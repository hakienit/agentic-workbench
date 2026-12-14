---
name: db-migration
description: >
  Changes the Postgres schema safely for P0: a numbered .sql file, existing rows, indexes, and
  verification. Use when a ticket adds or alters tables, columns or indexes. Tool choice **chưa có: M0**.
---

Purpose: an upgrade that keeps every existing database working, forward-only, under advisory lock.

**Workflow:**
1. Postgres version: docs say ≥ 15 (for `NULLS NOT DISTINCT`). Migration tool not yet chosen (M0 decision).
   Assume: numbered `.sql` files in `crates/wb-store/migrations/` or similar, run by `wb-server migrate`
   command.
2. File name: `0001-initial-schema.sql`, `0002-add-audit-table.sql`, etc. Append last, never edit old ones.
3. SQL:
   - New columns: `NOT NULL DEFAULT ...` or nullable, so existing rows stay valid.
   - Backfill in the same script: `ALTER TABLE ... ADD COLUMN; UPDATE ...;`
   - Drop: `ALTER TABLE ... DROP COLUMN` (not via `CREATE TABLE` rename dance unless necessary).
   - Foreign keys: `REFERENCES ... ON DELETE CASCADE` (or ON DELETE RESTRICT per design).
4. Indexes: add `CREATE INDEX` for each new lookup (filters, joins, WHERE clauses). Verify with
   `EXPLAIN (ANALYZE, BUFFERS) <your query>` on a Postgres copy: expect `Index Scan`, not `Seq Scan`.
5. Two Postgres roles (ADR-0004, mục 07 §5):
   - Owner role: runs `wb-server migrate` once at boot (advisory lock ensures single runner).
   - App role: server process, read/write DML only, no DDL, no UPDATE/DELETE on audit/event tables.
   Grant precisely per mục 07 §4 (single writer per table).
6. Code that reads the new schema: Rust in `crates/wb-store/` modules (one module per table group).
   Use `sqlx::query!` or parameterized queries; never string concatenation.
7. Test in `crates/wb-store/tests/migrations.rs` or similar:
   - Run all migrations on an empty Postgres (CI-06 part a).
   - For destructive upgrades, restore a backup from prior version and migrate forward (CI-06 part d,
     starts in bản phát hành thứ hai).
   - Assert schema version matches binary version (CI-06 part e).
8. Update `docs/p0/07-schema-data-ownership.md` section 3 or 4 if tables or owners changed.
9. Run `cargo test --package wb-store`, then `cargo test --workspace`.

**CI-06 checks** (mục 10 §6):
- (a) All migrations run on empty Postgres, correct version
- (b) Checksum of merged migration unchanged
- (c) No downgrade migrations
- (d) Prior-version backup + migrate forward (later)
- (e) Server refuses to start if schema version ≠ binary version
- (f) Two concurrent `wb-server migrate`: advisory lock, one wins
- (g) App role cannot UPDATE/DELETE audit/event/policy/execution tables, cannot run DDL

Checklist
- [ ] New file appended last; old files never edited or reordered
- [ ] Existing rows get defaults or in-script backfill
- [ ] Index per new query lookup; `EXPLAIN` checked
- [ ] Two Postgres roles respected: owner for migrate, app for server
- [ ] Test covers forward migration; backward in CI-06(d) later
- [ ] Schema docs in `docs/p0/07-schema-data-ownership.md` updated

Pitfalls
- Postgres refuses to load a migration you just edited (the advisory lock will deadlock). Always append.
- Two roles: app role has only `USAGE` on schema + `SELECT/INSERT/UPDATE/DELETE` on specific tables.
  `wb-server` running as app role cannot run `ALTER TABLE` or see `WB_MIGRATION_DATABASE_URL`.
- Migration tool not yet chosen: proposal comes in M0 ticket (consider: custom SQL files + psql, sqlx
  compile-time check too strict for forward-only evolution, or a lightweight runner in Rust).

---
name: dependency-update
description: >
  Updates or adds a Cargo crate (backend) or npm package (frontend/UI) with licence verification and
  quality gates. Use when a ticket bumps a dependency or proposes a new one.
---

Purpose: a dependency change that is justified, compatible, permissively licensed, and fully gated.

## Rust crates (backend: crates/)

1. Need: check `.claude/README.md` and docs/p0/02 §3 (crate dependency matrix). New dependencies must
   justify themselves (a few lines of code cannot meet the need); no new dependency for YAGNI.
   Check installed: `cargo tree -p <crate-name>`.
2. Read changelog/release notes between old and new version for breaking changes, Rust version bump,
   and licence changes. Report what you read.
3. Update: `cargo add <name>@<version> -p <target-crate>` or `cargo update <name> -p <target-crate>`.
   Pin versions consistently with existing crates in the same `Cargo.toml` (e.g., `tonic = "0.14"`,
   `serde = { version = "1", features = [...] }`).
4. Licence check: **chưa có: M1**. When defined, cargo deny or similar will fail if licence is not
   ALLOWED (MIT, Apache-2.0, BSD, ISC, etc.). Report to EM for PM decision if licence is outside ALLOWED.
5. Fix breakage in your own area only. Changes crossing owners go back to EM.
6. Run `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace`.
7. Packages for crypto, secrets, network (mTLS, TLS), process spawn, or sandbox need security-reviewer pass.
   Dev-only bumps skip it.

## npm packages (frontend: apps/web, packages/ui)

Tool and conventions **chưa có: M1**. When chosen, follow the same pattern: need, changelog, licence
check (CI gate for M1), and gates (jest, vitest, Playwright e2e per convention).

## Checklist
- [ ] Reason stated; changelog read between versions
- [ ] Version pinned per local convention
- [ ] Licence check passed (or **chưa có: M1**)
- [ ] All tests pass: `cargo test --workspace` (Rust) or npm/yarn per chosen tool (frontend, **chưa có: M1**)
- [ ] No vendor, client, or testing product names added to tracked files

## Pitfalls
- Rust: check Cargo.toml for the dependency's MSRV (Minimum Supported Rust Version).
- One dependency per change; no bulk updates.
- Security-review for crypto, spawn, network, or vault packages.

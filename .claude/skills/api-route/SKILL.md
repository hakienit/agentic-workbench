---
name: api-route
description: >
  Adds or changes a Workbench HTTP API route end to end (axum + OpenAPI via utoipa): handler, permission rule, error codes, tests and OpenAPI docs.
  Use when a ticket needs a new or changed endpoint in wb-server (`crates/wb-server/src/api/`).
---

Purpose: a route that is validated, classified by permission rule (CI-08), tested with refusals, and documented in OpenAPI spec (`docs/p0/02 §6.2`).

1. Add route to `crates/wb-server/src/api/` module by area. Prefix `/api/v1`. Pattern: `^/api/v1/<path>$` with `<ID>` for resource ID (`[0-9a-f-]{36}`), route param like `{projectId}`. Handler: `async fn route_name(State(state): State<AppState>, Path(params): Path<Params>, Json(body): Json<Body>) -> Result<Json<Response>>`.
2. Use axum extractors: `Path`, `Query`, `Json`, `HeaderMap`, `State`. Response status: 200 OK, 201 Created, 204 No Content, 400 bad request, 401 login-required, 403 forbidden, 404 not found, 409 conflict (state violation or Idempotency-Key duplicate with different body). Request and response: JSON only. Locking: Idempotency-Key header for writes (mục 09 §2). Validation: strong input validation at trust boundary (08 §1 lớp 5).
3. Put logic in `wb-domain` (pure functions, no IO), validation in domain constructors (throw `DomainError`). Call `Store::transaction` for writes. Use `wb-store` APIs that accept `&mut Tx` (single transaction for state change, event, and outbox command; mục 05 §4). Audit: call `audit_store.write(..., action, target, detail)` for security-relevant changes (mục 10 §7.6, CI-10 secret scan).
4. Errors: return `Result<..., AppError>`. Error types: `DomainError` (validation, e.g., invalid role name), `StorageError` (DB), `NotFoundError` (missing resource). Handler builds `ErrorResponse { error: { code: string, message: string, field?: string } }`. Code format per `docs/p0/08-security-sandbox.md §2` route table. For new codes, include in OpenAPI contract: (code, field, meaning, example). Frontend maps codes in `apps/web/src/api.ts` `MESSAGES`.
5. Permission rule in `docs/p0/08-security-sandbox.md §2` defines which routes check which 8-layer requirement (org, workspace, project, agent, node, worker, tool, resource). Each route claims ONE permission (e.g., `scope.read`, `run.submit`, `policy.edit`). Mục 08 §2 is authoritative; bảng in mục 02 §6.2 is a copy. Test (SEC-23, CI-08): list all routes from docs/p0/02 and verify each has a rule.
6. OpenAPI via utoipa: derive `OpenAPI` on request/response types, add `#[utoipa::path(...)]` macro on handler. Handler returns `OpenApiResponse<T>` for automatic 200/201 schema. Build descriptor: `wb-server openapi` prints JSON. CI-04 checks for drift (regen and fail if diff).
7. Lists: take `limit` (u32, default 50 or as spec says) and `cursor` (optional string) via `Query`. Core returns `{ items: [...], nextCursor?: string }`. Filter by membership (mục 08 §2): route danh sách lọc theo `visibleProjects(user_id)` nếu span nhiều project. Route chỉ có id đối tượng: scope từ hàng lưu, không từ request; người gọi không có `scope.read` ở scope đó nhận 404 (không phải 403).
8. Tests: `crates/wb-server/tests/` integration tests with compose stack. Cover success (200/201), error per code (400 for validation), and refusals (401 no session, 403 no permission, 404 not found, 409 state conflict, duplicate Idempotency-Key). Each test must fail without your change. No hardcoded sleeps; wait on observable state.
9. Test setup: `wb-acceptance` harness (chưa có: M1) or manual `curl`. Compose stack: `wb-server` on 0.0.0.0:3000, Postgres, test node enrolled. Session: `POST /auth/login`, extract `Set-Cookie`. Calls: `curl -b <cookie> ...` or test client.
10. Update `docs/p0/02 §6.2` route table and add route count. Mark features as `chưa có: Mx` if not implemented (e.g., Playwright e2e chưa có: M1).

Checklist
- [ ] Permission rule in `docs/p0/08-security-sandbox.md §2`; test (SEC-23, CI-08) verifies every route has a rule
- [ ] Input validated in domain; writes in `transaction`; `audit` for security-relevant changes (CI-10 secret scan)
- [ ] Error codes listed in OpenAPI contract; `cargo test --package wb-server` passes
- [ ] Refused-permission tests (401, 403, 404, 409); `cargo clippy -D warnings` clean
- [ ] `cargo fmt --check` clean; route in `docs/p0/02 §6.2` with Quyền column matched to `08 §2`

Pitfalls
- No permission rule = deny all by default (mục 08 §2). Test (SEC-23) fails when route missing. Frontend gets 403 instead of 200: feature looks broken.
- Too-weak rule on reads: `scope.read` without project scope leaks across projects. Use `scope.read` only after asserting project ownership (scope from stored row, not request).
- Idempotency-Key: writes (POST, PUT, DELETE) must accept it. Test duplicate with different body → 409. Test absent → accept once per immediate retry (mục 09 §2).
- Secrets (API key, git token): never return value, only metadata (exists, type). Never log. Secret store in `wb-server::secrets` (mục 02); fetch only in handler, pass to daemon via RPC (never in request).
- Daemon connectivity: messages queued in outbox (mục 06 §4); if daemon offline, delivery delayed. Handler does not wait for daemon confirmation (async).
- Fence and lease (mục 05 §8): test mutation of `WorkflowTask` Suspended lúc lease hết; dispatcher không ghi mà báo Orchestrator quyết (C-14, C-15, C-21).

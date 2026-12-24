# Change procedure for the frozen contracts C1 to C6

Owner: solution-architect. Ticket: WB-001 (contract 2.15 of `docs/specs/WB-001-tasks.md`; OQ-2 (b) of `docs/specs/WB-001.md`).

The record `freeze.json` in this directory lists the six contracts of `docs/p0/10-implementation-plan-acceptance-tests.md` §3, the files that make up each one, the owning `docs/p0` sections, a status, and a hash of the files. The test `crates/wb-acceptance/tests/freeze.rs` (A-41, A-42) recomputes every hash and fails when a file of a contract changed without a matching record update. `scripts/check.sh` runs it with the rest of the workspace tests.

Status:
- `candidate`: written and checked, G1 not yet declared.
- `frozen`: G1 is declared. The architect sets all six to `frozen` in one change when the PM accepts part A of WB-001 (OQ-2 (b)). Nothing else sets `frozen`.

**G1 declared on 2026-12-15.** The PM accepted WB-001 part A ("Chấp nhận WB-001 phần A, 3 phần còn lại theo đề xuất của em"). All six contracts are `frozen` since that date, with the hashes recorded before the acceptance. From now on the section "Additive only after G1" applies, and only R1 to R4 (section "Spike-forced changes") can reopen a contract. M0 itself stays open until WB-002 closes the spikes.

## Before G1

This section is history since 2026-12-15; it applied while the contracts were `candidate`.

- Any change to a contract file is allowed, additive or not.
- The owning section reviews it (next sections), and the change updates the text of that section where the text changes.
- The hash in the record is updated as in "Updating a hash".

## Additive only after G1

After G1, a change to C1 to C6 must be additive. Old data, old peers and old clients keep working without change. The rule of each contract comes from its owning section:

- C1, proto (06 §9): add messages, fields, enum values and RPCs with new numbers only. Never change or reuse a number, a name, a type, a label, presence (proto3 `optional`; WB-001 §10, D31), oneof membership or a streaming mode. A removed field becomes `reserved`. The descriptor tests of `crates/wb-proto/tests/proto_check.rs` enforce these rules against the committed baseline (WB-001-tasks 2.9). A breaking change opens package `workbench.node.v2`; it is not an edit of v1.
- C2, domain types (02 §5, 05, 09 §1): add types, functions, enum variants and error codes. Never change the meaning of an existing value, a transition row, a guard or a retry flag. A new transition row or state (R3) is not additive unless the owning section says so.
- C3, event schema (06 §9): add event types and optional fields without a `schemaVersion` bump. A change of meaning, a removed field, or an optional field made required bumps `schemaVersion`, and it is not additive. Stored events are never rewritten (07).
- C4, policy snapshot (08 §3): add optional fields, or accept input that was refused before (loosening a validation). Narrowing the accepted set, or changing what `merge` returns for an existing input, is not additive (WB-001 §10, D28).
- C5, HTTP API (02 §6.1): within `/api/v1` add routes and add response fields only. Never change the meaning of a field, or the `x-permission` or `x-permission-condition` of a route. 08 §2 wins over 02 §6.2 on conflict, so a permission change starts in 08 §2. Three more rules, decided for WB-003 (T-15, 2026-12-15):
  - **Statuses.** Adding an error status (4xx or 5xx) to an existing operation is additive, and so is adding a header to an error response. Reason: RFC 9110 §15 makes a client treat a status code it does not recognise as the `x00` code of its class, so a client written against the older document still reads the new status as a client or server error. The owning section lists the new status first (02 §6.1 for the API-wide rule, 08 §2 or §11 when it comes from a security rule). Not additive: removing a declared status, changing the success status of an operation, or giving an existing status a new meaning on an operation that is already served.
  - **Error codes.** Adding a `code` value to the error body is additive. Changing the meaning of a code is not.
  - **Generic bodies.** A body declared as a generic object (WB-001-tasks 2.16: "adding a real schema later is an additive change") may be replaced by a named schema while the route has never been served. Once a route is served, its request schema may only accept more, and its response schema may only gain fields.
- C6, migration 0001 (07 §7): a merged migration file is never edited. Schema changes come as a new, higher-numbered file in `crates/wb-store/migrations/`, by expand and contract for a breaking change. New files are outside C6, so they do not change its hash. After G1, a change of the C6 hash is a violation, never an update: revert it and write the next migration instead.

A need that cannot be met additively, and that no reopen condition (R1 to R4) covers, follows the versioning path of the owning section: a new proto package, a new `schemaVersion`, a new migration, or a new API version. If none fits, the EM takes it to the PM; G1 is not reopened by a team decision.

### Changes recorded after G1

Each entry names the contract, why it is additive, the hash it changes, and who reviews it. The hash itself is updated as in "Updating a hash", after the engineer task has regenerated the files; this list never holds a hash. One exception (2026-12-15, task A-2 of WB-003): entry 1 quotes the C5 hash, because the EM wrote it into `freeze.json` outside the order of "Updating a hash" and the entry records what was written. If the two ever differ, `freeze.json` is the record and the quote here is stale.

1. **C5, WB-003 part A (approved by the PM on 2026-12-15: "approve WB-003", PM-4 (a) and T-15).** Status: built, reviewed (security and code review) and accepted by the PM with part A (2026-12-15); the fix wave `e0624f5` did not change `openapi.json`, so the C5 hash stays. Until then: recorded, not yet built. Built by B-02 (wave W2, merged as `d44cbcd` per the commit subject). The EM reports the live freeze test green at `d50bf0c` with the hash below; which commit first carries that hash in `freeze.json` was not checked. Content as recorded before the build:
   - New route `POST /api/v1/me/password`, label `authenticated`, body `ChangePasswordRequest`, success 204. Its rule is in 08 §2 and its row in 02 §6.2 (written first, 2026-12-15). C5 grows from 66 to 67 operations. Additive: a new route.
   - New error statuses on existing operations, per the matrix of contract 2.9 of `docs/specs/WB-003-tasks.md`: 401 on login and on `/metrics`; 403 on every state-changing operation (the `Origin` check of 08 §11); 400 on list operations (`limit`, `cursor`); 404 on `/metrics` (no token configured); 413 and 415 on state-changing operations; 421 and 500 on every operation; 429 on login; 503 on `/readyz`. Additive under the "Statuses" rule above.
   - Error body: unchanged shape; the API error codes of 02 §6.1 are new `code` values. Additive. The request id travels only in the `X-Request-Id` header (02 §6.1, 09 §5), so that identical failures have byte-identical bodies (WB-003 3A-15).
   - 409 description widened to name a duplicate unique value (slug, email) and the last-organization-admin rule (T-16). Additive: the status already existed on these operations; no served client saw the old text.
   - Named schemas replace generic bodies on routes never served before: users (11 to 14), members (15 to 23), `GET /me`, `GET /audit-records` (62). `UserDto` gains `status`. Additive under the "Generic bodies" rule.
   - Hash it changes: C5 only (`crates/wb-server/openapi.json`). The engineer task regenerates the file with `cargo run -q -p wb-server -- openapi`; the solution-architect copies the new C5 hash into `freeze.json` at the end of part A, and only that hash (as built, the EM wrote it after B-02: see the exception below). From the moment the regenerated file lands until that update, the live freeze test (`live_freeze_record_is_valid_and_matches_the_files`) is red; this is the one planned red window of WB-003.
   - Reviewed by: the solution-architect against 02 and 08 (the owners of C5); the security-reviewer for the new route's rule and for the statuses that come from security rules (401, 403, 421, 429); the code-reviewer for the diff.
   - Not changed: any other contract. C2 stays untouched; WB-003 adds no type to `wb-domain`.
   - As built (read by the solution-architect in `crates/wb-server/openapi.json` at `d50bf0c`, 2026-12-15; the file was not diffed against its version before B-02):
     - 67 operations. `POST /api/v1/me/password` is `changeMyPassword`, label `authenticated`, body `ChangePasswordRequest`, success 204. Rule in 08 §2, row in 02 §6.2, count 67 in 02 §6.2. Additive: a new route.
     - The status matrix of contract 2.9 is declared per operation (`changeMyPassword`, for example, declares 400, 401, 403, 409, 413, 415, 421, 500 beside its 204); `routes.rs` holds `needs_session` and `can_refuse` on the permission label and a unit test `status_matrix_of_2_9`. Login's 429 declares the header `Retry-After` (integer seconds). Additive under "Statuses" (a new error status, and a header on an error response).
     - Typed bodies: the nine schemas that contract 2.15 names as new are present (newness taken from 2.15, not from a diff), `UserPage`, `CreateUserRequest`, `ResetPasswordRequest`, `ChangePasswordRequest`, `MembershipDto`, `MembershipPage`, `PutMemberRequest`, `AuditRecordDto`, `AuditRecordPage`. They replace generic bodies on routes that no server had served. Additive under "Generic bodies".
     - `UserDto` gains `status` (`"active"` or `"disabled"`), listed in `required`. Additive under the C5 rule "add response fields": it is a response field, and no route that returns `UserDto` was served before WB-003, so no client exists that a required field could break.
     - New C5 `sha256`: `7f023b054a9a73f146f69f30e442dd7e70a86b7e44ae72d6f85380e3d04adb4c`. No other contract hash changed for this entry.
   - Exception to "Updating a hash" (2026-12-15): the EM, not the solution-architect, wrote the C5 hash into `freeze.json`, after B-02 (EM report; the commit was not checked), so the planned red window closed before the end of part A instead of at A-2. Two consequences. (a) The hash was set before the security-reviewer and the code-reviewer read the diff, so a review finding that changes `openapi.json` changes the hash again; that change gets its own line under this entry, with the new hash, and the same reviewers. (b) Task A-2 did not recompute the hash (no shell in that task). It checked that `freeze.json` holds the value above, and relies on the EM's report that `scripts/check.sh` and the live freeze test are green at `d50bf0c`. The A-2 edit itself adds only a `note` to the C5 entry of `freeze.json`; the checker in `freeze.rs` does not read that key.
   - Review status (2026-12-15): solution-architect, done for the facts above, against 02 §6.2 (row and count 67) and 08 §2 (rule of the new route). Security-reviewer and code-reviewer: pending; their findings go to "Review of part A" in `docs/specs/WB-003-tasks.md`.
2. **C1 and C3, R2 option (a) (approved by the PM on 2026-12-15: "Duyệt R2: thêm subagentName và delegationRef").** Status: merged on 2026-12-15 ("feat: add optional subagentName and delegationRef to AGENT_DELEGATED (R2)"); the R2 note in `freeze.json` was missing until 2026-12-24. Read on 2026-12-15, before the merge: the proto fields (numbers 4 and 5, `optional string`) and the `PlatformEvent::new` check in `crates/wb-domain/src/event.rs` (1 to 256 bytes, `char::is_control`) match this record. Content:
   - Two optional fields on the `AGENT_DELEGATED` payload: `subagentName` (from `system/task_started.subagent_type`) and `delegationRef` (the `id` of the delegate `tool_use`). Shape and validation are in 06 §4 (written first, 2026-12-15); the adapter rule is in 03 §7.
   - C1 (proto): `optional string subagent_name = 4;` and `optional string delegation_ref = 5;` in `AgentDelegatedPayload`, appended after the last used number (3); JSON names `subagentName`, `delegationRef`. Additive under the C1 rule: new fields with new numbers; no existing number, name, type, label or presence changes.
   - C3 (domain event schema): both fields optional, absent when unknown; when present, a non-empty string of at most 256 bytes with no control characters. No `schemaVersion` bump (06 §9). Additive under the C3 rule: optional fields only; stored events without them stay valid and are never rewritten.
   - R2 itself did not occur (SP-02 found a stable delegate id), so this is not a reopen. It is the recorded exception of "Spike-forced changes" (an additive change the PM decides), option (a). In the same `freeze.json` update as the hashes, the R2 entry of the `reopen` register gets a `note`: "did not occur; option (a) approved by the PM on 2026-12-15 as an additive change of C1 and C3". The `freeze.rs` checker does not read the `reopen` entries, so the note does not change a test. C1 and C3 stay `frozen`.
   - Hashes it changes: C1 (`proto/` files and the descriptor baseline, re-blessed by the qa-engineer as in "Updating a hash", step 1) and C3 (`crates/wb-domain/src/event.rs`). If any other contract hash differs (for example C2, if a type or error code lands in another `wb-domain` file), stop as in step 3 and review it first.
   - Who updates the record: at the EM's request (2026-12-15), the EM copies the new C1 and C3 hashes into `freeze.json`, and only those, after the engineer's change lands and `proto_check` and the `wb-domain` tests pass. This is a named exception to "Only the solution-architect edits `freeze.json`" (end of this file); the solution-architect reviews the diff of `freeze.json`. From the moment the changed files land until that update, the live freeze test is red; this is the planned red window of this change, as in entry 1. The two windows can overlap: while entry 1 is open, a C5 difference belongs to entry 1, and while this entry is open, a C1 or C3 difference belongs to this one; neither is an unreviewed change under step 3 of "Updating a hash". Each update copies only its own hashes, and the live test is green only after both.
   - Reviewed by: the solution-architect against 06 (owner of C1 and C3) and 04 (owner of C1; no text change needed); the code-reviewer for the diff. No security-reviewer: no permission, secret or sandbox rule changes; the fields carry framework names and ids, which pass redaction like any other payload string.
   - Not changed: C2, C4, C5, C6.
3. **C5, WB-003 amendment D-3 (approved by the security-reviewer on 2026-12-22 with conditions, under WB-005 PM-13 (a)).** Status: built on the Rust side; browser proof on macOS 26 recorded on 2026-12-22 in "Amendment D-3". Content:
   - Only the description of the `Set-Cookie` header of the login response changes: `Secure` is present unless `WB_PUBLIC_URL` is http on loopback (08 §11). Additive: no route, field, schema, status or permission changes. The behaviour change itself is decided in "Amendment D-3" of `docs/specs/WB-003.md` and ADR-0010.
   - Hash it changes: C5 only, as printed by `cargo test -p wb-acceptance --test freeze` in the EM's run; no other contract hash differed. The solution-architect copied it into `freeze.json` on 2026-12-22 and did not recompute it (no shell in that task).
   - `apps/web/src/api/schema.d.ts` is generated from this document and must be regenerated in the same commit.
   - Reviewed by: the solution-architect against 08 §11 and 02 (no text change needed there); the security-reviewer for the rule; the code-reviewer for the diff.
   - Not changed: C1, C2, C3, C4, C6. Independent of entry 4.
4. **C5, WB-008 part A (spec approved by the PM on 2026-12-22).** Status: built on 2026-12-22 by A-01 and A-08 of `docs/specs/WB-008-tasks.md`, contract 2.8; hash copied the same day. Content:
   - Named schemas `CreateNodeEnrollmentRequest`, `NodeEnrollmentDto`, `NodeDto`, `NodePage` and `ActivateNodeRequest` replace the generic bodies of `createNodeEnrollment`, `listNodes`, `getNode`, `activateNode`, `disableNode` and `enableNode`. No server has served these routes. Additive under "Generic bodies". The last three are served from part C on and are typed now, so C5 is regenerated once.
   - New error status 404 on `createNodeEnrollment`: the organization, workspace or node is not visible to the caller (08 §2). Additive under "Statuses".
   - `NodeDto` holds `disabledAutomatically` (boolean, required): the system, not a person, disabled the node (WB-008 Q-2 (a), PM, 2026-12-22). Part of the new schema, so additive.
   - New error code `conflict.reenroll_required` on the existing 409 of `enableNode` (08 §10). Additive under "Error codes".
   - Two new condition texts (decided by the PM on 2026-12-22; built by A-08, a second regeneration). The owner of a personal node sees it without a membership (08 §2). `x-permission` stays `node.read` on both. Exact `x-permission-condition`:
     - `listNodes`: `filtered by membership, or the owner of a personal node`
     - `getNode`: `or the owner of a personal node`
     Additive: no released server has served these routes, and the text is free text, not a machine-read rule. Operations with a condition: 5 before, 7 after.
   - Unchanged: the number of operations, every `x-permission`, and the other five `x-permission-condition` texts.
   - Hash it changes: C5 only. Planned red window of the live freeze test: from the regenerated `openapi.json` of A-01 until the solution-architect copies the C5 hash into `freeze.json`. Copy it only after the regeneration of A-08; a hash taken earlier is not the final one. Closed on 2026-12-22: the freeze test in the EM's run on the final file differed for C5 only, and the solution-architect copied that value without recomputing it.
   - As built (read by the solution-architect in `crates/wb-server/openapi.json`, 2026-12-22): the five schemas, the bodies of the six node operations, the 404, the 409 text of `enableNode`, both condition texts and the count of 67 operations match this entry. `NodeDto` and `NodePage` hold no certificate or token; only `NodeEnrollmentDto` holds a token. The solution-architect had no shell to diff the file, so the EM compared it with `98c95aa`, operation by operation, on 2026-12-22: 67 operations before and after, none added or removed; every `x-permission` is the same; only the six node operations of this entry changed; five schemas added, none removed or changed; 5 conditions before, 7 after; nothing else changed at the top level. The freeze test passes with the new record (EM's run, 2026-12-22: 21 passed, 0 failed).
   - Reviewed by: the solution-architect against 02 and 08; the security-reviewer for the 404 rule and for the absence of certificate and token material in `NodeDto`; the code-reviewer for the diff.
   - Not changed: C1 (refusals use the gRPC status), C2, C3, C4, C6.
5. **No contract hash, WB-009 migration 0002 (spec approved by the PM on 2026-12-24, "Duyệt lần 37").** Status: recorded, not built. Listed here because it replaces two triggers that C6 created. Content:
   - New file `crates/wb-store/migrations/0002_break_glass_redaction.sql`, contract 2.7 of `docs/specs/WB-009-tasks.md`, ADR-0028. The row triggers of `platform_event` and `audit_record` allow the one replacement of 08 §12a; two indexes; UPDATE and DELETE on `pki_ca` revoked from `wb_app`.
   - It follows the C6 rule above: `0001_baseline.sql` is not edited and a new file is outside C6. A changed C6 hash would be a violation, so there is no planned red window.
   - Additive for data: no row or column changes. For behaviour, the triggers refuse less, for the owner role only; the revoke removes a right that no code uses.
   - Reviewed by: the solution-architect against 07 and 08; the security-reviewer (triggers and grants), before the merge; the code-reviewer for the diff.
   - Not changed: C1 to C6.
6. **C1 and C2, WB-010 part A (10-T-4; spec approved by the PM on 2026-12-24, "Duyệt lần 37").** Status: built on 2026-12-24 by A-01 and A-02 of `docs/specs/WB-010-tasks.md`; hashes copied the same day; accepted by the PM with part A on 2026-12-24 ("Duyệt lần 45"). Caused by contradiction 10-C-6: 06 §2.1 wants organization, workspace and project in every worker event, and no message carries them. Content:
   - C1, `command.proto`, `DispatchTaskPayload` (last used number 9): `string organization_id = 10; string workspace_id = 11; string project_id = 12;`.
   - C1, `worker_ipc.proto`, `IpcStart` (last used number 10): `string organization_id = 11; string workspace_id = 12; string project_id = 13; uint64 grace_ms = 14; uint64 kill_grace_ms = 15; string sandbox_check_address = 16;`. The descriptor baseline is re-blessed.
   - C2, `crates/wb-domain/src/command.rs`, `DispatchTaskPayload`: `organization_id: OrganizationId`, `workspace_id: WorkspaceId`, `project_id: ProjectId`, all required. C2, `crates/wb-domain/src/lib.rs`: one line `pub mod adapter;`. The new file `adapter.rs` belongs to C7 and is outside C2 until G2.
   - `crates/wb-proto/src/convert.rs` (no contract file) copies the three ids both ways. An empty string is `ConvertError::Missing`, another bad value `ConvertError::Invalid`.
   - Additive for C1 under 06 §9: new fields with new numbers; no number, name, type, label or presence changes; no new `ipc_version`, because daemon and worker always ship together. Without proto3 `optional`, an empty string or 0 means "missing" and the reader refuses it.
   - C2 adds three required fields to an existing type. Strictly read, a stored `DISPATCH_TASK` without them would no longer parse. None exists: no code creates or stores that command before M4, and no released daemon or server exchanges it. Same reasoning as `UserDto.status` in entry 1. Once M4 stores the first such command, this reasoning no longer holds.
   - Compatibility checks: `proto_check.rs` against the old baseline first, without re-blessing (it must report no breaking change); then the re-bless; `tests/convert.rs` round trip with the three ids and one refusal per missing id; `tests/descriptor.rs` unchanged and green.
   - Hashes it changes: C1 and C2 only. Planned red window of the live freeze test: from the merge of A-01 until the solution-architect copies the two hashes from the freeze test's output. If C3, C4, C5 or C6 differs, stop. On 2026-12-24 the freeze test differed for C1 and C2 only (EM report); the solution-architect copied the two values and did not recompute them.
   - As built (read by the solution-architect on 2026-12-24 in both proto files, `command.rs` and `lib.rs`): names, types and numbers match this entry. `command.rs` also gained a unit test for the three ids. The solution-architect had no shell to diff the files. The EM reports 12 proto lines added and none removed, and `proto_check` 28 of 28 against the old baseline before the single re-bless. The baseline is binary and was not read.
   - Reviewed by: the solution-architect against 06, 04 (C1) and 02, 05, 09 (C2): 06 §2.1, §7.2, §9 and 04 §4.2, §9.4 are updated; 02, 05 and 09 need no change. The security-reviewer for `sandbox_check_address` and for the code of A-01: accepted on 2026-12-24 (EM report). The code-reviewer for the diff: pending. The architect decides (additive, not forced by R1 to R4), and the EM informs the PM.
   - Not changed: C3, C4, C5, C6.
7. **C2, WB-010 part B (shared redaction).** Status: recorded and built on 2026-12-24 by B-01 of `docs/specs/WB-010-tasks.md`; hash copied the same day; not merged. Content:
   - One line `pub mod redact;` in `crates/wb-domain/src/lib.rs`. The new file `redact.rs` moves there from `wb-worker` and is outside the C2 file list: it holds rules of 08 §9, not a contract type.
   - Reason: worker and daemon must redact by the same rules, and neither may depend on the other (02 §3). A copy would put security code in two places.
   - Additive under the C2 rule: a new module; no existing type, value or transition changes. No new dependency of `wb-domain`.
   - Hash it changes: C2 only. Planned red window: from the merge of B-01 until the solution-architect copies the C2 hash from the output of the freeze test. If another hash differs, stop. On 2026-12-24 the EM gave the C2 value only; the solution-architect copied it and did not recompute it. The live freeze test on the updated record is still to be run by the EM.
   - As built (read by the solution-architect on 2026-12-24): `lib.rs` holds the module lines known before plus `pub mod redact;`, and nothing else. `redact.rs` uses only the standard library and `serde_json`, which `wb-domain` already had. The solution-architect had no shell to diff the files.
   - Reviewed by: the solution-architect against 02, 05, 09 (no text change needed): done on 2026-12-24. The security-reviewer for the module and the code-reviewer for the diff: finished and accepted (EM report, 2026-12-24).
   - Not changed: C1, C3, C4, C5, C6.

## Review by the owning section

- Every entry of `freeze.json` names its owning sections under `owners`. A change to a contract is reviewed against each owning section of that contract:
  - C1: 06, 04. C2: 02, 05, 09. C3: 06. C4: 08. C5: 02, 08. C6: 07.
- The solution-architect owns `docs/p0` and does this review. The review records which owning sections it checked, and whether the change is additive (after G1).
- When the change makes a section's text wrong, the same change edits that section. A contract file never says more than its owning section.
- The security-reviewer also reads every change to C4, to the permissions of C5, and to the grants, triggers and closing check of C6 (and of any later migration that touches roles or grants). The code-reviewer reads every diff.
- Formatting counts. Hashes cover file bytes, so `rustfmt`, a comment edit or a regenerated file with a new tool version also changes a hash and needs this review (WB-001-tasks §5, "Freezing a large surface").

## Spike-forced changes

A spike result can force a change that is not additive. Only R1 to R4 can reopen a frozen contract (OQ-2 (b), answered by the PM on 2026-12-15). The register is also in `freeze.json` under `reopen`.

| Id | Spike outcome | Written fallback (`docs/p0/10` §4) | Effect on C1 to C6 |
|---|---|---|---|
| R1 | SP-03 Linux differs from macOS | ADR-0014 fallback: a third listener only for `Enroll`; `docs/p0/01` §5.3 gets a row; compose publishes another port | C1: not stated whether `Enroll` stays in `NodeGateway` or moves to another service |
| R2 | SP-02 question 1: no stable delegate id | `AGENT_DELEGATED` is tied by order of appearance; AC-08 asserts less | C1, C3: payload shape of `AGENT_DELEGATED`: not stated |
| R3 | SP-02 question 7: no approval gate inside the run and fallback A fails | ĐX-09 (PM approved, conditional): add a `WorkflowTask`-level approval step before dispatch (`docs/p0/05` §7); design unwritten (PH-02) | C2: new transition and state in the `WorkflowTask` table; the guard of T2 would change; whether this is additive: not stated |
| R4 | SP-02 question 5: no usage per subagent | `attribution = ParentTotalOnly` | not stated whether C3 carries this field (it is named in the adapter spec, C7) |

Who decides:
- The change touches `docs/p0/05` or `docs/p0/06`: the PM decides. The EM brings the options and the architect's recommendation.
- Otherwise: the architect decides, and the EM informs the PM.
- An additive change caused by a spike follows the normal owner review. One recorded exception: the optional `AGENT_DELEGATED` fields of R2 option (a) are additive under 06 §9, but the PM decides them, because the shape of that payload is an open PM item (WB-001-tasks 9.6).

SP-02 outcome (`docs/p0/spikes/sp-02-claude-cli.md`, 2026-12-15, `claude` 2.1.346 on macOS): R2, R3 and R4 did not occur. Nothing is reopened.
- R2: a stable delegate id exists (`tool_use.id` of the `Agent` call, also `task_started.tool_use_id` and `parent_tool_use_id`). Option (a) of the recorded exception above therefore applies. **Approved by the PM on 2026-12-15** ("Duyệt R2: thêm subagentName và delegationRef"): two optional fields on `AGENT_DELEGATED`, `subagentName` (from `task_started.subagent_type`) and `delegationRef` (the delegate `tool_use.id`), with new proto field numbers and no `schemaVersion` bump (06 §4, §9). Recorded as entry 2 of "Changes recorded after G1".
- R3: not triggered, with one open condition: the in-band gate is reached only for commands the CLI escalates; full coverage of the `Ask` rules (a broad rule such as `"Bash"`) is not yet proven (03 §6). If it fails, fallback A is the next step and R3 can still occur.
- R4: not triggered. Per-subagent numbers exist but are a snapshot of the child's last request; `Exact` needs a sum over the child's messages (03 §7). No contract field changes. **Corrected on 2026-12-24: R4 occurred.** See the next paragraph but one.

State on 2026-12-24 (WB-002 B-07, prepared): R1 did not occur (SP-03 on Linux x86_64 gave the macOS result). R2 did not occur. R4 occurred (next paragraph; this line first said that it did not). R3 did not occur so far and is not excluded; its open condition above is still untested. The reopen conditions belong to G1, not to M0: closing M0 does not end them, and this section applies unchanged afterwards. If R3 occurs, the approval step may also touch C3 (`APPROVAL_REQUIRED` is sent only by a worker) and need a new migration (`approval.execution_id` is required), beyond the C2 effect in the table.

**R4 occurred (recorded on 2026-12-24, found by the qa-engineer in WB-010 part A).** "Not triggered" rested on the belief that a child's total can be summed from its own messages. The recordings of `claude` 2.1.346 disprove it: the messages give 16 output tokens where the child used 339 (`subagent`), and 18 where it used 146 (`subagent-forward-text`). The true values are `result.modelUsage` minus the parent's `result.usage`. Decision: the written fallback, `attribution = ParentTotalOnly`, with no usage on the child (03 §7). It changes no file of C1 to C6 and no hash, because C3 already has the value and the child's `usage` is optional. So nothing is reopened. The architect decides, because the change touches neither 05 nor the payload shapes of 06; the EM informs the PM. Limit: the recordings came through a rewriting proxy (03 §11.3), so the numbers are not the provider's. The conclusion rests on the difference inside one stream, and on the missing message of the child's last request in `subagent`.

R5 to R7 of the WB-001 risk table have no stated effect on C1 to C6, and WB-002 reports them as notes. If one of them turns out to change a contract, it is handled as R1 to R4 are.

Steps for a reopen:
1. The EM records which R condition occurred, with the spike note as evidence.
2. The decider (above) chooses the change. The architect writes it into the owning sections, and an ADR when the decision is lasting.
3. Engineers change the contract files. Then the record is updated as in "Updating a hash", with the R id named in the change.

## CI-01 rule table

The CI-01 checker (`crates/wb-acceptance/tests/ci01_deps.rs`, contract 2.14) holds the allowed crate edges and third-party rules. Its source of truth is the dependency matrix of 02 §3. It is not a frozen contract, but an edit to its rule table needs architect review. The table changes only together with 02 §3, and 02 §3 changes first.

## Updating a hash

1. Regenerate what is generated, never edit it by hand:
   - C5: `cargo run -q -p wb-server -- openapi > crates/wb-server/openapi.json`.
   - C1 baseline: after an additive proto change passes the breaking rules, the qa-engineer re-blesses once with `WB_BLESS_PROTO_BASELINE=1 cargo test -p wb-proto --test proto_check`, then runs the same test without the variable. Before G1 the baseline is re-blessed after any reviewed proto change.
2. Run `cargo test -p wb-acceptance --test freeze`. The live test `live_freeze_record_is_valid_and_matches_the_files` fails, names each contract whose hash differs, and prints the computed hashes of all six as a JSON array that can be pasted into the record.
3. The solution-architect copies the `sha256` of each contract that the reviewed change touched, and only those. If another contract shows a different hash, that change was not reviewed: stop and find it. Never paste all six without that check.
4. The EM runs `scripts/check.sh`. The live freeze test must pass.

The list of paths of a contract lives in two places: `CONTRACT_PATHS` in `freeze.rs` and contract 2.15 of `WB-001-tasks.md`. The live test fails when the record lists other paths, so a file cannot drop out of a contract quietly. Changing the paths needs architect review of both places and of the record in one change.

Only the solution-architect edits `freeze.json` (two recorded exceptions in "Changes recorded after G1": entry 2, where the EM copies the C1 and C3 hashes and the architect reviews the diff; and entry 1, where the EM wrote the C5 hash after B-02 of WB-003 and the architect recorded the value at task A-2 without recomputing it, 2026-12-15. Until 2026-12-15 this sentence named one exception). The status moved from `candidate` to `frozen` once, at G1 (2026-12-15). A reopen under R1 to R4 updates the hash, and the status stays `frozen`. An additive change after G1 also updates only the hash, after the review of "Review by the owning section"; the status stays `frozen`.

# 0035: `wb-server::policy` computes the snapshot through a pure function that `wb-workflow` receives; `wb-workflow::executions` writes the row

Status: accepted (2026-12-27, advisor decision 14). The security-reviewer reads it before task 11A-T2 is built. Changes the writer in one row of `docs/p0/07` §4, so it needs acceptance, not only a reading. The crate matrix of `docs/p0/02` §3 does not change. Builds on ADR-0004 (native backend, one step is one transaction).
Ticket: WB-011 (part A: 11A-09, 11A-10, 11A-11)

## Context
- E2 creates the execution and freezes its policy snapshot in one transaction (`docs/p0/05` §3, §4). That transaction belongs to `wb-workflow`.
- `docs/p0/07` §4 makes the module `policy` of `wb-server` the writer of `execution_policy_snapshot`, called by the orchestrator at E2. `docs/p0/02` §3 forbids `wb-workflow` to depend on `wb-server`. Neither text says how the call is made.
- The same gap exists for the stored JSON form of a run event: `payload_to_json` is in `wb-proto`, which `wb-workflow` may not use (`docs/p0/02` §3), and which `wb-server` may name only under `node_gateway/` (CI-02).
- `execution_policy_snapshot` is append-only, by trigger and by the grants of `wb_app`.

## Decision
1. **Port.** `wb-workflow` gets three plain functions (four with point 6) when `wb-server` builds the backend:
   - `freeze(&FreezeInput) -> Result<PolicySnapshot, ValidationFailure>`, implemented in `wb-server::policy`. It is pure: no IO, no clock, no random value. Ids and the time are fields of `FreezeInput`.
   - `encode(&EventPayload) -> serde_json::Value`, implemented in `node_gateway` as a wrapper of `payload_to_json`.
   - `project(&PolicySnapshot) -> (Vec<ToolDefinition>, Vec<Permission>)` (type `ProjectFn`), implemented in `wb-server::policy::projection`. It gives the `tools` and `permissions` of `AgentExecutionInput` at E2, computed only from the frozen snapshot (`docs/p0/08` §3). Pure, like `freeze`.
   They are function values, not a trait: there is one implementation, and a test passes its own function.
2. **Inputs.** `wb-workflow::native` reads the rows for `FreezeInput` in the transaction of the step. The server adds the installation switches at construction.
3. **Writer.** `wb-workflow::executions` inserts the snapshot in the transaction of E2, and is the only caller of that writer (CI-03). Before the insert it checks `validate()` and `hash_matches()`, and that the execution id, the snapshot id and the submitter are the ones it asked for. Otherwise the step fails and nothing is stored. The submitter is always `workflow_run.submitted_by`, never the caller of the request that drives the step: another user may resend the same key and body and take on an unfinished run. The columns `isolation` and `credential_mode`, also that of `agent_execution`, are copied from the snapshot; `organization_id` and `project_id` come from the run row.
4. **Who decides.** Only `wb-server::policy` decides what a snapshot allows. `wb-workflow` never builds or changes a field of a snapshot.
5. **Stored forms.**
   - `execution_policy_snapshot.content_sha256` is the `hash` of the snapshot without the prefix `sha256:`.
   - `workflow_definition.spec_sha256` is the SHA-256, in lowercase hex, of the JSON of the typed spec: the value that is stored, not the bytes of the request.
   - `workflow_run.failure` of a run that fails in Validating is `{code, class, message}`. `class` is the retry class of the code, here always `validation`. `message` names a field, never a value.
   - The actor of every step of a run is `workflow_run.submitted_by` (point 3).
6. **Fourth function (added 2026-12-27; built for Validating in T9b, not yet for E3; WB-012 12B-26, 12B-27).** `may_submit(&SubmitterRoles) -> bool` (type `MaySubmitFn`), implemented in `wb-server::policy` with the role table of `docs/p0/08` §2. `wb-workflow` reads the roles of the submitter under a lock, in the transaction of the step, and asks this function; it never reads the role table itself. Validating uses it, and E3 uses the same one. Contract: `docs/specs/WB-012-tasks-2.md` 3.3.

## Consequences
- `docs/p0/07` §4, row `execution_policy_snapshot`: "computed by `policy`, written by `wb-workflow::executions` at E2". The rule "one writer" holds.
- CI-03 gets one new rule for the new store module. No crate edge, no migration, no network call. Local and hosted behave the same.
- The orchestrator can be tested without `wb-server`.
- Reversible: if a later policy needs IO, the function becomes asynchronous. The stored data does not change.

## Alternatives
- **The port also writes** (keeps 07 §4 to the letter): the function would be asynchronous and take the transaction, so a type of `wb-store` would stand in the public interface of `wb-workflow`, outside `native/` and `executions/`, against CI-02.
- **Compute the snapshot in `wb-server` before the step**: the definitions, ceilings and the key could change between the computation and E2, and the snapshot would then not match what the transaction read.
- **Move the freeze into `wb-workflow` or `wb-domain`**: the workflow engine would decide about permissions, or C4 would gain the rules of an installation. Hard to take back.

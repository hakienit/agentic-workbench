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
- C5, HTTP API (02 §6.1): within `/api/v1` add routes and add response fields only. Never change the meaning of a field, or the `x-permission` or `x-permission-condition` of a route. 08 §2 wins over 02 §6.2 on conflict, so a permission change starts in 08 §2.
- C6, migration 0001 (07 §7): a merged migration file is never edited. Schema changes come as a new, higher-numbered file in `crates/wb-store/migrations/`, by expand and contract for a breaking change. New files are outside C6, so they do not change its hash. After G1, a change of the C6 hash is a violation, never an update: revert it and write the next migration instead.

A need that cannot be met additively, and that no reopen condition (R1 to R4) covers, follows the versioning path of the owning section: a new proto package, a new `schemaVersion`, a new migration, or a new API version. If none fits, the EM takes it to the PM; G1 is not reopened by a team decision.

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

Only the solution-architect edits `freeze.json`. The status moved from `candidate` to `frozen` once, at G1 (2026-12-15). A reopen under R1 to R4 updates the hash, and the status stays `frozen`. An additive change after G1 also updates only the hash, after the review of "Review by the owning section"; the status stays `frozen`.

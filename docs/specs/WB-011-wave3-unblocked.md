# WB-011 and WB-012: what can move while the PM's answers are open

Written by the solution-architect on 2026-12-28, from main at `c4a6cfb`. By reading only: nothing was built or run. This file approves nothing. Where it says that a decision is needed, that decision does not exist yet.

## 1. Answer in short

- **No task of Wave 3 (11B-T0 to 11B-T5) can start.** Parts C, E and F of WB-011, and parts C, D and F of WB-012, cannot start either. Section 5 names the answer that each one waits for.
- **Five small items can start now** (section 3): the split of part D (docs), the correction of stale plan texts (docs), spike SP-04 (the EM opens its ticket first), a test gap of the egress proxy, and the diagnosis of the flake 5A-34. None of them brings the first dispatch nearer by itself.
- **One piece of product code, the provider keys of WB-011 part D, waits for no recorded answer, but the approved plan holds it** (section 4). It needs a new plan decision of the EM with the advisor.
- The large step is the reply "11-PM-1: (a)". It alone opens parts B and C (decision 15).
- The EM's list did not name 12-PM-9. Decision 15 records it as open. If the PM has answered it and the answer is only not recorded, the command half of WB-012 part C (T16) becomes the largest item that can start.

## 2. Open answers

The EM named 11-PM-1 with its 403 part, 12-PM-1, 12-PM-6, 12-PM-7, 12-PM-8 and "approve WB-013". **Four more are the PM's: decision 11 lists them as such, and `docs/p0/00-gaps.md` records no reply to them:**

| Answer | Holds |
|---|---|
| 12-PM-9, both questions | the command half of WB-012 part C, also on seeded rows (`WB-012-tasks-2.md` T16) |
| 12-R-1 | the [L] and [K] runs of the new dispatch path, and part F of WB-011 |
| 11-PM-2 | 12A-11, the `process` case of 11D-21, part G |
| 12-PM-2 | 12E-11 |

11-PM-3, 11-PM-6 and 11-PM-7 are open too. They hold only part G or conditional criteria. The narrower reading of 12A-10 also waits for the PM and holds no new task.

## 3. Can start now

| Id | Scope | Owner | Files | Allowed by | Pending answers | securityReview |
|---|---|---|---|---|---|---|
| U1 | Split of WB-011 part D: tasks, contracts, and one task for each of C1 to C10 and each note of the security read. With it: update notes to ADR-0016 and ADR-0034, and the limits in `docs/p0/08` §16 | architect, then security-reviewer | new `docs/specs/WB-011-tasks-d.md`; `docs/adr/0016-*.md`, `docs/adr/0034-*.md`; `docs/p0/08` §16 | `WB-011-tasks-2.md`, "11D-T0, result" (the split settles C1 to C10); decision 20 (the notes are input for the split); `WB-011.md` line 112 (part D needs nothing from the PM) | Touches none, within the limits below | yes (reading) |
| U2 | Stale texts, listed below | architect; EM for `WB-011.md`, `WB-012.md` and `.claude/README.md` | `docs/specs/WB-011-tasks-2.md`, `WB-011-tasks.md`, `WB-012-tasks-2.md`, `WB-011.md`, `WB-012.md`, `.claude/README.md` | decisions 11 and 15 | Touches none: it says which reply holds what, and assumes no reply | no |
| U3 | Spike SP-04: a gRPC client with mTLS through an HTTP `CONNECT` proxy; the stream survives 10 minutes of silence | backend | new `spikes/sp-04-connect-proxy/` (own `Cargo.toml`, outside the workspace); new `docs/p0/spikes/sp-04-connect-proxy.md`; `docs/p0/spikes/README.md` | `docs/p0/10` §4 SP-04 ("after M2"; M2 closed on 2026-12-24); ADR-0002; `docs/p0/00-overview.md` §6 (owner; the EM opens the ticket) | Touches none | yes (TLS through a proxy) |
| U4 | Test only: the two gaps named in the results of T7: bytes from the server to the client before the verdict, and the `Interrupted` arm of the hello reader. Low value; if the second needs a change of product code, record it and stop | backend | `crates/wb-daemon/src/egress.rs`, test module only | `WB-012.md`, 12E-22 (accepted) and the gaps recorded for T7 | Touches none | yes (short reading of the diff) |
| U5 | Find the cause of the WebKit failure of 5A-34. First hypothesis of the record: a test timeout inside `reveal`, not a browser crash | qa | `apps/web/e2e/tree.spec.ts` | 5A-34 (`WB-005.md`); `WB-012.md`, known flakes: cause unknown | Touches none | no |

**Limits of U1.** The split must not:
- settle the `process` case of 11D-21, or allow `credentialInjection = env` (11-PM-2);
- place the relay socket outside `run/` of the workspace, because that changes 10D-03, which is the PM's;
- take a weaker reading of 11D-15 or 11D-19, which is the PM's;
- fix the parts that rest on code of B and C (E3, lease, ingest) as more than a contract.

C3 (refusals count), C6 (fixed table, query, `HEAD /api/hello`), C7 (join of the deltas) and a fixed list for `anthropic-beta` go to the EM and the advisor with the split. No decision on them is recorded.

**Texts of U2:**
- `WB-012-tasks-2.md` lines 10, 18, 40 and 96, and `WB-011-tasks-2.md` lines 10 and 150, ask for both replies on 11-PM-1. Decision 15 says that "11-PM-1: (a)" alone opens parts B and C, and that only 11E-15a waits for the 403 reply. `WB-011.md` lines 110, 111 and 113 are right already.
- `WB-011-tasks-2.md` section 4 says that 11B-T4 waits for "nothing of the server" and that the harness of 11B-T5 starts "at once". Section 1 holds both. One sentence must say so.
- `WB-011.md` and `WB-012.md`, line 3, still say "Pending PM approval". Decision 11 (2026-12-26) approved both specs: the advisor decided it for the PM under "Duyệt lần 50", and the PM may reverse it. The new line must say exactly that, not "approved by the PM".
- `WB-012.md` line 585 says that the change of `change-procedure.md` entry 10 (b) is still due. The text of the entry is on main and is held until 11-PM-1.
- `.claude/README.md`: `wb-fake-agent` "No"; relay "M5-M6"; the CI "has never run hosted".

**Limits of U3.** Throwaway code. It runs on loopback with test certificates and needs no key. `upstream_proxy` stays refused by the daemon. A product connector is another ticket.

**Under way already; do not hand out twice:**
- The lows of the machine guard, with the comment in `check.sh`, are on `wip/wb-lows-1`, not yet on main. That branch also changes `WB-012.md`, so the EM makes the U2 edits of that file after its merge.
- `wip/wb-wave3-wk` has a worktree and no commit. The name may mean WebKit, so U5 may have an owner already; the EM confirms.

**Nothing to build now:** `t12e10k_` has its diagnostics, and `8E-11` and `t10d06` have a fix whose cause is not confirmed. All three wait for a second failure. The open script low of `chk_check_sh_12c` closes with WB-012 part C.

## 4. No recorded PM answer in the way, but held by the approved plan

Decision 15 holds part D together with parts B, C and E. `WB-012-tasks-2.md` section 1 says why the six criteria are not pulled forward: "a stored key that nothing can fetch is of no use", and they do not bring the gate nearer. A new decision of the EM with the advisor must change that first. Acceptance would be by criterion, never as "part D".

| Id | Scope | Owner | Files | Spec lines | Would a choice inside pre-empt an answer? | securityReview |
|---|---|---|---|---|---|---|
| V1 | Provider keys: store, list metadata, delete; refuse a short key; refuse a prompt that names a `SecretRef`. 11D-01, 11D-02, 11D-03, 11D-25, and tests for 11D-06 and 11D-08 | backend; qa for the tests | backend: new `crates/wb-store/src/secrets.rs`, new `crates/wb-server/src/secrets.rs`, `node_gateway/pki.rs` (its private `seal` and `open` are shared, not copied), new `api/provider_keys.rs`, `api/{mod,mounts,routes,dto,openapi}.rs`, `planned-routes.txt`, `openapi.json`, `apps/web/src/api/schema.d.ts`, `agent_registry.rs`, `wb-store/src/lib.rs`. qa: new `crates/wb-acceptance/tests/r_provider_keys.rs`, `ci03_writers.rs`, `b_routes.rs`. architect: `change-procedure.md`, `freeze.json` | `WB-011.md` part D; `docs/p0/02` §6.2; `docs/p0/08` §2 and §9; 11-T-6 | Not by its text: 12-PM-6 and 12-PM-7 hold the first dispatch, not the storing of a key. But both are about the exposure of this key, so the advisor must see that. 11D-21 stays out (11-PM-2), and the submitter in the test of 11D-08 is an `operator`, as in 11A-11 | yes, critical |

- **V1, risks.** The route would accept a real key before 12-PM-6 and 12-PM-7 are answered. No node can fetch it, because `FetchSecret` refuses every call today. Tests use placeholder keys only; a real key stays the PM's. The final list of files comes with U1.
- **V1, order against others.** It shares `dto.rs` and `openapi.json` with 11B-T0, and the route files with WB-013 part A. One owner at a time: if "11-PM-1: (a)" arrives first, 11B-T0 goes first.

## 5. Blocked, with the exact answer

| Item | Waits for |
|---|---|
| 11B-T0 to 11B-T5, with 12A-13 to 12A-15, 12B-08 to 12B-12, 12B-21b, 12B-24, 12B-25b, 12B-27a | "11-PM-1: (a)". 11B-06, 11B-08, 11B-12, 11B-14 and the [K] case of 12A-14 also need "12-R-1: (a)"; 11B-13 needs the gate |
| WB-011 part C, with 12B-13, 12B-14, 12B-16, 12B-17, 12B-19; also its split | "11-PM-1: (a)", then part B. The state-free steps of the ingest are part C too |
| WB-011 part D: the rest, with 12B-06 | parts B and C, so indirectly 11-PM-1. The `process` case of 11D-21: 11-PM-2 |
| Core of the relay in the daemon (request reader, TLS, shared count of places), also with unit tests only | no direct PM answer. Not startable: ADR-0034 is only proposed and not yet read by the security-reviewer, C3 and C6 are undecided, U1 is not written, decision 15 holds part D, and it edits the live `egress.rs` below accepted 12E criteria |
| WB-011 part E, with 12B-07 for the upload | 11-PM-1, parts B and C, all of WB-012 part C. 11E-15a: "11-PM-1, 403: (i)" does not make it run; it stays NOT RUN |
| WB-011 part F | parts A to E, and 12-R-1 |
| WB-011 part G | the gate; 11-PM-2, 11-PM-3, 11-PM-6, 11-PM-7; key, caps and machine |
| WB-012 part C, command half (`redact`, `search`, migration) | 12-PM-9, both questions. Of the three conditions of T16 this is the only one left |
| WB-012 part D | 12-PM-1 |
| 12E-11 / 12A-11 | 12-PM-2 / 11-PM-2 |
| 12F-01, 12F-02, the run of 12E-20 on an ordinary machine, the option for `service-check.sh` | 12-PM-8 and the machine |
| 12E-13 (audit clause) | 11C-16, so 11-PM-1 |
| 12E-15 to 12E-17 | the first ticket that takes over a commit or a patch; no PM answer |
| 12B-27b | the route `resolve` of M5 |
| The gate | everything above that it lists, and 12-PM-6 and 12-PM-7 |
| WB-013, all parts, and `GET /projects/{projectId}/workflow-runs` | "approve WB-013". 11F-21 needs this route too, but `WB-011-tasks.md` 2.1 gives it to WB-013 part A, and its order and schema are choices of that spec |
| A spec for M5 | not advised now: 11-PM-1 (b) would move parts of M5 into M4 |
| SP-05 (`acp`) | target 1 needs a test API key (PM). The `custom` target alone cannot close G2, and the code belongs in `wb-worker`, not in `spikes/` |
| SP-06 / SP-07 | after M5 / after the Definition of Done |
| S-09 | a container runtime for the test on the PM's Mac; work on that machine is the PM's |

## 6. Order

1. U1 to U5 at once. They share no file. Only the `WB-012.md` edits of U2 wait, for the merge of `wip/wb-lows-1`.
2. The EM takes to the advisor: C3, C6, C7, the list for `anthropic-beta`, and whether V1 may be pulled forward.
3. If yes: V1 after U1.
4. When "11-PM-1: (a)" arrives, part B goes first. V1 finishes or stops before 11B-T0 touches the shared files.

**Recommendation.** Do U1 first: it is the only item that shortens later work. U2 to U5 are small. Leave V1 where the plan has it: nothing can use the key yet, and it does not bring the gate nearer.

**Replies that open the most, in this order:** "11-PM-1: (a)"; "12-R-1: (a)"; "12-PM-9: (a)" with "12-PM-9, restore: (a)" or "(b)"; "approve WB-013".

## 7. Risks and gates

| Risk | Verifies |
|---|---|
| V1: a key value in an answer, a log, an audit record or the dump | security-reviewer; CI-10 with a seeded key |
| V1: a key sealed in another way than the CA key (ADR-0026) | security-reviewer |
| U1 settles something that is the PM's | EM, against the limits in section 3 |

Not possible on a developer's machine: `sandbox-linux`, `sandbox-container`, `service-*`. V1 needs the Postgres test cluster and a new C5 hash.

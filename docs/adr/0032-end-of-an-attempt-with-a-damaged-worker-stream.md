# 0032: The daemon closes a damaged worker stream with `EVENTS_DISCARDED (damaged)`, and the attempt ends as a worker crash

Status: proposed (2026-12-26). The security-reviewer accepted it the same day with conditions; points 3, 4 and 6 hold them. The code-reviewer still reads the order of writes. Extends ADR-0015 point 6 and `docs/p0/05` §4.1.
Ticket: WB-011 (11-T-5, 11C-18, 11E-07)

## Context
- `WB-010-tasks.md` section 14 leaves open how a run ends when its worker stream has damage before the last segment.
- The spool reads old segments only while it sends them. By then `WORKER_EXITED` with the real last number N may be stored already. If the worker's own end event lies behind the damage, the daemon wrote no `EXECUTION_FAILED`.
- The control plane defers the end of the attempt until the worker stream is stored up to `finalWorkerSeq` or is closed (05 §4.1). Without a new signal it waits for N for ever. A lower number in a later `EXECUTION_FAILED` does not release what already waits for N.
- An `EVIDENCE_CREATED` can lie behind the damage. Its upload would get the retryable `UNAVAILABLE` until the daemon gives up after 7 days (04 §13), because no row will come.

## Decision
1. When the daemon finds damage behind event K of a worker stream, it stops sending after K. If the worker still lives, the daemon kills it, because none of its later events can be sent.
2. After the acknowledgement of K the daemon writes to its own stream, in this order: `EXECUTION_FAILED` with code `worker.crashed`, reason `spool_damaged` and `finalWorkerSeq = K`, unless it already wrote an `EXECUTION_FAILED` for this attempt or an end event is among the events up to K; then `EVENTS_DISCARDED` with `fromSeq = K + 1`, `toSeq` = the last number of the stream (from the line `ended`, else from the spool) and the new reason `damaged`. It keeps the damaged files for a person.
3. The control plane first applies the checks of ADR-0015 for node, pair and stream. Then, for the reason `damaged`:
   - current fence, the stream is open, `fromSeq = last_seq + 1` and `toSeq >= fromSeq`: it closes the worker stream. A closed stream counts as stored to its last received number, so a deferred end is released, as with `Rejected` and `Fenced` today;
   - any other numbers: a protocol violation, with a placeholder and `event.integrity`; the stream stays open. An honest daemon waits for the acknowledgement of K, so its number always fits;
   - old fence: stored as `fenced` and not applied, as every old event (ADR-0015 point 6). Nothing waits for that attempt any more;
   - the stream is closed already: stored, no effect.
4. Closing a stream this way writes the audit record `event.discarded` in the same transaction, with node, certificate serial, execution, fence, stream, `fromSeq` and `toSeq`, and raises the metric `wb_events_discarded_total` with the reason. The run history shows the gap.
5. `worker.crashed` keeps its class (infrastructure) and its retry rules. The run never becomes `Completed` from events that nobody can read.
6. `UploadArtifact` for a worker's file that has no evidence row answers `FAILED_PRECONDITION` when the worker stream is closed, for whatever reason, and the daemon deletes its copy. While the stream is open the answer stays `UNAVAILABLE`. Paths under `_daemon/` always get `UNAVAILABLE`: their `EVIDENCE_CREATED` comes on the daemon stream after `WORKER_EXITED`, so a closed worker stream says nothing about them. If that event was lost or quarantined, the row never comes, and the 7-day limit of the daemon ends the wait (04 §13, "Giữ artifact chưa upload"): it deletes its copy and logs it. The run does not wait for it: T11 looks only at the evidence that the task requires, and if a task requires such a path, the timer `evidence_wait` ends the wait with `artifact.lost`. A row that exists is uploaded as before.
7. Compaction keeps the lines of `commands.log` for an attempt until its worker stream is stored or discarded, because both events need the ids.

## Consequences
- No run waits for ever because of a damaged file. The upload of a worker's file ends at once when its stream is closed. The upload of a `_daemon/` file whose event was lost or quarantined is tried again for up to 7 days; the log is then lost, and only the log of the node (and `event.quarantined`, if the event arrived) says so.
- An agent that finished its work can still end as `Failed`. The message names the damage.
- **A hostile daemon can still hide tool calls** and get a retry: it can always stop sending, or kill the worker. The checks do not prevent this. They make a claimed loss visible and countable, and it cannot touch numbers that are stored or skip numbers in silence.
- **Not covered: damage in a daemon stream.** It stays as before: the daemon keeps the file and sends nothing behind the damage, and the server is not told. An attempt whose end is lost there ends through its lease and the reconciliation (ADR-0018).
- Contracts: one additive value of `EVENTS_DISCARDED.reason` (C1, C2, C3) with its entry in `docs/p0/contracts/change-procedure.md`. No migration. No older server or daemon has dispatched work, so no peer meets the unknown value in use.
- Local and hosted behave the same.
- Reversible: a later daemon may stop sending the value; the server keeps reading it.

## Alternatives
- Only `EXECUTION_FAILED` with a lower number: does not release a `WORKER_EXITED` that waits for N.
- A code without retry for `spool_damaged`: an honest disk fault then costs the user the run, and a hostile node loses nothing, because a killed worker is retried anyway.
- A timer on the server that gives up: it guesses, and it ends slow but healthy streams.
- Skip the damaged part and go on sending: the stream gets a gap, against ADR-0005.

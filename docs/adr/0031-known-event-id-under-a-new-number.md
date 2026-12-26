# 0031: An event id that is already stored keeps its new number as a placeholder; from another owner it is a violation

Status: proposed (2026-12-26). The security-reviewer accepted it the same day with conditions; points 3, 4 and 7 and the first two consequences hold them. Details ADR-0015 points 6 and 8 and `docs/p0/06` §5 step 1.
Ticket: WB-011 (11-T-1), WB-012 (12B-16, 12B-17, 12B-19)

## Context
- Ingest finds a repeat by `(stream_id, seq)`. `platform_event.event_id` is UNIQUE, so the same id under another number cannot be stored a second time.
- After a restart the daemon writes missing end events again, with the ids of `commands.log`. `Spool::append` always writes to the stream of the new boot. The daemon looks for the first copy in its spool; a copy that was acknowledged is deleted there. So an honest daemon sends a known id in another stream of its own. `WB-010-tasks.md` 10.3 step 4 demands that ingest treats this as one event.
- `WB-010-tasks.md` section 14 (security review of part B) demands the opposite for ids of another stream, "because a worker chooses these ids". Taken literally, it refuses the recovery copy too.
- The recovery builds the copy from `commands.log`. Only `occurredAt` can differ (`TASK_ACCEPTED` gets the time of the new writing), besides stream and number.

## Decision
1. The reason of the security rule holds for worker streams. Only an event on a **daemon stream** can be a recovery copy.
2. Ingest treats an event as a recovery copy when all of these hold: it arrives on a daemon stream of the node of the session certificate; its `eventId` is stored on a daemon stream of the same node; event type, execution and fence are the same.
3. A recovery copy keeps its number as a `quarantined` placeholder with the reason `duplicate_event`, is acknowledged, and changes no state. The first copy governs, whatever the second one says.
4. Ingest compares the copy with the stored event: payload, `workerId` and `causationId`, after the server's redaction, without `occurredAt`. A difference writes `event.integrity` with the reason `duplicate_differs`; the outcome of point 3 stays. If the stored payload is a break-glass tombstone, the payload is not compared.
5. Every other known `eventId` under a new number is a protocol violation, with the outcome of ADR-0015 point 6: on a daemon stream a placeholder, an acknowledgement and `event.integrity`; on a worker stream `Rejected`. This covers an id of another node, an id of any worker stream, and a different type, execution or fence. The answer never says that the id exists elsewhere.
6. A `childExecutionId` that exists stays a violation, as in ADR-0015 point 8.
7. An honest copy writes `event.quarantined`, as every placeholder does, with the count for each reason, so that a person can tell `duplicate_event` from a violation. It writes no `event.integrity`. Both records keep their limit per time window; a metric counts every case.
8. Recovery copies count against the hourly ceiling of placeholders. One pass of the recovery writes at most two for an attempt that was open: `TASK_ACCEPTED` and `EXECUTION_FAILED` when no worker was started, else `WORKER_EXITED` and `EXECUTION_FAILED` (`write_end` in `supervisor/mod.rs`). A pass comes again only when the daemon died, or had no room, before the line `closed`; after that line there is none. An exception from the ceiling would let a thief write placeholders without a limit.

## Consequences
- **This narrows a condition of the security review of WB-010 part B** ("an `eventId` that belongs to another stream is refused"). Only daemon streams of the same node qualify, and nothing is applied twice. For worker streams and other nodes the condition holds unchanged.
- A daemon that sends an end event again with another content changes nothing and leaves an alarm. After a redaction of the first copy this alarm is missing; `event.quarantined` remains.
- An honest restart never blocks the daemon stream. A new daemon version that words a message differently can raise a false alarm for an attempt that was open during the upgrade.
- A first copy that was itself quarantined has a server-made id, so the second copy is checked as a new event. That is right: nothing was applied.
- PH-04 is neither closed nor accepted by this. A thief with the certificate and the boot id can still take numbers first; that stays with the PM (12-PM-7).
- `reason` in the placeholder and in `event.integrity` gets one more value each. No column, no migration, no proto change. Local and hosted behave the same.
- Reversible: the rule is one branch in ingest. Placeholders that exist stay as they are.

## Alternatives
- Refuse every id of another stream, as section 14 reads: an honest daemon raises `event.integrity` after a normal crash, and the alarm loses its worth.
- Give the copy a new event id in the daemon: the server then sees two different end events of one attempt.
- Let the daemon write the copy to the old stream: an old stream is never written again (ADR-0005), and its numbers may be acknowledged and deleted.

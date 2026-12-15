//! `AgentExecution` transition table, `docs/p0/05` section 4 (rows E1 to E11, with E5 split into
//! E5(a), E5(b) and E10 into E10(a), E10(b), E10(c) as the table does). Frozen as part of C2.
//!
//! Resolution has two phases. The pair (`from`, `trigger`) picks the candidate rows; no candidate
//! means `NoRow`, whatever the guard says. Then the guard facts pick the row, or `GuardFailed`.
//! A terminal state accepts nothing: a late event is stored as history and changes no state
//! (05 section 1 rule 5).
//!
//! Law 4 of 05 section 1: every trigger that comes from an event (E4, E5(a), E6, E8, E9, E10(a), the
//! cancel confirmation) needs `fence_current`, even where the guard cell of the table omits it.
//!
//! Triggers that can reach several rows:
//! - `ExecutionFailed` (Assigned, Running, Waiting): without `fence_current` or without
//!   `stream_order_satisfied`, `GuardFailed { row: "E9" }` (D32: with the fence current it means
//!   "store in `deferred_exit` and recheck at each worker-stream ingest"). Else E10(a) if `infrastructure_class && retry_allowed && budget_left && (idempotent ||
//!   agent_never_ran)`, else E9. A `Queued` execution never fails this way (E9 from Queued is only
//!   `PolicyRevoked`).
//! - `LeaseExpired` (Assigned, Running, Waiting): E5(b) if Assigned and the `DISPATCH_TASK` command is
//!   still `pending`; else E10(b) if `idempotent && retry_allowed && budget_left`; else E9 if
//!   `idempotent` (budget exhausted or `lease.expired` in `non_retryable_errors`, D37; 05 section
//!   6.2: the E9 trigger cell does not name lease expiry, see the B-02 report);
//!   else the execution does not move and the result is `GuardFailed { row: "E10(b)" }` (a not
//!   idempotent task becomes Suspended, fence kept).
//! - `CancelConfirmed`, `CancelGraceExpired` (Assigned, Running, Waiting): E11 (Cancelled), except
//!   when `cancel_due_to_timeout`, which ends in Failed through E9 with code `limit.wall_clock`.
//!   `CancelConfirmed` needs `fence_current && stream_order_satisfied` (D32); the grace timer needs
//!   neither.

use super::{AgentExecutionState as S, RowId, Step, TransitionError};

/// Every row id of the execution table.
pub const ROWS: &[RowId] = &[
    "E1", "E2", "E3", "E4", "E5(a)", "E5(b)", "E6", "E7", "E8", "E9", "E10(a)", "E10(b)", "E10(c)",
    "E11",
];

/// What happened. Fieldless: every fact is in [`ExecutionGuard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExecutionTrigger {
    /// T2 or T7 creates the execution (E1).
    TaskStarted,
    /// Same step as E1: the policy snapshot is frozen (E2).
    SnapshotFrozen,
    /// A dispatcher round picked a node (E3).
    Dispatch,
    /// `EXECUTION_STARTED` from the worker (E4).
    ExecutionStarted,
    /// `TASK_REJECTED` from the daemon (E5(a)).
    TaskRejected,
    /// The lease expired (E5(b), E10(b)).
    LeaseExpired,
    /// `EXECUTION_WAITING` from the worker (E6).
    ExecutionWaiting,
    /// T5: the approval was decided (E7).
    ApprovalResolved,
    /// `EXECUTION_COMPLETED` from the worker (E8).
    ExecutionCompleted,
    /// `EXECUTION_FAILED` from the worker or the daemon (E9, E10(a)).
    ExecutionFailed,
    /// The dispatcher saw a narrowing condition change: `policy.revoked` (E9).
    PolicyRevoked,
    /// The worker stream of the execution's own node was `Rejected` at the current fence (E9).
    WorkerStreamRejected,
    /// T9(b): a person chose "run again" while the execution is alive (E10(c)).
    ResolveRerun,
    /// Cancel of an execution that is Created or Queued, applied at once (E11).
    CancelRequested,
    /// `EXECUTION_CANCELLED` from the worker, or from the daemon when it had to kill (E11, E9).
    CancelConfirmed,
    /// Timer `cancel_grace` fired without confirmation (E11, E9).
    CancelGraceExpired,
}

impl ExecutionTrigger {
    pub const ALL: &'static [Self] = &[
        Self::TaskStarted,
        Self::SnapshotFrozen,
        Self::Dispatch,
        Self::ExecutionStarted,
        Self::TaskRejected,
        Self::LeaseExpired,
        Self::ExecutionWaiting,
        Self::ApprovalResolved,
        Self::ExecutionCompleted,
        Self::ExecutionFailed,
        Self::PolicyRevoked,
        Self::WorkerStreamRejected,
        Self::ResolveRerun,
        Self::CancelRequested,
        Self::CancelConfirmed,
        Self::CancelGraceExpired,
    ];
}

/// Facts the guard column needs. `Default` sets every fact to `false`, and every requirement is
/// named so that `false` denies: a forgotten fact fails closed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecutionGuard {
    /// E2: the `ExecutionPolicySnapshot` row is written (immutable).
    pub snapshot_recorded: bool,
    /// E3: the task is Running (not Retrying, not Suspended).
    pub task_running: bool,
    /// E3: the run has no cancel flag.
    pub no_cancel_flag: bool,
    /// E3: a node passes every filter of the E3 guard (online, framework, isolation, credential mode,
    /// owner, consent, capacity, last rejection).
    pub node_eligible: bool,
    /// E3: the narrowing conditions the frozen snapshot cannot see still hold (SR-11).
    pub narrowing_conditions_hold: bool,
    /// E9 (`PolicyRevoked`): the dispatcher saw a narrowing condition change.
    pub policy_revoked: bool,
    /// Event triggers: the event comes from the node the `DISPATCH_TASK` went to, and its fence equals
    /// the current fence (05 section 1 rule 4, ADR-0015).
    pub fence_current: bool,
    /// E6: the waiting reason is `approval` (the only reason in P0).
    pub waiting_reason_is_approval: bool,
    /// E8, E9, E10(a), E11 (D32): the event carries no `final_worker_seq`, or the worker stream is
    /// ingested up to it, or that stream is closed by `Fenced` or `Rejected` (05 section 4.1). A
    /// worker-stream event always sets it true. Not needed by `CancelGraceExpired`,
    /// `WorkerStreamRejected`, `LeaseExpired` or `PolicyRevoked`.
    pub stream_order_satisfied: bool,
    /// E5(b): the `DISPATCH_TASK` command is still `pending` under the row lock.
    pub dispatch_command_pending: bool,
    /// E9, E10: the task declares `idempotent`.
    pub idempotent: bool,
    /// E9, E10(a): a positive fact says the agent never ran (daemon `worker_spawned = false`).
    pub agent_never_ran: bool,
    /// E10(a): the error code is of class `infrastructure` (09 section 1).
    pub infrastructure_class: bool,
    /// E10(a), E10(b): the class is retryable and the task overrides do not forbid it (D37: for
    /// E10(b) the code is `lease.expired`).
    pub retry_allowed: bool,
    /// E10(a): infrastructure budget is left (05 section 6.1).
    pub budget_left: bool,
    /// E10(c): the person is allowed to rerun and the dispatcher rechecked the narrowing conditions (T9(b)).
    pub rerun_authorised: bool,
    /// E11: the cancel came from `execution_timeout` (`CANCEL_EXECUTION` with `reason = timeout`).
    pub cancel_due_to_timeout: bool,
}

/// `from` is `None` only for E1.
pub fn transition(
    from: Option<S>,
    trigger: ExecutionTrigger,
    g: &ExecutionGuard,
) -> Result<Step<S>, TransitionError> {
    use ExecutionTrigger::*;
    const LIVE: [S; 3] = [S::Assigned, S::Running, S::Waiting];
    let (row, to, ok): (RowId, S, bool) = match (from, trigger) {
        (None, TaskStarted) => ("E1", S::Created, true),
        (Some(S::Created), SnapshotFrozen) => ("E2", S::Queued, g.snapshot_recorded),
        (Some(S::Queued), Dispatch) => (
            "E3",
            S::Assigned,
            g.task_running && g.no_cancel_flag && g.node_eligible && g.narrowing_conditions_hold,
        ),
        (Some(S::Assigned), ExecutionStarted) => ("E4", S::Running, g.fence_current),
        (Some(S::Assigned), TaskRejected) => ("E5(a)", S::Queued, g.fence_current),
        (Some(S::Running), ExecutionWaiting) => (
            "E6",
            S::Waiting,
            g.fence_current && g.waiting_reason_is_approval,
        ),
        (Some(S::Waiting), ApprovalResolved) => ("E7", S::Running, true),
        (Some(f), ExecutionCompleted) if LIVE.contains(&f) => (
            "E8",
            S::Completed,
            g.fence_current && g.stream_order_satisfied,
        ),
        (Some(f), ExecutionFailed) if LIVE.contains(&f) => return execution_failed(g),
        (Some(f), LeaseExpired) if LIVE.contains(&f) => return lease_expired(f, g),
        (Some(S::Queued), PolicyRevoked) => ("E9", S::Failed, g.policy_revoked),
        (Some(f), PolicyRevoked) if LIVE.contains(&f) => ("E9", S::Failed, g.policy_revoked),
        (Some(f), WorkerStreamRejected) if LIVE.contains(&f) => ("E9", S::Failed, g.fence_current),
        (Some(f), ResolveRerun) if LIVE.contains(&f) => ("E10(c)", S::Queued, g.rerun_authorised),
        (Some(S::Created | S::Queued), CancelRequested) => ("E11", S::Cancelled, true),
        (Some(f), CancelConfirmed) if LIVE.contains(&f) => {
            return cancel_end(g, g.fence_current && g.stream_order_satisfied);
        }
        (Some(f), CancelGraceExpired) if LIVE.contains(&f) => return cancel_end(g, true),
        _ => return Err(TransitionError::NoRow),
    };
    if ok {
        Ok(Step { to, row })
    } else {
        Err(TransitionError::GuardFailed { row })
    }
}

fn execution_failed(g: &ExecutionGuard) -> Result<Step<S>, TransitionError> {
    if !g.fence_current || !g.stream_order_satisfied {
        return Err(TransitionError::GuardFailed { row: "E9" });
    }
    if g.infrastructure_class
        && g.retry_allowed
        && g.budget_left
        && (g.idempotent || g.agent_never_ran)
    {
        Ok(Step {
            to: S::Queued,
            row: "E10(a)",
        })
    } else {
        Ok(Step {
            to: S::Failed,
            row: "E9",
        })
    }
}

fn lease_expired(from: S, g: &ExecutionGuard) -> Result<Step<S>, TransitionError> {
    if from == S::Assigned && g.dispatch_command_pending {
        Ok(Step {
            to: S::Queued,
            row: "E5(b)",
        })
    } else if g.idempotent && g.retry_allowed && g.budget_left {
        Ok(Step {
            to: S::Queued,
            row: "E10(b)",
        })
    } else if g.idempotent {
        // budget exhausted or retry forbidden by `non_retryable_errors` (D37); the caller raises
        // the fence at once: "Het ngan sach: E9, T12" (05 section 6.2)
        Ok(Step {
            to: S::Failed,
            row: "E9",
        })
    } else {
        Err(TransitionError::GuardFailed { row: "E10(b)" })
    }
}

fn cancel_end(g: &ExecutionGuard, allowed: bool) -> Result<Step<S>, TransitionError> {
    let (row, to) = if g.cancel_due_to_timeout {
        ("E9", S::Failed)
    } else {
        ("E11", S::Cancelled)
    };
    if allowed {
        Ok(Step { to, row })
    } else {
        Err(TransitionError::GuardFailed { row })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ExecutionTrigger::*;
    use std::collections::BTreeSet;

    fn all_true() -> ExecutionGuard {
        ExecutionGuard {
            snapshot_recorded: true,
            task_running: true,
            no_cancel_flag: true,
            node_eligible: true,
            narrowing_conditions_hold: true,
            policy_revoked: true,
            fence_current: true,
            waiting_reason_is_approval: true,
            stream_order_satisfied: true,
            dispatch_command_pending: true,
            idempotent: true,
            agent_never_ran: true,
            infrastructure_class: true,
            retry_allowed: true,
            budget_left: true,
            rerun_authorised: true,
            cancel_due_to_timeout: true,
        }
    }

    fn step(
        from: S,
        trig: ExecutionTrigger,
        g: &ExecutionGuard,
    ) -> Result<Step<S>, TransitionError> {
        transition(Some(from), trig, g)
    }

    #[test]
    fn every_row_is_reachable_and_returns_its_state() {
        let t = all_true();
        let d = ExecutionGuard::default();
        let fence = ExecutionGuard {
            fence_current: true,
            stream_order_satisfied: true,
            ..d.clone()
        };
        let cases: Vec<(Option<S>, ExecutionTrigger, ExecutionGuard, S, RowId)> = vec![
            (None, TaskStarted, d.clone(), S::Created, "E1"),
            (Some(S::Created), SnapshotFrozen, t.clone(), S::Queued, "E2"),
            (Some(S::Queued), Dispatch, t.clone(), S::Assigned, "E3"),
            (
                Some(S::Assigned),
                ExecutionStarted,
                t.clone(),
                S::Running,
                "E4",
            ),
            (
                Some(S::Assigned),
                TaskRejected,
                t.clone(),
                S::Queued,
                "E5(a)",
            ),
            (
                Some(S::Assigned),
                LeaseExpired,
                t.clone(),
                S::Queued,
                "E5(b)",
            ),
            (
                Some(S::Running),
                ExecutionWaiting,
                t.clone(),
                S::Waiting,
                "E6",
            ),
            (
                Some(S::Waiting),
                ApprovalResolved,
                d.clone(),
                S::Running,
                "E7",
            ),
            (
                Some(S::Assigned),
                ExecutionCompleted,
                t.clone(),
                S::Completed,
                "E8",
            ),
            (
                Some(S::Running),
                ExecutionCompleted,
                t.clone(),
                S::Completed,
                "E8",
            ),
            (
                Some(S::Waiting),
                ExecutionCompleted,
                t.clone(),
                S::Completed,
                "E8",
            ),
            (
                Some(S::Assigned),
                ExecutionFailed,
                fence.clone(),
                S::Failed,
                "E9",
            ),
            (
                Some(S::Running),
                ExecutionFailed,
                fence.clone(),
                S::Failed,
                "E9",
            ),
            (
                Some(S::Waiting),
                ExecutionFailed,
                fence.clone(),
                S::Failed,
                "E9",
            ),
            (Some(S::Queued), PolicyRevoked, t.clone(), S::Failed, "E9"),
            (Some(S::Running), PolicyRevoked, t.clone(), S::Failed, "E9"),
            (
                Some(S::Running),
                WorkerStreamRejected,
                t.clone(),
                S::Failed,
                "E9",
            ),
            (
                Some(S::Assigned),
                ExecutionFailed,
                t.clone(),
                S::Queued,
                "E10(a)",
            ),
            (
                Some(S::Running),
                ExecutionFailed,
                t.clone(),
                S::Queued,
                "E10(a)",
            ),
            (
                Some(S::Waiting),
                ExecutionFailed,
                t.clone(),
                S::Queued,
                "E10(a)",
            ),
            (
                Some(S::Running),
                LeaseExpired,
                t.clone(),
                S::Queued,
                "E10(b)",
            ),
            (
                Some(S::Waiting),
                LeaseExpired,
                t.clone(),
                S::Queued,
                "E10(b)",
            ),
            (
                Some(S::Running),
                ResolveRerun,
                t.clone(),
                S::Queued,
                "E10(c)",
            ),
            (
                Some(S::Created),
                CancelRequested,
                d.clone(),
                S::Cancelled,
                "E11",
            ),
            (
                Some(S::Queued),
                CancelRequested,
                d.clone(),
                S::Cancelled,
                "E11",
            ),
            (
                Some(S::Running),
                CancelConfirmed,
                ExecutionGuard {
                    cancel_due_to_timeout: false,
                    ..t.clone()
                },
                S::Cancelled,
                "E11",
            ),
            (
                Some(S::Waiting),
                CancelGraceExpired,
                ExecutionGuard {
                    cancel_due_to_timeout: false,
                    ..t.clone()
                },
                S::Cancelled,
                "E11",
            ),
        ];
        let mut seen = BTreeSet::new();
        for (from, trig, g, to, row) in cases {
            let s = transition(from, trig, &g).unwrap();
            assert_eq!((s.to, s.row), (to, row), "{from:?} {trig:?}");
            seen.insert(row);
        }
        let rows: BTreeSet<_> = ROWS.iter().copied().collect();
        assert_eq!(rows.len(), ROWS.len(), "ROWS has duplicates");
        assert_eq!(seen, rows);
    }

    #[test]
    fn execution_failed_selection() {
        let base = ExecutionGuard {
            fence_current: true,
            stream_order_satisfied: true,
            infrastructure_class: true,
            retry_allowed: true,
            budget_left: true,
            idempotent: true,
            ..Default::default()
        };
        let row = |g: ExecutionGuard| step(S::Running, ExecutionFailed, &g).unwrap().row;
        assert_eq!(row(base.clone()), "E10(a)");
        // not idempotent but the daemon says the worker never spawned
        let spawn = ExecutionGuard {
            idempotent: false,
            agent_never_ran: true,
            ..base.clone()
        };
        assert_eq!(row(spawn), "E10(a)");
        // not idempotent, worker spawned: E9 (the task becomes Suspended)
        assert_eq!(
            row(ExecutionGuard {
                idempotent: false,
                ..base.clone()
            }),
            "E9"
        );
        // budget exhausted, class not infrastructure, retry forbidden: E9
        assert_eq!(
            row(ExecutionGuard {
                budget_left: false,
                ..base.clone()
            }),
            "E9"
        );
        assert_eq!(
            row(ExecutionGuard {
                infrastructure_class: false,
                ..base.clone()
            }),
            "E9"
        );
        assert_eq!(
            row(ExecutionGuard {
                retry_allowed: false,
                ..base.clone()
            }),
            "E9"
        );
    }

    #[test]
    fn stale_or_foreign_fence_changes_nothing() {
        let g = ExecutionGuard {
            fence_current: false,
            ..all_true()
        };
        for (from, trig) in [
            (S::Assigned, ExecutionStarted),
            (S::Assigned, TaskRejected),
            (S::Running, ExecutionWaiting),
            (S::Running, ExecutionCompleted),
            (S::Running, ExecutionFailed),
            (S::Running, WorkerStreamRejected),
            (S::Running, CancelConfirmed),
        ] {
            assert!(
                matches!(
                    step(from, trig, &g),
                    Err(TransitionError::GuardFailed { .. })
                ),
                "{from:?} {trig:?}"
            );
        }
    }

    #[test]
    fn lease_expiry_selection() {
        let pending = ExecutionGuard {
            dispatch_command_pending: true,
            ..Default::default()
        };
        // pending command: E5(b) for any task, no budget used
        assert_eq!(
            step(S::Assigned, LeaseExpired, &pending).unwrap().row,
            "E5(b)"
        );
        let idem = ExecutionGuard {
            idempotent: true,
            ..pending.clone()
        };
        assert_eq!(step(S::Assigned, LeaseExpired, &idem).unwrap().row, "E5(b)");
        // command already sent: idempotent re-queues with a new fence, else nothing moves
        let sent = ExecutionGuard {
            idempotent: true,
            retry_allowed: true,
            budget_left: true,
            ..Default::default()
        };
        assert_eq!(
            step(S::Assigned, LeaseExpired, &sent).unwrap().row,
            "E10(b)"
        );
        // idempotent but infrastructure budget exhausted: E9 (then T12)
        let spent = ExecutionGuard {
            budget_left: false,
            ..sent.clone()
        };
        let s = step(S::Running, LeaseExpired, &spent).unwrap();
        assert_eq!((s.to, s.row), (S::Failed, "E9"));
        // D37: `lease.expired` in `non_retryable_errors` (retry_allowed false): E9, budget left
        let forbidden = ExecutionGuard {
            retry_allowed: false,
            ..sent.clone()
        };
        let s = step(S::Running, LeaseExpired, &forbidden).unwrap();
        assert_eq!((s.to, s.row), (S::Failed, "E9"));
        // ... but a pending command still moves to E5(b): nothing ran, nothing is retried
        let forbidden_pending = ExecutionGuard {
            dispatch_command_pending: true,
            ..forbidden.clone()
        };
        assert_eq!(
            step(S::Assigned, LeaseExpired, &forbidden_pending)
                .unwrap()
                .row,
            "E5(b)"
        );
        // D37: not idempotent, whatever the override: the execution does not move
        let non_idem = ExecutionGuard {
            idempotent: false,
            retry_allowed: false,
            ..sent.clone()
        };
        assert_eq!(
            step(S::Running, LeaseExpired, &non_idem),
            Err(TransitionError::GuardFailed { row: "E10(b)" })
        );
        // a pending command still wins over an exhausted budget: nothing was dispatched
        let spent_pending = ExecutionGuard {
            dispatch_command_pending: true,
            ..spent
        };
        assert_eq!(
            step(S::Assigned, LeaseExpired, &spent_pending).unwrap().row,
            "E5(b)"
        );
        assert_eq!(
            step(S::Running, LeaseExpired, &ExecutionGuard::default()),
            Err(TransitionError::GuardFailed { row: "E10(b)" })
        );
        // a pending command only exists while Assigned
        assert_eq!(
            step(S::Running, LeaseExpired, &pending).unwrap_err(),
            TransitionError::GuardFailed { row: "E10(b)" }
        );
    }

    #[test]
    fn timeout_cancel_ends_failed_not_cancelled() {
        let timeout = ExecutionGuard {
            fence_current: true,
            stream_order_satisfied: true,
            cancel_due_to_timeout: true,
            ..Default::default()
        };
        for trig in [CancelConfirmed, CancelGraceExpired] {
            let s = step(S::Running, trig, &timeout).unwrap();
            assert_eq!((s.to, s.row), (S::Failed, "E9"), "{trig:?}");
        }
        // the grace timer needs no fence; the confirmation does
        let no_fence = ExecutionGuard {
            fence_current: false,
            ..timeout
        };
        assert!(step(S::Running, CancelConfirmed, &no_fence).is_err());
        assert_eq!(
            step(S::Running, CancelGraceExpired, &no_fence).unwrap().row,
            "E9"
        );
    }

    #[test]
    fn daemon_end_of_attempt_waits_for_the_worker_stream() {
        // D32, C-10: the daemon's EXECUTION_FAILED arrives before worker seq k. Fence current,
        // stream not ingested: GuardFailed, never E10(a) (the completed attempt must not rerun).
        let early = ExecutionGuard {
            fence_current: true,
            stream_order_satisfied: false,
            ..all_true()
        };
        for from in [S::Assigned, S::Running, S::Waiting] {
            assert_eq!(
                step(from, ExecutionFailed, &early),
                Err(TransitionError::GuardFailed { row: "E9" }),
                "{from:?}"
            );
            // all_true has cancel_due_to_timeout: the confirmation would end in E9
            assert_eq!(
                step(from, CancelConfirmed, &early),
                Err(TransitionError::GuardFailed { row: "E9" }),
                "{from:?}"
            );
        }
        let cancel = ExecutionGuard {
            cancel_due_to_timeout: false,
            ..early.clone()
        };
        assert_eq!(
            step(S::Running, CancelConfirmed, &cancel),
            Err(TransitionError::GuardFailed { row: "E11" })
        );
        // triggers that do not wait for the worker stream
        for trig in [
            CancelGraceExpired,
            WorkerStreamRejected,
            LeaseExpired,
            PolicyRevoked,
        ] {
            assert!(step(S::Running, trig, &early).is_ok(), "{trig:?}");
        }
        // once ingested, the same event moves
        let ready = ExecutionGuard {
            stream_order_satisfied: true,
            ..early
        };
        assert_eq!(
            step(S::Running, ExecutionFailed, &ready).unwrap().row,
            "E10(a)"
        );
    }

    #[test]
    fn cancel_paths_by_state() {
        let d = ExecutionGuard::default();
        // Assigned, Running, Waiting cannot be cancelled "at once": they wait for the confirmation
        for from in [S::Assigned, S::Running, S::Waiting] {
            assert_eq!(step(from, CancelRequested, &d), Err(TransitionError::NoRow));
        }
        // Created and Queued have no worker to confirm
        for from in [S::Created, S::Queued] {
            assert_eq!(
                step(from, CancelConfirmed, &all_true()),
                Err(TransitionError::NoRow)
            );
            assert_eq!(
                step(from, CancelGraceExpired, &all_true()),
                Err(TransitionError::NoRow)
            );
        }
    }

    #[test]
    fn queued_fails_only_by_policy_revoked() {
        for &trig in ExecutionTrigger::ALL {
            let r = step(S::Queued, trig, &all_true());
            let to_failed = matches!(r, Ok(Step { to: S::Failed, .. }));
            assert_eq!(to_failed, trig == PolicyRevoked, "{trig:?}");
        }
        // policy.revoked needs the dispatcher's fact
        assert_eq!(
            step(S::Queued, PolicyRevoked, &ExecutionGuard::default()),
            Err(TransitionError::GuardFailed { row: "E9" })
        );
    }

    #[test]
    fn guard_failures_name_the_row() {
        let d = ExecutionGuard::default();
        let fails = |from: S, trig, row: RowId| {
            assert_eq!(
                step(from, trig, &d),
                Err(TransitionError::GuardFailed { row }),
                "{trig:?}"
            );
        };
        fails(S::Created, SnapshotFrozen, "E2");
        fails(S::Queued, Dispatch, "E3");
        fails(S::Assigned, ExecutionStarted, "E4");
        fails(S::Assigned, TaskRejected, "E5(a)");
        fails(S::Running, ExecutionWaiting, "E6");
        fails(S::Running, ExecutionCompleted, "E8");
        fails(S::Running, ExecutionFailed, "E9");
        fails(S::Running, PolicyRevoked, "E9");
        fails(S::Running, WorkerStreamRejected, "E9");
        fails(S::Running, ResolveRerun, "E10(c)");
    }

    #[test]
    fn each_dispatch_fact_is_needed() {
        let t = all_true();
        let off = |f: fn(&mut ExecutionGuard)| {
            let mut g = t.clone();
            f(&mut g);
            g
        };
        let denied = |g: ExecutionGuard| assert!(step(S::Queued, Dispatch, &g).is_err());
        denied(off(|g| g.task_running = false));
        denied(off(|g| g.no_cancel_flag = false));
        denied(off(|g| g.node_eligible = false));
        denied(off(|g| g.narrowing_conditions_hold = false));
        // E6, E8 extra facts
        assert!(
            step(
                S::Running,
                ExecutionWaiting,
                &off(|g| g.waiting_reason_is_approval = false)
            )
            .is_err()
        );
        assert!(
            step(
                S::Running,
                ExecutionCompleted,
                &off(|g| g.stream_order_satisfied = false)
            )
            .is_err()
        );
    }

    #[test]
    fn no_row_depends_on_the_pair_only() {
        let froms: Vec<Option<S>> = std::iter::once(None)
            .chain(S::ALL.iter().copied().map(Some))
            .collect();
        let no_row =
            |r: &Result<Step<S>, TransitionError>| matches!(r, Err(TransitionError::NoRow));
        for from in froms {
            for &trig in ExecutionTrigger::ALL {
                let a = transition(from, trig, &ExecutionGuard::default());
                let b = transition(from, trig, &all_true());
                assert_eq!(no_row(&a), no_row(&b), "{from:?} {trig:?}");
            }
        }
    }

    #[test]
    fn terminal_states_accept_nothing_and_only_e1_starts_from_none() {
        for from in [S::Completed, S::Failed, S::Cancelled] {
            for &trig in ExecutionTrigger::ALL {
                assert_eq!(
                    step(from, trig, &all_true()),
                    Err(TransitionError::NoRow),
                    "{from:?} {trig:?}"
                );
            }
        }
        for &trig in ExecutionTrigger::ALL {
            assert_eq!(
                transition(None, trig, &all_true()).is_ok(),
                trig == TaskStarted,
                "{trig:?}"
            );
        }
    }
}

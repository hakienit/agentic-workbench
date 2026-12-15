//! `WorkflowTask` transition table, `docs/p0/05` section 3 (rows T1 to T13, with T9 split into
//! T9(a), T9(b), T9(c) as the table does). Frozen as part of C2.
//!
//! Resolution has two phases. The pair (`from`, `trigger`) picks the candidate rows; no candidate
//! means `NoRow`, whatever the guard says. Then the guard facts pick the row, or `GuardFailed`.
//!
//! Fence: the execution machine checks the fence of every event (`execution::transition`). The
//! triggers `AttemptFailed`, `OutputRejected`, `ExecutionCompleted` and `LeaseExpired` are raised only
//! after that machine accepted the event, so this guard does not repeat `fence_current`. T4 and T9
//! repeat it because their trigger cell names it.
//!
//! Triggers that can reach several rows:
//! - `AttemptFailed` (Running, WaitingForApproval):
//!   1. T6 if `retry_allowed && budget_left && (idempotent || agent_never_ran)` (05 section 6.3);
//!   2. else T8 if `infrastructure_class && retry_allowed && !idempotent && !agent_never_ran`
//!      (agent may have run, a person decides);
//!   3. else T12 (Running and WaitingForApproval, D12).
//! - `OutputRejected` (`EXECUTION_COMPLETED` with an output that fails the schema): T6 if
//!   `retry_allowed && budget_left && idempotent`, else T12 (D33: a rejected output proves that the
//!   agent ran, so a non-idempotent task never retries here).
//! - `LeaseExpired`: T8 if not idempotent (whatever `retry_allowed`, D37); else T6 if
//!   `retry_allowed && budget_left`; else T12 (budget exhausted or `lease.expired` in
//!   `non_retryable_errors`, 05 section 6.2).
//!   The caller does not raise it while the `DISPATCH_TASK` command is still `pending` (E5(b) moves
//!   only the execution).
//! - `ExecutionCompleted` (T11) and `EvidenceWaitExpired` (T12) apply from Running and from
//!   WaitingForApproval (D12): the execution can end while the approval is open. The caller moves the
//!   open `Approval` to Cancelled in the same step (05 section 7); T8 keeps it Pending.
//! - `CancelRequested` and `CancelPathEnded`: T13 only when no execution is live. A live execution
//!   first goes through the cancel path of 05 section 5, so the guard fails.

use super::{RowId, Step, TransitionError, WorkflowTaskState as S};

/// Every row id of the task table.
pub const ROWS: &[RowId] = &[
    "T1", "T2", "T3", "T4", "T5", "T6", "T7", "T8", "T9(a)", "T9(b)", "T9(c)", "T10", "T11", "T12",
    "T13",
];

/// What happened. Fieldless: every fact is in [`TaskGuard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskTrigger {
    /// R5 creates the task (T1).
    RunTasksCreated,
    /// Last dependency Completed, or R5 for a task with no dependency (T2).
    DependenciesSatisfied,
    /// A dependency ended and is not Completed (T3).
    DependencyNotCompleted,
    /// The run is ending: fail-fast or cancel (T3).
    RunEnding,
    /// `APPROVAL_REQUIRED` then `EXECUTION_WAITING` (T4).
    ExecutionWaiting,
    /// An approver decided through the API (T5).
    ApprovalDecided,
    /// Timer `approval_expiry` fired, counted as a rejection (T5).
    ApprovalExpired,
    /// The attempt ended failed (T6, T8, T12).
    AttemptFailed,
    /// `EXECUTION_COMPLETED` but the output is not acceptable (T6, T12).
    OutputRejected,
    /// The lease expired on a sent `DISPATCH_TASK` (T6, T8).
    LeaseExpired,
    /// Timer `retry_backoff` fired (T7).
    RetryTimerFired,
    /// The same daemon reconnected and reports the execution alive (T9(a)).
    DaemonReconnected,
    /// Spool replay carries a terminal event with the current fence (T9(a)).
    SpoolReplayTerminal,
    /// A person chose "run again" (T9(b)).
    ResolveRerun,
    /// The daemon rejected a resent `DISPATCH_TASK` (T9(c)).
    TaskRejected,
    /// A person chose "mark failed" (T10).
    ResolveMarkFailed,
    /// The current `AgentExecution` is Completed (T11).
    ExecutionCompleted,
    /// Timer `evidence_wait` fired (T12).
    EvidenceWaitExpired,
    /// Run cancel, task cancel or fail-fast reached this task (T13).
    CancelRequested,
    /// The live execution of a cancelling task reached a terminal state (T13).
    CancelPathEnded,
}

impl TaskTrigger {
    pub const ALL: &'static [Self] = &[
        Self::RunTasksCreated,
        Self::DependenciesSatisfied,
        Self::DependencyNotCompleted,
        Self::RunEnding,
        Self::ExecutionWaiting,
        Self::ApprovalDecided,
        Self::ApprovalExpired,
        Self::AttemptFailed,
        Self::OutputRejected,
        Self::LeaseExpired,
        Self::RetryTimerFired,
        Self::DaemonReconnected,
        Self::SpoolReplayTerminal,
        Self::ResolveRerun,
        Self::TaskRejected,
        Self::ResolveMarkFailed,
        Self::ExecutionCompleted,
        Self::EvidenceWaitExpired,
        Self::CancelRequested,
        Self::CancelPathEnded,
    ];
}

/// Facts the guard column needs. `Default` sets every fact to `false`, and every requirement is
/// named so that `false` denies: a forgotten fact fails closed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskGuard {
    /// T2, T7: the run has no cancel flag.
    pub no_cancel_flag: bool,
    /// T2: the run is not in fail-fast.
    pub no_fail_fast: bool,
    /// T4: the current execution is Running.
    pub execution_running: bool,
    /// T5: the `Approval` is still Pending.
    pub approval_pending: bool,
    /// T5: the fence of the `Approval` equals the current fence.
    pub approval_fence_current: bool,
    /// T4, T9(a), T9(c): the event or heartbeat comes from the node of the session and its fence equals
    /// the current fence (05 section 1 rule 4, ADR-0015).
    pub fence_current: bool,
    /// T9(c): the current execution is Assigned with that fence.
    pub execution_assigned_with_fence: bool,
    /// T9(b), T10: the person holds `task.retry_suspended` (08, D36).
    pub resolve_permitted: bool,
    /// T9(b): the dispatcher rechecked the narrowing conditions of E3 and they hold.
    pub narrowing_conditions_hold: bool,
    /// T9(b), T10: an `AuditRecord` is written in the same step (D36).
    pub audit_recorded: bool,
    /// T6, T8: the task declares `idempotent`.
    pub idempotent: bool,
    /// T6, T8: a positive fact says the agent never ran (`TASK_REJECTED`, daemon `worker_spawned =
    /// false`, command still `pending` at lease expiry; 05 section 6.3). Not seeing
    /// `EXECUTION_STARTED` is not such a fact.
    pub agent_never_ran: bool,
    /// T8: the error code is of class `infrastructure` (09 section 1).
    pub infrastructure_class: bool,
    /// T6, T8: the class of the error code is retryable and the task overrides do not forbid it.
    /// `LeaseExpired` also reads it for T6 (D37).
    pub retry_allowed: bool,
    /// T6: budget is left for the class (05 section 6.1).
    pub budget_left: bool,
    /// T11: the output matches `output_schema` of the `AgentDefinition`.
    pub output_matches_schema: bool,
    /// T11: every evidence the task requires is `stored`.
    pub required_evidence_stored: bool,
    /// T13: no execution of the task is live.
    pub no_live_execution: bool,
}

/// `from` is `None` only for T1.
pub fn transition(
    from: Option<S>,
    trigger: TaskTrigger,
    g: &TaskGuard,
) -> Result<Step<S>, TransitionError> {
    use TaskTrigger::*;
    let (row, to, ok): (RowId, S, bool) = match (from, trigger) {
        (None, RunTasksCreated) => ("T1", S::Pending, true),
        (Some(S::Pending), DependenciesSatisfied) => {
            ("T2", S::Running, g.no_cancel_flag && g.no_fail_fast)
        }
        (Some(S::Pending), DependencyNotCompleted | RunEnding) => ("T3", S::Skipped, true),
        (Some(S::Running), ExecutionWaiting) => (
            "T4",
            S::WaitingForApproval,
            g.execution_running && g.fence_current,
        ),
        (Some(S::WaitingForApproval), ApprovalDecided | ApprovalExpired) => (
            "T5",
            S::Running,
            g.approval_pending && g.approval_fence_current,
        ),
        (Some(S::Running | S::WaitingForApproval), AttemptFailed) => {
            return attempt_failed(g);
        }
        (Some(S::Running | S::WaitingForApproval), OutputRejected) => {
            return output_rejected(g);
        }
        (Some(S::Running | S::WaitingForApproval), LeaseExpired) => {
            return lease_expired(g);
        }
        (Some(S::Retrying), RetryTimerFired) => ("T7", S::Running, g.no_cancel_flag),
        (Some(S::Suspended), DaemonReconnected | SpoolReplayTerminal) => {
            ("T9(a)", S::Running, g.fence_current)
        }
        (Some(S::Suspended), ResolveRerun) => (
            "T9(b)",
            S::Running,
            g.resolve_permitted && g.narrowing_conditions_hold && g.audit_recorded,
        ),
        (Some(S::Suspended), TaskRejected) => (
            "T9(c)",
            S::Running,
            g.fence_current && g.execution_assigned_with_fence,
        ),
        (Some(S::Suspended), ResolveMarkFailed) => {
            ("T10", S::Failed, g.resolve_permitted && g.audit_recorded)
        }
        (Some(S::Running | S::WaitingForApproval), ExecutionCompleted) => (
            "T11",
            S::Completed,
            g.output_matches_schema && g.required_evidence_stored,
        ),
        (Some(S::Running | S::WaitingForApproval), EvidenceWaitExpired) => ("T12", S::Failed, true),
        (
            Some(S::Running | S::WaitingForApproval | S::Retrying | S::Suspended),
            CancelRequested | CancelPathEnded,
        ) => ("T13", S::Cancelled, g.no_live_execution),
        _ => return Err(TransitionError::NoRow),
    };
    if ok {
        Ok(Step { to, row })
    } else {
        Err(TransitionError::GuardFailed { row })
    }
}

fn attempt_failed(g: &TaskGuard) -> Result<Step<S>, TransitionError> {
    let may_run_again = g.idempotent || g.agent_never_ran;
    if g.retry_allowed && g.budget_left && may_run_again {
        Ok(Step {
            to: S::Retrying,
            row: "T6",
        })
    } else if g.infrastructure_class && g.retry_allowed && !may_run_again {
        Ok(Step {
            to: S::Suspended,
            row: "T8",
        })
    } else {
        no_retry()
    }
}

fn output_rejected(g: &TaskGuard) -> Result<Step<S>, TransitionError> {
    if g.retry_allowed && g.budget_left && g.idempotent {
        Ok(Step {
            to: S::Retrying,
            row: "T6",
        })
    } else {
        no_retry()
    }
}

fn lease_expired(g: &TaskGuard) -> Result<Step<S>, TransitionError> {
    if !g.idempotent {
        Ok(Step {
            to: S::Suspended,
            row: "T8",
        })
    } else if g.retry_allowed && g.budget_left {
        Ok(Step {
            to: S::Retrying,
            row: "T6",
        })
    } else {
        no_retry()
    }
}

/// T12 from Running and from WaitingForApproval (D12).
fn no_retry() -> Result<Step<S>, TransitionError> {
    Ok(Step {
        to: S::Failed,
        row: "T12",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use TaskTrigger::*;
    use std::collections::BTreeSet;

    fn all_true() -> TaskGuard {
        TaskGuard {
            no_cancel_flag: true,
            no_fail_fast: true,
            execution_running: true,
            approval_pending: true,
            approval_fence_current: true,
            fence_current: true,
            execution_assigned_with_fence: true,
            resolve_permitted: true,
            narrowing_conditions_hold: true,
            audit_recorded: true,
            idempotent: true,
            agent_never_ran: true,
            infrastructure_class: true,
            retry_allowed: true,
            budget_left: true,
            output_matches_schema: true,
            required_evidence_stored: true,
            no_live_execution: true,
        }
    }

    fn step(from: S, trig: TaskTrigger, g: &TaskGuard) -> Result<Step<S>, TransitionError> {
        transition(Some(from), trig, g)
    }

    #[test]
    fn every_row_is_reachable_and_returns_its_state() {
        let t = all_true();
        let d = TaskGuard::default();
        let cases: Vec<(Option<S>, TaskTrigger, TaskGuard, S, RowId)> = vec![
            (None, RunTasksCreated, d.clone(), S::Pending, "T1"),
            (
                Some(S::Pending),
                DependenciesSatisfied,
                t.clone(),
                S::Running,
                "T2",
            ),
            (
                Some(S::Pending),
                DependencyNotCompleted,
                d.clone(),
                S::Skipped,
                "T3",
            ),
            (Some(S::Pending), RunEnding, d.clone(), S::Skipped, "T3"),
            (
                Some(S::Running),
                ExecutionWaiting,
                t.clone(),
                S::WaitingForApproval,
                "T4",
            ),
            (
                Some(S::WaitingForApproval),
                ApprovalDecided,
                t.clone(),
                S::Running,
                "T5",
            ),
            (
                Some(S::WaitingForApproval),
                ApprovalExpired,
                t.clone(),
                S::Running,
                "T5",
            ),
            (
                Some(S::Running),
                AttemptFailed,
                t.clone(),
                S::Retrying,
                "T6",
            ),
            (
                Some(S::WaitingForApproval),
                AttemptFailed,
                t.clone(),
                S::Retrying,
                "T6",
            ),
            (
                Some(S::Running),
                OutputRejected,
                t.clone(),
                S::Retrying,
                "T6",
            ),
            (Some(S::Running), LeaseExpired, t.clone(), S::Retrying, "T6"),
            (
                Some(S::Retrying),
                RetryTimerFired,
                t.clone(),
                S::Running,
                "T7",
            ),
            (
                Some(S::Running),
                LeaseExpired,
                TaskGuard {
                    idempotent: false,
                    ..t.clone()
                },
                S::Suspended,
                "T8",
            ),
            (
                Some(S::WaitingForApproval),
                LeaseExpired,
                TaskGuard {
                    idempotent: false,
                    ..t.clone()
                },
                S::Suspended,
                "T8",
            ),
            (
                Some(S::Suspended),
                DaemonReconnected,
                t.clone(),
                S::Running,
                "T9(a)",
            ),
            (
                Some(S::Suspended),
                SpoolReplayTerminal,
                t.clone(),
                S::Running,
                "T9(a)",
            ),
            (
                Some(S::Suspended),
                ResolveRerun,
                t.clone(),
                S::Running,
                "T9(b)",
            ),
            (
                Some(S::Suspended),
                TaskRejected,
                t.clone(),
                S::Running,
                "T9(c)",
            ),
            (
                Some(S::Suspended),
                ResolveMarkFailed,
                t.clone(),
                S::Failed,
                "T10",
            ),
            (
                Some(S::Running),
                ExecutionCompleted,
                t.clone(),
                S::Completed,
                "T11",
            ),
            (
                Some(S::WaitingForApproval),
                ExecutionCompleted,
                t.clone(),
                S::Completed,
                "T11",
            ),
            (
                Some(S::WaitingForApproval),
                EvidenceWaitExpired,
                d.clone(),
                S::Failed,
                "T12",
            ),
            (Some(S::Running), AttemptFailed, d.clone(), S::Failed, "T12"),
            (
                Some(S::Running),
                OutputRejected,
                d.clone(),
                S::Failed,
                "T12",
            ),
            (
                Some(S::Running),
                EvidenceWaitExpired,
                d.clone(),
                S::Failed,
                "T12",
            ),
            (
                Some(S::Running),
                CancelRequested,
                t.clone(),
                S::Cancelled,
                "T13",
            ),
            (
                Some(S::WaitingForApproval),
                CancelRequested,
                t.clone(),
                S::Cancelled,
                "T13",
            ),
            (
                Some(S::Retrying),
                CancelRequested,
                t.clone(),
                S::Cancelled,
                "T13",
            ),
            (
                Some(S::Suspended),
                CancelRequested,
                t.clone(),
                S::Cancelled,
                "T13",
            ),
            (
                Some(S::Running),
                CancelPathEnded,
                t.clone(),
                S::Cancelled,
                "T13",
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
    fn attempt_failed_selection() {
        let base = TaskGuard {
            infrastructure_class: true,
            retry_allowed: true,
            budget_left: true,
            ..Default::default()
        };
        let run = |g: TaskGuard| step(S::Running, AttemptFailed, &g).unwrap();
        // idempotent with budget: retry
        assert_eq!(
            run(TaskGuard {
                idempotent: true,
                ..base.clone()
            })
            .row,
            "T6"
        );
        // not idempotent, positive evidence the agent never ran: retry
        assert_eq!(
            run(TaskGuard {
                agent_never_ran: true,
                ..base.clone()
            })
            .row,
            "T6"
        );
        // not idempotent, agent may have run: a person decides, with or without budget
        assert_eq!(run(base.clone()).row, "T8");
        assert_eq!(
            run(TaskGuard {
                budget_left: false,
                ..base.clone()
            })
            .row,
            "T8"
        );
        // idempotent, budget exhausted: fail
        assert_eq!(
            run(TaskGuard {
                idempotent: true,
                budget_left: false,
                ..base.clone()
            })
            .row,
            "T12"
        );
        // class not retryable or overridden: fail, never T8
        assert_eq!(
            run(TaskGuard {
                retry_allowed: false,
                ..base.clone()
            })
            .row,
            "T12"
        );
        // not infrastructure and not idempotent (framework class, budget 0 by 6.3): fail
        assert_eq!(
            run(TaskGuard {
                infrastructure_class: false,
                budget_left: false,
                ..base.clone()
            })
            .row,
            "T12"
        );
        // framework class, idempotent, budget: T6 (new AgentExecution at T7)
        assert_eq!(
            run(TaskGuard {
                infrastructure_class: false,
                idempotent: true,
                ..base
            })
            .row,
            "T6"
        );
    }

    #[test]
    fn non_idempotent_never_retries_without_positive_evidence() {
        // 6.3: even with retry_allowed and budget, "not seen EXECUTION_STARTED" is not evidence.
        let g = TaskGuard {
            retry_allowed: true,
            budget_left: true,
            infrastructure_class: true,
            ..Default::default()
        };
        assert_eq!(
            step(S::Running, AttemptFailed, &g).unwrap().to,
            S::Suspended
        );
        assert_ne!(
            step(S::Running, OutputRejected, &g).unwrap().to,
            S::Retrying,
            "D33: retry_allowed and budget_left, not idempotent: a rejected output proves the agent ran"
        );
        assert_eq!(step(S::Running, OutputRejected, &g).unwrap().row, "T12");
        // the same facts with an idempotent task retry
        let idem = TaskGuard {
            idempotent: true,
            ..g
        };
        assert_eq!(step(S::Running, OutputRejected, &idem).unwrap().row, "T6");
    }

    #[test]
    fn lease_expired_follows_idempotency() {
        let g = TaskGuard {
            retry_allowed: true,
            budget_left: true,
            ..Default::default()
        };
        assert_eq!(step(S::Running, LeaseExpired, &g).unwrap().row, "T8");
        let idem = TaskGuard {
            idempotent: true,
            ..g.clone()
        };
        assert_eq!(step(S::Running, LeaseExpired, &idem).unwrap().row, "T6");
        // idempotent without budget: Failed (05 section 6.2 "Het ngan sach: E9, T12")
        let none = TaskGuard {
            budget_left: false,
            ..idem
        };
        assert_eq!(step(S::Running, LeaseExpired, &none).unwrap().row, "T12");
        // D37: `lease.expired` in `non_retryable_errors`: idempotent fails with budget left
        let forbidden = TaskGuard {
            retry_allowed: false,
            ..g.clone()
        };
        let forbidden = TaskGuard {
            idempotent: true,
            ..forbidden
        };
        assert_eq!(
            step(S::Running, LeaseExpired, &forbidden).unwrap().row,
            "T12"
        );
        // D37: not idempotent still goes to Suspended, whatever the override
        assert_eq!(
            step(
                S::Running,
                LeaseExpired,
                &TaskGuard {
                    retry_allowed: false,
                    ..g.clone()
                }
            )
            .unwrap()
            .row,
            "T8"
        );
        // D12: T12 also from WaitingForApproval
        assert_eq!(
            step(S::WaitingForApproval, LeaseExpired, &none)
                .unwrap()
                .row,
            "T12"
        );
        // not idempotent: Suspended even with no budget
        assert_eq!(
            step(S::Running, LeaseExpired, &TaskGuard::default())
                .unwrap()
                .row,
            "T8"
        );
    }

    #[test]
    fn waiting_for_approval_takes_t11_and_t12_like_running() {
        let d = TaskGuard::default();
        let t = all_true();
        for (trig, g, to, row) in [
            (AttemptFailed, &d, S::Failed, "T12"),
            (OutputRejected, &d, S::Failed, "T12"),
            (EvidenceWaitExpired, &d, S::Failed, "T12"),
            (ExecutionCompleted, &t, S::Completed, "T11"),
        ] {
            let s = step(S::WaitingForApproval, trig, g).unwrap();
            assert_eq!((s.to, s.row), (to, row), "{trig:?}");
            assert_eq!(step(S::Running, trig, g), Ok(s), "{trig:?}");
        }
        // the T11 guard applies from WaitingForApproval too
        assert_eq!(
            step(S::WaitingForApproval, ExecutionCompleted, &d),
            Err(TransitionError::GuardFailed { row: "T11" })
        );
    }

    #[test]
    fn guard_failures_name_the_row() {
        let d = TaskGuard::default();
        let fails = |from: S, trig, row: RowId| {
            assert_eq!(
                step(from, trig, &d),
                Err(TransitionError::GuardFailed { row }),
                "{trig:?}"
            );
        };
        fails(S::Pending, DependenciesSatisfied, "T2");
        fails(S::Running, ExecutionWaiting, "T4");
        fails(S::WaitingForApproval, ApprovalDecided, "T5");
        fails(S::Retrying, RetryTimerFired, "T7");
        fails(S::Suspended, DaemonReconnected, "T9(a)");
        fails(S::Suspended, SpoolReplayTerminal, "T9(a)");
        fails(S::Suspended, ResolveRerun, "T9(b)");
        fails(S::Suspended, TaskRejected, "T9(c)");
        fails(S::Suspended, ResolveMarkFailed, "T10");
        fails(S::Running, ExecutionCompleted, "T11");
        fails(S::WaitingForApproval, ExecutionCompleted, "T11");
        fails(S::Running, CancelRequested, "T13");
        fails(S::Suspended, CancelPathEnded, "T13");
    }

    #[test]
    fn each_guard_fact_is_needed() {
        let t = all_true();
        let off = |f: fn(&mut TaskGuard)| {
            let mut g = t.clone();
            f(&mut g);
            g
        };
        let denied =
            |from: S, trig, g: TaskGuard| assert!(step(from, trig, &g).is_err(), "{trig:?}");
        denied(
            S::Running,
            ExecutionWaiting,
            off(|g| g.fence_current = false),
        );
        denied(
            S::Running,
            ExecutionWaiting,
            off(|g| g.execution_running = false),
        );
        denied(
            S::Pending,
            DependenciesSatisfied,
            off(|g| g.no_cancel_flag = false),
        );
        denied(
            S::Pending,
            DependenciesSatisfied,
            off(|g| g.no_fail_fast = false),
        );
        denied(
            S::WaitingForApproval,
            ApprovalDecided,
            off(|g| g.approval_pending = false),
        );
        denied(
            S::WaitingForApproval,
            ApprovalExpired,
            off(|g| g.approval_fence_current = false),
        );
        denied(
            S::Suspended,
            DaemonReconnected,
            off(|g| g.fence_current = false),
        );
        denied(
            S::Suspended,
            ResolveRerun,
            off(|g| g.resolve_permitted = false),
        );
        denied(
            S::Suspended,
            ResolveRerun,
            off(|g| g.narrowing_conditions_hold = false),
        );
        // D36: T9(b) and T10 need both the permission and the audit record
        denied(
            S::Suspended,
            ResolveRerun,
            off(|g| g.audit_recorded = false),
        );
        denied(
            S::Suspended,
            ResolveMarkFailed,
            off(|g| g.resolve_permitted = false),
        );
        denied(
            S::Suspended,
            ResolveMarkFailed,
            off(|g| g.audit_recorded = false),
        );
        denied(S::Suspended, TaskRejected, off(|g| g.fence_current = false));
        denied(
            S::Suspended,
            TaskRejected,
            off(|g| g.execution_assigned_with_fence = false),
        );
        denied(
            S::Running,
            ExecutionCompleted,
            off(|g| g.output_matches_schema = false),
        );
        denied(
            S::Running,
            ExecutionCompleted,
            off(|g| g.required_evidence_stored = false),
        );
        denied(
            S::Retrying,
            RetryTimerFired,
            off(|g| g.no_cancel_flag = false),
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
            for &trig in TaskTrigger::ALL {
                let a = transition(from, trig, &TaskGuard::default());
                let b = transition(from, trig, &all_true());
                assert_eq!(no_row(&a), no_row(&b), "{from:?} {trig:?}");
            }
        }
    }

    #[test]
    fn terminal_states_accept_nothing() {
        for from in [S::Completed, S::Failed, S::Skipped, S::Cancelled] {
            for &trig in TaskTrigger::ALL {
                assert_eq!(
                    step(from, trig, &all_true()),
                    Err(TransitionError::NoRow),
                    "{from:?} {trig:?}"
                );
            }
        }
    }

    #[test]
    fn t13_excludes_pending_and_only_t1_starts_from_none() {
        assert_eq!(
            step(S::Pending, CancelRequested, &all_true()),
            Err(TransitionError::NoRow)
        );
        for &trig in TaskTrigger::ALL {
            assert_eq!(
                transition(None, trig, &all_true()).is_ok(),
                trig == RunTasksCreated,
                "{trig:?}"
            );
        }
    }

    #[test]
    fn suspended_task_does_not_complete_or_retry_by_itself() {
        for trig in [
            ExecutionCompleted,
            AttemptFailed,
            OutputRejected,
            RetryTimerFired,
            ExecutionWaiting,
        ] {
            assert_eq!(
                step(S::Suspended, trig, &all_true()),
                Err(TransitionError::NoRow),
                "{trig:?}"
            );
        }
    }
}

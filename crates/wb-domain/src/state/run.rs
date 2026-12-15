//! `WorkflowRun` transition table, `docs/p0/05` section 2 (rows R1 to R10). Frozen as part of C2.
//!
//! Resolution has two phases. The pair (`from`, `trigger`) picks the candidate rows; if the pair
//! has none the result is `NoRow`, whatever the guard says. Then the guard facts pick the row, or
//! the result is `GuardFailed`.
//!
//! The sub-state recompute (R6) is a transition `Running -> Running`; the new sub-state itself is
//! derived by the orchestrator (05 section 2, DX-05-2), not here.
//!
//! `LastTaskEnded` covers R7, R8 and R9. Selection once every task is terminal:
//! 1. cancel flag set: R9 (Cancelled), even when a task finished Completed;
//! 2. else any task Failed: R8 (Failed);
//! 3. else any task Cancelled: R9 (Cancelled, task-level cancel);
//! 4. else R7 (Completed: every task Completed or Skipped).
//!
//! If a task is not terminal yet, the result is `GuardFailed { row: "R7" }` (first row of the group).

use super::{RowId, Step, TransitionError, WorkflowRunState as S};

/// Every row id of the run table.
pub const ROWS: &[RowId] = &["R1", "R2", "R3", "R4", "R5", "R6", "R7", "R8", "R9", "R10"];

/// What happened. Fieldless: every fact is in [`RunGuard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunTrigger {
    /// API submit (R1).
    Submit,
    /// Next backend step after R1 (R2).
    BeginValidation,
    /// All checks of 05 section 2.1 passed (R3).
    ValidationPassed,
    /// One check failed (R4).
    ValidationFailed,
    /// Next step after R3: tasks are created (R5).
    TasksCreated,
    /// Orchestrator recomputed the sub-state after a task or execution change (R6).
    SubStateRecomputed,
    /// The last task reached a terminal state (R7, R8, R9).
    LastTaskEnded,
    /// The user cancels before the run has tasks (R10).
    UserCancel,
}

impl RunTrigger {
    pub const ALL: &'static [Self] = &[
        Self::Submit,
        Self::BeginValidation,
        Self::ValidationPassed,
        Self::ValidationFailed,
        Self::TasksCreated,
        Self::SubStateRecomputed,
        Self::LastTaskEnded,
        Self::UserCancel,
    ];
}

/// Facts the guard column needs. `Default` sets every fact to `false`: a field named as a
/// requirement (`submit_permitted`) then denies, so a forgotten fact fails closed. The raw
/// observations of R7 to R9 are all `false` by default, which means "tasks not terminal".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunGuard {
    /// R1: the caller may submit on the project (08).
    pub submit_permitted: bool,
    /// R1: `idempotency_key` is not used yet in the project. If it is used, the caller returns the old run.
    pub idempotency_key_unused: bool,
    /// R2: the run has no cancel flag.
    pub no_cancel_flag: bool,
    /// R3: every check of 05 section 2.1 passed.
    pub validation_checks_passed: bool,
    /// R6: the new sub-state differs from the stored one.
    pub sub_state_changed: bool,
    /// R7 to R9: every task of the run is terminal.
    pub all_tasks_terminal: bool,
    /// R8, R9: at least one task is Failed.
    pub any_task_failed: bool,
    /// R9: at least one task is Cancelled.
    pub any_task_cancelled: bool,
    /// R7 to R9: `cancel_requested_at` is set on the run.
    pub cancel_requested: bool,
    /// R10: the caller may cancel (08).
    pub cancel_permitted: bool,
    /// R10: the run has no task yet.
    pub no_tasks: bool,
}

/// `from` is `None` only for R1.
pub fn transition(
    from: Option<S>,
    trigger: RunTrigger,
    g: &RunGuard,
) -> Result<Step<S>, TransitionError> {
    use RunTrigger::*;
    let (row, to, ok): (RowId, S, bool) = match (from, trigger) {
        (None, Submit) => (
            "R1",
            S::Created,
            g.submit_permitted && g.idempotency_key_unused,
        ),
        (Some(S::Created), BeginValidation) => ("R2", S::Validating, g.no_cancel_flag),
        (Some(S::Validating), ValidationPassed) => ("R3", S::Ready, g.validation_checks_passed),
        (Some(S::Validating), ValidationFailed) => ("R4", S::Failed, true),
        (Some(S::Ready), TasksCreated) => ("R5", S::Running, true),
        (Some(S::Running), SubStateRecomputed) => ("R6", S::Running, g.sub_state_changed),
        (Some(S::Running), LastTaskEnded) => return last_task_ended(g),
        (Some(S::Created | S::Validating | S::Ready), UserCancel) => {
            ("R10", S::Cancelled, g.cancel_permitted && g.no_tasks)
        }
        _ => return Err(TransitionError::NoRow),
    };
    if ok {
        Ok(Step { to, row })
    } else {
        Err(TransitionError::GuardFailed { row })
    }
}

fn last_task_ended(g: &RunGuard) -> Result<Step<S>, TransitionError> {
    if !g.all_tasks_terminal {
        return Err(TransitionError::GuardFailed { row: "R7" });
    }
    let (row, to) = if g.cancel_requested || (!g.any_task_failed && g.any_task_cancelled) {
        ("R9", S::Cancelled)
    } else if g.any_task_failed {
        ("R8", S::Failed)
    } else {
        ("R7", S::Completed)
    };
    Ok(Step { to, row })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn all_true() -> RunGuard {
        RunGuard {
            submit_permitted: true,
            idempotency_key_unused: true,
            no_cancel_flag: true,
            validation_checks_passed: true,
            sub_state_changed: true,
            all_tasks_terminal: true,
            any_task_failed: true,
            any_task_cancelled: true,
            cancel_requested: true,
            cancel_permitted: true,
            no_tasks: true,
        }
    }

    fn terminal(failed: bool, cancelled: bool, cancel_flag: bool) -> RunGuard {
        RunGuard {
            all_tasks_terminal: true,
            any_task_failed: failed,
            any_task_cancelled: cancelled,
            cancel_requested: cancel_flag,
            ..Default::default()
        }
    }

    /// (from, trigger, guard, expected to, expected row)
    fn cases() -> Vec<(Option<S>, RunTrigger, RunGuard, S, RowId)> {
        use RunTrigger::*;
        let g = all_true;
        vec![
            (None, Submit, g(), S::Created, "R1"),
            (Some(S::Created), BeginValidation, g(), S::Validating, "R2"),
            (Some(S::Validating), ValidationPassed, g(), S::Ready, "R3"),
            (
                Some(S::Validating),
                ValidationFailed,
                RunGuard::default(),
                S::Failed,
                "R4",
            ),
            (
                Some(S::Ready),
                TasksCreated,
                RunGuard::default(),
                S::Running,
                "R5",
            ),
            (Some(S::Running), SubStateRecomputed, g(), S::Running, "R6"),
            (
                Some(S::Running),
                LastTaskEnded,
                terminal(false, false, false),
                S::Completed,
                "R7",
            ),
            (
                Some(S::Running),
                LastTaskEnded,
                terminal(true, false, false),
                S::Failed,
                "R8",
            ),
            (
                Some(S::Running),
                LastTaskEnded,
                terminal(false, true, false),
                S::Cancelled,
                "R9",
            ),
            (Some(S::Created), UserCancel, g(), S::Cancelled, "R10"),
            (Some(S::Validating), UserCancel, g(), S::Cancelled, "R10"),
            (Some(S::Ready), UserCancel, g(), S::Cancelled, "R10"),
        ]
    }

    #[test]
    fn every_row_is_reachable_and_returns_its_state() {
        let mut seen = BTreeSet::new();
        for (from, trig, guard, to, row) in cases() {
            let step = transition(from, trig, &guard).unwrap();
            assert_eq!((step.to, step.row), (to, row), "{from:?} {trig:?}");
            seen.insert(row);
        }
        let rows: BTreeSet<_> = ROWS.iter().copied().collect();
        assert_eq!(rows.len(), ROWS.len(), "ROWS has duplicates");
        assert_eq!(seen, rows);
    }

    #[test]
    fn r7_r8_r9_selection() {
        let at = |f, c, flag| {
            transition(
                Some(S::Running),
                RunTrigger::LastTaskEnded,
                &terminal(f, c, flag),
            )
            .unwrap()
        };
        // cancel flag wins over a Failed task and over a clean finish
        assert_eq!(at(false, false, true).row, "R9");
        assert_eq!(at(true, false, true).row, "R9");
        assert_eq!(at(true, true, true).to, S::Cancelled);
        // fail-fast cancels siblings: Failed and Cancelled without the flag is R8
        assert_eq!(at(true, true, false).row, "R8");
        assert_eq!(at(true, false, false).to, S::Failed);
        assert_eq!(at(false, true, false).to, S::Cancelled);
        assert_eq!(at(false, false, false).to, S::Completed);
    }

    #[test]
    fn guard_failure_names_the_row() {
        use RunTrigger::*;
        let d = RunGuard::default();
        let fail = |from, trig, g: &RunGuard| transition(from, trig, g).unwrap_err();
        assert_eq!(
            fail(None, Submit, &d),
            TransitionError::GuardFailed { row: "R1" }
        );
        // each R1 fact alone is not enough
        let only = |submit, unused| RunGuard {
            submit_permitted: submit,
            idempotency_key_unused: unused,
            ..Default::default()
        };
        assert!(transition(None, Submit, &only(true, false)).is_err());
        assert!(transition(None, Submit, &only(false, true)).is_err());
        assert_eq!(
            fail(Some(S::Created), BeginValidation, &d),
            TransitionError::GuardFailed { row: "R2" }
        );
        assert_eq!(
            fail(Some(S::Validating), ValidationPassed, &d),
            TransitionError::GuardFailed { row: "R3" }
        );
        assert_eq!(
            fail(Some(S::Running), SubStateRecomputed, &d),
            TransitionError::GuardFailed { row: "R6" }
        );
        assert_eq!(
            fail(Some(S::Running), LastTaskEnded, &d),
            TransitionError::GuardFailed { row: "R7" }
        );
        // R10 needs the permission AND no task
        let cancel = |permitted, no_tasks| RunGuard {
            cancel_permitted: permitted,
            no_tasks,
            ..Default::default()
        };
        assert!(transition(Some(S::Ready), UserCancel, &cancel(true, false)).is_err());
        assert!(transition(Some(S::Ready), UserCancel, &cancel(false, true)).is_err());
    }

    #[test]
    fn no_row_depends_on_the_pair_only() {
        let froms: Vec<Option<S>> = std::iter::once(None)
            .chain(S::ALL.iter().copied().map(Some))
            .collect();
        let mut rows_hit = BTreeSet::new();
        for from in froms {
            for &trig in RunTrigger::ALL {
                let a = transition(from, trig, &RunGuard::default());
                let b = transition(from, trig, &all_true());
                let no_row =
                    |r: &Result<Step<S>, TransitionError>| matches!(r, Err(TransitionError::NoRow));
                assert_eq!(no_row(&a), no_row(&b), "{from:?} {trig:?}");
                if let Ok(s) = b {
                    rows_hit.insert(s.row);
                }
            }
        }
        assert!(!rows_hit.is_empty());
    }

    #[test]
    fn terminal_states_accept_nothing() {
        for from in [S::Completed, S::Failed, S::Cancelled] {
            for &trig in RunTrigger::ALL {
                assert_eq!(
                    transition(Some(from), trig, &all_true()),
                    Err(TransitionError::NoRow),
                    "{from:?} {trig:?}"
                );
            }
        }
    }

    #[test]
    fn from_none_only_for_r1() {
        for &trig in RunTrigger::ALL {
            let r = transition(None, trig, &all_true());
            assert_eq!(r.is_ok(), trig == RunTrigger::Submit, "{trig:?}");
        }
        assert_eq!(
            transition(Some(S::Created), RunTrigger::Submit, &all_true()),
            Err(TransitionError::NoRow)
        );
    }

    #[test]
    fn cancel_after_tasks_exist_is_not_r10() {
        // Running has no R10: cancel there is the flag plus R9 (05 section 2).
        assert_eq!(
            transition(Some(S::Running), RunTrigger::UserCancel, &all_true()),
            Err(TransitionError::NoRow)
        );
    }
}

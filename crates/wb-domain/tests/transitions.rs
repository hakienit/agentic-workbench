//! Q-02, A-14 and A-15 (WB-001): the three transition tables of `docs/p0/05` section 2 to 4.
//!
//! Second pair of hands. The cases below are transcribed from the tables of 05 (rows R1 to R10,
//! T1 to T13, E1 to E11, lettered variants separate) and from the W2 decisions D12 and D13 of
//! `docs/specs/WB-001-tasks.md`, not from the engineer's unit tests. Each guard is built from
//! `Default` plus only the facts that the guard cell of the row names. Where the row is picked by
//! a negative fact (T8, T12, E9, R7) the case is a selector: the facts set are the ones that
//! make the row win.
//!
//! The trigger and guard-field names are the engineer's (the doc names events, not enums); the
//! expected (from, to, row) values are the doc's.

use std::collections::{BTreeSet, HashSet};
use std::fmt::Debug;
use std::hash::Hash;

use wb_domain::state::execution::{self as ex, ExecutionGuard, ExecutionTrigger};
use wb_domain::state::run::{self, RunGuard, RunTrigger};
use wb_domain::state::task::{self, TaskGuard, TaskTrigger};
use wb_domain::state::{
    AgentExecutionState as E, RowId, RunSubState, Step, TransitionError, WorkflowRunState as R,
    WorkflowTaskState as T,
};

// ---- case table ----------------------------------------------------------------------------

struct Case<St, Tr, G> {
    row: &'static str,
    from: Option<St>,
    trig: Tr,
    /// `Default` plus the facts of the guard cell, all `true`.
    guard: G,
    to: St,
    /// One setter per fact the guard cell names. Turning any one off must refuse the row with
    /// `GuardFailed` on that row. Empty for a selector case, where turning a fact off picks
    /// another row.
    needed: Vec<fn(&mut G)>,
}

macro_rules! case {
    ($G:ident, $row:literal, $from:expr, $trig:expr, [$($f:ident),*] => $to:expr) => {
        Case {
            row: $row,
            from: $from,
            trig: $trig,
            guard: $G { $($f: true,)* ..Default::default() },
            to: $to,
            needed: vec![$({
                fn off(g: &mut $G) {
                    g.$f = false;
                }
                off as fn(&mut $G)
            }),*],
        }
    };
    ($G:ident, $row:literal, $from:expr, $trig:expr, sel [$($f:ident),*] => $to:expr) => {
        Case {
            row: $row,
            from: $from,
            trig: $trig,
            guard: $G { $($f: true,)* ..Default::default() },
            to: $to,
            needed: vec![],
        }
    };
}

// ---- generic checks ------------------------------------------------------------------------

fn assert_rows<St, Tr, G>(rows: &[RowId], cases: &[Case<St, Tr, G>], doc_rows: &[&str]) {
    let have: BTreeSet<&str> = rows.iter().copied().collect();
    assert_eq!(have.len(), rows.len(), "ROWS has a duplicate: {rows:?}");
    let want: BTreeSet<&str> = doc_rows.iter().copied().collect();
    assert_eq!(have, want, "ROWS differs from the rows of 05");
    let used: BTreeSet<&str> = cases.iter().map(|c| c.row).collect();
    assert_eq!(
        used, want,
        "a row of 05 has no case, or a case names a row 05 does not have"
    );
}

fn assert_cases<St, Tr, G>(
    cases: &[Case<St, Tr, G>],
    f: impl Fn(Option<St>, Tr, &G) -> Result<Step<St>, TransitionError>,
) where
    St: Copy + PartialEq + Debug,
    Tr: Copy + Debug,
    G: Debug,
{
    for c in cases {
        assert_eq!(
            f(c.from, c.trig, &c.guard),
            Ok(Step {
                to: c.to,
                row: c.row
            }),
            "{} from {:?} on {:?} with {:?}",
            c.row,
            c.from,
            c.trig,
            c.guard
        );
    }
}

fn assert_needed<St, Tr, G>(
    cases: &[Case<St, Tr, G>],
    f: impl Fn(Option<St>, Tr, &G) -> Result<Step<St>, TransitionError>,
) where
    St: Copy + PartialEq + Debug,
    Tr: Copy + Debug,
    G: Clone + Debug,
{
    let mut checked = 0;
    for c in cases {
        for (i, off) in c.needed.iter().enumerate() {
            let mut g = c.guard.clone();
            off(&mut g);
            assert_eq!(
                f(c.from, c.trig, &g),
                Err(TransitionError::GuardFailed { row: c.row }),
                "{} from {:?} on {:?}: fact #{i} turned off in {:?}",
                c.row,
                c.from,
                c.trig,
                g
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no guard fact was checked");
}

/// A-15: every (from, trigger) pair that no case uses returns `NoRow`, whatever the guard says;
/// every pair that a case uses returns a row (or a guard failure), never `NoRow`.
fn assert_complement<St, Tr, G>(
    cases: &[Case<St, Tr, G>],
    states: &[St],
    triggers: &[Tr],
    all_true: G,
    f: impl Fn(Option<St>, Tr, &G) -> Result<Step<St>, TransitionError>,
) where
    St: Copy + Eq + Hash + Debug,
    Tr: Copy + Eq + Hash + Debug,
    G: Default,
{
    assert!(
        cases
            .iter()
            .all(|c| triggers.contains(&c.trig) && c.from.is_none_or(|s| states.contains(&s))),
        "a case uses a state or trigger missing from ALL"
    );
    let pairs: HashSet<(Option<St>, Tr)> = cases.iter().map(|c| (c.from, c.trig)).collect();
    let guards = [G::default(), all_true];
    let froms = std::iter::once(None).chain(states.iter().copied().map(Some));
    for from in froms {
        for &trig in triggers {
            for (i, g) in guards.iter().enumerate() {
                let r = f(from, trig, g);
                if pairs.contains(&(from, trig)) {
                    assert_ne!(r, Err(TransitionError::NoRow), "{from:?} {trig:?}");
                    if i == 1 {
                        assert!(r.is_ok(), "{from:?} {trig:?} with every fact true: {r:?}");
                    }
                } else {
                    assert_eq!(
                        r,
                        Err(TransitionError::NoRow),
                        "{from:?} {trig:?} is in no row of 05"
                    );
                }
            }
        }
    }
}

fn step<S>(to: S, row: RowId) -> Result<Step<S>, TransitionError> {
    Ok(Step { to, row })
}

// ---- WorkflowRun: 05 section 2, R1 to R10 ---------------------------------------------------

const RUN_DOC_ROWS: &[&str] = &["R1", "R2", "R3", "R4", "R5", "R6", "R7", "R8", "R9", "R10"];

fn run_cases() -> Vec<Case<R, RunTrigger, RunGuard>> {
    use RunTrigger::*;
    let mut v = vec![
        case!(RunGuard, "R1", None, Submit, [submit_permitted, idempotency_key_unused] => R::Created),
        case!(RunGuard, "R2", Some(R::Created), BeginValidation, [no_cancel_flag] => R::Validating),
        case!(RunGuard, "R3", Some(R::Validating), ValidationPassed, [validation_checks_passed] => R::Ready),
        case!(RunGuard, "R4", Some(R::Validating), ValidationFailed, [] => R::Failed),
        case!(RunGuard, "R5", Some(R::Ready), TasksCreated, [] => R::Running),
        case!(RunGuard, "R6", Some(R::Running), SubStateRecomputed, [sub_state_changed] => R::Running),
        // R7: every task Completed or Skipped (none Failed, none Cancelled), no cancel flag.
        case!(RunGuard, "R7", Some(R::Running), LastTaskEnded, sel [all_tasks_terminal] => R::Completed),
        // R8: at least one Failed, no cancel flag; fail-fast leaves Cancelled siblings, still R8.
        case!(RunGuard, "R8", Some(R::Running), LastTaskEnded, sel [all_tasks_terminal, any_task_failed] => R::Failed),
        case!(RunGuard, "R8", Some(R::Running), LastTaskEnded, sel [all_tasks_terminal, any_task_failed, any_task_cancelled] => R::Failed),
        // R9: cancel flag always wins (even with a Completed or Failed task); else only
        // Cancelled tasks and no Failed one.
        case!(RunGuard, "R9", Some(R::Running), LastTaskEnded, sel [all_tasks_terminal, cancel_requested] => R::Cancelled),
        case!(RunGuard, "R9", Some(R::Running), LastTaskEnded, sel [all_tasks_terminal, cancel_requested, any_task_failed] => R::Cancelled),
        case!(RunGuard, "R9", Some(R::Running), LastTaskEnded, sel [all_tasks_terminal, any_task_cancelled] => R::Cancelled),
    ];
    for f in [R::Created, R::Validating, R::Ready] {
        v.push(case!(RunGuard, "R10", Some(f), UserCancel, [cancel_permitted, no_tasks] => R::Cancelled));
    }
    v
}

fn run_all_true() -> RunGuard {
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

#[test]
fn a14_run_rows_equal_the_doc_and_rows_const() {
    assert_rows(run::ROWS, &run_cases(), RUN_DOC_ROWS);
}

#[test]
fn a14_run_every_row_returns_its_state() {
    assert_cases(&run_cases(), run::transition);
}

#[test]
fn a14_run_every_guard_fact_is_needed() {
    assert_needed(&run_cases(), run::transition);
}

#[test]
fn a15_run_pairs_in_no_row_return_no_row() {
    assert_complement(
        &run_cases(),
        R::ALL,
        RunTrigger::ALL,
        run_all_true(),
        run::transition,
    );
}

/// R7, R8, R9 over every combination of the four facts that pick among them.
#[test]
fn a14_run_r7_r8_r9_selection_is_exhaustive() {
    for bits in 0u8..16 {
        let (terminal, failed, cancelled, flag) =
            (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
        let g = RunGuard {
            all_tasks_terminal: terminal,
            any_task_failed: failed,
            any_task_cancelled: cancelled,
            cancel_requested: flag,
            ..Default::default()
        };
        let got = run::transition(Some(R::Running), RunTrigger::LastTaskEnded, &g);
        let ctx = format!("terminal={terminal} failed={failed} cancelled={cancelled} flag={flag}");
        if !terminal {
            // the run ends only when every task is terminal (05 section 1, rule 6)
            assert!(
                matches!(got, Err(TransitionError::GuardFailed { .. })),
                "{ctx}: {got:?}"
            );
        } else if flag || (!failed && cancelled) {
            assert_eq!(got, step(R::Cancelled, "R9"), "{ctx}");
        } else if failed {
            assert_eq!(got, step(R::Failed, "R8"), "{ctx}");
        } else {
            assert_eq!(got, step(R::Completed, "R7"), "{ctx}");
        }
    }
}

#[test]
fn a15_run_examples() {
    let g = run_all_true();
    // from = None only for R1
    assert_eq!(
        run::transition(None, RunTrigger::BeginValidation, &g),
        Err(TransitionError::NoRow)
    );
    // Submit on an existing run is not R1
    assert_eq!(
        run::transition(Some(R::Created), RunTrigger::Submit, &g),
        Err(TransitionError::NoRow)
    );
    // R10 ends at Ready: once Running, cancel is the flag plus R9, not UserCancel
    assert_eq!(
        run::transition(Some(R::Running), RunTrigger::UserCancel, &g),
        Err(TransitionError::NoRow)
    );
    // a terminal run moves no more
    for from in [R::Completed, R::Failed, R::Cancelled] {
        for &t in RunTrigger::ALL {
            assert_eq!(
                run::transition(Some(from), t, &g),
                Err(TransitionError::NoRow),
                "{from:?} {t:?}"
            );
        }
    }
    // a guard failure is a different error from NoRow
    assert_eq!(
        run::transition(None, RunTrigger::Submit, &RunGuard::default()),
        Err(TransitionError::GuardFailed { row: "R1" })
    );
}

// ---- WorkflowTask: 05 section 3, T1 to T13, T9 split (a)(b)(c) -----------------------------

const TASK_DOC_ROWS: &[&str] = &[
    "T1", "T2", "T3", "T4", "T5", "T6", "T7", "T8", "T9(a)", "T9(b)", "T9(c)", "T10", "T11", "T12",
    "T13",
];

fn task_cases() -> Vec<Case<T, TaskTrigger, TaskGuard>> {
    use TaskTrigger::*;
    let mut v = vec![
        case!(TaskGuard, "T1", None, RunTasksCreated, [] => T::Pending),
        case!(TaskGuard, "T2", Some(T::Pending), DependenciesSatisfied, [no_cancel_flag, no_fail_fast] => T::Running),
        case!(TaskGuard, "T3", Some(T::Pending), DependencyNotCompleted, [] => T::Skipped),
        case!(TaskGuard, "T3", Some(T::Pending), RunEnding, [] => T::Skipped),
        case!(TaskGuard, "T4", Some(T::Running), ExecutionWaiting, [execution_running, fence_current] => T::WaitingForApproval),
        case!(TaskGuard, "T5", Some(T::WaitingForApproval), ApprovalDecided, [approval_pending, approval_fence_current] => T::Running),
        case!(TaskGuard, "T5", Some(T::WaitingForApproval), ApprovalExpired, [approval_pending, approval_fence_current] => T::Running),
        case!(TaskGuard, "T7", Some(T::Retrying), RetryTimerFired, [no_cancel_flag] => T::Running),
        case!(TaskGuard, "T9(a)", Some(T::Suspended), DaemonReconnected, [fence_current] => T::Running),
        case!(TaskGuard, "T9(a)", Some(T::Suspended), SpoolReplayTerminal, [fence_current] => T::Running),
        case!(TaskGuard, "T9(b)", Some(T::Suspended), ResolveRerun, [resolve_permitted, narrowing_conditions_hold, audit_recorded] => T::Running),
        case!(TaskGuard, "T9(c)", Some(T::Suspended), TaskRejected, [fence_current, execution_assigned_with_fence] => T::Running),
        case!(TaskGuard, "T10", Some(T::Suspended), ResolveMarkFailed, [resolve_permitted, audit_recorded] => T::Failed),
    ];
    // T6, T8, T11, T12: from Running and, by D12, from WaitingForApproval.
    for f in [T::Running, T::WaitingForApproval] {
        let f = Some(f);
        v.extend([
            // T6: the retry rule allows it and budget is left; the agent may run again when the
            // task is idempotent or a positive fact says it never ran (6.3).
            case!(TaskGuard, "T6", f, AttemptFailed, sel [retry_allowed, budget_left, idempotent] => T::Retrying),
            case!(TaskGuard, "T6", f, AttemptFailed, sel [retry_allowed, budget_left, agent_never_ran] => T::Retrying),
            // D33: a rejected output proves the agent ran, so T6 only for an idempotent task.
            case!(TaskGuard, "T6", f, OutputRejected, sel [retry_allowed, budget_left, idempotent] => T::Retrying),
            case!(TaskGuard, "T6", f, LeaseExpired, sel [idempotent, budget_left, retry_allowed] => T::Retrying),
            // T8: result unknown, no automatic retry: a person decides. Budget does not matter (D13).
            // D37: T8 whatever the `lease.expired` override (retry_allowed false) and the budget.
            case!(TaskGuard, "T8", f, LeaseExpired, sel [] => T::Suspended),
            case!(TaskGuard, "T8", f, LeaseExpired, sel [budget_left] => T::Suspended),
            case!(TaskGuard, "T8", f, LeaseExpired, sel [retry_allowed] => T::Suspended),
            case!(TaskGuard, "T8", f, LeaseExpired, sel [budget_left, retry_allowed] => T::Suspended),
            case!(TaskGuard, "T8", f, AttemptFailed, sel [infrastructure_class, retry_allowed] => T::Suspended),
            case!(TaskGuard, "T8", f, AttemptFailed, sel [infrastructure_class, retry_allowed, budget_left] => T::Suspended),
            // T11
            case!(TaskGuard, "T11", f, ExecutionCompleted, [output_matches_schema, required_evidence_stored] => T::Completed),
            // T12: five triggers of D12
            case!(TaskGuard, "T12", f, AttemptFailed, sel [] => T::Failed),
            case!(TaskGuard, "T12", f, AttemptFailed, sel [infrastructure_class, idempotent, retry_allowed] => T::Failed),
            case!(TaskGuard, "T12", f, AttemptFailed, sel [infrastructure_class, idempotent, budget_left] => T::Failed),
            case!(TaskGuard, "T12", f, OutputRejected, sel [idempotent, retry_allowed] => T::Failed),
            case!(TaskGuard, "T12", f, OutputRejected, sel [idempotent, budget_left] => T::Failed),
            // D33: non-idempotent, rule and budget allow it, even with a positive "never ran".
            case!(TaskGuard, "T12", f, OutputRejected, sel [retry_allowed, budget_left] => T::Failed),
            case!(TaskGuard, "T12", f, OutputRejected, sel [retry_allowed, budget_left, agent_never_ran, infrastructure_class] => T::Failed),
            case!(TaskGuard, "T12", f, LeaseExpired, sel [idempotent, retry_allowed] => T::Failed),
            // D37: the task lists `lease.expired` as non-retryable (retry_allowed false), budget left.
            case!(TaskGuard, "T12", f, LeaseExpired, sel [idempotent, budget_left] => T::Failed),
            case!(TaskGuard, "T12", f, LeaseExpired, sel [idempotent] => T::Failed),
            case!(TaskGuard, "T12", f, EvidenceWaitExpired, [] => T::Failed),
        ]);
    }
    // T13: every state that is not final, except Pending.
    for f in [T::Running, T::WaitingForApproval, T::Retrying, T::Suspended] {
        for t in [CancelRequested, CancelPathEnded] {
            v.push(case!(TaskGuard, "T13", Some(f), t, [no_live_execution] => T::Cancelled));
        }
    }
    v
}

fn task_all_true() -> TaskGuard {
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

#[test]
fn a14_task_rows_equal_the_doc_and_rows_const() {
    assert_rows(task::ROWS, &task_cases(), TASK_DOC_ROWS);
}

#[test]
fn a14_task_every_row_returns_its_state() {
    assert_cases(&task_cases(), task::transition);
}

#[test]
fn a14_task_every_guard_fact_is_needed() {
    assert_needed(&task_cases(), task::transition);
}

#[test]
fn a15_task_pairs_in_no_row_return_no_row() {
    assert_complement(
        &task_cases(),
        T::ALL,
        TaskTrigger::ALL,
        task_all_true(),
        task::transition,
    );
}

/// D12: T11 and T12 apply from WaitingForApproval exactly as from Running, for each trigger.
#[test]
fn a14_d12_t11_and_t12_from_waiting_for_approval_as_from_running() {
    use TaskTrigger::*;
    let ok = task_all_true();
    let none = TaskGuard::default();
    let no_budget = TaskGuard {
        idempotent: true,
        retry_allowed: true,
        budget_left: false,
        ..Default::default()
    };
    let cases: [(&str, TaskTrigger, &TaskGuard, T, RowId); 5] = [
        (
            "execution Completed",
            ExecutionCompleted,
            &ok,
            T::Completed,
            "T11",
        ),
        (
            "execution failed, no retry",
            AttemptFailed,
            &none,
            T::Failed,
            "T12",
        ),
        (
            "output rejected, no budget",
            OutputRejected,
            &no_budget,
            T::Failed,
            "T12",
        ),
        (
            "evidence_wait fired",
            EvidenceWaitExpired,
            &none,
            T::Failed,
            "T12",
        ),
        // idempotent, no budget: T12. A default guard would be non-idempotent and give T8.
        (
            "lease expired, no budget",
            LeaseExpired,
            &no_budget,
            T::Failed,
            "T12",
        ),
    ];
    for (what, trig, g, to, row) in cases {
        for from in [T::Running, T::WaitingForApproval] {
            assert_eq!(
                task::transition(Some(from), trig, g),
                step(to, row),
                "{what} from {from:?}"
            );
        }
    }
    // the T11 guard holds from WaitingForApproval too
    assert_eq!(
        task::transition(
            Some(T::WaitingForApproval),
            ExecutionCompleted,
            &TaskGuard::default()
        ),
        Err(TransitionError::GuardFailed { row: "T11" })
    );
}

/// 05 section 6.2 and 6.3, D13: where an attempt fails, the five facts pick T6, T8 or T12.
#[test]
fn a14_task_attempt_failed_selection_is_exhaustive() {
    for bits in 0u8..32 {
        let (idem, never_ran, infra, allowed, budget) = (
            bits & 1 != 0,
            bits & 2 != 0,
            bits & 4 != 0,
            bits & 8 != 0,
            bits & 16 != 0,
        );
        // 6.3: an agent that may have run is retried only for an idempotent task or on a
        // positive fact that it never ran.
        let may_run_again = idem || never_ran;
        let want = if allowed && budget && may_run_again {
            step(T::Retrying, "T6")
        } else if infra && allowed && !may_run_again {
            // D13: infrastructure failure, agent may have run: T8 whatever the budget
            step(T::Suspended, "T8")
        } else {
            step(T::Failed, "T12")
        };
        let g = TaskGuard {
            idempotent: idem,
            agent_never_ran: never_ran,
            infrastructure_class: infra,
            retry_allowed: allowed,
            budget_left: budget,
            ..Default::default()
        };
        for from in [T::Running, T::WaitingForApproval] {
            assert_eq!(
                task::transition(Some(from), TaskTrigger::AttemptFailed, &g),
                want,
                "{from:?} idem={idem} never_ran={never_ran} infra={infra} allowed={allowed} budget={budget}"
            );
        }
    }
}

#[test]
fn a14_task_output_rejected_selection_is_exhaustive() {
    for bits in 0u8..16 {
        let (idem, allowed, budget, never_ran) =
            (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
        // D33 (05 6.3): the output was produced, so the agent ran: T6 needs the rule, budget and
        // an idempotent task, whatever `agent_never_ran` says; otherwise T12, never T8.
        let want = if allowed && budget && idem {
            step(T::Retrying, "T6")
        } else {
            step(T::Failed, "T12")
        };
        let g = TaskGuard {
            idempotent: idem,
            agent_never_ran: never_ran,
            retry_allowed: allowed,
            budget_left: budget,
            ..Default::default()
        };
        for from in [T::Running, T::WaitingForApproval] {
            assert_eq!(
                task::transition(Some(from), TaskTrigger::OutputRejected, &g),
                want,
                "{from:?} idem={idem} allowed={allowed} budget={budget} never_ran={never_ran}"
            );
        }
    }
}

/// 05 section 8 table, D13 and D37: a non-idempotent task goes to T8 whatever the override and the
/// budget; an idempotent task retries (T6) only when the retry rule allows it (`lease.expired` not
/// in `non_retryable_errors`) and budget is left, else T12.
#[test]
fn a14_task_lease_expired_selection_is_exhaustive() {
    for bits in 0u8..8 {
        let (idem, budget, allowed) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
        let want = if !idem {
            step(T::Suspended, "T8")
        } else if allowed && budget {
            step(T::Retrying, "T6")
        } else {
            step(T::Failed, "T12")
        };
        let g = TaskGuard {
            idempotent: idem,
            budget_left: budget,
            retry_allowed: allowed,
            ..Default::default()
        };
        for from in [T::Running, T::WaitingForApproval] {
            assert_eq!(
                task::transition(Some(from), TaskTrigger::LeaseExpired, &g),
                want,
                "{from:?} idem={idem} budget={budget} allowed={allowed}"
            );
        }
    }
}

type Off = fn(&mut TaskGuard);

/// D36: T9(b) needs the permission, the narrowing conditions and the audit; T10 needs the
/// permission and the audit. Each fact alone is necessary (the others true).
#[test]
fn a14_d36_t9b_and_t10_need_permission_and_audit() {
    let all = task_all_true();
    let t9b: [(&str, Off); 3] = [
        ("resolve_permitted", |g| g.resolve_permitted = false),
        ("narrowing_conditions_hold", |g| {
            g.narrowing_conditions_hold = false
        }),
        ("audit_recorded", |g| g.audit_recorded = false),
    ];
    for (fact, off) in t9b {
        let mut g = all.clone();
        off(&mut g);
        assert_eq!(
            task::transition(Some(T::Suspended), TaskTrigger::ResolveRerun, &g),
            Err(TransitionError::GuardFailed { row: "T9(b)" }),
            "T9(b) without {fact}"
        );
    }
    let t10: [(&str, Off); 2] = [
        ("resolve_permitted", |g| g.resolve_permitted = false),
        ("audit_recorded", |g| g.audit_recorded = false),
    ];
    for (fact, off) in t10 {
        let mut g = all.clone();
        off(&mut g);
        assert_eq!(
            task::transition(Some(T::Suspended), TaskTrigger::ResolveMarkFailed, &g),
            Err(TransitionError::GuardFailed { row: "T10" }),
            "T10 without {fact}"
        );
    }
    // the permission alone is not enough: an audit-less decision never passes
    let no_audit = TaskGuard {
        resolve_permitted: true,
        narrowing_conditions_hold: true,
        ..Default::default()
    };
    for trig in [TaskTrigger::ResolveRerun, TaskTrigger::ResolveMarkFailed] {
        assert!(matches!(
            task::transition(Some(T::Suspended), trig, &no_audit),
            Err(TransitionError::GuardFailed { .. })
        ));
    }
    // T10 does not need the narrowing conditions
    let g = TaskGuard {
        resolve_permitted: true,
        audit_recorded: true,
        ..Default::default()
    };
    assert_eq!(
        task::transition(Some(T::Suspended), TaskTrigger::ResolveMarkFailed, &g),
        step(T::Failed, "T10")
    );
}

#[test]
fn a15_task_examples() {
    let g = task_all_true();
    // only T1 starts from nothing
    assert_eq!(
        task::transition(None, TaskTrigger::DependenciesSatisfied, &g),
        Err(TransitionError::NoRow)
    );
    // T13 excludes Pending (a Pending task is Skipped by T3, never Cancelled)
    assert_eq!(
        task::transition(Some(T::Pending), TaskTrigger::CancelRequested, &g),
        Err(TransitionError::NoRow)
    );
    // a Suspended task does not complete or retry by itself
    for t in [
        TaskTrigger::ExecutionCompleted,
        TaskTrigger::AttemptFailed,
        TaskTrigger::OutputRejected,
        TaskTrigger::RetryTimerFired,
    ] {
        assert_eq!(
            task::transition(Some(T::Suspended), t, &g),
            Err(TransitionError::NoRow),
            "{t:?}"
        );
    }
    // a final task moves no more
    for from in [T::Completed, T::Failed, T::Skipped, T::Cancelled] {
        for &t in TaskTrigger::ALL {
            assert_eq!(
                task::transition(Some(from), t, &g),
                Err(TransitionError::NoRow),
                "{from:?} {t:?}"
            );
        }
    }
}

// ---- AgentExecution: 05 section 4, E1 to E11, E5 (a)(b), E10 (a)(b)(c) --------------------

const EXEC_DOC_ROWS: &[&str] = &[
    "E1", "E2", "E3", "E4", "E5(a)", "E5(b)", "E6", "E7", "E8", "E9", "E10(a)", "E10(b)", "E10(c)",
    "E11",
];

const LIVE: [E; 3] = [E::Assigned, E::Running, E::Waiting];

fn exec_cases() -> Vec<Case<E, ExecutionTrigger, ExecutionGuard>> {
    use ExecutionTrigger::*;
    let mut v = vec![
        case!(ExecutionGuard, "E1", None, TaskStarted, [] => E::Created),
        case!(ExecutionGuard, "E2", Some(E::Created), SnapshotFrozen, [snapshot_recorded] => E::Queued),
        case!(ExecutionGuard, "E3", Some(E::Queued), Dispatch, [task_running, no_cancel_flag, node_eligible, narrowing_conditions_hold] => E::Assigned),
        case!(ExecutionGuard, "E4", Some(E::Assigned), ExecutionStarted, [fence_current] => E::Running),
        case!(ExecutionGuard, "E5(a)", Some(E::Assigned), TaskRejected, [fence_current] => E::Queued),
        // E5(b): lease expires while DISPATCH_TASK is still pending, idempotent or not
        case!(ExecutionGuard, "E5(b)", Some(E::Assigned), LeaseExpired, sel [dispatch_command_pending] => E::Queued),
        case!(ExecutionGuard, "E5(b)", Some(E::Assigned), LeaseExpired, sel [dispatch_command_pending, idempotent, budget_left] => E::Queued),
        case!(ExecutionGuard, "E6", Some(E::Running), ExecutionWaiting, [fence_current, waiting_reason_is_approval] => E::Waiting),
        case!(ExecutionGuard, "E7", Some(E::Waiting), ApprovalResolved, [] => E::Running),
        // E9 from Queued: only policy.revoked from the dispatcher (E3)
        case!(ExecutionGuard, "E9", Some(E::Queued), PolicyRevoked, [policy_revoked] => E::Failed),
        // E11 for Created and Queued: cancel applies at once
        case!(ExecutionGuard, "E11", Some(E::Created), CancelRequested, [] => E::Cancelled),
        case!(ExecutionGuard, "E11", Some(E::Queued), CancelRequested, [] => E::Cancelled),
    ];
    for f in LIVE {
        let f = Some(f);
        v.extend([
            // E8
            case!(ExecutionGuard, "E8", f, ExecutionCompleted, [fence_current, stream_order_satisfied] => E::Completed),
            // E9: no new attempt allowed (other class; budget gone; non-idempotent and spawned)
            // D32: EXECUTION_FAILED needs the fence and the stream order (E9 and E10(a)).
            case!(ExecutionGuard, "E9", f, ExecutionFailed, sel [fence_current, stream_order_satisfied] => E::Failed),
            case!(ExecutionGuard, "E9", f, ExecutionFailed, sel [fence_current, stream_order_satisfied, infrastructure_class, retry_allowed, budget_left] => E::Failed),
            case!(ExecutionGuard, "E9", f, ExecutionFailed, sel [fence_current, stream_order_satisfied, infrastructure_class, retry_allowed, idempotent] => E::Failed),
            case!(ExecutionGuard, "E9", f, PolicyRevoked, [policy_revoked] => E::Failed),
            case!(ExecutionGuard, "E9", f, WorkerStreamRejected, [fence_current] => E::Failed),
            // E9: a cancel caused by execution_timeout ends Failed (limit.wall_clock), also when
            // cancel_grace fires unconfirmed
            case!(ExecutionGuard, "E9", f, CancelConfirmed, sel [fence_current, stream_order_satisfied, cancel_due_to_timeout] => E::Failed),
            case!(ExecutionGuard, "E9", f, CancelGraceExpired, sel [cancel_due_to_timeout] => E::Failed),
            // E10(a): infrastructure failure, idempotent or the agent never ran, budget left
            case!(ExecutionGuard, "E10(a)", f, ExecutionFailed, sel [fence_current, stream_order_satisfied, infrastructure_class, retry_allowed, budget_left, idempotent] => E::Queued),
            case!(ExecutionGuard, "E10(a)", f, ExecutionFailed, sel [fence_current, stream_order_satisfied, infrastructure_class, retry_allowed, budget_left, agent_never_ran] => E::Queued),
            // E10(c): T9(b), a person runs a live execution again
            case!(ExecutionGuard, "E10(c)", f, ResolveRerun, [rerun_authorised] => E::Queued),
            // E11 for a live execution: confirmation, or cancel_grace fired
            case!(ExecutionGuard, "E11", f, CancelConfirmed, [fence_current, stream_order_satisfied] => E::Cancelled),
            case!(ExecutionGuard, "E11", f, CancelGraceExpired, [] => E::Cancelled),
        ]);
    }
    // E9 by lease expiry with no budget (D13), and E10(b): the lease expires on an idempotent
    // task. The command is no longer pending for Running and Waiting, and for Assigned once sent.
    for f in LIVE {
        v.push(case!(ExecutionGuard, "E9", Some(f), LeaseExpired, sel [idempotent, retry_allowed] => E::Failed));
        // D37: the task lists `lease.expired` as non-retryable: E9 with budget left (fence raised).
        v.push(case!(ExecutionGuard, "E9", Some(f), LeaseExpired, sel [idempotent, budget_left] => E::Failed));
        v.push(case!(ExecutionGuard, "E10(b)", Some(f), LeaseExpired, sel [idempotent, budget_left, retry_allowed] => E::Queued));
    }
    v
}

fn exec_all_true() -> ExecutionGuard {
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

#[test]
fn a14_execution_rows_equal_the_doc_and_rows_const() {
    assert_rows(ex::ROWS, &exec_cases(), EXEC_DOC_ROWS);
}

#[test]
fn a14_execution_every_row_returns_its_state() {
    assert_cases(&exec_cases(), ex::transition);
}

#[test]
fn a14_execution_every_guard_fact_is_needed() {
    assert_needed(&exec_cases(), ex::transition);
}

#[test]
fn a15_execution_pairs_in_no_row_return_no_row() {
    assert_complement(
        &exec_cases(),
        E::ALL,
        ExecutionTrigger::ALL,
        exec_all_true(),
        ex::transition,
    );
}

/// 05 section 1 rule 4: an event with a fence that is not the current one moves nothing.
#[test]
fn a14_execution_stale_fence_moves_nothing_on_every_event_trigger() {
    use ExecutionTrigger::*;
    let g = ExecutionGuard {
        // everything else satisfied, only the fence is stale
        fence_current: false,
        ..exec_all_true()
    };
    for (from, trig) in [
        (E::Assigned, ExecutionStarted),
        (E::Assigned, TaskRejected),
        (E::Running, ExecutionWaiting),
        (E::Assigned, ExecutionCompleted),
        (E::Running, ExecutionCompleted),
        (E::Waiting, ExecutionCompleted),
        (E::Running, ExecutionFailed),
        (E::Running, WorkerStreamRejected),
        (E::Running, CancelConfirmed),
    ] {
        let r = ex::transition(Some(from), trig, &g);
        assert!(
            matches!(r, Err(TransitionError::GuardFailed { .. })),
            "{from:?} {trig:?}: {r:?}"
        );
    }
}

/// 05 section 6.2 and 6.3: where an execution fails, the five facts pick E10(a) or E9.
#[test]
fn a14_execution_failed_selection_is_exhaustive() {
    for bits in 0u8..32 {
        let (idem, never_ran, infra, allowed, budget) = (
            bits & 1 != 0,
            bits & 2 != 0,
            bits & 4 != 0,
            bits & 8 != 0,
            bits & 16 != 0,
        );
        let want = if infra && allowed && budget && (idem || never_ran) {
            step(E::Queued, "E10(a)")
        } else {
            step(E::Failed, "E9")
        };
        let g = ExecutionGuard {
            fence_current: true,
            stream_order_satisfied: true,
            idempotent: idem,
            agent_never_ran: never_ran,
            infrastructure_class: infra,
            retry_allowed: allowed,
            budget_left: budget,
            ..Default::default()
        };
        for from in LIVE {
            assert_eq!(
                ex::transition(Some(from), ExecutionTrigger::ExecutionFailed, &g),
                want,
                "{from:?} idem={idem} never_ran={never_ran} infra={infra} allowed={allowed} budget={budget}"
            );
        }
    }
}

/// 05 section 8 table, D13 and D37: the lease expires. A pending `DISPATCH_TASK` gives E5(b)
/// whatever the override (a positive fact, not a retry). Otherwise an idempotent task gets E10(b)
/// only when the retry rule allows it and budget is left, else E9 (fence raised at once); a
/// non-idempotent execution does not move.
#[test]
fn a14_execution_lease_expired_selection_is_exhaustive() {
    for bits in 0u8..16 {
        let (idem, budget, pending, allowed) =
            (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
        let g = ExecutionGuard {
            idempotent: idem,
            budget_left: budget,
            dispatch_command_pending: pending,
            retry_allowed: allowed,
            ..Default::default()
        };
        for from in LIVE {
            // a pending DISPATCH_TASK exists only while Assigned
            if pending && from != E::Assigned {
                continue;
            }
            let want = if pending {
                step(E::Queued, "E5(b)")
            } else if idem && allowed && budget {
                step(E::Queued, "E10(b)")
            } else if idem {
                step(E::Failed, "E9")
            } else {
                // D13, D37: a non-idempotent task: the execution does not move; the orchestrator
                // applies T8 only, whatever the override. This result means "no execution row
                // applies".
                Err(TransitionError::GuardFailed { row: "E10(b)" })
            };
            assert_eq!(
                ex::transition(Some(from), ExecutionTrigger::LeaseExpired, &g),
                want,
                "{from:?} idem={idem} budget={budget} pending={pending} allowed={allowed}"
            );
        }
    }
}

/// D32 (05 4.1): `stream_order_satisfied` is required by `ExecutionCompleted` (E8),
/// `ExecutionFailed` (E9, E10(a)) and `CancelConfirmed` (E11, and E9 for a timeout cancel). An
/// unsatisfied order is a `GuardFailed`, which the caller stores in `deferred_exit`.
#[test]
fn a14_d32_stream_order_is_required_by_completed_failed_and_cancel_confirmed() {
    use ExecutionTrigger::*;
    let late = ExecutionGuard {
        stream_order_satisfied: false,
        ..exec_all_true()
    };
    for from in LIVE {
        assert_eq!(
            ex::transition(Some(from), ExecutionCompleted, &late),
            Err(TransitionError::GuardFailed { row: "E8" }),
            "{from:?} ExecutionCompleted"
        );
        // E9 and E10(a) both need it: with every other fact true, and with the facts of each
        // row alone
        for g in [
            late.clone(),
            ExecutionGuard {
                stream_order_satisfied: false,
                fence_current: true,
                ..Default::default()
            },
            ExecutionGuard {
                stream_order_satisfied: false,
                fence_current: true,
                infrastructure_class: true,
                retry_allowed: true,
                budget_left: true,
                idempotent: true,
                ..Default::default()
            },
        ] {
            let r = ex::transition(Some(from), ExecutionFailed, &g);
            assert!(
                matches!(r, Err(TransitionError::GuardFailed { .. })),
                "{from:?} ExecutionFailed: {r:?}"
            );
        }
        // the same guard with the order satisfied does move
        for want in ["E9", "E10(a)"] {
            let g = ExecutionGuard {
                stream_order_satisfied: true,
                fence_current: true,
                infrastructure_class: want == "E10(a)",
                retry_allowed: true,
                budget_left: true,
                idempotent: true,
                ..Default::default()
            };
            assert_eq!(
                ex::transition(Some(from), ExecutionFailed, &g).map(|s| s.row),
                Ok(want),
                "{from:?}"
            );
        }
        // CancelConfirmed: E11 for a plain cancel, E9 for a timeout cancel
        for (timeout, row) in [(false, "E11"), (true, "E9")] {
            let g = ExecutionGuard {
                cancel_due_to_timeout: timeout,
                ..late.clone()
            };
            assert_eq!(
                ex::transition(Some(from), CancelConfirmed, &g),
                Err(TransitionError::GuardFailed { row }),
                "{from:?} CancelConfirmed timeout={timeout}"
            );
        }
    }
}

/// D32: the triggers that do not need the stream order give the same result with it satisfied
/// or not: the `cancel_grace` timer, a rejected worker stream, lease expiry and `policy.revoked`.
#[test]
fn a14_d32_stream_order_is_not_required_by_timer_rejected_lease_and_revoked() {
    use ExecutionTrigger::*;
    for from in LIVE {
        for trig in [
            CancelGraceExpired,
            WorkerStreamRejected,
            LeaseExpired,
            PolicyRevoked,
        ] {
            for timeout in [false, true] {
                let base = ExecutionGuard {
                    cancel_due_to_timeout: timeout,
                    // the lease case: idempotent, rule and budget allow: E10(b), not pending
                    dispatch_command_pending: false,
                    ..exec_all_true()
                };
                let with = ExecutionGuard {
                    stream_order_satisfied: true,
                    ..base.clone()
                };
                let without = ExecutionGuard {
                    stream_order_satisfied: false,
                    ..base
                };
                let r = ex::transition(Some(from), trig, &without);
                assert!(r.is_ok(), "{from:?} {trig:?} timeout={timeout}: {r:?}");
                assert_eq!(
                    r,
                    ex::transition(Some(from), trig, &with),
                    "{from:?} {trig:?} timeout={timeout}"
                );
            }
        }
    }
}

/// D13: a cancel caused by `execution_timeout` ends in E9 and not in E11, with or without
/// confirmation; any other cancel ends in E11.
#[test]
fn a14_execution_timeout_cancel_ends_failed_other_cancel_ends_cancelled() {
    for from in LIVE {
        for timeout in [true, false] {
            let g = ExecutionGuard {
                fence_current: true,
                stream_order_satisfied: true,
                cancel_due_to_timeout: timeout,
                ..Default::default()
            };
            let want = if timeout {
                step(E::Failed, "E9")
            } else {
                step(E::Cancelled, "E11")
            };
            for trig in [
                ExecutionTrigger::CancelConfirmed,
                ExecutionTrigger::CancelGraceExpired,
            ] {
                assert_eq!(
                    ex::transition(Some(from), trig, &g),
                    want,
                    "{from:?} {trig:?} timeout={timeout}"
                );
            }
        }
    }
}

#[test]
fn a15_execution_examples() {
    let g = exec_all_true();
    // E9 from Queued exists only for PolicyRevoked: a Queued execution never fails by an event
    for t in [
        ExecutionTrigger::ExecutionFailed,
        ExecutionTrigger::WorkerStreamRejected,
        ExecutionTrigger::LeaseExpired,
        ExecutionTrigger::ExecutionStarted,
        ExecutionTrigger::ExecutionCompleted,
    ] {
        assert_eq!(
            ex::transition(Some(E::Queued), t, &g),
            Err(TransitionError::NoRow),
            "Queued {t:?}"
        );
    }
    // Created only takes E2 and the cancel of E11
    assert_eq!(
        ex::transition(Some(E::Created), ExecutionTrigger::Dispatch, &g),
        Err(TransitionError::NoRow)
    );
    // a final execution takes nothing: a late event is stored as history (05 section 1, rule 5)
    for from in [E::Completed, E::Failed, E::Cancelled] {
        for &t in ExecutionTrigger::ALL {
            assert_eq!(
                ex::transition(Some(from), t, &g),
                Err(TransitionError::NoRow),
                "{from:?} {t:?}"
            );
        }
    }
    assert_eq!(
        ex::transition(None, ExecutionTrigger::Dispatch, &g),
        Err(TransitionError::NoRow)
    );
}

/// Infrastructure class, 05 section 6.2: a new attempt of the same execution (E10) goes with
/// T6; a task that may not retry goes with E9 and T8 or T12. The two machines agree.
#[test]
fn a14_execution_and_task_agree_on_infrastructure_failures() {
    for bits in 0u8..16 {
        let (idem, never_ran, allowed, budget) =
            (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
        let eg = ExecutionGuard {
            fence_current: true,
            stream_order_satisfied: true,
            idempotent: idem,
            agent_never_ran: never_ran,
            infrastructure_class: true,
            retry_allowed: allowed,
            budget_left: budget,
            ..Default::default()
        };
        let tg = TaskGuard {
            idempotent: idem,
            agent_never_ran: never_ran,
            infrastructure_class: true,
            retry_allowed: allowed,
            budget_left: budget,
            ..Default::default()
        };
        let e = ex::transition(Some(E::Running), ExecutionTrigger::ExecutionFailed, &eg).unwrap();
        let t = task::transition(Some(T::Running), TaskTrigger::AttemptFailed, &tg).unwrap();
        assert_eq!(e.row == "E10(a)", t.row == "T6", "{eg:?} {tg:?}");
        if t.row != "T6" {
            assert_eq!(e.row, "E9", "{eg:?}");
        }
    }
}

// ---- cross-machine counts and names --------------------------------------------------------

/// A-14 counts 34 rows: R1 to R10, T1 to T13, E1 to E11. Lettered variants are separate ids of
/// the same row: 10 + 15 + 14 = 39 ids.
#[test]
fn a14_row_counts_are_34_rows_and_39_ids() {
    let ids: Vec<&str> = run::ROWS
        .iter()
        .chain(task::ROWS)
        .chain(ex::ROWS)
        .copied()
        .collect();
    assert_eq!(ids.len(), 39);
    let base: BTreeSet<&str> = ids.iter().map(|id| id.split('(').next().unwrap()).collect();
    assert_eq!(base.len(), 34, "{base:?}");
    assert_eq!(run::ROWS.len(), 10);
    assert_eq!(task::ROWS.len(), 15);
    assert_eq!(ex::ROWS.len(), 14);
    let lettered: BTreeSet<&str> = ids.iter().copied().filter(|i| i.contains('(')).collect();
    assert_eq!(
        lettered,
        BTreeSet::from([
            "T9(a)", "T9(b)", "T9(c)", "E5(a)", "E5(b)", "E10(a)", "E10(b)", "E10(c)"
        ])
    );
}

/// 05 section 2, 3, 4 and 2.4 of the task split: names are the 05 names in snake_case.
#[test]
fn state_names_are_the_05_names_in_snake_case() {
    fn set(names: Vec<&'static str>) -> BTreeSet<&'static str> {
        names.into_iter().collect()
    }
    assert_eq!(
        set(R::ALL.iter().map(|s| s.as_str()).collect()),
        set(vec![
            "created",
            "validating",
            "ready",
            "running",
            "completed",
            "failed",
            "cancelled"
        ])
    );
    assert_eq!(
        set(T::ALL.iter().map(|s| s.as_str()).collect()),
        set(vec![
            "pending",
            "running",
            "waiting_for_approval",
            "retrying",
            "suspended",
            "completed",
            "failed",
            "skipped",
            "cancelled"
        ])
    );
    assert_eq!(
        set(E::ALL.iter().map(|s| s.as_str()).collect()),
        set(vec![
            "created",
            "queued",
            "assigned",
            "running",
            "waiting",
            "completed",
            "failed",
            "cancelled"
        ])
    );
    assert_eq!(
        set(RunSubState::ALL.iter().map(|s| s.as_str()).collect()),
        set(vec![
            "suspended",
            "waiting_for_approval",
            "retrying",
            "waiting_for_execution"
        ])
    );
    assert_eq!(R::ALL.len(), 7);
    assert_eq!(T::ALL.len(), 9);
    assert_eq!(E::ALL.len(), 8);
    assert_eq!(RunSubState::ALL.len(), 4);
    // serde uses the same strings, and anything else is rejected
    assert_eq!(
        serde_json::to_string(&T::WaitingForApproval).unwrap(),
        "\"waiting_for_approval\""
    );
    assert!(serde_json::from_str::<T>("\"WaitingForApproval\"").is_err());
    assert!("Running".parse::<R>().is_err());
    assert!("done".parse::<E>().is_err());
}

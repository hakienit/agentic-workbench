//! The decision function of the native backend (docs/p0/05 section 9, docs/specs/WB-011-tasks.md
//! 2.6). Pure: no IO, no clock, no randomness, no id. It takes the graph of tasks and returns the
//! steps in the order of the event table of `docs/p0/05` section 12.1; `native` gives each step its
//! ids and its time and writes it. Every state change goes through `transition` of `wb-domain`.
//!
//! `clippy.toml` of this crate bans the clock and randomness: workflow code takes both from its
//! context (CI-07).

use wb_domain::state::execution::{self, ExecutionGuard, ExecutionTrigger};
use wb_domain::state::run::{self, RunGuard, RunTrigger};
use wb_domain::state::task::{self, TaskGuard, TaskTrigger};
use wb_domain::state::{
    AgentExecutionState, RowId, RunSubState, WorkflowRunState, WorkflowTaskState,
};

/// A task of the definition, by its place in the list.
#[derive(Debug, Clone, Copy)]
pub struct TaskNode<'a> {
    pub key: &'a str,
    pub depends_on: &'a [String],
}

/// One step of the plan. Each is one event of the run stream except none: E1 and E2 have no event
/// of their own, the execution shows in the `executionId` of the task event (05 section 12.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// `WORKFLOW_RUN_STATE_CHANGED`.
    Run {
        from: Option<WorkflowRunState>,
        to: WorkflowRunState,
        sub_state: Option<RunSubState>,
        row: RowId,
    },
    /// `TASK_CREATED` of task `task`.
    TaskCreated { task: usize },
    /// `WORKFLOW_TASK_STATE_CHANGED` of task `task`. `execution`: the step also made the execution
    /// of the task (E1, E2), which the event names.
    Task {
        task: usize,
        from: Option<WorkflowTaskState>,
        to: WorkflowTaskState,
        execution: bool,
        row: RowId,
    },
}

/// What transaction 3 does when every check passed (R3, R5, T1, T2, E1, E2, R6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartPlan {
    pub steps: Vec<Step>,
    /// The tasks that start now (no dependency), in the order of the definition.
    pub started: Vec<usize>,
    /// The state of every execution that E1 and E2 make: `queued`.
    pub execution_state: AgentExecutionState,
    /// The sub-state of the run after the plan.
    pub sub_state: Option<RunSubState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanError {
    /// Every task waits for another one: the graph has a cycle. `definition::check` refuses it
    /// first; the plan does not trust that.
    NoRootTask,
    /// A table of `wb-domain` refused a step that the plan took for granted. A fault of the code.
    Refused(RowId),
}

fn run_step(
    from: Option<WorkflowRunState>,
    trigger: RunTrigger,
    guard: &RunGuard,
    sub_state: Option<RunSubState>,
    row: RowId,
) -> Result<Step, PlanError> {
    let step = run::transition(from, trigger, guard).map_err(|_| PlanError::Refused(row))?;
    Ok(Step::Run {
        from,
        to: step.to,
        sub_state,
        row: step.row,
    })
}

/// R2: `created` to `validating`. `None` when the cancel flag is set (the guard of R2) or the run
/// is not in `created`: nothing to do.
pub fn begin_validation(state: WorkflowRunState, cancel_requested: bool) -> Option<Step> {
    let guard = RunGuard {
        no_cancel_flag: !cancel_requested,
        ..RunGuard::default()
    };
    let step = run::transition(Some(state), RunTrigger::BeginValidation, &guard).ok()?;
    Some(Step::Run {
        from: Some(state),
        to: step.to,
        sub_state: None,
        row: step.row,
    })
}

/// R4: `validating` to `failed`. The only step of transaction 3 when a check fails.
pub fn fail_validation() -> Result<Step, PlanError> {
    run_step(
        Some(WorkflowRunState::Validating),
        RunTrigger::ValidationFailed,
        &RunGuard::default(),
        None,
        "R4",
    )
}

/// The sub-state of a running run from its tasks (docs/p0/05 section 2, ĐX-05-2): what needs a
/// person comes first. Each item is a task and the state of its current execution.
pub fn derive_sub_state(
    tasks: &[(WorkflowTaskState, Option<AgentExecutionState>)],
) -> Option<RunSubState> {
    use AgentExecutionState as E;
    use WorkflowTaskState as T;
    let any = |state: T| tasks.iter().any(|(t, _)| *t == state);
    if any(T::Suspended) {
        Some(RunSubState::Suspended)
    } else if any(T::WaitingForApproval) {
        Some(RunSubState::WaitingForApproval)
    } else if any(T::Retrying) {
        Some(RunSubState::Retrying)
    } else if tasks
        .iter()
        .any(|(t, e)| *t == T::Running && matches!(e, Some(E::Created | E::Queued | E::Assigned)))
    {
        Some(RunSubState::WaitingForExecution)
    } else {
        None
    }
}

/// R3, R5, T1, T2 with E1 and E2, and R6, in the order of the table of `docs/p0/05` section 12.1:
/// the two run events, `TASK_CREATED` per task, `pending` per task, `running` per task without a
/// dependency, then the sub-state. "Per task" is the order of `tasks`.
pub fn plan_start(tasks: &[TaskNode<'_>]) -> Result<StartPlan, PlanError> {
    let mut steps = Vec::new();
    // R3 and R5 hold in this plan because the caller made every check before it called.
    steps.push(run_step(
        Some(WorkflowRunState::Validating),
        RunTrigger::ValidationPassed,
        &RunGuard {
            validation_checks_passed: true,
            ..RunGuard::default()
        },
        None,
        "R3",
    )?);
    steps.push(run_step(
        Some(WorkflowRunState::Ready),
        RunTrigger::TasksCreated,
        &RunGuard::default(),
        None,
        "R5",
    )?);
    for task in 0..tasks.len() {
        steps.push(Step::TaskCreated { task });
    }
    for task in 0..tasks.len() {
        let t1 = task::transition(None, TaskTrigger::RunTasksCreated, &TaskGuard::default())
            .map_err(|_| PlanError::Refused("T1"))?;
        steps.push(Step::Task {
            task,
            from: None,
            to: t1.to,
            execution: false,
            row: t1.row,
        });
    }
    // E1 then E2, the same for every task that starts.
    let e1 = execution::transition(
        None,
        ExecutionTrigger::TaskStarted,
        &ExecutionGuard::default(),
    )
    .map_err(|_| PlanError::Refused("E1"))?;
    let e2 = execution::transition(
        Some(e1.to),
        ExecutionTrigger::SnapshotFrozen,
        &ExecutionGuard {
            snapshot_recorded: true,
            ..ExecutionGuard::default()
        },
    )
    .map_err(|_| PlanError::Refused("E2"))?;
    let mut started = Vec::new();
    let mut after = vec![(WorkflowTaskState::Pending, None); tasks.len()];
    for (task, node) in tasks.iter().enumerate() {
        if !node.depends_on.is_empty() {
            continue;
        }
        let t2 = task::transition(
            Some(WorkflowTaskState::Pending),
            TaskTrigger::DependenciesSatisfied,
            &TaskGuard {
                no_cancel_flag: true,
                no_fail_fast: true,
                ..TaskGuard::default()
            },
        )
        .map_err(|_| PlanError::Refused("T2"))?;
        steps.push(Step::Task {
            task,
            from: Some(WorkflowTaskState::Pending),
            to: t2.to,
            execution: true,
            row: t2.row,
        });
        after[task] = (t2.to, Some(e2.to));
        started.push(task);
    }
    if started.is_empty() {
        return Err(PlanError::NoRootTask);
    }
    let sub_state = derive_sub_state(&after);
    // R6 only when the sub-state is not the one it was (`None` after R5).
    if sub_state.is_some() {
        steps.push(run_step(
            Some(WorkflowRunState::Running),
            RunTrigger::SubStateRecomputed,
            &RunGuard {
                sub_state_changed: true,
                ..RunGuard::default()
            },
            sub_state,
            "R6",
        )?);
    }
    Ok(StartPlan {
        steps,
        started,
        execution_state: e2.to,
        sub_state,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use WorkflowRunState as R;
    use WorkflowTaskState as T;

    fn nodes<'a>(spec: &'a [(&'a str, Vec<String>)]) -> Vec<TaskNode<'a>> {
        spec.iter()
            .map(|(key, deps)| TaskNode {
                key,
                depends_on: deps,
            })
            .collect()
    }

    fn deps(d: &[&str]) -> Vec<String> {
        d.iter().map(|s| (*s).to_owned()).collect()
    }

    fn run(from: Option<R>, to: R, sub: Option<RunSubState>, row: RowId) -> Step {
        Step::Run {
            from,
            to,
            sub_state: sub,
            row,
        }
    }

    #[test]
    fn two_free_tasks_both_start_in_the_order_of_the_table() {
        let spec = [("a", deps(&[])), ("b", deps(&[]))];
        let plan = plan_start(&nodes(&spec)).unwrap();
        let task = |task, from, to, execution, row| Step::Task {
            task,
            from,
            to,
            execution,
            row,
        };
        assert_eq!(
            plan.steps,
            vec![
                run(Some(R::Validating), R::Ready, None, "R3"),
                run(Some(R::Ready), R::Running, None, "R5"),
                Step::TaskCreated { task: 0 },
                Step::TaskCreated { task: 1 },
                task(0, None, T::Pending, false, "T1"),
                task(1, None, T::Pending, false, "T1"),
                task(0, Some(T::Pending), T::Running, true, "T2"),
                task(1, Some(T::Pending), T::Running, true, "T2"),
                run(
                    Some(R::Running),
                    R::Running,
                    Some(RunSubState::WaitingForExecution),
                    "R6"
                ),
            ]
        );
        assert_eq!(plan.started, [0, 1]);
        assert_eq!(plan.execution_state, AgentExecutionState::Queued);
        assert_eq!(plan.sub_state, Some(RunSubState::WaitingForExecution));
    }

    #[test]
    fn a_chain_starts_only_its_first_task() {
        let spec = [("a", deps(&[])), ("b", deps(&["a"])), ("c", deps(&["b"]))];
        let plan = plan_start(&nodes(&spec)).unwrap();
        assert_eq!(plan.started, [0]);
        let running: Vec<_> = plan
            .steps
            .iter()
            .filter_map(|s| match s {
                Step::Task {
                    task,
                    to: T::Running,
                    ..
                } => Some(*task),
                _ => None,
            })
            .collect();
        assert_eq!(running, [0]);
        let created = plan
            .steps
            .iter()
            .filter(|s| matches!(s, Step::TaskCreated { .. }))
            .count();
        let pending = plan
            .steps
            .iter()
            .filter(|s| matches!(s, Step::Task { to: T::Pending, .. }))
            .count();
        assert_eq!((created, pending), (3, 3));
        // The last step is R6, the first two are R3 and R5.
        assert!(matches!(plan.steps[0], Step::Run { row: "R3", .. }));
        assert!(matches!(plan.steps[1], Step::Run { row: "R5", .. }));
        assert!(matches!(
            plan.steps.last(),
            Some(Step::Run { row: "R6", .. })
        ));
    }

    #[test]
    fn a_graph_with_no_root_is_refused_not_started() {
        let spec = [("a", deps(&["b"])), ("b", deps(&["a"]))];
        assert_eq!(plan_start(&nodes(&spec)), Err(PlanError::NoRootTask));
    }

    #[test]
    fn r2_only_from_created_and_without_the_cancel_flag() {
        assert_eq!(
            begin_validation(R::Created, false),
            Some(run(Some(R::Created), R::Validating, None, "R2"))
        );
        assert_eq!(begin_validation(R::Created, true), None);
        for state in [R::Validating, R::Ready, R::Running, R::Failed, R::Completed] {
            assert_eq!(begin_validation(state, false), None, "{state:?}");
        }
    }

    #[test]
    fn r4_is_the_one_step_of_a_failed_validation() {
        assert_eq!(
            fail_validation(),
            Ok(run(Some(R::Validating), R::Failed, None, "R4"))
        );
    }

    #[test]
    fn the_sub_state_puts_what_needs_a_person_first() {
        use AgentExecutionState as E;
        let queued = (T::Running, Some(E::Queued));
        let running = (T::Running, Some(E::Running));
        assert_eq!(derive_sub_state(&[]), None);
        assert_eq!(derive_sub_state(&[(T::Pending, None)]), None);
        assert_eq!(derive_sub_state(&[running]), None);
        assert_eq!(
            derive_sub_state(&[queued]),
            Some(RunSubState::WaitingForExecution)
        );
        assert_eq!(
            derive_sub_state(&[queued, (T::Retrying, None)]),
            Some(RunSubState::Retrying)
        );
        assert_eq!(
            derive_sub_state(&[(T::Retrying, None), (T::WaitingForApproval, None), queued]),
            Some(RunSubState::WaitingForApproval)
        );
        assert_eq!(
            derive_sub_state(&[queued, (T::Suspended, None), (T::WaitingForApproval, None)]),
            Some(RunSubState::Suspended)
        );
    }
}

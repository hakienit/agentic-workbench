//! State enums and shared transition types of `docs/p0/05`. The transition functions live in
//! `run`, `task` and `execution` (B-02). Names are the 05 names in snake_case; serde and the
//! `CHECK` constraints of migration 0001 use these strings.

pub mod execution;
pub mod run;
pub mod task;

use crate::values::str_enum;

/// A row id of a 05 table, for example `"R6"`, `"T9(a)"`, `"E10(c)"`.
pub type RowId = &'static str;

/// Result of an accepted transition: the new state and the table row that allowed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step<S> {
    pub to: S,
    pub row: RowId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionError {
    /// No row of the table has this (from, trigger) pair.
    NoRow,
    /// A row matches but its guard is false.
    GuardFailed { row: RowId },
}

str_enum! {
    pub enum WorkflowRunState {
        Created => "created",
        Validating => "validating",
        Ready => "ready",
        Running => "running",
        Completed => "completed",
        Failed => "failed",
        Cancelled => "cancelled",
    }
}

str_enum! {
    pub enum WorkflowTaskState {
        Pending => "pending",
        Running => "running",
        WaitingForApproval => "waiting_for_approval",
        Retrying => "retrying",
        Suspended => "suspended",
        Completed => "completed",
        Failed => "failed",
        Skipped => "skipped",
        Cancelled => "cancelled",
    }
}

str_enum! {
    pub enum AgentExecutionState {
        Created => "created",
        Queued => "queued",
        Assigned => "assigned",
        Running => "running",
        Waiting => "waiting",
        Completed => "completed",
        Failed => "failed",
        Cancelled => "cancelled",
    }
}

str_enum! {
    /// Sub-state of a `Running` run (05 section 2). An empty sub-state is `Option::None` in Rust
    /// and SQL `NULL`.
    pub enum RunSubState {
        Suspended => "suspended",
        WaitingForApproval => "waiting_for_approval",
        Retrying => "retrying",
        WaitingForExecution => "waiting_for_execution",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_the_05_names_in_snake_case() {
        let run: Vec<_> = WorkflowRunState::ALL.iter().map(|s| s.as_str()).collect();
        assert_eq!(
            run,
            [
                "created",
                "validating",
                "ready",
                "running",
                "completed",
                "failed",
                "cancelled"
            ]
        );
        assert_eq!(WorkflowTaskState::ALL.len(), 9);
        assert_eq!(AgentExecutionState::ALL.len(), 8);
        assert_eq!(
            serde_json::to_string(&WorkflowTaskState::WaitingForApproval).unwrap(),
            "\"waiting_for_approval\""
        );
        assert_eq!(
            serde_json::to_string(&RunSubState::WaitingForExecution).unwrap(),
            "\"waiting_for_execution\""
        );
        assert_eq!(
            serde_json::to_string(&Option::<RunSubState>::None).unwrap(),
            "null"
        );
        assert!("Running".parse::<WorkflowRunState>().is_err());
        assert!("waiting-for-approval".parse::<RunSubState>().is_err());
    }
}

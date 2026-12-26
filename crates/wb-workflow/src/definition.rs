//! The `spec` of a workflow definition: its typed form, the rules of 422 and the merge with the
//! defaults of `docs/p0/05` section 6.1 (docs/specs/WB-011-tasks.md 2.1, 2.2). Pure: no store, no
//! clock, no randomness.
//!
//! The server stores the SERIALIZED typed value of the request, never its text (serde reads a JSON
//! array as a struct, so the text can say what the typed value does not): `require_same_shape`
//! compares the two and refuses a struct that came in as an array.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use wb_domain::ids::AgentDefinitionId;

/// Defaults of `docs/p0/05` section 6.1. They go into `workflow_task.retry_policy` at step R5; the
/// freeze of the policy never sees them (a value that nobody set is not compared with a ceiling).
pub const DEFAULT_TIMEOUT_MS: u64 = 3_600_000;
pub const DEFAULT_APPROVAL_TIMEOUT_MS: u64 = 900_000;
pub const DEFAULT_CANCEL_GRACE_MS: u64 = 30_000;
const DEFAULT_BACKOFF: (u64, f64, u64) = (5_000, 2.0, 60_000);
/// The largest number that a JSON reader in JavaScript keeps exactly (`docs/p0/08` section 3).
const MAX_SAFE_INT: u64 = (1 << 53) - 1;
/// No document names a limit on the tasks of a definition or on `maxRetries`; these are chosen here
/// (reported to the EM). 50 tasks keep the copy of the run `inputs` that each started task holds
/// small next to the 64 KiB body, and 10 retries are far above the defaults (0 to 2) of 05 section 6.1.
pub const MAX_TASKS: usize = 50;
pub const MAX_RETRIES: u64 = 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Spec {
    pub tasks: Vec<TaskSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskSpec {
    pub task_key: String,
    pub agent_definition_id: AgentDefinitionId,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub idempotent: bool,
    #[serde(default)]
    pub required_evidence: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<Retry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel: Option<Cancel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<Approval>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Retry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub infrastructure: Option<RetryClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub framework: Option<RetryClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_reasoning: Option<RetryClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub testing: Option<RetryClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retryable_errors: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_retryable_errors: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetryClass {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_retries: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backoff: Option<Backoff>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Backoff {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiplier: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cancel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Approval {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// A rule of 422: the path of the field that breaks it and a fixed text. Never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionError {
    pub field: String,
    pub message: &'static str,
}

fn error(field: impl Into<String>, message: &'static str) -> DefinitionError {
    DefinitionError {
        field: field.into(),
        message,
    }
}

impl Spec {
    /// The stored form of a definition read back. A value that does not parse is a definition that
    /// cannot be used (`validation.definition` at run time).
    pub fn parse(spec: &Value) -> Result<Spec, DefinitionError> {
        serde_json::from_value(spec.clone()).map_err(|_| error("spec", "the spec does not parse"))
    }

    /// The agents of the tasks, each once, in the order of first use.
    pub fn agent_ids(&self) -> Vec<AgentDefinitionId> {
        let mut seen = BTreeSet::new();
        self.tasks
            .iter()
            .map(|t| t.agent_definition_id)
            .filter(|id| seen.insert(*id))
            .collect()
    }
}

/// The struct of the typed value was an array in the request. `typed` is `to_value` of what serde
/// made of `raw`: where `typed` is an object, `raw` must be one, at every depth. A key that is only
/// in `typed` was filled by a default and is skipped.
pub fn require_same_shape(raw: &Value, typed: &Value, path: &str) -> Result<(), DefinitionError> {
    match (typed, raw) {
        (Value::Object(t), Value::Object(r)) => {
            for (key, t_value) in t {
                if let Some(r_value) = r.get(key) {
                    require_same_shape(r_value, t_value, &format!("{path}.{key}"))?;
                }
            }
            Ok(())
        }
        (Value::Object(_), _) => Err(error(path, "must be a JSON object")),
        (Value::Array(t), Value::Array(r)) if t.len() == r.len() => {
            for (i, (t_item, r_item)) in t.iter().zip(r).enumerate() {
                require_same_shape(r_item, t_item, &format!("{path}[{i}]"))?;
            }
            Ok(())
        }
        (Value::Array(_), _) => Err(error(path, "must be a JSON list")),
        _ => Ok(()),
    }
}

fn task_path(i: usize, field: &str) -> String {
    format!("spec.tasks[{i}].{field}")
}

/// `^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$`: the key names a task in events and in `dependsOn`.
fn valid_task_key(key: &str) -> bool {
    let b = key.as_bytes();
    (1..=64).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

/// A relative logical path (`docs/p0/06` D20): 1 to 1024 bytes, segments of 1 to 255 bytes that are
/// not `.` or `..`, no backslash, no control character.
fn valid_logical_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|s| (1..=255).contains(&s.len()) && s != "." && s != "..")
}

/// `^[a-z][a-z0-9_]*(\.[a-z0-9_]+)*$`, at most 128 bytes: the form of an error code of `docs/p0/09`.
fn valid_error_code(code: &str) -> bool {
    let b = code.as_bytes();
    let word = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    };
    b.len() <= 128 && b.first().is_some_and(u8::is_ascii_lowercase) && code.split('.').all(word)
}

fn count_ok(n: Option<u64>) -> bool {
    n.is_none_or(|n| n <= MAX_SAFE_INT)
}

fn retries_ok(n: Option<u64>) -> bool {
    n.is_none_or(|n| n <= MAX_RETRIES)
}

/// One task: its strings, numbers and retry fields. `i` is its place in the list.
fn check_task(i: usize, task: &TaskSpec) -> Result<(), DefinitionError> {
    if !valid_task_key(&task.task_key) {
        return Err(error(task_path(i, "taskKey"), "is not a valid task key"));
    }
    if !task.required_evidence.iter().all(|p| valid_logical_path(p)) {
        return Err(error(
            task_path(i, "requiredEvidence"),
            "holds a path that is not a logical path",
        ));
    }
    if task
        .timeout_ms
        .is_some_and(|t| !(1..=MAX_SAFE_INT).contains(&t))
    {
        return Err(error(task_path(i, "timeoutMs"), "is out of range"));
    }
    if !count_ok(task.cancel.as_ref().and_then(|c| c.grace_ms)) {
        return Err(error(task_path(i, "cancel.graceMs"), "is out of range"));
    }
    if let Some(approval) = task.approval.as_ref().and_then(|a| a.timeout_ms) {
        if !(1..=MAX_SAFE_INT).contains(&approval) {
            return Err(error(task_path(i, "approval.timeoutMs"), "is out of range"));
        }
        // The wait for an approval is inside the timeout of the attempt (docs/p0/05 section 6.1).
        if approval >= task.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS) {
            return Err(error(
                task_path(i, "approval.timeoutMs"),
                "must be below timeoutMs",
            ));
        }
    }
    let Some(retry) = &task.retry else {
        return Ok(());
    };
    for (name, class) in [
        ("infrastructure", &retry.infrastructure),
        ("framework", &retry.framework),
        ("agentReasoning", &retry.agent_reasoning),
        ("testing", &retry.testing),
    ] {
        let Some(class) = class else { continue };
        if !retries_ok(class.max_retries) {
            return Err(error(
                task_path(i, &format!("retry.{name}.maxRetries")),
                "is out of range",
            ));
        }
        if let Some(b) = &class.backoff {
            let multiplier_ok = b.multiplier.is_none_or(|m| m.is_finite() && m >= 1.0);
            if !(count_ok(b.initial_ms) && count_ok(b.max_ms) && multiplier_ok) {
                return Err(error(
                    task_path(i, &format!("retry.{name}.backoff")),
                    "is out of range",
                ));
            }
        }
    }
    // docs/p0/05 section 6.3: a task that may repeat a side effect never retries in the class of the
    // framework or of agent reasoning. Validating refuses it, so no run starts with it.
    if !task.idempotent {
        for (name, class) in [
            ("framework", &retry.framework),
            ("agentReasoning", &retry.agent_reasoning),
        ] {
            if class.as_ref().and_then(|c| c.max_retries).unwrap_or(0) > 0 {
                return Err(error(
                    task_path(i, &format!("retry.{name}.maxRetries")),
                    "must be 0 for a task that is not idempotent",
                ));
            }
        }
    }
    for (name, list) in [
        ("retryableErrors", &retry.retryable_errors),
        ("nonRetryableErrors", &retry.non_retryable_errors),
    ] {
        if list
            .as_ref()
            .is_some_and(|l| !l.iter().all(|c| valid_error_code(c)))
        {
            return Err(error(
                task_path(i, &format!("retry.{name}")),
                "holds an error code that is not valid",
            ));
        }
    }
    Ok(())
}

/// Every rule of 422 that needs no database: a list that is not empty, valid tasks, no duplicate
/// `taskKey`, a `dependsOn` that names a task of the list, no cycle. The first fault in this order
/// is returned.
pub fn check(spec: &Spec) -> Result<(), DefinitionError> {
    if spec.tasks.is_empty() {
        return Err(error("spec.tasks", "needs at least one task"));
    }
    if spec.tasks.len() > MAX_TASKS {
        return Err(error(
            "spec.tasks",
            "has more tasks than a definition may hold",
        ));
    }
    for (i, task) in spec.tasks.iter().enumerate() {
        check_task(i, task)?;
    }
    let mut index = BTreeMap::new();
    for (i, task) in spec.tasks.iter().enumerate() {
        if index.insert(task.task_key.as_str(), i).is_some() {
            return Err(error(task_path(i, "taskKey"), "is used by another task"));
        }
    }
    for (i, task) in spec.tasks.iter().enumerate() {
        if task
            .depends_on
            .iter()
            .any(|d| !index.contains_key(d.as_str()))
        {
            return Err(error(
                task_path(i, "dependsOn"),
                "names a task that is not in the list",
            ));
        }
    }
    // Kahn: take every task whose dependencies are all taken; what is left is on a cycle or waits
    // for one. A task that depends on itself is a cycle of one.
    let mut taken = BTreeSet::new();
    loop {
        let ready: Vec<usize> = spec
            .tasks
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                !taken.contains(i)
                    && t.depends_on
                        .iter()
                        .all(|d| index.get(d.as_str()).is_some_and(|j| taken.contains(j)))
            })
            .map(|(i, _)| i)
            .collect();
        if ready.is_empty() {
            break;
        }
        taken.extend(ready);
    }
    if let Some(i) = (0..spec.tasks.len()).find(|i| !taken.contains(i)) {
        return Err(error(task_path(i, "dependsOn"), "is part of a cycle"));
    }
    Ok(())
}

/// The approval timeout that applies: the value of the spec, or, when the spec sets none, the default
/// clamped below the timeout of the task, so a short timeout never fails on a value that nobody set
/// (05 section 6.1: Validating requires approval < timeout). An explicit value is never changed;
/// `check` refuses one that is not below the timeout.
fn approval_timeout_ms(task: &TaskSpec) -> u64 {
    let set = task.approval.as_ref().and_then(|a| a.timeout_ms);
    set.unwrap_or_else(|| {
        let timeout = task.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
        DEFAULT_APPROVAL_TIMEOUT_MS.min(timeout.saturating_sub(1))
    })
}

/// The spec of a task merged with the defaults of `docs/p0/05` section 6.1, in the camelCase of
/// the spec. It is copied into `workflow_task.retry_policy` at step R5, so a run never changes
/// when its definition does. The framework class defaults to 1 retry for an idempotent task, 0
/// otherwise. `requiredEvidence` travels here too: the table has no column of its own for it.
pub fn task_policy(task: &TaskSpec) -> Value {
    let retry = task.retry.as_ref();
    let class = |given: Option<&RetryClass>, max_retries: u64| {
        let backoff = given.and_then(|c| c.backoff.as_ref());
        json!({
            "maxRetries": given.and_then(|c| c.max_retries).unwrap_or(max_retries),
            "backoff": {
                "initialMs": backoff.and_then(|b| b.initial_ms).unwrap_or(DEFAULT_BACKOFF.0),
                "multiplier": backoff.and_then(|b| b.multiplier).unwrap_or(DEFAULT_BACKOFF.1),
                "maxMs": backoff.and_then(|b| b.max_ms).unwrap_or(DEFAULT_BACKOFF.2),
            },
        })
    };
    json!({
        "timeoutMs": task.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS),
        "retry": {
            "infrastructure": class(retry.and_then(|r| r.infrastructure.as_ref()), 2),
            "framework": class(
                retry.and_then(|r| r.framework.as_ref()),
                u64::from(task.idempotent),
            ),
            "agentReasoning": class(retry.and_then(|r| r.agent_reasoning.as_ref()), 0),
            "testing": class(retry.and_then(|r| r.testing.as_ref()), 0),
            "retryableErrors": retry.and_then(|r| r.retryable_errors.clone()).unwrap_or_default(),
            "nonRetryableErrors": retry.and_then(|r| r.non_retryable_errors.clone()).unwrap_or_default(),
        },
        "cancel": {
            "graceMs": task.cancel.as_ref().and_then(|c| c.grace_ms).unwrap_or(DEFAULT_CANCEL_GRACE_MS),
        },
        "approval": {
            "timeoutMs": approval_timeout_ms(task),
        },
        "requiredEvidence": task.required_evidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGENT: &str = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

    fn task(key: &str, deps: &[&str]) -> Value {
        json!({"taskKey": key, "agentDefinitionId": AGENT, "dependsOn": deps})
    }

    fn spec(tasks: Vec<Value>) -> Spec {
        Spec::parse(&json!({ "tasks": tasks })).unwrap()
    }

    fn failure(tasks: Vec<Value>) -> (String, &'static str) {
        let e = check(&spec(tasks)).unwrap_err();
        (e.field, e.message)
    }

    #[test]
    fn a_chain_and_free_tasks_are_valid() {
        assert!(check(&spec(vec![task("a", &[])])).is_ok());
        assert!(
            check(&spec(vec![
                task("a", &[]),
                task("b", &["a"]),
                task("c", &["b"])
            ]))
            .is_ok()
        );
        assert!(check(&spec(vec![task("a", &[]), task("b", &[])])).is_ok());
        // Diamond: two paths to one task are no cycle.
        assert!(
            check(&spec(vec![
                task("a", &[]),
                task("b", &["a"]),
                task("c", &["a"]),
                task("d", &["b", "c"]),
            ]))
            .is_ok()
        );
    }

    #[test]
    fn a_cycle_of_one_two_and_three_tasks_is_refused_at_the_first_task_on_it() {
        let cases = [
            (vec![task("a", &["a"])], "spec.tasks[0].dependsOn"),
            (
                vec![task("a", &["b"]), task("b", &["a"])],
                "spec.tasks[0].dependsOn",
            ),
            (
                vec![task("a", &["c"]), task("b", &["a"]), task("c", &["b"])],
                "spec.tasks[0].dependsOn",
            ),
            // A free task before the cycle is not blamed; a task that only waits for the cycle is.
            (
                vec![task("f", &[]), task("a", &["b"]), task("b", &["a"])],
                "spec.tasks[1].dependsOn",
            ),
            (
                vec![task("a", &["b"]), task("b", &["a"]), task("c", &["a"])],
                "spec.tasks[0].dependsOn",
            ),
        ];
        for (tasks, field) in cases {
            assert_eq!(failure(tasks), (field.to_owned(), "is part of a cycle"));
        }
    }

    #[test]
    fn empty_list_duplicate_key_and_unknown_dependency() {
        assert_eq!(
            failure(vec![]),
            ("spec.tasks".into(), "needs at least one task")
        );
        assert_eq!(
            failure(vec![task("a", &[]), task("a", &[])]),
            ("spec.tasks[1].taskKey".into(), "is used by another task")
        );
        assert_eq!(
            failure(vec![task("a", &["ghost"])]),
            (
                "spec.tasks[0].dependsOn".into(),
                "names a task that is not in the list"
            )
        );
    }

    #[test]
    fn a_task_key_and_a_logical_path_are_checked() {
        for key in ["", " a", "a b", "a\u{0}", "-a", &"a".repeat(65)] {
            assert_eq!(
                failure(vec![task(key, &[])]).0,
                "spec.tasks[0].taskKey",
                "{key:?}"
            );
        }
        for path in ["", "/abs", "a/../b", "a\\b", "a\u{0}", "a//b", "./a"] {
            let mut t = task("a", &[]);
            t["requiredEvidence"] = json!([path]);
            assert_eq!(
                failure(vec![t]).0,
                "spec.tasks[0].requiredEvidence",
                "{path:?}"
            );
        }
        let mut ok = task("analyze", &[]);
        ok["requiredEvidence"] = json!(["report.md", "out/a.txt"]);
        assert!(check(&spec(vec![ok])).is_ok());
    }

    #[test]
    fn retry_fields_follow_section_6_3() {
        let with = |idempotent: bool, retry: Value| {
            let mut t = task("a", &[]);
            t["idempotent"] = json!(idempotent);
            t["retry"] = retry;
            vec![t]
        };
        for class in ["framework", "agentReasoning"] {
            let retry = json!({ class: {"maxRetries": 1} });
            assert_eq!(
                failure(with(false, retry.clone())),
                (
                    format!("spec.tasks[0].retry.{class}.maxRetries"),
                    "must be 0 for a task that is not idempotent"
                )
            );
            assert!(check(&spec(with(true, retry))).is_ok());
            assert!(check(&spec(with(false, json!({ class: {"maxRetries": 0} })))).is_ok());
        }
        // The infrastructure class may retry for a task that is not idempotent: the agent never ran.
        assert!(
            check(&spec(with(
                false,
                json!({"infrastructure": {"maxRetries": 5}})
            )))
            .is_ok()
        );
        assert_eq!(
            failure(with(true, json!({"retryableErrors": ["Bad Code"]}))).0,
            "spec.tasks[0].retry.retryableErrors"
        );
        assert_eq!(
            failure(with(
                true,
                json!({"infrastructure": {"backoff": {"multiplier": 0.5}}})
            ))
            .0,
            "spec.tasks[0].retry.infrastructure.backoff"
        );
    }

    #[test]
    fn the_approval_timeout_is_below_the_timeout_of_the_task() {
        let with = |timeout: Option<u64>, approval: u64| {
            let mut t = task("a", &[]);
            if let Some(t_ms) = timeout {
                t["timeoutMs"] = json!(t_ms);
            }
            t["approval"] = json!({"timeoutMs": approval});
            vec![t]
        };
        let field = "spec.tasks[0].approval.timeoutMs";
        assert_eq!(failure(with(Some(1000), 1000)).0, field);
        assert_eq!(failure(with(Some(1000), 2000)).0, field);
        assert!(check(&spec(with(Some(1000), 999))).is_ok());
        // No timeout set: the default of one hour is the bound.
        assert_eq!(failure(with(None, DEFAULT_TIMEOUT_MS)).0, field);
        assert!(check(&spec(with(None, DEFAULT_TIMEOUT_MS - 1))).is_ok());
        assert_eq!(failure(with(Some(5000), 0)).0, field);
    }

    #[test]
    fn the_task_count_and_max_retries_have_a_boundary() {
        let tasks = |n: usize| {
            (0..n)
                .map(|i| task(&format!("t{i}"), &[]))
                .collect::<Vec<_>>()
        };
        assert!(check(&spec(tasks(MAX_TASKS))).is_ok());
        assert_eq!(
            failure(tasks(MAX_TASKS + 1)),
            (
                "spec.tasks".into(),
                "has more tasks than a definition may hold"
            )
        );
        let with = |n: u64| {
            let mut t = task("a", &[]);
            t["retry"] = json!({"infrastructure": {"maxRetries": n}});
            vec![t]
        };
        assert!(check(&spec(with(MAX_RETRIES))).is_ok());
        assert_eq!(
            failure(with(MAX_RETRIES + 1)).0,
            "spec.tasks[0].retry.infrastructure.maxRetries"
        );
    }

    #[test]
    fn a_number_outside_the_safe_range_is_refused() {
        let mut t = task("a", &[]);
        t["timeoutMs"] = json!(0);
        assert_eq!(failure(vec![t.clone()]).0, "spec.tasks[0].timeoutMs");
        t["timeoutMs"] = json!(MAX_SAFE_INT + 1);
        assert_eq!(failure(vec![t]).0, "spec.tasks[0].timeoutMs");
    }

    #[test]
    fn a_struct_that_came_in_as_an_array_is_refused_by_the_shape_check() {
        // serde reads each of these as a struct; the shape check compares with the raw value.
        let raws = [
            json!({"tasks": [["a", AGENT]]}),
            json!({"tasks": [{"taskKey": "a", "agentDefinitionId": AGENT, "retry": [null, null]}]}),
            json!({"tasks": [{"taskKey": "a", "agentDefinitionId": AGENT,
                              "retry": {"framework": [1, null]}}]}),
            json!({"tasks": [{"taskKey": "a", "agentDefinitionId": AGENT,
                              "retry": {"framework": {"backoff": [1, 2.0, 3]}}}]}),
            json!({"tasks": [{"taskKey": "a", "agentDefinitionId": AGENT, "cancel": [5]}]}),
            json!({"tasks": [{"taskKey": "a", "agentDefinitionId": AGENT, "approval": [5]}]}),
        ];
        for raw in raws {
            // Serde accepts it, which is the gap.
            let typed: Result<Spec, _> = serde_json::from_value(raw.clone());
            assert!(typed.is_ok(), "{raw}");
            let as_value = serde_json::to_value(typed.unwrap()).unwrap();
            assert!(
                require_same_shape(&raw, &as_value, "spec").is_err(),
                "{raw}"
            );
        }
        // The same request as objects, with defaults left out, passes.
        let raw = json!({"tasks": [{"taskKey": "a", "agentDefinitionId": AGENT,
                                    "retry": {"framework": {"maxRetries": 1}}}]});
        let typed: Spec = serde_json::from_value(raw.clone()).unwrap();
        assert!(require_same_shape(&raw, &serde_json::to_value(&typed).unwrap(), "spec").is_ok());
    }

    #[test]
    fn the_task_policy_holds_the_defaults_of_05_section_6_1() {
        let t: TaskSpec = serde_json::from_value(task("a", &[])).unwrap();
        let p = task_policy(&t);
        assert_eq!(p["timeoutMs"], 3_600_000);
        assert_eq!(p["retry"]["infrastructure"]["maxRetries"], 2);
        assert_eq!(p["retry"]["framework"]["maxRetries"], 0);
        assert_eq!(p["retry"]["agentReasoning"]["maxRetries"], 0);
        assert_eq!(p["retry"]["testing"]["maxRetries"], 0);
        assert_eq!(p["retry"]["infrastructure"]["backoff"]["initialMs"], 5000);
        assert_eq!(p["retry"]["infrastructure"]["backoff"]["multiplier"], 2.0);
        assert_eq!(p["retry"]["infrastructure"]["backoff"]["maxMs"], 60_000);
        assert_eq!(p["cancel"]["graceMs"], 30_000);
        assert_eq!(p["approval"]["timeoutMs"], 900_000);
        assert_eq!(p["requiredEvidence"], json!([]));

        let mut idem = task("a", &[]);
        idem["idempotent"] = json!(true);
        idem["timeoutMs"] = json!(5000);
        idem["requiredEvidence"] = json!(["report.md"]);
        idem["retry"] = json!({"infrastructure": {"maxRetries": 4, "backoff": {"initialMs": 7}}});
        let p = task_policy(&serde_json::from_value(idem).unwrap());
        assert_eq!(p["timeoutMs"], 5000);
        assert_eq!(p["retry"]["framework"]["maxRetries"], 1);
        assert_eq!(p["retry"]["infrastructure"]["maxRetries"], 4);
        assert_eq!(p["retry"]["infrastructure"]["backoff"]["initialMs"], 7);
        assert_eq!(p["retry"]["infrastructure"]["backoff"]["maxMs"], 60_000);
        assert_eq!(p["requiredEvidence"], json!(["report.md"]));
    }

    #[test]
    fn an_unset_approval_timeout_is_clamped_below_the_task_timeout_and_a_set_one_is_kept() {
        let policy = |timeout: Option<u64>, approval: Option<u64>| {
            let mut t = task("a", &[]);
            if let Some(v) = timeout {
                t["timeoutMs"] = json!(v);
            }
            if let Some(v) = approval {
                t["approval"] = json!({"timeoutMs": v});
            }
            let t: TaskSpec = serde_json::from_value(t).unwrap();
            (
                check(&Spec {
                    tasks: vec![t.clone()],
                })
                .is_ok(),
                task_policy(&t)["approval"]["timeoutMs"].clone(),
            )
        };
        // Nothing set: the default of 900000 under the default timeout of one hour.
        assert_eq!(policy(None, None), (true, json!(900_000)));
        // A short timeout: the default is clamped below it, and the task is valid.
        assert_eq!(policy(Some(5_000), None), (true, json!(4_999)));
        assert_eq!(policy(Some(900_001), None), (true, json!(900_000)));
        assert_eq!(policy(Some(900_000), None), (true, json!(899_999)));
        // Set and below: kept. Set and not below: refused, and not changed.
        assert_eq!(policy(Some(5_000), Some(1_000)), (true, json!(1_000)));
        assert_eq!(policy(Some(5_000), Some(5_000)), (false, json!(5_000)));
        assert_eq!(policy(Some(5_000), Some(900_000)), (false, json!(900_000)));
    }

    #[test]
    fn agent_ids_are_listed_once_in_order_of_first_use() {
        let other = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c";
        let mut b = task("b", &[]);
        b["agentDefinitionId"] = json!(other);
        let s = spec(vec![task("a", &[]), b, task("c", &[])]);
        let ids: Vec<String> = s.agent_ids().iter().map(ToString::to_string).collect();
        assert_eq!(ids, [AGENT, other]);
    }
}

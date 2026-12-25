//! The types between the worker runtime and an agent framework adapter: `docs/p0/03` section 3
//! (C7, not frozen until G2). Pure: no IO.
//!
//! They also read what the wire of C1 writes, so that nobody has to copy field by field:
//! `AgentExecutionInput` as `pbjson` writes it (64-bit integers as strings, fields at their default
//! left out), and `ToolDefinition` as a `google.protobuf.Struct` (every number a float).
//! `context`, `outputSchema`, `inputSchema` and `frameworkOptions` travel as `Struct` too: `3`
//! arrives there as `3.0`, and an integer above 2^53 loses digits.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::entity::AdapterImpl;
use crate::error::ErrorCode;
use crate::event::{OutputStatus, ResourceUsage};
use crate::ids::{AgentDefinitionId, AgentExecutionId, ExecutionPolicySnapshotId, WorkflowTaskId};
use crate::policy::Timestamp;
use crate::values::{AgentFrameworkId, CredentialMode, str_enum};

str_enum! {
    pub enum ToolKind {
        FrameworkBuiltin => "framework_builtin",
        Platform => "platform",
    }
}

str_enum! {
    /// Whether a call of the tool waits for a person.
    pub enum ApprovalMode {
        Never => "never",
        Required => "required",
    }
}

str_enum! {
    pub enum ResourceKind {
        Filesystem => "filesystem",
        Network => "network",
        Shell => "shell",
        Tool => "tool",
        Secret => "secret",
    }
}

str_enum! {
    pub enum Access {
        Read => "read",
        Write => "write",
        Execute => "execute",
        Connect => "connect",
        Use => "use",
    }
}

str_enum! {
    /// `deny` wins over `allow`; no matching rule is `deny`.
    pub enum Effect {
        Allow => "allow",
        Deny => "deny",
        Ask => "ask",
    }
}

str_enum! {
    pub enum HealthStatus {
        Healthy => "healthy",
        Degraded => "degraded",
        Unavailable => "unavailable",
    }
}

str_enum! {
    pub enum AdapterCapability {
        Subagents => "subagents",
        StructuredOutput => "structured_output",
        InBandApproval => "in_band_approval",
        TokenUsage => "token_usage",
    }
}

/// 03 section 3.1. Holds no secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentExecutionInput {
    pub execution_id: AgentExecutionId,
    pub task_id: WorkflowTaskId,
    pub agent_definition_id: AgentDefinitionId,
    #[serde(default)]
    pub prompt: String,
    /// Data, never instructions.
    #[serde(default)]
    pub context: Map<String, Value>,
    /// A projection of the policy snapshot (D-06), as are `permissions`.
    #[serde(default)]
    pub tools: Vec<ToolDefinition>,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(deserialize_with = "wire_u64")]
    pub timeout_ms: u64,
    #[serde(deserialize_with = "wire_u32")]
    pub attempt: u32,
    #[serde(deserialize_with = "wire_u64")]
    pub fence: u64,
    pub policy_snapshot_id: ExecutionPolicySnapshotId,
    /// Root of the workspace of the attempt. Empty until the daemon fills it, before `IpcStart`.
    #[serde(default)]
    pub workspace_path: String,
    pub credential_mode: CredentialMode,
    pub agent_definition: AgentDefinitionSpec,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentDefinitionSpec {
    pub version: u32,
    pub framework_id: AgentFrameworkId,
    /// `None`: the default of the framework.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    /// JSON Schema of the result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    /// One level: a subagent has no subagents.
    #[serde(default)]
    pub subagents: Vec<SubagentSpec>,
    /// Checked by the adapter that owns them.
    #[serde(default)]
    pub framework_options: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubagentSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub tools: Vec<String>,
}

/// A tool the agent gets to see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolDefinition {
    /// Platform name: `fs.read`, `shell.exec`, `platform.<name>`.
    pub name: String,
    pub kind: ToolKind,
    /// The names of the framework; the adapter fills them.
    #[serde(default)]
    pub framework_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Required for a platform tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<Value>,
    #[serde(
        default,
        deserialize_with = "wire_opt_u64",
        skip_serializing_if = "Option::is_none"
    )]
    pub timeout_ms: Option<u64>,
    pub approval: ApprovalMode,
}

/// One flattened rule of the policy snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Permission {
    pub resource: ResourceKind,
    /// Path glob, host, command prefix, tool name or `SecretRef` name.
    pub target: String,
    pub access: Access,
    pub effect: Effect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentError {
    pub code: ErrorCode,
    /// Redacted, at most 2 KiB, readable by a person.
    pub message: String,
    /// A hint of the adapter; the control plane decides about a retry.
    pub retryable: bool,
}

/// Stays inside the worker: the runtime turns it into events and `result.json`, so it has no JSON
/// form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentExecutionOutput {
    pub execution_id: AgentExecutionId,
    pub status: OutputStatus,
    pub result: Option<Value>,
    /// Present exactly when `status` is `failed`.
    pub error: Option<AgentError>,
    pub usage: Option<ResourceUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdapterHealth {
    pub framework_id: AgentFrameworkId,
    pub implementation: AdapterImpl,
    pub status: HealthStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_version: Option<String>,
    pub protocol: String,
    /// The modes the adapter allows here; says nothing about a login.
    pub credential_modes: Vec<CredentialMode>,
    pub capabilities: Vec<AdapterCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub checked_at: Timestamp,
    /// Files of a repository that configure this framework (03 section 11.6).
    pub repo_config_paths: Vec<String>,
    /// Files of the home folder that the sandbox gives to the agent empty and read-only, relative
    /// to it (WB-010 tasks, part C, section 3.1). The daemon knows no such name itself.
    #[serde(default)]
    pub read_only_home_files: Vec<String>,
}

/// An unsigned integer as the wire writes it: `pbjson` gives a decimal string for 64 bits, and a
/// number inside a `Struct` is a float.
fn wire_number<E: serde::de::Error>(v: &Value) -> Result<u64, E> {
    /// Above this a float does not hold every integer.
    const EXACT: f64 = 9_007_199_254_740_991.0;
    let n = match v {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_u64().or_else(|| {
            n.as_f64()
                .filter(|f| (0.0..=EXACT).contains(f) && f.fract() == 0.0)
                .map(|f| f as u64)
        }),
        _ => None,
    };
    n.ok_or_else(|| E::custom("not an unsigned integer"))
}

fn wire_u64<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    wire_number(&Value::deserialize(d)?)
}

fn wire_u32<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    u32::try_from(wire_u64(d)?).map_err(|_| serde::de::Error::custom("too large"))
}

fn wire_opt_u64<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    Option::<Value>::deserialize(d)?
        .map(|v| wire_number(&v))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use serde_json::json;

    fn id(n: u128) -> String {
        uuid::Uuid::from_u128(n).to_string()
    }

    fn tool() -> Value {
        json!({"name": "shell.exec", "kind": "platform", "frameworkNames": [], "approval": "required",
               "description": "d", "inputSchema": {"type": "object"}, "timeoutMs": 5000})
    }

    fn input() -> Value {
        json!({
            "executionId": id(1), "taskId": id(2), "agentDefinitionId": id(3),
            "prompt": "p", "context": {"k": 1}, "tools": [tool()],
            "permissions": [{"resource": "shell", "target": "ls", "access": "execute",
                             "effect": "allow"}],
            "timeoutMs": 60000, "attempt": 1, "fence": 3, "policySnapshotId": id(4),
            "workspacePath": "/w", "credentialMode": "api-key",
            "agentDefinition": {
                "version": 1, "frameworkId": "claude-code", "model": "m", "systemPrompt": "s",
                "maxTurns": 2, "outputSchema": {"type": "object"},
                "subagents": [{"name": "r", "description": "d", "prompt": "p", "tools": ["fs.read"]}],
                "frameworkOptions": {"k": true}
            }
        })
    }

    fn health() -> Value {
        json!({
            "frameworkId": "claude-code", "implementation": "claude_code", "status": "degraded",
            "runtimeVersion": "2.1.346", "protocol": "claude-stream-json",
            "credentialModes": ["api-key"],
            "capabilities": ["subagents", "structured_output", "in_band_approval", "token_usage"],
            "detail": "d", "checkedAt": "2026-12-24T08:30:00.000000Z",
            "repoConfigPaths": [".claude/"],
            "readOnlyHomeFiles": [".agent/settings.json"]
        })
    }

    /// Reads and writes the same JSON, and refuses a field it does not know.
    fn same<T: DeserializeOwned + Serialize>(v: &Value) {
        let parsed: T = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(&serde_json::to_value(&parsed).unwrap(), v);
        let mut more = v.clone();
        more["unknown"] = json!(1);
        assert!(serde_json::from_value::<T>(more).is_err(), "{v}");
    }

    #[test]
    fn every_type_keeps_its_json_and_refuses_an_unknown_field() {
        let i = input();
        same::<AgentExecutionInput>(&i);
        same::<AgentDefinitionSpec>(&i["agentDefinition"]);
        same::<SubagentSpec>(&i["agentDefinition"]["subagents"][0]);
        same::<ToolDefinition>(&tool());
        same::<Permission>(&i["permissions"][0]);
        same::<AgentError>(&json!({"code": "agent.no_result", "message": "m", "retryable": true}));
        same::<AdapterHealth>(&health());
    }

    #[test]
    fn what_the_wire_leaves_out_or_writes_as_text_or_float_is_read() {
        let mut v = input();
        for field in ["prompt", "context", "tools", "permissions", "workspacePath"] {
            v.as_object_mut().unwrap().remove(field);
        }
        v["timeoutMs"] = json!("60000");
        v["attempt"] = json!("1");
        v["fence"] = json!("18446744073709551615");
        let parsed: AgentExecutionInput = serde_json::from_value(v).unwrap();
        assert_eq!((parsed.timeout_ms, parsed.attempt), (60_000, 1));
        assert_eq!(parsed.fence, u64::MAX);
        assert!(parsed.tools.is_empty() && parsed.prompt.is_empty());

        let mut t = tool();
        t["timeoutMs"] = json!(5000.0);
        let parsed: ToolDefinition = serde_json::from_value(t).unwrap();
        assert_eq!(parsed.timeout_ms, Some(5000));
    }

    #[test]
    fn a_number_that_is_not_one_and_a_missing_required_field_are_refused() {
        for bad in [
            json!(-1),
            json!(1.5),
            json!(1e300),
            // 2^53: the first float that no longer holds every integer.
            json!(9007199254740992.0),
            json!("x"),
            json!(null),
        ] {
            for field in ["timeoutMs", "attempt", "fence"] {
                let mut v = input();
                v[field] = bad.clone();
                let parsed = serde_json::from_value::<AgentExecutionInput>(v);
                assert!(parsed.is_err(), "{field} {bad}");
            }
        }
        let mut v = input();
        v["attempt"] = json!(u64::from(u32::MAX) + 1);
        assert!(serde_json::from_value::<AgentExecutionInput>(v).is_err());
        for field in [
            "executionId",
            "taskId",
            "agentDefinitionId",
            "timeoutMs",
            "attempt",
            "fence",
            "policySnapshotId",
            "credentialMode",
            "agentDefinition",
        ] {
            let mut v = input();
            v.as_object_mut().unwrap().remove(field);
            let parsed = serde_json::from_value::<AgentExecutionInput>(v);
            assert!(parsed.is_err(), "{field}");
        }
    }
}

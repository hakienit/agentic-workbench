//! The stored `default_policy` of a tier or an agent, as a `PolicyLayer` (docs/specs/WB-011-tasks.md
//! 2.3). The strict parser is `DefaultPolicy` of `api/dto.rs` (unknown keys refused): this module
//! converts, it does not parse a second time. `PolicyLayer` has no `Deserialize` (C4 does not change).
//!
//! Two uses: `freeze` reads the stored text of the four sources of a run, and the routes that create
//! an agent (11A-T1) check the policy of the request before they store it. A policy that does not
//! parse is an error, never an empty layer.

use std::fmt;

use wb_domain::policy::{NetworkAllow, PolicyLayer};

use crate::api::dto::DefaultPolicy;

/// Where the policy comes from. An agent has one source for its tools, the field `tools`, so a
/// policy of an agent that lists `tools.allow` is refused (docs/specs/WB-011-tasks.md 2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Tier,
    Agent,
}

/// The policy does not parse, or a value breaks a rule of docs/p0/08 section 3. Names a field,
/// never a value: serde messages quote the input, so they are not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyParseError {
    /// `defaultPolicy` when the shape is wrong, else the field of the snapshot that is invalid.
    pub field: &'static str,
}

impl fmt::Display for PolicyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "policy is invalid at {}", self.field)
    }
}

impl std::error::Error for PolicyParseError {}

/// Strict parse of the stored JSON text, the conversion, and the check of the values.
pub fn parse(text: &str, source: Source) -> Result<PolicyLayer, PolicyParseError> {
    // serde reads a JSON array as a struct, field by field: `[]` would be an empty policy and
    // `{"network":[null,true,true,true]}` would set three flags. Every level is an object.
    if !is_object_shaped(text) {
        return Err(SHAPE);
    }
    let policy: DefaultPolicy = serde_json::from_str(text).map_err(|_| SHAPE)?;
    layer_of(&policy, source)
}

/// The same for a policy that is already typed (the body of a request).
pub fn layer_of(policy: &DefaultPolicy, source: Source) -> Result<PolicyLayer, PolicyParseError> {
    if source == Source::Agent && policy.tools.as_ref().is_some_and(|t| t.allow.is_some()) {
        return Err(PolicyParseError {
            field: "tools.allow",
        });
    }
    let layer = convert(policy);
    super::freeze::check_values(&layer)?;
    Ok(layer)
}

/// The sections of a policy and the elements of `network.allow` are JSON objects (or `null`, which
/// reads as unset). Duplicate keys are caught by the typed parse that follows.
fn is_object_shaped(text: &str) -> bool {
    use serde_json::Value;
    let Ok(Value::Object(top)) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let section_ok = |v: &Value| v.is_object() || v.is_null();
    top.values().all(section_ok)
        && top
            .get("network")
            .and_then(|n| n.get("allow"))
            .and_then(Value::as_array)
            .is_none_or(|hosts| hosts.iter().all(Value::is_object))
}

/// The name that the caller sent for a field that `PolicyError::Invalid` names. `wb-domain` writes
/// the limits in snake case (`limits.memory_mb`); every other field is already the API name.
pub(super) fn api_name(field: &'static str) -> &'static str {
    match field {
        "limits.wall_clock_seconds" => "limits.wallClockSeconds",
        "limits.tool_call_timeout_seconds" => "limits.toolCallTimeoutSeconds",
        "limits.memory_mb" => "limits.memoryMb",
        "limits.max_processes" => "limits.maxProcesses",
        "limits.cpu_cores" => "limits.cpuCores",
        "limits.max_file_bytes" => "limits.maxFileBytes",
        "limits.max_event_bytes" => "limits.maxEventBytes",
        "limits.max_events" => "limits.maxEvents",
        "limits.max_artifact_bytes" => "limits.maxArtifactBytes",
        "limits.max_policy_denials" => "limits.maxPolicyDenials",
        other => other,
    }
}

const SHAPE: PolicyParseError = PolicyParseError {
    field: "defaultPolicy",
};

fn convert(p: &DefaultPolicy) -> PolicyLayer {
    let mut layer = PolicyLayer::default();
    if let Some(fs) = &p.filesystem {
        layer.read_only.clone_from(&fs.read_only);
        layer.deny_paths.clone_from(&fs.deny);
        layer.repo_agent_config = fs.repo_agent_config;
    }
    if let Some(net) = &p.network {
        layer.network_allow = net.allow.as_ref().map(|hosts| {
            hosts
                .iter()
                .map(|h| NetworkAllow {
                    host: h.host.clone(),
                    ports: h.ports.clone(),
                })
                .collect()
        });
        layer.allow_ip_literals = net.allow_ip_literals;
        layer.allow_private_ranges = net.allow_private_ranges;
        layer.allow_plain_http = net.allow_plain_http;
    }
    if let Some(shell) = &p.shell {
        layer.shell_mode = shell.mode;
        layer.shell_allow.clone_from(&shell.allow);
        layer.approval_timeout_seconds = shell.approval_timeout_seconds;
    }
    if let Some(tools) = &p.tools {
        layer.tools_allow.clone_from(&tools.allow);
        layer.tools_deny.clone_from(&tools.deny);
        layer.mcp_servers.clone_from(&tools.mcp_servers);
    }
    if let Some(sub) = &p.subagents {
        layer.subagents_allowed = sub.allowed;
        layer.subagents_max_depth = sub.max_depth;
    }
    if let Some(l) = &p.limits {
        layer.limits.wall_clock_seconds = l.wall_clock_seconds;
        layer.limits.tool_call_timeout_seconds = l.tool_call_timeout_seconds;
        layer.limits.memory_mb = l.memory_mb;
        layer.limits.max_processes = l.max_processes;
        layer.limits.cpu_cores = l.cpu_cores;
        layer.limits.max_file_bytes = l.max_file_bytes;
        layer.limits.max_event_bytes = l.max_event_bytes;
        layer.limits.max_events = l.max_events;
        layer.limits.max_artifact_bytes = l.max_artifact_bytes;
        layer.limits.max_policy_denials = l.max_policy_denials;
    }
    layer
}

#[cfg(test)]
mod tests {
    use super::*;
    use wb_domain::policy::{RepoAgentConfig, ShellMode};

    #[test]
    fn an_empty_policy_sets_nothing() {
        assert_eq!(parse("{}", Source::Tier).unwrap(), PolicyLayer::default());
        assert_eq!(
            parse(r#"{"filesystem":{},"limits":{}}"#, Source::Agent).unwrap(),
            PolicyLayer::default()
        );
    }

    #[test]
    fn every_key_reaches_the_layer() {
        let text = r#"{
            "filesystem": {"readOnly": ["/a"], "deny": ["/b"], "repoAgentConfig": "allow"},
            "network": {"allow": [{"host": "h.example", "ports": [443, 80]}],
                        "allowIpLiterals": true, "allowPrivateRanges": false, "allowPlainHttp": true},
            "shell": {"mode": "approval", "allow": [["git", "status"]], "approvalTimeoutSeconds": 60},
            "tools": {"allow": ["fs.read"], "deny": ["fs.write"], "mcpServers": ["docs"]},
            "subagents": {"allowed": false, "maxDepth": 2},
            "limits": {"wallClockSeconds": 1, "toolCallTimeoutSeconds": 2, "memoryMb": 3,
                       "maxProcesses": 4, "cpuCores": 5, "maxFileBytes": 6, "maxEventBytes": 7,
                       "maxEvents": 8, "maxArtifactBytes": 9, "maxPolicyDenials": 10}
        }"#;
        let l = parse(text, Source::Tier).unwrap();
        assert_eq!(l.read_only, Some(vec!["/a".to_owned()]));
        assert_eq!(l.deny_paths, Some(vec!["/b".to_owned()]));
        assert_eq!(l.repo_agent_config, Some(RepoAgentConfig::Allow));
        assert_eq!(
            l.network_allow,
            Some(vec![NetworkAllow {
                host: "h.example".to_owned(),
                ports: vec![443, 80]
            }])
        );
        assert_eq!(l.allow_ip_literals, Some(true));
        assert_eq!(l.allow_private_ranges, Some(false));
        assert_eq!(l.allow_plain_http, Some(true));
        assert_eq!(l.shell_mode, Some(ShellMode::Approval));
        assert_eq!(
            l.shell_allow,
            Some(vec![vec!["git".into(), "status".into()]])
        );
        assert_eq!(l.approval_timeout_seconds, Some(60));
        assert_eq!(l.tools_allow, Some(vec!["fs.read".to_owned()]));
        assert_eq!(l.tools_deny, Some(vec!["fs.write".to_owned()]));
        assert_eq!(l.mcp_servers, Some(vec!["docs".to_owned()]));
        assert_eq!(l.subagents_allowed, Some(false));
        assert_eq!(l.subagents_max_depth, Some(2));
        let n = &l.limits;
        let got = [
            n.wall_clock_seconds,
            n.tool_call_timeout_seconds,
            n.memory_mb,
            n.max_processes,
            n.cpu_cores,
            n.max_file_bytes,
            n.max_event_bytes,
            n.max_events,
            n.max_artifact_bytes,
            n.max_policy_denials,
        ];
        assert_eq!(got, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10].map(Some));
    }

    #[test]
    fn a_policy_that_does_not_parse_is_an_error() {
        for text in [
            "",
            "null",
            "[]",
            r#"{"unknown":1}"#,
            r#"{"filesystem":{"unknown":1}}"#,
            r#"{"shell":{"mode":"open"}}"#,
            r#"{"limits":{"memoryMb":"1"}}"#,
            r#"{"limits":{"memoryMb":-1}}"#,
            r#"{"network":{"allow":[{"host":"h.example"}]}}"#,
            r#"{"limits":{"memoryMb":1,"memoryMb":2}}"#,
            r#"[{"readOnly":["/a"]}]"#,
            r#"{"network":[null,true,true,true]}"#,
            r#"{"filesystem":[["/a"],[],"ignore"]}"#,
            r#"{"network":{"allow":[["h.example",[443]]]}}"#,
        ] {
            for source in [Source::Tier, Source::Agent] {
                let e = parse(text, source).unwrap_err();
                assert_eq!(e.field, "defaultPolicy", "{text}");
            }
        }
    }

    #[test]
    fn tools_allow_is_refused_in_an_agent_only() {
        let text = r#"{"tools":{"allow":["fs.read"]}}"#;
        assert!(parse(text, Source::Tier).is_ok());
        assert_eq!(parse(text, Source::Agent).unwrap_err().field, "tools.allow");
        assert!(parse(r#"{"tools":{"deny":["fs.read"]}}"#, Source::Agent).is_ok());
    }

    #[test]
    fn a_value_that_breaks_a_rule_of_the_snapshot_is_refused_with_its_field() {
        for (text, field) in [
            (
                r#"{"filesystem":{"readOnly":["relative"]}}"#,
                "filesystem.readOnly",
            ),
            (r#"{"filesystem":{"deny":["/a/../b"]}}"#, "filesystem.deny"),
            (
                r#"{"network":{"allow":[{"host":"Bad Host","ports":[443]}]}}"#,
                "network.allow",
            ),
            (
                r#"{"network":{"allow":[{"host":"h.example","ports":[]}]}}"#,
                "network.allow",
            ),
            (r#"{"shell":{"allow":[[]]}}"#, "shell.allow"),
            (r#"{"tools":{"deny":["Not A Tool"]}}"#, "tools.deny"),
            (r#"{"tools":{"mcpServers":["UPPER"]}}"#, "tools.mcpServers"),
            (
                r#"{"limits":{"memoryMb":9007199254740992}}"#,
                "limits.memoryMb",
            ),
            (
                r#"{"shell":{"approvalTimeoutSeconds":9007199254740992}}"#,
                "shell.approvalTimeoutSeconds",
            ),
        ] {
            assert_eq!(
                parse(text, Source::Tier).unwrap_err().field,
                field,
                "{text}"
            );
        }
        // `repoAgentConfig = allow` is a legal request here: freeze refuses it while only
        // `container` exists.
        assert!(
            parse(
                r#"{"filesystem":{"repoAgentConfig":"allow"}}"#,
                Source::Tier
            )
            .is_ok()
        );
    }

    #[test]
    fn every_limit_is_named_as_the_caller_sent_it() {
        for name in [
            "wallClockSeconds",
            "toolCallTimeoutSeconds",
            "memoryMb",
            "maxProcesses",
            "cpuCores",
            "maxFileBytes",
            "maxEventBytes",
            "maxEvents",
            "maxArtifactBytes",
            "maxPolicyDenials",
        ] {
            let text = format!(r#"{{"limits":{{"{name}":9007199254740992}}}}"#);
            let e = parse(&text, Source::Tier).unwrap_err();
            assert_eq!(e.field, format!("limits.{name}"));
        }
    }

    #[test]
    fn the_error_holds_no_value_of_the_input() {
        let e = parse(
            r#"{"filesystem":{"readOnly":["secret-zz9"]}}"#,
            Source::Tier,
        )
        .unwrap_err();
        assert!(!format!("{e} {e:?}").contains("zz9"));
        let e = parse(r#"{"limits":{"memoryMb":"secret-zz9"}}"#, Source::Tier).unwrap_err();
        assert!(!format!("{e} {e:?}").contains("zz9"));
    }
}

//! `project`: the `tools` and `permissions` of `AgentExecutionInput` as a pure function of the
//! snapshot, by the table of docs/p0/08 section 3 (docs/specs/WB-011-tasks.md 2.5). The worker checks
//! that its input is not wider than this. The projection is no boundary: the sandbox and the proxy
//! always read the snapshot.
//!
//! The acceptance harness keeps its own copy of this table (`wb-acceptance/tests/support/feed.rs`),
//! written apart on purpose. The order of the rules is the one of that copy.

use std::path::Path;

use wb_domain::adapter::{
    Access, ApprovalMode, Effect, Permission, ResourceKind, ToolDefinition, ToolKind,
};
use wb_domain::policy::{PolicySnapshot, ShellMode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Projection {
    pub tools: Vec<ToolDefinition>,
    pub permissions: Vec<Permission>,
    /// Each argv of `shell.allow` that has a space inside a word, when `shell.mode` is not `deny`.
    /// `["echo", "a b"]` joined with one space is `echo a b`, which is another command, so it is
    /// not projected; the run record names it (criterion 11A-12).
    pub left_out: Vec<Vec<String>>,
}

pub fn project(snapshot: &PolicySnapshot) -> Projection {
    let mut tools = Vec::new();
    let mut permissions = Vec::new();
    let mut rule = |resource, target: &str, access, effect| {
        permissions.push(Permission {
            resource,
            target: target.to_owned(),
            access,
            effect,
        });
    };

    for name in &snapshot.tools.allow {
        // Dropped here: `freeze` refuses a run whose agent asks for one of these, so the agent
        // never loses a tool without a word.
        if snapshot.tools.deny.contains(name)
            || (name == "agent.delegate" && !snapshot.subagents.allowed)
            || (name == "shell.exec" && snapshot.shell.mode == ShellMode::Deny)
        {
            continue;
        }
        let approval = if name == "shell.exec" && snapshot.shell.mode == ShellMode::Approval {
            ApprovalMode::Required
        } else {
            ApprovalMode::Never
        };
        tools.push(ToolDefinition {
            name: name.clone(),
            kind: ToolKind::FrameworkBuiltin,
            framework_names: Vec::new(),
            description: None,
            input_schema: None,
            timeout_ms: None,
            approval,
        });
        rule(ResourceKind::Tool, name, Access::Use, Effect::Allow);
    }

    let mut left_out = Vec::new();
    if snapshot.shell.mode != ShellMode::Deny {
        for argv in &snapshot.shell.allow {
            if argv.iter().any(|word| word.contains(' ')) {
                left_out.push(argv.clone());
            } else {
                rule(
                    ResourceKind::Shell,
                    &argv.join(" "),
                    Access::Execute,
                    Effect::Allow,
                );
            }
        }
    }

    for entry in &snapshot.network.allow {
        for port in &entry.ports {
            rule(
                ResourceKind::Network,
                &format!("{}:{port}", entry.host),
                Access::Connect,
                Effect::Allow,
            );
        }
    }

    for access in [Access::Read, Access::Write] {
        rule(ResourceKind::Filesystem, "**", access, Effect::Allow);
        for path in &snapshot.filesystem.deny {
            rule(ResourceKind::Filesystem, path, access, Effect::Deny);
        }
    }
    for path in &snapshot.filesystem.read_only {
        // Equal to a denied path or below it, by path components, not by text.
        let denied = |d: &String| Path::new(path).starts_with(d);
        if !snapshot.filesystem.deny.iter().any(denied) {
            rule(ResourceKind::Filesystem, path, Access::Read, Effect::Allow);
        }
    }

    Projection {
        tools,
        permissions,
        left_out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wb_domain::ids::{
        AgentDefinitionId, AgentExecutionId, ExecutionPolicySnapshotId, OrganizationId, ProjectId,
        SecretRefId, UserId, WorkflowTaskId, WorkspaceId,
    };
    use wb_domain::policy::{NetworkAllow, Provider, Timestamp};
    use wb_workflow::freeze::{AgentInput, FreezeInput, TaskInput};

    use super::super::freeze::freeze;

    fn id(n: u128) -> uuid::Uuid {
        uuid::Uuid::from_u128(n)
    }

    /// A frozen snapshot of an agent with `tools`, the policy `agent` and an organization that
    /// opens `org`.
    fn snapshot(tools: &[&str], org: &str, agent: &str) -> PolicySnapshot {
        let input = FreezeInput {
            snapshot_id: ExecutionPolicySnapshotId::from_uuid(id(1)),
            execution_id: AgentExecutionId::from_uuid(id(2)),
            now: Timestamp::parse("2026-12-26T10:00:00.000000Z").unwrap(),
            submitter: UserId::from_uuid(id(3)),
            organization_id: OrganizationId::from_uuid(id(4)),
            workspace_id: WorkspaceId::from_uuid(id(5)),
            project_id: ProjectId::from_uuid(id(6)),
            task_id: WorkflowTaskId::from_uuid(id(7)),
            organization_policy: Some(org.to_owned()),
            workspace_policy: None,
            project_policy: None,
            agent: AgentInput {
                id: AgentDefinitionId::from_uuid(id(8)),
                version: 1,
                tools: tools.iter().map(|t| (*t).to_owned()).collect(),
                policy: Some(agent.to_owned()),
                adapter_impl: Some(wb_domain::entity::AdapterImpl::ClaudeCode),
                framework_enabled: true,
            },
            task: TaskInput {
                timeout_ms: Some(3_600_000),
                approval_timeout_ms: Some(900_000),
            },
            provider_keys: vec![(Provider::Anthropic, SecretRefId::from_uuid(id(9)))],
            api_key_relay_verified: true,
        };
        let s = freeze(&input).unwrap_or_else(|e| panic!("{e}"));
        assert!(s.hash_matches());
        s
    }

    fn perm(resource: ResourceKind, target: &str, access: Access, effect: Effect) -> Permission {
        Permission {
            resource,
            target: target.to_owned(),
            access,
            effect,
        }
    }

    fn names(p: &Projection) -> Vec<&str> {
        p.tools.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn the_baseline_projects_the_workspace_the_provider_host_and_the_tools() {
        let s = snapshot(&["fs.read", "fs.write"], "{}", "{}");
        let p = project(&s);
        assert_eq!(names(&p), ["fs.read", "fs.write"]);
        assert!(p.tools.iter().all(|t| t.kind == ToolKind::FrameworkBuiltin
            && t.approval == ApprovalMode::Never
            && t.framework_names.is_empty()
            && t.description.is_none()
            && t.input_schema.is_none()
            && t.timeout_ms.is_none()));
        assert_eq!(
            p.permissions,
            vec![
                perm(ResourceKind::Tool, "fs.read", Access::Use, Effect::Allow),
                perm(ResourceKind::Tool, "fs.write", Access::Use, Effect::Allow),
                perm(
                    ResourceKind::Network,
                    "api.anthropic.com:443",
                    Access::Connect,
                    Effect::Allow
                ),
                perm(ResourceKind::Filesystem, "**", Access::Read, Effect::Allow),
                perm(ResourceKind::Filesystem, "**", Access::Write, Effect::Allow),
            ]
        );
        assert!(p.left_out.is_empty());
    }

    #[test]
    fn a_tool_in_deny_is_not_projected() {
        let mut s = snapshot(&["fs.read", "fs.write"], "{}", "{}");
        s.tools.deny.push("fs.write".to_owned());
        let p = project(&s);
        assert_eq!(names(&p), ["fs.read"]);
        assert!(!p.permissions.iter().any(|r| r.target == "fs.write"));
    }

    #[test]
    fn agent_delegate_is_dropped_when_subagents_are_not_allowed() {
        let mut s = snapshot(&["fs.read", "agent.delegate"], "{}", "{}");
        assert_eq!(names(&project(&s)), ["agent.delegate", "fs.read"]);
        s.subagents.allowed = false;
        assert_eq!(names(&project(&s)), ["fs.read"]);
    }

    #[test]
    fn shell_exec_is_dropped_in_deny_and_needs_approval_in_approval() {
        let open = r#"{"shell":{"mode":"approval"}}"#;
        let mut s = snapshot(&["shell.exec"], open, open);
        let p = project(&s);
        assert_eq!(p.tools[0].approval, ApprovalMode::Required);
        s.shell.mode = ShellMode::Allowlist;
        assert_eq!(project(&s).tools[0].approval, ApprovalMode::Never);
        s.shell.mode = ShellMode::Deny;
        let p = project(&s);
        assert!(p.tools.is_empty());
        assert!(!p.permissions.iter().any(|r| r.target == "shell.exec"));
    }

    #[test]
    fn approval_is_required_for_shell_exec_only() {
        let open = r#"{"shell":{"mode":"approval"}}"#;
        let s = snapshot(&["shell.exec", "fs.read"], open, open);
        let p = project(&s);
        let approval = |n: &str| p.tools.iter().find(|t| t.name == n).unwrap().approval;
        assert_eq!(approval("shell.exec"), ApprovalMode::Required);
        assert_eq!(approval("fs.read"), ApprovalMode::Never);
    }

    #[test]
    fn shell_argv_are_whole_commands_and_an_argv_with_a_space_is_left_out() {
        let policy =
            r#"{"shell":{"mode":"allowlist","allow":[["git","status"],["echo","a b"],["ls"]]}}"#;
        let s = snapshot(&["fs.read"], policy, policy);
        let p = project(&s);
        let shell: Vec<_> = p
            .permissions
            .iter()
            .filter(|r| r.resource == ResourceKind::Shell)
            .collect();
        let targets: Vec<&str> = shell.iter().map(|r| r.target.as_str()).collect();
        assert_eq!(targets.len(), 2);
        assert!(targets.contains(&"git status") && targets.contains(&"ls"));
        assert!(
            shell
                .iter()
                .all(|r| r.access == Access::Execute && r.effect == Effect::Allow)
        );
        assert_eq!(p.left_out, vec![vec!["echo".to_owned(), "a b".to_owned()]]);
    }

    #[test]
    fn a_shell_policy_in_deny_mode_projects_nothing_and_leaves_nothing_out() {
        let policy = r#"{"shell":{"mode":"allowlist","allow":[["git","status"],["echo","a b"]]}}"#;
        let mut s = snapshot(&["fs.read"], policy, policy);
        s.shell.mode = ShellMode::Deny;
        let p = project(&s);
        assert!(
            !p.permissions
                .iter()
                .any(|r| r.resource == ResourceKind::Shell)
        );
        assert!(p.left_out.is_empty());
    }

    #[test]
    fn shell_in_approval_mode_projects_the_list_too() {
        let policy = r#"{"shell":{"mode":"approval","allow":[["git","status"],["a b"]]}}"#;
        let s = snapshot(&["fs.read"], policy, policy);
        let p = project(&s);
        assert!(p.permissions.iter().any(|r| r.target == "git status"));
        assert_eq!(p.left_out, vec![vec!["a b".to_owned()]]);
    }

    #[test]
    fn network_is_one_rule_per_host_and_port_with_the_host_copied() {
        let mut s = snapshot(&["fs.read"], "{}", "{}");
        s.network.allow = vec![
            NetworkAllow {
                host: "*.example.com".to_owned(),
                ports: vec![443, 8443],
            },
            NetworkAllow {
                host: "api.example.org".to_owned(),
                ports: vec![443],
            },
        ];
        let p = project(&s);
        let net: Vec<&str> = p
            .permissions
            .iter()
            .filter(|r| r.resource == ResourceKind::Network)
            .map(|r| r.target.as_str())
            .collect();
        assert_eq!(
            net,
            [
                "*.example.com:443",
                "*.example.com:8443",
                "api.example.org:443"
            ]
        );
        // A host never appears without a port.
        assert!(net.iter().all(|t| t.rsplit_once(':').is_some()));
        s.network.allow.clear();
        assert!(
            !project(&s)
                .permissions
                .iter()
                .any(|r| r.resource == ResourceKind::Network)
        );
    }

    #[test]
    fn the_workspace_is_read_and_write_everywhere_inside() {
        let s = snapshot(&[], "{}", "{}");
        let p = project(&s);
        let ws: Vec<_> = p
            .permissions
            .iter()
            .filter(|r| r.resource == ResourceKind::Filesystem)
            .collect();
        assert_eq!(ws.len(), 2);
        assert!(
            ws.iter()
                .all(|r| r.target == "**" && r.effect == Effect::Allow)
        );
        assert_eq!(ws[0].access, Access::Read);
        assert_eq!(ws[1].access, Access::Write);
    }

    #[test]
    fn read_only_paths_are_read_rules_and_a_denied_one_is_dropped_by_components() {
        let policy = r#"{"filesystem":{"readOnly":["/opt/data","/opt/data/sub","/opt/keep","/opt/denied","/opt/denied/under","/opt/deniedother"],"deny":["/opt/denied"]}}"#;
        let s = snapshot(&["fs.read"], policy, policy);
        let p = project(&s);
        let read: Vec<&str> = p
            .permissions
            .iter()
            .filter(|r| {
                r.resource == ResourceKind::Filesystem
                    && r.access == Access::Read
                    && r.effect == Effect::Allow
                    && r.target != "**"
            })
            .map(|r| r.target.as_str())
            .collect();
        // `/opt/deniedother` is not under `/opt/denied`: a prefix of the text is not a parent.
        assert_eq!(
            read,
            [
                "/opt/data",
                "/opt/data/sub",
                "/opt/deniedother",
                "/opt/keep"
            ]
        );
    }

    #[test]
    fn deny_paths_deny_read_and_write_even_when_they_look_unrelated() {
        let policy = r#"{"filesystem":{"deny":["/home/u/.ssh"]}}"#;
        let s = snapshot(&["fs.read"], policy, policy);
        let p = project(&s);
        for access in [Access::Read, Access::Write] {
            assert!(p.permissions.contains(&perm(
                ResourceKind::Filesystem,
                "/home/u/.ssh",
                access,
                Effect::Deny
            )));
        }
    }

    #[test]
    fn secrets_project_to_nothing() {
        let s = snapshot(&["fs.read"], "{}", "{}");
        assert!(
            !project(&s)
                .permissions
                .iter()
                .any(|r| r.resource == ResourceKind::Secret)
        );
    }

    #[test]
    fn the_flags_and_limits_are_not_in_the_projection() {
        let policy = r#"{"network":{"allowPrivateRanges":true,"allowIpLiterals":true,"allowPlainHttp":true},"limits":{"memoryMb":1024}}"#;
        let a = project(&snapshot(&["fs.read"], policy, policy));
        let b = project(&snapshot(&["fs.read"], "{}", "{}"));
        assert_eq!(a, b);
    }

    #[test]
    fn the_projection_is_a_function_of_the_snapshot_alone() {
        let s = snapshot(&["fs.read", "fs.write"], "{}", "{}");
        assert_eq!(project(&s), project(&s.clone()));
        // The hash of the snapshot is not an input: a changed hash gives the same projection.
        let mut t = s.clone();
        t.hash = format!("sha256:{}", "1".repeat(64));
        assert_eq!(project(&s), project(&t));
    }

    #[test]
    fn the_hash_of_the_snapshot_matches_the_content_that_is_projected() {
        let s = snapshot(&["fs.read"], "{}", "{}");
        assert!(s.hash_matches());
        let mut wider = s.clone();
        wider.network.allow_private_ranges = true;
        assert!(
            !wider.hash_matches(),
            "an edited snapshot no longer matches its hash"
        );
    }
}

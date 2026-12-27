//! `freeze`: the policy snapshot of one execution (docs/specs/WB-011-tasks.md 2.4; ADR-0035).
//! Pure: no IO, no clock, no random value. Ids and the time are fields of `FreezeInput`.
//!
//! `merge` alone is not safe: for `merge` a tier that sets nothing sets no limit, so with no
//! organization policy a project that sets one field open would open it for an agent that asked for
//! nothing. The order below closes that:
//!
//! 1. Fill the organization tier with the baseline of docs/p0/08 section 3, for the fields that the
//!    baseline closes. Compared and merged only after that.
//! 2. Compare each value that the request (agent and task) sets with the organization, the
//!    workspace and the project. A wider request fails; it is never narrowed silently.
//! 3. Fill the request with the baseline wherever it sets nothing. A ceiling permits, it grants
//!    nothing.
//! 4. `merge`.
//! 5. Check the finished snapshot against every tier on its own, without `merge`.
//!
//! Between 4 and 5: no tool of the agent may be dropped by the projection without a word, and
//! `repoAgentConfig = allow` needs `process`, which this wave never chooses.
//!
//! Which failure wins when several apply: the framework (`validation.definition`), a policy that does
//! not parse, a request wider than a ceiling, a dropped tool, `repoAgentConfig`, the finished snapshot
//! (all `validation.policy_ceiling`), then the credential (`validation.credential_mode`: the relay
//! switch first, then the key), then the content rules of the snapshot (`policy_ceiling`).
//! Failure texts name a field and a tier, never a value.

use std::collections::BTreeSet;

use uuid::Uuid;
use wb_domain::entity::AdapterImpl;
use wb_domain::error::ErrorCode;
use wb_domain::ids::{ExecutionPolicySnapshotId, SecretRefId, UserId};
use wb_domain::policy::{
    Credential, Filesystem, Limits, LimitsLayer, Network, NetworkAllow, NoSecrets, PolicyError,
    PolicyLayer, PolicyRules, PolicyScope, PolicySnapshot, PolicySource, Provider, RepoAgentConfig,
    SCHEMA_VERSION, Shell, ShellMode, Subagents, Timestamp, Tools, WorkspaceAccess, merge,
};
use wb_domain::values::{CredentialMode, IsolationProfile};
use wb_workflow::freeze::{FreezeInput, ValidationFailure};

use super::layer::{self, PolicyParseError, Source};

/// `sources[].version` of a tier and of the task: they have no version column (docs/p0/07
/// section 3.1), so the number is 1. Only an agent has a version.
const UNVERSIONED: u32 = 1;
/// `subagents.maxDepth` has no ceiling to choose: docs/p0/08 section 3 fixes it at 1 and docs/p0/03
/// section 7 allows one level, so no source may ask for more.
const MAX_SUBAGENT_DEPTH: u32 = 1;
const ZERO_HASH: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

/// The model provider of an adapter and its host (docs/p0/08 section 3: `network.allow` is "only the
/// host of the model provider"). `acp` serves more than one provider and the adapter alone does not
/// say which, so it has none: the run fails closed (reported to the EM).
fn provider_of(adapter: AdapterImpl) -> Option<(Provider, &'static str)> {
    match adapter {
        AdapterImpl::ClaudeCode => Some((Provider::Anthropic, "api.anthropic.com")),
        AdapterImpl::Acp => None,
    }
}

/// The baseline of docs/p0/08 section 3, every field set.
fn baseline(host: &str) -> PolicyLayer {
    PolicyLayer {
        read_only: Some(Vec::new()),
        deny_paths: Some(Vec::new()),
        repo_agent_config: Some(RepoAgentConfig::Ignore),
        network_allow: Some(vec![NetworkAllow {
            host: host.to_owned(),
            ports: vec![443],
        }]),
        allow_ip_literals: Some(false),
        allow_private_ranges: Some(false),
        allow_plain_http: Some(false),
        shell_mode: Some(ShellMode::Deny),
        shell_allow: Some(Vec::new()),
        approval_timeout_seconds: Some(900),
        tools_allow: Some(Vec::new()),
        tools_deny: Some(Vec::new()),
        mcp_servers: Some(Vec::new()),
        subagents_allowed: Some(true),
        subagents_max_depth: Some(1),
        limits: LimitsLayer {
            wall_clock_seconds: Some(3600),
            tool_call_timeout_seconds: Some(300),
            memory_mb: Some(4096),
            max_processes: Some(256),
            cpu_cores: Some(2),
            max_file_bytes: Some(1_073_741_824),
            max_event_bytes: Some(52_428_800),
            max_events: Some(100_000),
            max_artifact_bytes: Some(1_073_741_824),
            max_policy_denials: Some(20),
        },
    }
}

/// Installation maximum (12B-23): memoryMb and wallClockSeconds only. The other fields
/// have no installation maximum: a tier that sets them wider than a default is not fault.
/// These two fields are checked in both step 2 (request) and step 5 (finished snapshot);
/// the generic "wider than a default" loop leaves them out; the "a ceiling grants nothing"
/// test includes them, and they have explicit tests too (12B-23).
/// ponytail: applies to every request, personal nodes included (S-2 of WB-012-tasks-2.md); an
/// exemption for personal nodes loosens a control and is a decision of the PM.
pub(super) fn installation_maximum() -> LimitsLayer {
    let base = baseline("api.anthropic.com");
    LimitsLayer {
        memory_mb: base.limits.memory_mb,
        wall_clock_seconds: base.limits.wall_clock_seconds,
        ..LimitsLayer::default()
    }
}

/// What an unset organization tier closes: the fields of docs/p0/08 section 3 that the baseline
/// sets as a limit. `tools.allow`, `shell.allow`, `mcpServers` and the numbers stay unset: the
/// baseline sets no limit there (P-1 (b)).
fn organization_baseline(base: &PolicyLayer) -> PolicyLayer {
    PolicyLayer {
        read_only: base.read_only.clone(),
        repo_agent_config: base.repo_agent_config,
        network_allow: base.network_allow.clone(),
        allow_ip_literals: base.allow_ip_literals,
        allow_private_ranges: base.allow_private_ranges,
        allow_plain_http: base.allow_plain_http,
        shell_mode: base.shell_mode,
        ..PolicyLayer::default()
    }
}

/// `layer` where it sets a field, else `base`.
fn fill(layer: PolicyLayer, base: &PolicyLayer) -> PolicyLayer {
    PolicyLayer {
        read_only: layer.read_only.or_else(|| base.read_only.clone()),
        deny_paths: layer.deny_paths.or_else(|| base.deny_paths.clone()),
        repo_agent_config: layer.repo_agent_config.or(base.repo_agent_config),
        network_allow: layer.network_allow.or_else(|| base.network_allow.clone()),
        allow_ip_literals: layer.allow_ip_literals.or(base.allow_ip_literals),
        allow_private_ranges: layer.allow_private_ranges.or(base.allow_private_ranges),
        allow_plain_http: layer.allow_plain_http.or(base.allow_plain_http),
        shell_mode: layer.shell_mode.or(base.shell_mode),
        shell_allow: layer.shell_allow.or_else(|| base.shell_allow.clone()),
        approval_timeout_seconds: layer
            .approval_timeout_seconds
            .or(base.approval_timeout_seconds),
        tools_allow: layer.tools_allow.or_else(|| base.tools_allow.clone()),
        tools_deny: layer.tools_deny.or_else(|| base.tools_deny.clone()),
        mcp_servers: layer.mcp_servers.or_else(|| base.mcp_servers.clone()),
        subagents_allowed: layer.subagents_allowed.or(base.subagents_allowed),
        subagents_max_depth: layer.subagents_max_depth.or(base.subagents_max_depth),
        limits: fill_limits(&layer.limits, &base.limits),
    }
}

/// The ten limits, once: fill, final values, the view of a snapshot, and the comparison.
macro_rules! limit_ops {
    ($($f:ident => $name:literal),+ $(,)?) => {
        fn fill_limits(l: &LimitsLayer, b: &LimitsLayer) -> LimitsLayer {
            LimitsLayer { $($f: l.$f.or(b.$f)),+ }
        }

        /// Fail closed on a field that nobody set: the baseline sets all ten, so 0 is not reached.
        fn limits_of(l: &LimitsLayer, b: &LimitsLayer) -> Limits {
            Limits { $($f: l.$f.or(b.$f).unwrap_or_default()),+ }
        }

        fn layer_of_limits(l: &Limits) -> LimitsLayer {
            LimitsLayer { $($f: Some(l.$f)),+ }
        }

        fn wider_limit(r: &LimitsLayer, t: &LimitsLayer) -> Option<&'static str> {
            $( if num_wider(r.$f, t.$f) { return Some(concat!("limits.", $name)); } )+
            None
        }
    };
}

limit_ops!(
    wall_clock_seconds => "wallClockSeconds",
    tool_call_timeout_seconds => "toolCallTimeoutSeconds",
    memory_mb => "memoryMb",
    max_processes => "maxProcesses",
    cpu_cores => "cpuCores",
    max_file_bytes => "maxFileBytes",
    max_event_bytes => "maxEventBytes",
    max_events => "maxEvents",
    max_artifact_bytes => "maxArtifactBytes",
    max_policy_denials => "maxPolicyDenials",
);

// ---- comparison: one value of a layer against the same value of a tier ----------------------

/// `r` is wider than `t` in a list that both set: `r` holds an element that `t` lacks.
fn list_wider<T: Ord>(r: &Option<Vec<T>>, t: &Option<Vec<T>>) -> bool {
    match (r, t) {
        (Some(r), Some(t)) => {
            let allowed: BTreeSet<&T> = t.iter().collect();
            r.iter().any(|x| !allowed.contains(x))
        }
        _ => false,
    }
}

/// `t` has an element that `s` lacks (a deny list that the snapshot must contain).
fn list_lacks<T: Ord>(s: &Option<Vec<T>>, t: &Option<Vec<T>>) -> bool {
    match (s, t) {
        (Some(s), Some(t)) => {
            let held: BTreeSet<&T> = s.iter().collect();
            t.iter().any(|x| !held.contains(x))
        }
        // The snapshot holds every list; a missing one holds nothing.
        (None, Some(t)) => !t.is_empty(),
        _ => false,
    }
}

/// A boolean that loosens: `true` against a tier that says `false`.
fn flag_wider(r: Option<bool>, t: Option<bool>) -> bool {
    r == Some(true) && t == Some(false)
}

fn num_wider<T: Ord>(r: Option<T>, t: Option<T>) -> bool {
    matches!((r, t), (Some(r), Some(t)) if r > t)
}

/// The ports of an entry are a set (D42), so `[8443, 443, 443]` is `[443, 8443]`.
fn normalised(list: &Option<Vec<NetworkAllow>>) -> Option<Vec<NetworkAllow>> {
    list.as_ref().map(|entries| {
        entries
            .iter()
            .map(|a| {
                let mut ports = a.ports.clone();
                ports.sort_unstable();
                ports.dedup();
                NetworkAllow {
                    host: a.host.clone(),
                    ports,
                }
            })
            .collect()
    })
}

const fn strictness(m: ShellMode) -> u8 {
    match m {
        ShellMode::Deny => 2,
        ShellMode::Allowlist => 1,
        ShellMode::Approval => 0,
    }
}

fn mode_wider(r: Option<ShellMode>, t: Option<ShellMode>) -> bool {
    matches!((r, t), (Some(r), Some(t)) if strictness(r) < strictness(t))
}

fn allows(c: Option<RepoAgentConfig>) -> Option<bool> {
    c.map(|c| c == RepoAgentConfig::Allow)
}

/// The first field in which `r` asks for more than the tier `t` permits. Fields that only narrow
/// (`filesystem.deny`, `tools.deny`) cannot be wider.
fn exceeds(r: &PolicyLayer, t: &PolicyLayer) -> Option<&'static str> {
    if list_wider(&r.read_only, &t.read_only) {
        return Some("filesystem.readOnly");
    }
    if flag_wider(allows(r.repo_agent_config), allows(t.repo_agent_config)) {
        return Some("filesystem.repoAgentConfig");
    }
    if list_wider(&normalised(&r.network_allow), &normalised(&t.network_allow)) {
        return Some("network.allow");
    }
    if flag_wider(r.allow_ip_literals, t.allow_ip_literals) {
        return Some("network.allowIpLiterals");
    }
    if flag_wider(r.allow_private_ranges, t.allow_private_ranges) {
        return Some("network.allowPrivateRanges");
    }
    if flag_wider(r.allow_plain_http, t.allow_plain_http) {
        return Some("network.allowPlainHttp");
    }
    if mode_wider(r.shell_mode, t.shell_mode) {
        return Some("shell.mode");
    }
    if list_wider(&r.shell_allow, &t.shell_allow) {
        return Some("shell.allow");
    }
    if num_wider(r.approval_timeout_seconds, t.approval_timeout_seconds) {
        return Some("shell.approvalTimeoutSeconds");
    }
    if list_wider(&r.tools_allow, &t.tools_allow) {
        return Some("tools.allow");
    }
    if list_wider(&r.mcp_servers, &t.mcp_servers) {
        return Some("tools.mcpServers");
    }
    if flag_wider(r.subagents_allowed, t.subagents_allowed) {
        return Some("subagents.allowed");
    }
    if num_wider(r.subagents_max_depth, t.subagents_max_depth) {
        return Some("subagents.maxDepth");
    }
    wider_limit(&r.limits, &t.limits)
}

/// Step 5, one tier: the finished snapshot, read as a layer, is inside the tier. Not `merge`:
/// the same comparison as step 2, plus the deny lists, which must contain those of the tier.
fn outside_tier(snapshot: &PolicyLayer, tier: &PolicyLayer) -> Option<&'static str> {
    exceeds(snapshot, tier).or_else(|| {
        if list_lacks(&snapshot.deny_paths, &tier.deny_paths) {
            Some("filesystem.deny")
        } else if list_lacks(&snapshot.tools_deny, &tier.tools_deny) {
            Some("tools.deny")
        } else {
            None
        }
    })
}

/// A snapshot as a layer that sets every field.
fn snapshot_layer(s: &PolicySnapshot) -> PolicyLayer {
    PolicyLayer {
        read_only: Some(s.filesystem.read_only.clone()),
        deny_paths: Some(s.filesystem.deny.clone()),
        repo_agent_config: Some(s.filesystem.repo_agent_config),
        network_allow: Some(s.network.allow.clone()),
        allow_ip_literals: Some(s.network.allow_ip_literals),
        allow_private_ranges: Some(s.network.allow_private_ranges),
        allow_plain_http: Some(s.network.allow_plain_http),
        shell_mode: Some(s.shell.mode),
        shell_allow: Some(s.shell.allow.clone()),
        approval_timeout_seconds: Some(s.shell.approval_timeout_seconds),
        tools_allow: Some(s.tools.allow.clone()),
        tools_deny: Some(s.tools.deny.clone()),
        mcp_servers: Some(s.tools.mcp_servers.clone()),
        subagents_allowed: Some(s.subagents.allowed),
        subagents_max_depth: Some(s.subagents.max_depth),
        limits: layer_of_limits(&s.limits),
    }
}

// ---- the snapshot ----------------------------------------------------------------------------

struct Header {
    id: ExecutionPolicySnapshotId,
    execution: wb_domain::ids::AgentExecutionId,
    created_at: Timestamp,
    submitter: UserId,
    sources: Vec<PolicySource>,
    isolation: IsolationProfile,
    credential: Credential,
}

fn set_list<T: Ord + Clone>(set: &Option<BTreeSet<T>>, base: &Option<Vec<T>>) -> Vec<T> {
    match set {
        Some(s) => s.iter().cloned().collect(),
        None => base.clone().unwrap_or_default(),
    }
}

/// The merged rules as the document of docs/p0/08 section 3, unsealed. A field that no tier set
/// takes the baseline `base`; one that the baseline lacks is closed.
fn assemble(h: Header, r: &PolicyRules, b: &PolicyLayer) -> PolicySnapshot {
    PolicySnapshot {
        schema_version: SCHEMA_VERSION,
        id: h.id,
        agent_execution_id: h.execution,
        created_at: h.created_at,
        hash: ZERO_HASH.to_owned(),
        sources: h.sources,
        submitter_user_id: h.submitter,
        isolation: h.isolation,
        credential: h.credential,
        filesystem: Filesystem {
            workspace: WorkspaceAccess::Rw,
            read_only: set_list(&r.read_only, &b.read_only),
            deny: r.deny_paths.iter().cloned().collect(),
            repo_agent_config: r
                .repo_agent_config
                .or(b.repo_agent_config)
                .unwrap_or(RepoAgentConfig::Ignore),
        },
        network: Network {
            allow: set_list(&r.network_allow, &b.network_allow),
            allow_ip_literals: r.allow_ip_literals.or(b.allow_ip_literals).unwrap_or(false),
            allow_private_ranges: r
                .allow_private_ranges
                .or(b.allow_private_ranges)
                .unwrap_or(false),
            allow_plain_http: r.allow_plain_http.or(b.allow_plain_http).unwrap_or(false),
        },
        shell: Shell {
            mode: r.shell_mode.or(b.shell_mode).unwrap_or(ShellMode::Deny),
            allow: set_list(&r.shell_allow, &b.shell_allow),
            approval_timeout_seconds: r
                .approval_timeout_seconds
                .or(b.approval_timeout_seconds)
                .unwrap_or_default(),
        },
        tools: Tools {
            allow: set_list(&r.tools_allow, &b.tools_allow),
            deny: r.tools_deny.iter().cloned().collect(),
            mcp_servers: set_list(&r.mcp_servers, &b.mcp_servers),
        },
        secrets: NoSecrets,
        subagents: Subagents {
            allowed: r.subagents_allowed.or(b.subagents_allowed).unwrap_or(false),
            max_depth: r
                .subagents_max_depth
                .or(b.subagents_max_depth)
                .unwrap_or_default(),
        },
        limits: limits_of(&r.limits, &b.limits),
    }
}

/// The rules of docs/p0/08 section 3 that the types do not state, applied to the values of one
/// layer: the creation of an agent uses this to answer 422 for a bad value, and `freeze` for every
/// source. The layer goes through the same `merge` and `assemble` as a run, then `validate`.
pub(super) fn check_values(layer: &PolicyLayer) -> Result<(), PolicyParseError> {
    const SHAPE: PolicyParseError = PolicyParseError {
        field: "defaultPolicy",
    };
    // The cap of 1 (docs/p0/08 section 3, docs/p0/03 section 7): an agent that asks for more could
    // be created and then fail every run, so the creation refuses it, naming the field.
    if layer
        .subagents_max_depth
        .is_some_and(|d| d > MAX_SUBAGENT_DEPTH)
    {
        return Err(PolicyParseError {
            field: "subagents.maxDepth",
        });
    }
    let created_at = Timestamp::new(time::OffsetDateTime::UNIX_EPOCH).map_err(|_| SHAPE)?;
    let nil = Uuid::nil();
    let header = Header {
        id: ExecutionPolicySnapshotId::from_uuid(nil),
        execution: wb_domain::ids::AgentExecutionId::from_uuid(nil),
        created_at,
        submitter: UserId::from_uuid(nil),
        sources: Vec::new(),
        // `process` and a key: only so that `validate` does not refuse the probe for them. A layer
        // that asks for `repoAgentConfig = allow` is a legal request; `freeze` refuses it.
        isolation: IsolationProfile::Process,
        credential: Credential {
            mode: CredentialMode::ApiKey,
            provider: Provider::Anthropic,
            secret_ref: Some(SecretRefId::from_uuid(nil)),
        },
    };
    let base = baseline("api.example.test");
    assemble(header, &merge(std::slice::from_ref(layer)), &base)
        .sealed()
        .validate()
        .map_err(|e| match e {
            PolicyError::Invalid(field) => PolicyParseError {
                field: layer::api_name(field),
            },
            _ => SHAPE,
        })
}

fn failure(code: ErrorCode, text: impl Into<String>) -> ValidationFailure {
    ValidationFailure::new(code, text)
}

fn ceiling(text: impl Into<String>) -> ValidationFailure {
    failure(ErrorCode::ValidationPolicyCeiling, text)
}

fn load(tier: &str, text: Option<&str>, source: Source) -> Result<PolicyLayer, ValidationFailure> {
    match text {
        None => Ok(PolicyLayer::default()),
        Some(text) => layer::parse(text, source)
            .map_err(|e| ceiling(format!("the {tier} policy does not parse at {}", e.field))),
    }
}

/// `timeout_ms` as whole seconds, rounded up: a wall clock that ends before the timeout of the
/// task would kill an attempt that is still inside its time.
fn seconds(ms: u64) -> u64 {
    ms.div_ceil(1000)
}

fn source(scope: PolicyScope, id: Uuid, version: u32) -> PolicySource {
    PolicySource { scope, id, version }
}

/// The finished snapshot against every tier (step 5), without `merge`.
fn check_finished(
    snapshot: &PolicySnapshot,
    tiers: &[(&'static str, &PolicyLayer)],
) -> Result<(), ValidationFailure> {
    let layer = snapshot_layer(snapshot);
    for (name, tier) in tiers {
        if let Some(field) = outside_tier(&layer, tier) {
            return Err(ceiling(format!(
                "the snapshot is outside the {name} ceiling at {field}"
            )));
        }
    }
    // Check installation maximum for memoryMb and wallClockSeconds.
    if let Some(field) = wider_limit(&layer.limits, &installation_maximum()) {
        return Err(ceiling(format!(
            "the snapshot is above the installation ceiling at {field}"
        )));
    }
    Ok(())
}

/// `freeze(&FreezeInput) -> Result<PolicySnapshot, ValidationFailure>` of ADR-0035 point 1.
pub fn freeze(input: &FreezeInput) -> Result<PolicySnapshot, ValidationFailure> {
    let agent = &input.agent;
    let definition = |text: &str| failure(ErrorCode::ValidationDefinition, text);
    let Some(adapter) = agent.adapter_impl else {
        return Err(definition("the framework has no adapter"));
    };
    if !agent.framework_enabled {
        return Err(definition("the framework is disabled"));
    }
    let Some((provider, host)) = provider_of(adapter) else {
        return Err(definition("no model provider is known for the adapter"));
    };
    let base = baseline(host);

    // The tiers, parsed. A policy that does not parse ends the run; it is never skipped.
    let organization = load(
        "organization",
        input.organization_policy.as_deref(),
        Source::Tier,
    )?;
    let workspace = load("workspace", input.workspace_policy.as_deref(), Source::Tier)?;
    let project = load("project", input.project_policy.as_deref(), Source::Tier)?;
    let mut request = load("agent", agent.policy.as_deref(), Source::Agent)?;

    // 1. The organization tier, filled where it is unset.
    let organization = fill(organization, &organization_baseline(&base));
    let tiers = [
        ("organization", &organization),
        ("workspace", &workspace),
        ("project", &project),
    ];

    // The depth cap of 1 holds for every source before this point: `load` parses each layer with
    // `check_values`, which refuses a depth above it. The finished snapshot is checked again below.

    // 2. What the request sets, against every ceiling. The agent sets its policy and its tools; the
    // task sets two timeouts. Each is compared as it was set, before `min` joins them.
    request.tools_allow = Some(agent.tools.clone());
    let task = PolicyLayer {
        approval_timeout_seconds: input.task.approval_timeout_ms.map(seconds),
        limits: LimitsLayer {
            wall_clock_seconds: input.task.timeout_ms.map(seconds),
            ..LimitsLayer::default()
        },
        ..PolicyLayer::default()
    };
    for (name, tier) in &tiers {
        for (who, layer) in [("agent", &request), ("task", &task)] {
            if let Some(field) = exceeds(layer, tier) {
                return Err(ceiling(format!(
                    "{field} of the {who} is wider than the {name} ceiling"
                )));
            }
        }
    }

    // Check installation maximum for memoryMb and wallClockSeconds.
    let inst_max = installation_maximum();
    for (who, layer) in [("agent", &request), ("task", &task)] {
        if let Some(field) = wider_limit(&layer.limits, &inst_max) {
            return Err(ceiling(format!(
                "{field} of the {who} is wider than the installation ceiling"
            )));
        }
    }

    // 3. The request, filled with the baseline. The agent and the task both limit the two timeouts.
    let min = |a: Option<u64>, b: Option<u64>| [a, b].into_iter().flatten().min();
    request.limits.wall_clock_seconds = min(
        request.limits.wall_clock_seconds,
        task.limits.wall_clock_seconds,
    );
    request.approval_timeout_seconds = min(
        request.approval_timeout_seconds,
        task.approval_timeout_seconds,
    );
    let request = fill(request, &base);

    // 4. Merge.
    let rules = merge(&[
        organization.clone(),
        workspace.clone(),
        project.clone(),
        request,
    ]);
    let header = Header {
        id: input.snapshot_id,
        execution: input.execution_id,
        created_at: input.now,
        submitter: input.submitter,
        sources: vec![
            source(
                PolicyScope::Org,
                input.organization_id.as_uuid(),
                UNVERSIONED,
            ),
            source(
                PolicyScope::Workspace,
                input.workspace_id.as_uuid(),
                UNVERSIONED,
            ),
            source(
                PolicyScope::Project,
                input.project_id.as_uuid(),
                UNVERSIONED,
            ),
            source(PolicyScope::Agent, agent.id.as_uuid(), agent.version),
            source(PolicyScope::Task, input.task_id.as_uuid(), UNVERSIONED),
        ],
        // `process` comes with part B (11B-01); `container` is the closed default.
        isolation: IsolationProfile::Container,
        // `cli-login` is off (10-PM-6) and is never chosen.
        credential: Credential {
            mode: CredentialMode::ApiKey,
            provider,
            secret_ref: None,
        },
    };
    let mut snapshot = assemble(header, &rules, &base);
    // The approval wait counts inside the wall clock (docs/p0/05 section 6.1: approval below
    // timeout), and this is the value that the run enforces. Rounding up the seconds of the task
    // could leave it equal to the wall clock, so it is cut to one second below (1 s at least, as a
    // bound, not a floor). Only ever lowered: a value of 0 that a tier or the agent set stays 0, and
    // the result stays inside every ceiling.
    snapshot.shell.approval_timeout_seconds = snapshot
        .shell
        .approval_timeout_seconds
        .min(snapshot.limits.wall_clock_seconds.saturating_sub(1).max(1));

    // The projection drops these tools without a word, so the run fails instead.
    for tool in &agent.tools {
        if snapshot.tools.deny.contains(tool) {
            return Err(ceiling("a tool of the agent is in tools.deny of a tier"));
        }
    }
    let asks = |name: &str| agent.tools.iter().any(|t| t == name);
    if asks("agent.delegate") && !snapshot.subagents.allowed {
        return Err(ceiling(
            "agent.delegate is asked while subagents.allowed is false",
        ));
    }
    if asks("shell.exec") && snapshot.shell.mode == ShellMode::Deny {
        return Err(ceiling("shell.exec is asked while shell.mode is deny"));
    }
    if snapshot.filesystem.repo_agent_config == RepoAgentConfig::Allow {
        return Err(ceiling(
            "filesystem.repoAgentConfig allow needs the process isolation",
        ));
    }

    // 5. The finished snapshot, against every tier and against installation maximum.
    check_finished(&snapshot, &tiers)?;

    if snapshot.subagents.max_depth > MAX_SUBAGENT_DEPTH {
        return Err(ceiling(
            "subagents.maxDepth of the snapshot is above the cap",
        ));
    }

    // The credential: `api-key`, with the key of the installation for the provider.
    let mode_failure = |text: &str| failure(ErrorCode::ValidationCredentialMode, text);
    if !input.api_key_relay_verified {
        return Err(mode_failure("api-key is off: the relay is not verified"));
    }
    let Some((_, key)) = input.provider_keys.iter().find(|(p, _)| *p == provider) else {
        return Err(mode_failure("no installation key for the provider"));
    };
    snapshot.credential.secret_ref = Some(*key);

    let snapshot = snapshot.sealed();
    snapshot.validate().map_err(|e| match e {
        PolicyError::Invalid(field) => ceiling(format!(
            "the snapshot is invalid at {}",
            layer::api_name(field)
        )),
        _ => ceiling("the snapshot is invalid"),
    })?;
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wb_domain::ids::{
        AgentDefinitionId, AgentExecutionId, OrganizationId, ProjectId, WorkflowTaskId, WorkspaceId,
    };
    use wb_workflow::freeze::{AgentInput, TaskInput};

    fn uid(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn input() -> FreezeInput {
        FreezeInput {
            snapshot_id: ExecutionPolicySnapshotId::from_uuid(uid(1)),
            execution_id: AgentExecutionId::from_uuid(uid(2)),
            now: Timestamp::parse("2026-12-26T10:00:00.000000Z").unwrap(),
            submitter: UserId::from_uuid(uid(3)),
            organization_id: OrganizationId::from_uuid(uid(4)),
            workspace_id: WorkspaceId::from_uuid(uid(5)),
            project_id: ProjectId::from_uuid(uid(6)),
            task_id: WorkflowTaskId::from_uuid(uid(7)),
            organization_policy: None,
            workspace_policy: None,
            project_policy: None,
            agent: AgentInput {
                id: AgentDefinitionId::from_uuid(uid(8)),
                version: 2,
                tools: vec!["fs.read".to_owned()],
                policy: None,
                adapter_impl: Some(AdapterImpl::ClaudeCode),
                framework_enabled: true,
            },
            // 3000 s and 1800 s: above the baseline but below the installation maximum, so a test can
            // tell the task from the baseline without exceeding the ceiling.
            task: TaskInput {
                timeout_ms: Some(3_000_000),
                approval_timeout_ms: Some(1_800_000),
            },
            provider_keys: vec![(Provider::Anthropic, SecretRefId::from_uuid(uid(9)))],
            api_key_relay_verified: true,
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Tier {
        Organization,
        Workspace,
        Project,
    }
    const TIERS: [Tier; 3] = [Tier::Organization, Tier::Workspace, Tier::Project];

    impl Tier {
        fn name(self) -> &'static str {
            match self {
                Self::Organization => "organization",
                Self::Workspace => "workspace",
                Self::Project => "project",
            }
        }

        fn set(self, i: &mut FreezeInput, policy: Option<&str>) {
            let slot = match self {
                Self::Organization => &mut i.organization_policy,
                Self::Workspace => &mut i.workspace_policy,
                Self::Project => &mut i.project_policy,
            };
            *slot = policy.map(str::to_owned);
        }
    }

    fn code(r: &Result<PolicySnapshot, ValidationFailure>) -> ErrorCode {
        r.as_ref().unwrap_err().code
    }

    fn assert_ceiling(r: &Result<PolicySnapshot, ValidationFailure>, what: &str) {
        match r {
            Err(f) if f.code == ErrorCode::ValidationPolicyCeiling => {
                // For installation ceiling cases, verify field name and "installation" are both present.
                if what.contains("installation") {
                    let field_name = what.split(' ').next().unwrap_or("");
                    assert!(
                        f.text.contains(field_name) && f.text.contains("installation"),
                        "{}: expected field and 'installation' in '{}'",
                        what,
                        f.text
                    );
                }
            }
            other => panic!("{what}: expected policy_ceiling, got {other:?}"),
        }
    }

    /// Frozen and sealed: the properties of every snapshot that `freeze` returns.
    fn assert_sound(s: &PolicySnapshot) {
        s.validate().unwrap();
        assert!(s.hash_matches());
        assert_eq!(PolicySnapshot::from_json(&s.to_json()).unwrap(), *s);
    }

    // ---- the valid run and the rows of 2.4 that are not about a ceiling

    #[test]
    fn a_valid_submit_freezes_the_baseline() {
        let s = freeze(&input()).unwrap();
        assert_sound(&s);
        assert_eq!(s.isolation, IsolationProfile::Container);
        assert_eq!(s.credential.mode, CredentialMode::ApiKey);
        assert_eq!(s.credential.provider, Provider::Anthropic);
        assert_eq!(
            s.credential.secret_ref,
            Some(SecretRefId::from_uuid(uid(9)))
        );
        assert_eq!(s.id, ExecutionPolicySnapshotId::from_uuid(uid(1)));
        assert_eq!(s.agent_execution_id, AgentExecutionId::from_uuid(uid(2)));
        assert_eq!(s.submitter_user_id, UserId::from_uuid(uid(3)));
        assert_eq!(s.created_at, input().now);
        assert_eq!(
            s.network.allow,
            vec![NetworkAllow {
                host: "api.anthropic.com".to_owned(),
                ports: vec![443]
            }]
        );
        assert!(!s.network.allow_ip_literals);
        assert!(!s.network.allow_private_ranges);
        assert!(!s.network.allow_plain_http);
        assert_eq!(s.filesystem.repo_agent_config, RepoAgentConfig::Ignore);
        assert!(s.filesystem.read_only.is_empty() && s.filesystem.deny.is_empty());
        assert_eq!(s.shell.mode, ShellMode::Deny);
        assert!(s.shell.allow.is_empty());
        assert_eq!(s.tools.allow, vec!["fs.read".to_owned()]);
        assert!(s.tools.deny.is_empty() && s.tools.mcp_servers.is_empty());
        assert!(s.subagents.allowed);
        assert_eq!(s.subagents.max_depth, 1);
        // The two timeouts come from the task, in whole seconds.
        assert_eq!(s.limits.wall_clock_seconds, 3000);
        assert_eq!(s.shell.approval_timeout_seconds, 1800);
        assert_eq!(s.limits.memory_mb, 4096);
        assert_eq!(s.limits.max_policy_denials, 20);
    }

    #[test]
    fn the_sources_name_every_tier_the_agent_and_the_task() {
        let s = freeze(&input()).unwrap();
        let got: Vec<_> = s
            .sources
            .iter()
            .map(|x| (x.scope, x.id, x.version))
            .collect();
        assert_eq!(
            got,
            vec![
                (PolicyScope::Org, uid(4), 1),
                (PolicyScope::Workspace, uid(5), 1),
                (PolicyScope::Project, uid(6), 1),
                (PolicyScope::Agent, uid(8), 2),
                (PolicyScope::Task, uid(7), 1),
            ]
        );
    }

    #[test]
    fn the_same_input_gives_the_same_snapshot_and_hash() {
        assert_eq!(freeze(&input()).unwrap(), freeze(&input()).unwrap());
        let mut other = input();
        other.submitter = UserId::from_uuid(uid(30));
        assert_ne!(
            freeze(&other).unwrap().hash,
            freeze(&input()).unwrap().hash,
            "the submitter is part of the hash"
        );
    }

    #[test]
    fn the_timeouts_of_the_task_round_up_to_whole_seconds() {
        let mut i = input();
        i.task = TaskInput {
            timeout_ms: Some(1500),
            approval_timeout_ms: Some(1001),
        };
        let s = freeze(&i).unwrap();
        assert_eq!(s.limits.wall_clock_seconds, 2);
        // Rounded up to 2, then cut to one second below the wall clock.
        assert_eq!(s.shell.approval_timeout_seconds, 1);
    }

    #[test]
    fn the_approval_timeout_is_below_the_wall_clock_whatever_the_rounding() {
        let run = |timeout_ms, approval_ms| {
            let mut i = input();
            i.task = TaskInput {
                timeout_ms,
                approval_timeout_ms: approval_ms,
            };
            let s = freeze(&i).unwrap();
            (
                s.limits.wall_clock_seconds,
                s.shell.approval_timeout_seconds,
            )
        };
        // A task of 5 s with no approval: the baseline of 900 s is cut to 4.
        assert_eq!(run(Some(5000), None), (5, 4));
        // 4500 ms rounds up to 5 s, equal to the wall clock: cut to 4.
        assert_eq!(run(Some(5000), Some(4500)), (5, 4));
        // Below: kept. A wall clock of 1 s: at least 1.
        assert_eq!(run(Some(5000), Some(2000)), (5, 2));
        assert_eq!(run(Some(1000), None), (1, 1));
        // No task timeout: the baseline wall clock of 3600 s and approval of 900 s are untouched.
        assert_eq!(run(None, None), (3600, 900));
    }

    #[test]
    fn an_approval_timeout_of_zero_is_never_raised_by_the_cut() {
        let zero = r#"{"shell":{"approvalTimeoutSeconds":0}}"#;
        let mut i = input();
        i.task = TaskInput {
            timeout_ms: Some(5000),
            approval_timeout_ms: None,
        };
        // No zero anywhere: the 900 s default is cut to 4; a wall clock of 1 s gives 1.
        assert_eq!(freeze(&i).unwrap().shell.approval_timeout_seconds, 4);
        i.task.timeout_ms = Some(1000);
        assert_eq!(freeze(&i).unwrap().shell.approval_timeout_seconds, 1);
        // Zero from a tier, then zero from the agent: it stays 0, also with a 1 s wall clock.
        for t in TIERS {
            for timeout_ms in [Some(5000), Some(1000), None] {
                let mut i = input();
                i.task = TaskInput {
                    timeout_ms,
                    approval_timeout_ms: None,
                };
                t.set(&mut i, Some(zero));
                let s = freeze(&i).unwrap_or_else(|e| panic!("{}: {e}", t.name()));
                assert_eq!(s.shell.approval_timeout_seconds, 0, "{}", t.name());
            }
        }
        let mut i = input();
        i.task.timeout_ms = Some(1000);
        i.agent.policy = Some(zero.to_owned());
        assert_eq!(freeze(&i).unwrap().shell.approval_timeout_seconds, 0);
    }

    #[test]
    fn the_agent_may_set_a_timeout_below_the_task() {
        let mut i = input();
        i.agent.policy = Some(
            r#"{"limits":{"wallClockSeconds":60},"shell":{"approvalTimeoutSeconds":30}}"#.into(),
        );
        let s = freeze(&i).unwrap();
        assert_eq!(s.limits.wall_clock_seconds, 60);
        assert_eq!(s.shell.approval_timeout_seconds, 30);
    }

    #[test]
    fn the_framework_must_be_enabled_and_have_an_adapter() {
        let mut i = input();
        i.agent.framework_enabled = false;
        let r = freeze(&i);
        assert_eq!(code(&r), ErrorCode::ValidationDefinition);
        let mut i = input();
        i.agent.adapter_impl = None;
        assert_eq!(code(&freeze(&i)), ErrorCode::ValidationDefinition);
        // `acp` names no provider: fail closed.
        let mut i = input();
        i.agent.adapter_impl = Some(AdapterImpl::Acp);
        assert_eq!(code(&freeze(&i)), ErrorCode::ValidationDefinition);
    }

    #[test]
    fn the_relay_switch_off_refuses_api_key_for_every_submitter() {
        let mut i = input();
        i.api_key_relay_verified = false;
        assert_eq!(code(&freeze(&i)), ErrorCode::ValidationCredentialMode);
        // The control is the valid run above.
    }

    #[test]
    fn a_missing_key_for_the_provider_refuses_the_run() {
        let mut i = input();
        i.provider_keys.clear();
        assert_eq!(code(&freeze(&i)), ErrorCode::ValidationCredentialMode);
        let mut i = input();
        i.provider_keys = vec![(Provider::Openai, SecretRefId::from_uuid(uid(9)))];
        assert_eq!(code(&freeze(&i)), ErrorCode::ValidationCredentialMode);
        let mut i = input();
        i.provider_keys = vec![
            (Provider::Openai, SecretRefId::from_uuid(uid(10))),
            (Provider::Anthropic, SecretRefId::from_uuid(uid(11))),
        ];
        assert_eq!(
            freeze(&i).unwrap().credential.secret_ref,
            Some(SecretRefId::from_uuid(uid(11)))
        );
    }

    #[test]
    fn repo_agent_config_allow_needs_process_so_it_always_fails_here() {
        let allow = r#"{"filesystem":{"repoAgentConfig":"allow"}}"#;
        // Every tier and the agent say allow: still no `process` in this wave.
        let mut i = input();
        for t in TIERS {
            t.set(&mut i, Some(allow));
        }
        i.agent.policy = Some(allow.to_owned());
        assert_ceiling(&freeze(&i), "allow everywhere");
        // Asked by the agent against an organization that closes it.
        let mut i = input();
        i.agent.policy = Some(allow.to_owned());
        assert_ceiling(&freeze(&i), "organization unset");
    }

    // ---- 2.4, fields wider than a tier

    enum Ask {
        Policy(&'static str),
        Tools(&'static [&'static str]),
    }

    struct Field {
        name: &'static str,
        /// What a tier says when it opens the field; the agent asks for the same.
        open: &'static str,
        /// What a tier says when it closes the field.
        closed: &'static str,
        ask: Ask,
        is_open: fn(&PolicySnapshot) -> bool,
        /// The baseline closes it, so with no organization policy nothing opens it.
        closed_without_organization: bool,
    }

    fn has_host(s: &PolicySnapshot, host: &str) -> bool {
        s.network.allow.iter().any(|a| a.host == host)
    }

    fn fields() -> Vec<Field> {
        let host_open = r#"{"network":{"allow":[{"host":"api.anthropic.com","ports":[443]},{"host":"extra.example.com","ports":[443]}]}}"#;
        let host_closed = r#"{"network":{"allow":[{"host":"api.anthropic.com","ports":[443]}]}}"#;
        vec![
            Field {
                name: "network.allowPrivateRanges",
                open: r#"{"network":{"allowPrivateRanges":true}}"#,
                closed: r#"{"network":{"allowPrivateRanges":false}}"#,
                ask: Ask::Policy(r#"{"network":{"allowPrivateRanges":true}}"#),
                is_open: |s| s.network.allow_private_ranges,
                closed_without_organization: true,
            },
            Field {
                name: "network.allowIpLiterals",
                open: r#"{"network":{"allowIpLiterals":true}}"#,
                closed: r#"{"network":{"allowIpLiterals":false}}"#,
                ask: Ask::Policy(r#"{"network":{"allowIpLiterals":true}}"#),
                is_open: |s| s.network.allow_ip_literals,
                closed_without_organization: true,
            },
            Field {
                name: "network.allowPlainHttp",
                open: r#"{"network":{"allowPlainHttp":true}}"#,
                closed: r#"{"network":{"allowPlainHttp":false}}"#,
                ask: Ask::Policy(r#"{"network":{"allowPlainHttp":true}}"#),
                is_open: |s| s.network.allow_plain_http,
                closed_without_organization: true,
            },
            Field {
                name: "network.allow",
                open: host_open,
                closed: host_closed,
                ask: Ask::Policy(host_open),
                is_open: |s| has_host(s, "extra.example.com"),
                closed_without_organization: true,
            },
            Field {
                name: "shell.mode",
                open: r#"{"shell":{"mode":"allowlist"}}"#,
                closed: r#"{"shell":{"mode":"deny"}}"#,
                ask: Ask::Policy(r#"{"shell":{"mode":"allowlist"}}"#),
                is_open: |s| s.shell.mode == ShellMode::Allowlist,
                closed_without_organization: true,
            },
            Field {
                name: "filesystem.readOnly",
                open: r#"{"filesystem":{"readOnly":["/opt/data"]}}"#,
                closed: r#"{"filesystem":{"readOnly":[]}}"#,
                ask: Ask::Policy(r#"{"filesystem":{"readOnly":["/opt/data"]}}"#),
                is_open: |s| s.filesystem.read_only.iter().any(|p| p == "/opt/data"),
                closed_without_organization: true,
            },
            Field {
                name: "shell.allow",
                open: r#"{"shell":{"mode":"allowlist","allow":[["git","status"],["ls"]]}}"#,
                closed: r#"{"shell":{"mode":"allowlist","allow":[["git","status"]]}}"#,
                ask: Ask::Policy(
                    r#"{"shell":{"mode":"allowlist","allow":[["git","status"],["ls"]]}}"#,
                ),
                is_open: |s| s.shell.allow.iter().any(|a| a == &["ls"]),
                closed_without_organization: false,
            },
            Field {
                name: "tools.allow",
                open: r#"{"tools":{"allow":["fs.read","fs.write"]}}"#,
                closed: r#"{"tools":{"allow":["fs.read"]}}"#,
                ask: Ask::Tools(&["fs.read", "fs.write"]),
                is_open: |s| s.tools.allow.iter().any(|t| t == "fs.write"),
                closed_without_organization: false,
            },
            Field {
                name: "tools.mcpServers",
                open: r#"{"tools":{"mcpServers":["docs","extra"]}}"#,
                closed: r#"{"tools":{"mcpServers":["docs"]}}"#,
                ask: Ask::Policy(r#"{"tools":{"mcpServers":["docs","extra"]}}"#),
                is_open: |s| s.tools.mcp_servers.iter().any(|t| t == "extra"),
                closed_without_organization: false,
            },
            Field {
                name: "subagents.allowed",
                open: r#"{"subagents":{"allowed":true}}"#,
                closed: r#"{"subagents":{"allowed":false}}"#,
                ask: Ask::Policy(r#"{"subagents":{"allowed":true}}"#),
                is_open: |s| s.subagents.allowed,
                closed_without_organization: false,
            },
            Field {
                name: "shell.approvalTimeoutSeconds",
                open: r#"{"shell":{"approvalTimeoutSeconds":1800}}"#,
                closed: r#"{"shell":{"approvalTimeoutSeconds":600}}"#,
                ask: Ask::Policy(r#"{"shell":{"approvalTimeoutSeconds":1800}}"#),
                is_open: |s| s.shell.approval_timeout_seconds == 1800,
                closed_without_organization: false,
            },
        ]
    }

    /// Above every baseline (`2^53 - 1`, the largest value that a snapshot holds).
    const HIGH: u64 = 9_007_199_254_740_991;

    type LimitField = (&'static str, fn(&Limits) -> u64);

    fn lim(name: &'static str, get: fn(&Limits) -> u64) -> LimitField {
        (name, get)
    }

    /// One field per limit: the closed ceiling is 10, the open one is `HIGH`.
    fn limit_fields() -> Vec<LimitField> {
        vec![
            lim("wallClockSeconds", |l| l.wall_clock_seconds),
            lim("toolCallTimeoutSeconds", |l| l.tool_call_timeout_seconds),
            lim("memoryMb", |l| l.memory_mb),
            lim("maxProcesses", |l| l.max_processes),
            lim("cpuCores", |l| l.cpu_cores),
            lim("maxFileBytes", |l| l.max_file_bytes),
            lim("maxEventBytes", |l| l.max_event_bytes),
            lim("maxEvents", |l| l.max_events),
            lim("maxArtifactBytes", |l| l.max_artifact_bytes),
            lim("maxPolicyDenials", |l| l.max_policy_denials),
        ]
    }

    struct Owned {
        name: String,
        open: String,
        closed: String,
        ask_policy: Option<String>,
        ask_tools: Option<Vec<String>>,
        is_open: Box<dyn Fn(&PolicySnapshot) -> bool>,
        closed_without_organization: bool,
    }

    fn all_fields() -> Vec<Owned> {
        let mut all: Vec<Owned> = fields()
            .into_iter()
            .map(|f| Owned {
                name: f.name.to_owned(),
                open: f.open.to_owned(),
                closed: f.closed.to_owned(),
                ask_policy: match f.ask {
                    Ask::Policy(p) => Some(p.to_owned()),
                    Ask::Tools(_) => None,
                },
                ask_tools: match f.ask {
                    Ask::Tools(t) => Some(t.iter().map(|s| (*s).to_owned()).collect()),
                    Ask::Policy(_) => None,
                },
                is_open: Box::new(f.is_open),
                closed_without_organization: f.closed_without_organization,
            })
            .collect();
        for (name, get) in limit_fields() {
            let policy = |n: u64| format!(r#"{{"limits":{{"{name}":{n}}}}}"#);
            all.push(Owned {
                name: format!("limits.{name}"),
                open: policy(HIGH),
                closed: policy(10),
                ask_policy: Some(policy(HIGH)),
                ask_tools: None,
                is_open: Box::new(move |s: &PolicySnapshot| get(&s.limits) == HIGH),
                closed_without_organization: false,
            });
        }
        all
    }

    /// The input where the agent asks for the field and the tiers say `says(tier)`.
    fn asking(f: &Owned, says: impl Fn(Tier) -> Option<String>) -> FreezeInput {
        let mut i = input();
        // The task sets no timeout: the two timeouts then come from the agent and the baseline.
        i.task = TaskInput {
            timeout_ms: None,
            approval_timeout_ms: None,
        };
        for t in TIERS {
            t.set(&mut i, says(t).as_deref());
        }
        i.agent.policy.clone_from(&f.ask_policy);
        if let Some(tools) = &f.ask_tools {
            i.agent.tools.clone_from(tools);
        }
        i
    }

    #[test]
    fn a_field_wider_than_any_tier_fails_and_names_the_tier() {
        for f in all_fields() {
            for closing in TIERS {
                let i = asking(&f, |t| {
                    Some(if t == closing { &f.closed } else { &f.open }.clone())
                });
                let r = freeze(&i);
                assert_ceiling(&r, &format!("{} at {}", f.name, closing.name()));
                let text = r.unwrap_err().text;
                assert!(
                    text.contains(closing.name())
                        && text.contains(f.name.trim_start_matches("limits.")),
                    "{}: {text}",
                    f.name
                );
            }
        }
    }

    #[test]
    fn the_control_where_every_tier_opens_the_field_and_the_agent_asks_is_open() {
        for f in all_fields()
            .iter()
            .filter(|f| !["limits.wallClockSeconds", "limits.memoryMb"].contains(&f.name.as_str()))
        {
            let s = freeze(&asking(f, |_| Some(f.open.clone())))
                .unwrap_or_else(|e| panic!("{}: {e}", f.name));
            assert_sound(&s);
            assert!((f.is_open)(&s), "{} must be open", f.name);
        }
    }

    #[test]
    fn a_field_that_equals_every_ceiling_is_inside() {
        for f in all_fields() {
            let mut i = input();
            i.task = TaskInput {
                timeout_ms: None,
                approval_timeout_ms: None,
            };
            for t in TIERS {
                t.set(&mut i, Some(&f.closed));
            }
            // An agent cannot list `tools.allow`: its tools stay `fs.read`, the ceiling.
            i.agent.policy = f.ask_tools.is_none().then(|| f.closed.clone());
            assert!(freeze(&i).is_ok(), "{}", f.name);
        }
    }

    #[test]
    fn a_ceiling_grants_nothing_for_every_field_and_every_tier() {
        // Every tier alone opens every field, far above the baseline; the agent and the task set
        // nothing. The snapshot holds the baseline, never the ceiling. This includes
        // `limits.wallClockSeconds` and `limits.memoryMb`: an organization ceiling above the
        // installation maximum with no request is no fault (the ceiling only limits, 12B-23), and
        // the snapshot holds the baseline, which is the maximum itself.
        for f in all_fields()
            .iter()
            .filter(|f| !["tools.allow", "subagents.allowed"].contains(&f.name.as_str()))
        {
            for opening in TIERS {
                let mut i = input();
                i.task = TaskInput {
                    timeout_ms: None,
                    approval_timeout_ms: None,
                };
                opening.set(&mut i, Some(&f.open));
                let s = freeze(&i).unwrap_or_else(|e| panic!("{} {}: {e}", f.name, opening.name()));
                assert!(
                    !(f.is_open)(&s),
                    "{} opened by the {} alone",
                    f.name,
                    opening.name()
                );
            }
        }
    }

    #[test]
    fn a_ceiling_on_a_number_narrows_the_baseline_when_nobody_asked() {
        // A tier that sets 600 and a task and an agent that set nothing: the run goes on with 600.
        for t in TIERS {
            let mut i = input();
            i.task = TaskInput {
                timeout_ms: None,
                approval_timeout_ms: None,
            };
            t.set(
                &mut i,
                Some(
                    r#"{"limits":{"wallClockSeconds":600},"shell":{"approvalTimeoutSeconds":600}}"#,
                ),
            );
            let s = freeze(&i).unwrap_or_else(|e| panic!("{}: {e}", t.name()));
            assert_eq!(s.limits.wall_clock_seconds, 600);
            // Equal to the wall clock in the tier: cut to one second below it.
            assert_eq!(s.shell.approval_timeout_seconds, 599);
            // With no tier at all the baseline holds.
            let mut none = input();
            none.task = i.task;
            let s = freeze(&none).unwrap();
            assert_eq!(s.limits.wall_clock_seconds, 3600);
            assert_eq!(s.shell.approval_timeout_seconds, 900);
        }
    }

    #[test]
    fn no_organization_policy_a_tier_opens_a_field_the_agent_sets_nothing_gets_the_baseline() {
        for f in all_fields()
            .iter()
            .filter(|f| f.closed_without_organization)
        {
            for opening in [Tier::Workspace, Tier::Project] {
                let mut i = input();
                opening.set(&mut i, Some(&f.open));
                let s = freeze(&i).unwrap_or_else(|e| panic!("{}: {e}", f.name));
                assert!(
                    !(f.is_open)(&s),
                    "{} opened by the {} without an organization",
                    f.name,
                    opening.name()
                );
            }
            // Both at once.
            let mut i = input();
            i.workspace_policy = Some(f.open.clone());
            i.project_policy = Some(f.open.clone());
            assert!(!(f.is_open)(&freeze(&i).unwrap()), "{}", f.name);
        }
        // `repoAgentConfig`, which can never be open in this wave.
        for opening in [Tier::Workspace, Tier::Project] {
            let mut i = input();
            opening.set(
                &mut i,
                Some(r#"{"filesystem":{"repoAgentConfig":"allow"}}"#),
            );
            let s = freeze(&i).unwrap();
            assert_eq!(s.filesystem.repo_agent_config, RepoAgentConfig::Ignore);
        }
    }

    #[test]
    fn no_organization_policy_a_tier_opens_a_field_the_agent_asks_for_it_fails() {
        for f in all_fields()
            .iter()
            .filter(|f| f.closed_without_organization)
        {
            for opening in [Tier::Workspace, Tier::Project] {
                let i = asking(f, |t| (t == opening).then(|| f.open.clone()));
                let r = freeze(&i);
                assert_ceiling(&r, &format!("{} asked, {} opens", f.name, opening.name()));
                assert!(r.unwrap_err().text.contains("organization"), "{}", f.name);
            }
        }
        for opening in [Tier::Workspace, Tier::Project] {
            let mut i = input();
            opening.set(
                &mut i,
                Some(r#"{"filesystem":{"repoAgentConfig":"allow"}}"#),
            );
            i.agent.policy = Some(r#"{"filesystem":{"repoAgentConfig":"allow"}}"#.to_owned());
            assert_ceiling(&freeze(&i), "repoAgentConfig asked");
        }
    }

    #[test]
    fn the_organization_opens_a_field_the_agent_sets_nothing_gets_the_baseline() {
        for f in all_fields()
            .iter()
            .filter(|f| f.closed_without_organization)
        {
            let mut i = input();
            i.organization_policy = Some(f.open.clone());
            let s = freeze(&i).unwrap_or_else(|e| panic!("{}: {e}", f.name));
            assert!(!(f.is_open)(&s), "{}: a ceiling grants nothing", f.name);
            // The control: the agent asks for it and it is open.
            let s = freeze(&asking(f, |t| {
                (t == Tier::Organization).then(|| f.open.clone())
            }))
            .unwrap_or_else(|e| panic!("{}: {e}", f.name));
            assert!((f.is_open)(&s), "{}", f.name);
        }
        let mut i = input();
        i.organization_policy = Some(r#"{"filesystem":{"repoAgentConfig":"allow"}}"#.to_owned());
        assert_eq!(
            freeze(&i).unwrap().filesystem.repo_agent_config,
            RepoAgentConfig::Ignore
        );
    }

    #[test]
    fn a_tier_that_sets_nothing_sets_no_limit_on_a_list_or_a_number() {
        // Organization unset: the lists and numbers are open to the agent, inside the workspace
        // and the project. Fields without an installation maximum (like maxProcesses) can be set
        // by the agent even with no tier.
        let mut i = input();
        i.agent.tools = vec!["fs.read".to_owned(), "fs.write".to_owned()];
        i.agent.policy = Some(
            r#"{"tools":{"mcpServers":["docs"]},"limits":{"maxProcesses":512},"subagents":{"maxDepth":0}}"#
                .to_owned(),
        );
        let s = freeze(&i).unwrap();
        assert_eq!(s.tools.allow.len(), 2);
        assert_eq!(s.tools.mcp_servers, vec!["docs".to_owned()]);
        assert_eq!(s.limits.max_processes, 512);
        assert_eq!(s.subagents.max_depth, 0);
    }

    #[test]
    fn an_organization_that_sets_a_list_limits_the_request_to_it() {
        let mut i = input();
        i.organization_policy = Some(r#"{"tools":{"allow":["fs.write"]}}"#.to_owned());
        // The agent has fs.read, which the organization does not allow.
        let r = freeze(&i);
        assert_ceiling(&r, "tools.allow of the organization");
        assert!(r.unwrap_err().text.contains("organization"));
        i.agent.tools = vec!["fs.write".to_owned()];
        assert!(freeze(&i).is_ok(), "control");
    }

    #[test]
    fn ports_are_compared_as_a_set_and_the_entry_as_a_whole() {
        let mut i = input();
        i.organization_policy = Some(
            r#"{"network":{"allow":[{"host":"api.anthropic.com","ports":[8443,443,443]}]}}"#
                .to_owned(),
        );
        i.agent.policy = Some(
            r#"{"network":{"allow":[{"host":"api.anthropic.com","ports":[443,8443]}]}}"#.to_owned(),
        );
        let s = freeze(&i).unwrap();
        assert_eq!(s.network.allow[0].ports, vec![443, 8443]);
        // Only one of the two ports is not an element of the ceiling.
        i.agent.policy = Some(
            r#"{"network":{"allow":[{"host":"api.anthropic.com","ports":[443]}]}}"#.to_owned(),
        );
        assert_ceiling(&freeze(&i), "an entry is compared as a whole");
    }

    #[test]
    fn a_shell_mode_looser_than_a_tier_fails_and_a_stricter_one_is_inside() {
        let mode = |m: &str| format!(r#"{{"shell":{{"mode":"{m}"}}}}"#);
        for (tier, agent, ok) in [
            ("allowlist", "approval", false),
            ("deny", "allowlist", false),
            ("deny", "approval", false),
            ("approval", "allowlist", true),
            ("approval", "deny", true),
            ("allowlist", "deny", true),
        ] {
            let mut i = input();
            i.organization_policy = Some(mode("approval"));
            i.workspace_policy = Some(mode(tier));
            i.agent.policy = Some(mode(agent));
            assert_eq!(freeze(&i).is_ok(), ok, "{tier} {agent}");
        }
    }

    #[test]
    fn deny_lists_union_over_the_tiers() {
        let mut i = input();
        i.organization_policy = Some(r#"{"filesystem":{"deny":["/a"]}}"#.to_owned());
        i.workspace_policy = Some(r#"{"filesystem":{"deny":["/b"]}}"#.to_owned());
        i.project_policy = Some(r#"{"tools":{"deny":["fs.write"]}}"#.to_owned());
        i.agent.policy = Some(r#"{"filesystem":{"deny":["/c"]}}"#.to_owned());
        let s = freeze(&i).unwrap();
        assert_eq!(s.filesystem.deny, vec!["/a", "/b", "/c"]);
        assert_eq!(s.tools.deny, vec!["fs.write".to_owned()]);
    }

    // ---- the task

    #[test]
    fn a_task_timeout_above_a_ceiling_fails() {
        for t in TIERS {
            let mut i = input();
            t.set(&mut i, Some(r#"{"limits":{"wallClockSeconds":600}}"#));
            let r = freeze(&i);
            assert_ceiling(&r, t.name());
            assert!(r.unwrap_err().text.contains("task"));
            // The control: a task that fits.
            i.task.timeout_ms = Some(600_000);
            assert_eq!(freeze(&i).unwrap().limits.wall_clock_seconds, 600);
        }
    }

    #[test]
    fn an_approval_timeout_of_the_task_above_a_ceiling_fails() {
        for t in TIERS {
            let mut i = input();
            t.set(&mut i, Some(r#"{"shell":{"approvalTimeoutSeconds":600}}"#));
            assert_ceiling(&freeze(&i), t.name());
            i.task.approval_timeout_ms = Some(600_000);
            assert_eq!(freeze(&i).unwrap().shell.approval_timeout_seconds, 600);
        }
    }

    #[test]
    fn an_agent_timeout_above_a_ceiling_fails_even_when_the_task_is_lower() {
        let mut i = input();
        i.workspace_policy = Some(r#"{"limits":{"wallClockSeconds":600}}"#.to_owned());
        i.task.timeout_ms = Some(300_000);
        i.agent.policy = Some(r#"{"limits":{"wallClockSeconds":900}}"#.to_owned());
        let r = freeze(&i);
        assert_ceiling(&r, "the agent asked for more than the ceiling");
        assert!(r.unwrap_err().text.contains("agent"));
    }

    // ---- the three deny cases

    #[test]
    fn a_tool_in_the_deny_list_of_any_tier_fails() {
        for t in TIERS {
            let mut i = input();
            t.set(&mut i, Some(r#"{"tools":{"deny":["fs.read"]}}"#));
            assert_ceiling(&freeze(&i), t.name());
            // The control: the tier denies another tool, which stays in the snapshot.
            t.set(&mut i, Some(r#"{"tools":{"deny":["fs.write"]}}"#));
            assert_eq!(freeze(&i).unwrap().tools.deny, vec!["fs.write".to_owned()]);
        }
    }

    #[test]
    fn a_tool_in_the_deny_list_of_the_agent_itself_fails() {
        let mut i = input();
        i.agent.policy = Some(r#"{"tools":{"deny":["fs.read"]}}"#.to_owned());
        assert_ceiling(&freeze(&i), "agent deny");
    }

    #[test]
    fn agent_delegate_fails_when_a_tier_forbids_subagents() {
        for t in TIERS {
            let mut i = input();
            i.agent.tools = vec!["fs.read".to_owned(), "agent.delegate".to_owned()];
            t.set(&mut i, Some(r#"{"subagents":{"allowed":false}}"#));
            assert_ceiling(&freeze(&i), t.name());
            // Controls: the tier allows subagents; or the agent does not ask for delegation.
            t.set(&mut i, Some(r#"{"subagents":{"allowed":true}}"#));
            assert!(freeze(&i).unwrap().subagents.allowed);
            i.agent.tools = vec!["fs.read".to_owned()];
            t.set(&mut i, Some(r#"{"subagents":{"allowed":false}}"#));
            assert!(!freeze(&i).unwrap().subagents.allowed);
        }
    }

    #[test]
    fn shell_exec_fails_while_the_final_shell_mode_is_deny() {
        let mut i = input();
        i.agent.tools = vec!["shell.exec".to_owned()];
        // The baseline is deny and the agent sets no mode.
        assert_ceiling(&freeze(&i), "no mode");
        // The organization opens the mode and the agent sets nothing: still deny.
        i.organization_policy = Some(r#"{"shell":{"mode":"allowlist"}}"#.to_owned());
        assert_ceiling(&freeze(&i), "a ceiling grants nothing");
        // The agent asks for the mode: open, and the tool is in the snapshot.
        i.agent.policy = Some(r#"{"shell":{"mode":"allowlist"}}"#.to_owned());
        let s = freeze(&i).unwrap();
        assert_eq!(s.shell.mode, ShellMode::Allowlist);
        assert!(s.tools.allow.iter().any(|t| t == "shell.exec"));
        // A tier that closes it again.
        i.project_policy = Some(r#"{"shell":{"mode":"deny"}}"#.to_owned());
        assert_ceiling(&freeze(&i), "the project denies");
    }

    #[test]
    fn subagent_depth_above_one_fails_from_every_source_and_the_boundary_holds() {
        let depth = |n: u32| format!(r#"{{"subagents":{{"maxDepth":{n}}}}}"#);
        // 2 fails in each tier and in the agent, naming the field and the source.
        for t in TIERS {
            let mut i = input();
            t.set(&mut i, Some(&depth(2)));
            let r = freeze(&i);
            assert_ceiling(&r, t.name());
            let text = r.unwrap_err().text;
            assert!(
                text.contains("subagents.maxDepth") && text.contains(t.name()),
                "{text}"
            );
            // 1 passes.
            t.set(&mut i, Some(&depth(1)));
            assert_eq!(freeze(&i).unwrap().subagents.max_depth, 1, "{}", t.name());
            // 0 passes and narrows.
            t.set(&mut i, Some(&depth(0)));
            assert_eq!(freeze(&i).unwrap().subagents.max_depth, 0, "{}", t.name());
        }
        let mut i = input();
        i.agent.policy = Some(depth(2));
        let r = freeze(&i);
        assert_ceiling(&r, "agent");
        let text = r.unwrap_err().text;
        assert!(
            text.contains("subagents.maxDepth") && text.contains("agent"),
            "{text}"
        );
        i.agent.policy = Some(depth(1));
        assert_eq!(freeze(&i).unwrap().subagents.max_depth, 1);
        // Far above, and the largest value a policy holds.
        for n in [3, 100, u32::MAX] {
            i.agent.policy = Some(depth(n));
            assert_ceiling(&freeze(&i), "above");
        }
        // Unset: the baseline.
        assert_eq!(freeze(&input()).unwrap().subagents.max_depth, 1);
    }

    #[test]
    fn a_depth_below_the_ceiling_of_a_tier_is_still_compared() {
        // The tier says 0; the agent asks for 1: wider than the tier, inside the cap.
        for t in TIERS {
            let mut i = input();
            t.set(&mut i, Some(r#"{"subagents":{"maxDepth":0}}"#));
            i.agent.policy = Some(r#"{"subagents":{"maxDepth":1}}"#.to_owned());
            let r = freeze(&i);
            assert_ceiling(&r, t.name());
            assert!(r.unwrap_err().text.contains(t.name()));
            // A tier of 0 and nothing asked: 0.
            i.agent.policy = None;
            assert_eq!(freeze(&i).unwrap().subagents.max_depth, 0);
        }
    }

    // ---- a policy that does not parse, and the values

    #[test]
    fn a_policy_that_does_not_parse_fails_for_every_source() {
        for bad in [
            r#"{"unknown":1}"#,
            "not json",
            "null",
            r#"{"limits":{"memoryMb":"1"}}"#,
        ] {
            for t in TIERS {
                let mut i = input();
                t.set(&mut i, Some(bad));
                let r = freeze(&i);
                assert_ceiling(&r, &format!("{} {bad}", t.name()));
                assert!(r.unwrap_err().text.contains(t.name()));
            }
            let mut i = input();
            i.agent.policy = Some(bad.to_owned());
            let r = freeze(&i);
            assert_ceiling(&r, bad);
            assert!(r.unwrap_err().text.contains("agent"));
        }
    }

    #[test]
    fn a_stored_agent_policy_with_tools_allow_does_not_parse() {
        let mut i = input();
        i.agent.policy = Some(r#"{"tools":{"allow":["fs.read"]}}"#.to_owned());
        assert_ceiling(&freeze(&i), "agent tools.allow");
        // The same text is a legal policy of a tier.
        let mut i = input();
        i.workspace_policy = Some(r#"{"tools":{"allow":["fs.read"]}}"#.to_owned());
        assert!(freeze(&i).is_ok());
    }

    #[test]
    fn a_bad_value_in_any_source_fails_and_never_reaches_the_snapshot() {
        // A deny path that is relative would be unioned straight into the snapshot.
        for t in TIERS {
            let mut i = input();
            t.set(&mut i, Some(r#"{"filesystem":{"deny":["relative"]}}"#));
            assert_ceiling(&freeze(&i), t.name());
        }
        let mut i = input();
        i.agent.policy = Some(r#"{"filesystem":{"readOnly":["relative"]}}"#.to_owned());
        assert_ceiling(&freeze(&i), "agent");
        // An invalid tool name of the agent is caught by the check of the snapshot.
        let mut i = input();
        i.agent.tools = vec!["Not A Tool".to_owned()];
        assert_ceiling(&freeze(&i), "tool name");
    }

    #[test]
    fn a_failure_text_names_the_field_and_holds_no_value() {
        let mut i = input();
        i.agent.policy = Some(
            r#"{"network":{"allow":[{"host":"leak-zz9.example.com","ports":[443]}]},"filesystem":{"readOnly":["/leak-zz9"]}}"#
                .to_owned(),
        );
        let t = freeze(&i).unwrap_err().text;
        assert!(
            t.contains("filesystem.readOnly") && t.contains("organization"),
            "{t}"
        );
        assert!(!t.contains("zz9"), "{t}");
        for bad in [
            r#"{"filesystem":{"deny":["leak-zz9"]}}"#,
            r#"{"filesystem":{"readOnly":["leak-zz9"]}}"#,
            r#"{"x-leak-zz9":1}"#,
        ] {
            let mut i = input();
            i.project_policy = Some(bad.to_owned());
            let t = freeze(&i).map(|_| ()).unwrap_err().text;
            assert!(!t.contains("zz9"), "{t}");
        }
    }

    // ---- step 5: the finished snapshot against a tier, on its own

    /// A snapshot with non-empty deny lists and subagents closed, so that each field can be
    /// made wider by hand.
    fn tight_snapshot() -> PolicySnapshot {
        let mut i = input();
        i.agent.policy = Some(
            r#"{"filesystem":{"deny":["/x"]},"tools":{"deny":["fs.write"]},"subagents":{"allowed":false,"maxDepth":0}}"#
                .to_owned(),
        );
        freeze(&i).unwrap()
    }

    #[test]
    fn a_snapshot_is_inside_the_tier_that_is_made_of_itself() {
        let s = tight_snapshot();
        assert_eq!(outside_tier(&snapshot_layer(&s), &snapshot_layer(&s)), None);
        assert!(check_finished(&s, &[("project", &snapshot_layer(&s))]).is_ok());
    }

    #[test]
    fn a_snapshot_made_wider_by_hand_in_any_field_is_refused() {
        macro_rules! cases {
            ($($field:literal, |$s:ident| $edit:expr;)+) => {
                vec![$(($field, Box::new(|$s: &mut PolicySnapshot| { $edit; }) as Box<dyn Fn(&mut PolicySnapshot)>)),+]
            };
        }
        let extra = || NetworkAllow {
            host: "extra.example.com".to_owned(),
            ports: vec![443],
        };
        let cases = cases! {
            "filesystem.readOnly", |s| s.filesystem.read_only.push("/y".into());
            "filesystem.deny", |s| s.filesystem.deny.clear();
            "filesystem.repoAgentConfig", |s| s.filesystem.repo_agent_config = RepoAgentConfig::Allow;
            "network.allow", |s| s.network.allow.push(extra());
            "network.allow", |s| s.network.allow[0].ports.push(8443);
            "network.allowIpLiterals", |s| s.network.allow_ip_literals = true;
            "network.allowPrivateRanges", |s| s.network.allow_private_ranges = true;
            "network.allowPlainHttp", |s| s.network.allow_plain_http = true;
            "shell.mode", |s| s.shell.mode = ShellMode::Approval;
            "shell.mode", |s| s.shell.mode = ShellMode::Allowlist;
            "shell.allow", |s| s.shell.allow.push(vec!["ls".into()]);
            "shell.approvalTimeoutSeconds", |s| s.shell.approval_timeout_seconds += 1;
            "tools.allow", |s| s.tools.allow.push("fs.write".into());
            "tools.deny", |s| s.tools.deny.clear();
            "tools.mcpServers", |s| s.tools.mcp_servers.push("extra".into());
            "subagents.allowed", |s| s.subagents.allowed = true;
            "subagents.maxDepth", |s| s.subagents.max_depth += 1;
            "limits.wallClockSeconds", |s| s.limits.wall_clock_seconds += 1;
            "limits.toolCallTimeoutSeconds", |s| s.limits.tool_call_timeout_seconds += 1;
            "limits.memoryMb", |s| s.limits.memory_mb += 1;
            "limits.maxProcesses", |s| s.limits.max_processes += 1;
            "limits.cpuCores", |s| s.limits.cpu_cores += 1;
            "limits.maxFileBytes", |s| s.limits.max_file_bytes += 1;
            "limits.maxEventBytes", |s| s.limits.max_event_bytes += 1;
            "limits.maxEvents", |s| s.limits.max_events += 1;
            "limits.maxArtifactBytes", |s| s.limits.max_artifact_bytes += 1;
            "limits.maxPolicyDenials", |s| s.limits.max_policy_denials += 1;
        };
        let base = tight_snapshot();
        let tier = snapshot_layer(&base);
        for (field, edit) in cases {
            let mut s = base.clone();
            edit(&mut s);
            assert_eq!(
                outside_tier(&snapshot_layer(&s), &tier),
                Some(field),
                "{field}"
            );
            let r = check_finished(&s, &[("workspace", &tier)]);
            let f = r.unwrap_err();
            assert_eq!(f.code, ErrorCode::ValidationPolicyCeiling);
            assert!(
                f.text.contains(field) && f.text.contains("workspace"),
                "{}",
                f.text
            );
        }
    }

    #[test]
    fn t12b23u_above_installation_maximum_is_refused_at_submit() {
        // 3,600,001 ms and 4,097 MB are refused (the values that pass are in `t12b25au_`).
        let mut i = input();
        i.task.timeout_ms = Some(3_600_001);
        let r = freeze(&i);
        assert_ceiling(&r, "limits.wallClockSeconds at installation");

        let mut i = input();
        i.agent.policy = Some(r#"{"limits":{"memoryMb":4097}}"#.to_owned());
        let r = freeze(&i);
        assert_ceiling(&r, "limits.memoryMb at installation");
    }

    #[test]
    fn t12b25au_exactly_at_the_installation_maximum_passes() {
        let mut i = input();
        i.task.timeout_ms = Some(3_600_000);
        let s = freeze(&i).unwrap();
        assert_eq!(s.limits.wall_clock_seconds, 3600);

        let mut i = input();
        i.agent.policy = Some(r#"{"limits":{"memoryMb":4096}}"#.to_owned());
        let s = freeze(&i).unwrap();
        assert_eq!(s.limits.memory_mb, 4096);
    }

    #[test]
    fn t12b23u_snapshot_above_installation_maximum_is_refused_at_step_5() {
        // Hand-made snapshot with limits above the maximum.
        let mut s = tight_snapshot();
        s.limits.wall_clock_seconds = 3601;
        let r = check_finished(&s, &[("workspace", &PolicyLayer::default())]);
        assert!(r.is_err());
        assert!(r.unwrap_err().text.contains("installation"));

        let mut s = tight_snapshot();
        s.limits.memory_mb = 4097;
        let r = check_finished(&s, &[("workspace", &PolicyLayer::default())]);
        assert!(r.is_err());
        assert!(r.unwrap_err().text.contains("installation"));
    }

    #[test]
    fn t9a_both_above_installation_maximum() {
        // Both wallClockSeconds and memoryMb above maximum.
        let mut i = input();
        i.task.timeout_ms = Some(3_600_001);
        i.agent.policy = Some(r#"{"limits":{"memoryMb":4097}}"#.to_owned());
        let r = freeze(&i);
        // The agent is checked before the task: its memory is the first refusal.
        assert_ceiling(&r, "limits.memoryMb at installation");
    }

    #[test]
    fn t9a_organization_ceiling_above_installation_maximum() {
        // Organization ceiling above the maximum, agent asks for the ceiling.
        let mut i = input();
        i.organization_policy =
            Some(r#"{"limits":{"wallClockSeconds":5000,"memoryMb":8192}}"#.to_owned());
        i.agent.policy = Some(r#"{"limits":{"wallClockSeconds":5000}}"#.to_owned());
        i.task = TaskInput {
            timeout_ms: None,
            approval_timeout_ms: None,
        };
        let r = freeze(&i);
        // The agent asks for 5000 s, inside the organization ceiling, above the maximum of 3600 s.
        assert_ceiling(&r, "limits.wallClockSeconds at installation");
    }

    #[test]
    fn the_check_of_the_finished_snapshot_does_not_use_merge() {
        // A tier that sets a list that `merge` would intersect: the check reads the snapshot
        // against it directly. A hand-made snapshot with a host that the tier lacks is refused
        // although no merge ran.
        let mut s = tight_snapshot();
        s.network.allow.push(NetworkAllow {
            host: "other.example.com".to_owned(),
            ports: vec![80],
        });
        let tier = PolicyLayer {
            network_allow: Some(vec![NetworkAllow {
                host: "api.anthropic.com".to_owned(),
                ports: vec![443],
            }]),
            ..PolicyLayer::default()
        };
        assert_eq!(
            outside_tier(&snapshot_layer(&s), &tier),
            Some("network.allow")
        );
        // Ports are normalised on both sides.
        let mut s = tight_snapshot();
        s.network.allow[0].ports = vec![443, 443];
        let tier = PolicyLayer {
            network_allow: Some(vec![NetworkAllow {
                host: "api.anthropic.com".to_owned(),
                ports: vec![443],
            }]),
            ..PolicyLayer::default()
        };
        assert_eq!(outside_tier(&snapshot_layer(&s), &tier), None);
    }

    #[test]
    fn the_organization_tier_is_filled_before_the_check_of_the_snapshot() {
        // With no organization policy the filled tier holds the baseline: a snapshot that opens a
        // flag is outside it.
        let base = baseline("api.anthropic.com");
        let org = fill(PolicyLayer::default(), &organization_baseline(&base));
        assert_eq!(org.allow_private_ranges, Some(false));
        assert_eq!(org.shell_mode, Some(ShellMode::Deny));
        assert_eq!(org.repo_agent_config, Some(RepoAgentConfig::Ignore));
        assert_eq!(org.read_only, Some(Vec::new()));
        assert_eq!(org.tools_allow, None);
        assert_eq!(org.shell_allow, None);
        assert_eq!(org.mcp_servers, None);
        assert_eq!(org.limits, LimitsLayer::default());
        let mut s = tight_snapshot();
        s.network.allow_private_ranges = true;
        assert_eq!(
            check_finished(&s, &[("organization", &org)])
                .unwrap_err()
                .code,
            ErrorCode::ValidationPolicyCeiling
        );
    }

    // ---- check_values, for the route that creates an agent

    #[test]
    fn check_values_accepts_what_freeze_accepts_and_names_the_field_it_refuses() {
        assert!(check_values(&PolicyLayer::default()).is_ok());
        let ok = layer::parse(
            r#"{"filesystem":{"repoAgentConfig":"allow","readOnly":["/a"]}}"#,
            Source::Tier,
        );
        assert!(ok.is_ok());
        let bad = PolicyLayer {
            read_only: Some(vec!["relative".to_owned()]),
            ..PolicyLayer::default()
        };
        assert_eq!(check_values(&bad).unwrap_err().field, "filesystem.readOnly");
    }
}

//! The agent registry (docs/specs/WB-011-tasks.md 2.2, 2.7; `docs/p0/02` section 3): the creation of
//! an agent definition, its two reads and the framework list. The creation is the only caller of the
//! writer of `wb_store::agents` (CI-03). Every check that needs no database is `check`, a pure
//! function, so the rules of 422 are tested without a pool.

use serde_json::{Value, json};
use uuid::Uuid;
use wb_domain::adapter::{AdapterHealth, HealthStatus};
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_domain::ids::{AgentDefinitionId, OrganizationId, ProjectId, UserId, WorkspaceId};
use wb_domain::values::AgentFrameworkId;
use wb_store::StoreError;
use wb_store::audit::NewAudit;

use crate::api::dto::{
    AgentDefinitionDto, AgentFrameworkDto, CreateAgentDefinitionRequest, DefaultPolicy, PolicyTools,
};
use crate::api::error::ApiError;
use crate::api::extract::rfc3339;
use crate::api::guard;
use crate::api::routes::Permission;
use crate::api::state::{AppState, Caller};
use crate::api::validate;
use crate::policy::layer::{self, PolicyParseError, Source};

type AgentRow = wb_store::agents::AgentDefinitionRow;
type ScopeChain = wb_store::projects::ScopeChain;
type ScopeRef = wb_store::projects::ScopeRef;

const FRAMEWORK_MESSAGE: &str = "the framework is not known or not enabled";

/// What a creation stores, after every check that needs no database.
#[derive(Debug, PartialEq)]
struct Checked {
    name: String,
    framework: AgentFrameworkId,
    prompt_template: String,
    tools: Value,
    output_schema: Option<Value>,
    /// The SERIALIZED typed policy, an object: never the text of the request (serde reads a JSON
    /// array as a struct, so the text can say what the typed value does not).
    default_policy: Option<Value>,
    model: Option<String>,
}

/// No string or key of the value holds a NUL: `jsonb` refuses `\u0000`, which would answer 500.
pub(crate) fn has_nul(v: &Value) -> bool {
    match v {
        Value::String(s) => s.contains('\0'),
        Value::Array(a) => a.iter().any(has_nul),
        Value::Object(o) => o.iter().any(|(k, v)| k.contains('\0') || has_nul(v)),
        _ => false,
    }
}

/// The 422 of a policy that is refused: the path of the field, never a value.
fn policy_error(e: PolicyParseError) -> ApiError {
    let field = if e.field == "defaultPolicy" {
        "defaultPolicy".to_owned()
    } else {
        format!("defaultPolicy.{}", e.field)
    };
    ApiError::unprocessable(&field, "the policy is not valid")
}

/// The policy of the request, checked by the one parser that `freeze` uses (`layer::parse`, with
/// `Source::Agent`: shape of every level, unknown keys, `tools.allow`, the values of
/// `docs/p0/08` section 3), and the value to store. `raw` is the policy as the client sent it, `typed`
/// what serde made of it: a nested array such as `{"network":[null,true,true,true]}` reads as a
/// struct for serde, so only the raw value can show it. It is refused with 422, and what is stored
/// is the serialized `typed`, an object, never the text of the request.
fn checked_policy(
    raw: Option<&Value>,
    typed: Option<&DefaultPolicy>,
) -> Result<Option<Value>, ApiError> {
    let shape = || {
        policy_error(PolicyParseError {
            field: "defaultPolicy",
        })
    };
    // `null` reads as unset. A raw value and a typed one that disagree on presence cannot come
    // from the handler: refuse, so that a wiring fault never stores a policy that was not checked.
    let (raw, typed) = match (raw.filter(|v| !v.is_null()), typed) {
        (None, None) => return Ok(None),
        (Some(raw), Some(typed)) => (raw, typed),
        _ => return Err(shape()),
    };
    layer::parse(&raw.to_string(), Source::Agent).map_err(policy_error)?;
    // A struct made of options and serialized with `skip_serializing_if`: always an object.
    let stored = serde_json::to_value(typed).map_err(|_| ApiError::internal())?;
    if !stored.is_object() || has_nul(&stored) {
        return Err(shape());
    }
    Ok(Some(stored))
}

/// The platform tool names, by the same check that `freeze` makes on the tools of the agent
/// (`PolicySnapshot::validate`, reached through `layer_of`): no second copy of the pattern.
fn checked_tools(tools: &[String]) -> Result<Value, ApiError> {
    let probe = DefaultPolicy {
        tools: Some(PolicyTools {
            allow: Some(tools.to_vec()),
            ..PolicyTools::default()
        }),
        ..DefaultPolicy::default()
    };
    layer::layer_of(&probe, Source::Tier)
        .map_err(|_| ApiError::unprocessable("tools", "a tool name is not a platform tool name"))?;
    Ok(json!(tools))
}

/// 400 for a field of the wrong shape or size, then 422 for a value that breaks a rule of the
/// definition. `raw_policy` is `defaultPolicy` of the body as sent (see `checked_policy`).
fn check(
    req: &CreateAgentDefinitionRequest,
    raw_policy: Option<&Value>,
) -> Result<Checked, ApiError> {
    let name = validate::name("name", &req.name)?;
    validate::prompt_template("promptTemplate", &req.prompt_template)?;
    if req.output_schema.as_ref().is_some_and(|v| !v.is_object()) {
        return Err(ApiError::invalid(
            Some("outputSchema"),
            "must be a JSON Schema object",
        ));
    }
    let model = req
        .model
        .as_deref()
        .map(|m| validate::name("model", m))
        .transpose()?;
    let framework = AgentFrameworkId::parse(&req.framework_id)
        .map_err(|_| ApiError::unprocessable("frameworkId", FRAMEWORK_MESSAGE))?;
    let tools = checked_tools(&req.tools)?;
    if req.output_schema.as_ref().is_some_and(has_nul) {
        return Err(ApiError::unprocessable(
            "outputSchema",
            "the schema holds a character that cannot be stored",
        ));
    }
    Ok(Checked {
        name,
        framework,
        prompt_template: req.prompt_template.clone(),
        tools,
        output_schema: req.output_schema.clone(),
        default_policy: checked_policy(raw_policy, req.default_policy.as_ref())?,
        model,
    })
}

/// The lost race for a version number is the 409 of 2.2; any other store error is what it is.
fn creation_error(e: StoreError) -> ApiError {
    match e {
        StoreError::UniqueViolation { constraint }
            if constraint == wb_store::agents::VERSION_CONSTRAINT =>
        {
            ApiError::creation_conflict()
        }
        other => other.into(),
    }
}

/// `POST /projects/{projectId}/agent-definitions` (`agent.edit`). `chain` is the project's, from
/// the guard: the organization and workspace ids come from it, never from the body. 201 data is
/// the stored row. 422: unknown or disabled framework, invalid tool name, invalid `defaultPolicy`.
/// 409 `conflict.concurrent_change`: another creation of the name took the version number.
pub async fn create(
    state: &AppState,
    caller: &Caller,
    chain: &ScopeChain,
    req: &CreateAgentDefinitionRequest,
    raw_policy: Option<&Value>,
) -> Result<AgentRow, ApiError> {
    let checked = check(req, raw_policy)?;
    let (Some(workspace), Some(project)) = (chain.workspace_id, chain.project_id) else {
        return Err(ApiError::internal_logged(
            "agent create without a project scope",
        ));
    };
    let mut conn = state.db.client().await?;
    let enabled =
        wb_store::agents::get_framework_enabled(&conn, checked.framework.as_str()).await?;
    if enabled != Some(true) {
        return Err(ApiError::unprocessable("frameworkId", FRAMEWORK_MESSAGE));
    }
    let tx = wb_store::db::begin(&mut conn).await?;
    let new = wb_store::agents::NewAgentDefinition {
        organization_id: chain.organization_id,
        workspace_id: workspace,
        project_id: project,
        name: &checked.name,
        framework_id: checked.framework.as_str(),
        prompt_template: &checked.prompt_template,
        tools: &checked.tools,
        output_schema: checked.output_schema.as_ref(),
        default_policy: checked.default_policy.as_ref(),
        model: checked.model.as_deref(),
        created_by: caller.user_id,
    };
    // On an error the transaction is dropped, which rolls it back.
    let row = wb_store::agents::insert_agent_definition(&tx, &new)
        .await
        .map_err(creation_error)?;
    // Name, version and project only: no prompt, no policy value (docs/p0/08 section 12).
    wb_store::audit::append(
        &tx,
        &NewAudit {
            organization_id: Some(row.organization_id),
            actor_type: ActorType::User,
            actor_id: Some(caller.user_id),
            action: "agent_definition.created",
            target_type: "agent_definition",
            target_id: Some(row.id.to_string()),
            outcome: AuditOutcome::Success,
            correlation_id: caller.request_id,
            details: json!({
                "name": row.name,
                "version": row.version,
                "projectId": project.to_string(),
            }),
            client_ip: caller.client_ip,
        },
    )
    .await?;
    wb_store::db::commit(tx).await?;
    Ok(row)
}

/// `GET /agent-definitions/{id}` (`scope.read`). The scope is the deepest one the stored row names,
/// never a parameter; a row that does not exist and one the caller cannot read answer the same 404.
pub async fn get(state: &AppState, caller: &Caller, id: Uuid) -> Result<AgentRow, ApiError> {
    let conn = state.db.client().await?;
    let row = wb_store::agents::get_agent_definition(&conn, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    drop(conn);
    let scope = match (row.project_id, row.workspace_id) {
        (Some(project), _) => ScopeRef::Project(project),
        (None, Some(workspace)) => ScopeRef::Workspace(workspace),
        (None, None) => ScopeRef::Organization(row.organization_id),
    };
    guard::check_scope(state, caller, Permission::ScopeRead, None, scope).await?;
    Ok(row)
}

/// `GET /projects/{projectId}/agent-definitions` after the guard: `project` is from the chain.
pub async fn list(
    state: &AppState,
    project: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<AgentRow>, ApiError> {
    let conn = state.db.client().await?;
    Ok(wb_store::agents::list_agent_definitions(&conn, project, after, limit).await?)
}

/// How good a health word is: the best one of the nodes is the one of the framework.
fn rank(h: HealthStatus) -> u8 {
    match h {
        HealthStatus::Healthy => 3,
        HealthStatus::Degraded => 2,
        HealthStatus::Unavailable => 1,
    }
}

/// The best health of the capability values of one adapter, `healthy`, then `degraded`, then
/// `unavailable`, and `unknown` when there is none. A value that does not parse as `AdapterHealth`,
/// or that says it is the adapter of another framework, counts as `unknown`, so it never lifts the
/// result and never fails the list.
fn best_health(id: &AgentFrameworkId, values: &[&Value]) -> &'static str {
    values
        .iter()
        .filter_map(|v| serde_json::from_value::<AdapterHealth>((*v).clone()).ok())
        .filter(|h| &h.framework_id == id)
        .map(|h| h.status)
        .max_by_key(|s| rank(*s))
        .map_or("unknown", |s| s.as_str())
}

/// `GET /agent-frameworks` (`authenticated`): one row per framework and its health on the online
/// nodes that `caller` can see (the predicate of `GET /nodes`). Two statements for a page.
pub async fn list_frameworks(
    state: &AppState,
    caller: &Caller,
    after: Option<&str>,
    limit: i64,
) -> Result<Vec<AgentFrameworkDto>, ApiError> {
    let conn = state.db.client().await?;
    let rows = wb_store::agents::list_frameworks(&conn, after, limit).await?;
    let keys: Vec<String> = rows.iter().map(|r| format!("adapter/{}", r.id)).collect();
    let caps = wb_store::agents::list_adapter_capabilities(&conn, caller.user_id, &keys).await?;
    rows.into_iter()
        .map(|r| {
            let id = AgentFrameworkId::parse(&r.id)
                .map_err(|_| ApiError::internal_logged("stored framework id is not valid"))?;
            let key = format!("adapter/{}", r.id);
            let values: Vec<&Value> = caps
                .iter()
                .filter(|(k, _)| *k == key)
                .map(|(_, v)| v)
                .collect();
            Ok(AgentFrameworkDto {
                health: best_health(&id, &values).to_owned(),
                id,
                display_name: r.display_name,
                enabled: r.enabled,
            })
        })
        .collect()
}

/// The stored row as the response body. A stored value that does not read back is a stored-data
/// fault: 500, not a wrong body.
pub fn dto(r: &AgentRow) -> Result<AgentDefinitionDto, ApiError> {
    let fault = ApiError::internal_logged;
    Ok(AgentDefinitionDto {
        id: AgentDefinitionId::from_uuid(r.id),
        organization_id: OrganizationId::from_uuid(r.organization_id),
        workspace_id: r.workspace_id.map(WorkspaceId::from_uuid),
        project_id: r.project_id.map(ProjectId::from_uuid),
        name: r.name.clone(),
        version: u32::try_from(r.version).map_err(|_| fault("stored agent version"))?,
        framework_id: AgentFrameworkId::parse(&r.framework_id)
            .map_err(|_| fault("stored framework id"))?,
        prompt_template: r.prompt_template.clone(),
        tools: serde_json::from_value(r.tools.clone()).map_err(|_| fault("stored agent tools"))?,
        output_schema: r.output_schema.clone(),
        default_policy: r
            .default_policy
            .clone()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| fault("stored agent policy"))?,
        model: r.model.clone(),
        created_by: UserId::from_uuid(r.created_by),
        created_at: rfc3339(r.created_at)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(extra: Value) -> (CreateAgentDefinitionRequest, Value) {
        let mut body = json!({
            "name": "repo-analyst",
            "frameworkId": "claude-code",
            "promptTemplate": "Analyse the repository.",
            "tools": ["fs.read"],
        });
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        (serde_json::from_value(body.clone()).unwrap(), body)
    }

    fn run(extra: Value) -> Result<Checked, ApiError> {
        let (req, body) = request(extra);
        check(&req, body.get("defaultPolicy"))
    }

    /// `checked_policy` as the handler calls it: the raw value and what serde made of it (`None`
    /// when serde refuses it, which the real handler answers with a 400 before this point).
    fn stored_policy(raw: &Value) -> Result<Option<Value>, ApiError> {
        let typed = serde_json::from_value::<DefaultPolicy>(raw.clone()).ok();
        checked_policy(Some(raw), typed.as_ref())
    }

    fn field(e: &ApiError) -> (u16, &str, Option<&str>) {
        (e.status.as_u16(), e.code, e.field.as_deref())
    }

    #[test]
    fn a_valid_request_is_stored_as_given_with_the_trimmed_name() {
        let c = run(json!({"name": "  repo-analyst ", "model": " m1 "})).unwrap();
        assert_eq!(c.name, "repo-analyst");
        assert_eq!(c.model.as_deref(), Some("m1"));
        assert_eq!(c.framework.as_str(), "claude-code");
        assert_eq!(c.tools, json!(["fs.read"]));
        assert_eq!(c.default_policy, None);
        assert_eq!(c.output_schema, None);
    }

    #[test]
    fn shape_and_size_faults_are_400_with_the_field() {
        for (extra, f) in [
            (json!({"name": " "}), "name"),
            (json!({"promptTemplate": ""}), "promptTemplate"),
            (json!({"outputSchema": 5}), "outputSchema"),
            (json!({"outputSchema": [1]}), "outputSchema"),
            (json!({"model": ""}), "model"),
        ] {
            let e = run(extra.clone()).unwrap_err();
            assert_eq!(field(&e), (400, "input.invalid", Some(f)), "{extra}");
        }
    }

    #[test]
    fn a_bad_framework_id_or_tool_name_is_422() {
        for (extra, f) in [
            (json!({"frameworkId": "Claude Code"}), "frameworkId"),
            (json!({"frameworkId": "a\u{0}b"}), "frameworkId"),
            (json!({"frameworkId": ""}), "frameworkId"),
            (json!({"tools": ["Fs.Read"]}), "tools"),
            (json!({"tools": ["fs.read", ""]}), "tools"),
            (json!({"tools": ["a b"]}), "tools"),
            (json!({"tools": ["a\u{0}"]}), "tools"),
        ] {
            let e = run(extra.clone()).unwrap_err();
            assert_eq!(field(&e), (422, "input.unprocessable", Some(f)), "{extra}");
        }
        assert!(run(json!({"tools": []})).is_ok());
        assert!(run(json!({"tools": ["fs.read", "shell.exec", "platform.my-tool_2"]})).is_ok());
    }

    #[test]
    fn a_nul_in_the_output_schema_is_422_and_a_schema_object_is_kept() {
        let e = run(json!({"outputSchema": {"a": "x\u{0}"}})).unwrap_err();
        assert_eq!(
            field(&e),
            (422, "input.unprocessable", Some("outputSchema"))
        );
        let e = run(json!({"outputSchema": {"a\u{0}": 1}})).unwrap_err();
        assert_eq!(
            field(&e),
            (422, "input.unprocessable", Some("outputSchema"))
        );
        let schema = json!({"type": "object", "properties": {"n": {"type": "integer"}}});
        let c = run(json!({"outputSchema": schema.clone()})).unwrap();
        assert_eq!(c.output_schema, Some(schema));
    }

    /// The finding of 11A-T2: serde reads a nested array as a struct, so the typed request alone
    /// would store `{"network": {...three flags...}}`. The request is refused (422) and nothing is
    /// read from the array.
    #[test]
    fn a_nested_array_policy_is_refused_with_422_not_read_as_a_struct() {
        for policy in [
            json!({"network": [null, true, true, true]}),
            json!({"network": [null, true]}),
            json!({"limits": [1, 2, 3]}),
            json!({"shell": [null, [["ls"]], 5]}),
            json!({"network": {"allow": [["h", [443]]]}}),
        ] {
            // The typed request reads it: that is the gap the raw check closes.
            let (req, body) = request(json!({"defaultPolicy": policy.clone()}));
            if policy["network"].is_array() {
                assert!(req.default_policy.as_ref().unwrap().network.is_some());
            }
            let e = check(&req, body.get("defaultPolicy")).unwrap_err();
            assert_eq!(
                field(&e),
                (422, "input.unprocessable", Some("defaultPolicy")),
                "{policy}"
            );
        }
        // A top-level array never reaches the handler (`ApiBody::parse`), and as a field value:
        let e = stored_policy(&json!([])).unwrap_err();
        assert_eq!(
            field(&e),
            (422, "input.unprocessable", Some("defaultPolicy"))
        );
    }

    #[test]
    fn the_stored_policy_is_the_serialized_typed_object_not_the_request() {
        let sent = json!({
            "network": {"allowIpLiterals": false, "allow": [{"host": "h.example", "ports": [443]}]},
            "shell": null,
            "limits": {"memoryMb": 512},
        });
        let c = run(json!({"defaultPolicy": sent})).unwrap();
        let stored = c.default_policy.unwrap();
        assert!(stored.is_object());
        // `shell: null` reads as unset and is left out; every other key is kept.
        assert_eq!(
            stored,
            json!({
                "network": {"allow": [{"host": "h.example", "ports": [443]}], "allowIpLiterals": false},
                "limits": {"memoryMb": 512},
            })
        );
        // `null` and `{}`: nothing, and an empty object.
        assert_eq!(
            run(json!({"defaultPolicy": null})).unwrap().default_policy,
            None
        );
        assert_eq!(
            run(json!({"defaultPolicy": {}})).unwrap().default_policy,
            Some(json!({}))
        );
    }

    #[test]
    fn a_policy_that_breaks_a_rule_is_422_and_names_the_field_not_the_value() {
        for (policy, f) in [
            (
                json!({"tools": {"allow": ["fs.read"]}}),
                "defaultPolicy.tools.allow",
            ),
            (
                json!({"filesystem": {"readOnly": ["relative"]}}),
                "defaultPolicy.filesystem.readOnly",
            ),
            (
                json!({"tools": {"deny": ["Bad Name"]}}),
                "defaultPolicy.tools.deny",
            ),
            (
                json!({"shell": {"allow": [[]]}}),
                "defaultPolicy.shell.allow",
            ),
            (json!({"shell": {"allow": [["a\u{0}b"]]}}), "defaultPolicy"),
            (
                json!({"network": {"allow": [{"host": "Bad Host!", "ports": [443]}]}}),
                "defaultPolicy.network.allow",
            ),
            (
                json!({"subagents": {"maxDepth": 2}}),
                "defaultPolicy.subagents.maxDepth",
            ),
            (json!({"unknown": {}}), "defaultPolicy"),
            (json!({"network": {"x": 1}}), "defaultPolicy"),
            (json!({"limits": {"memoryMb": "1"}}), "defaultPolicy"),
        ] {
            // A type error or an unknown key is also a 400 in the typed parse of the real handler;
            // here the raw check is what is under test.
            let e = stored_policy(&policy).unwrap_err();
            assert_eq!(field(&e), (422, "input.unprocessable", Some(f)), "{policy}");
            assert!(!e.message.contains("Bad") && !e.message.contains("relative"));
        }
    }

    #[test]
    fn a_policy_that_sets_agent_tools_in_the_list_of_the_field_is_the_one_source_rule() {
        // `tools.deny` is allowed in the policy of an agent; `tools.allow` is not (2.3).
        for depth in [0, 1] {
            run(json!({"defaultPolicy": {"subagents": {"maxDepth": depth}}})).unwrap();
        }
        let ok = run(json!({"defaultPolicy": {"tools": {"deny": ["agent.delegate"]}}})).unwrap();
        assert_eq!(
            ok.default_policy.unwrap(),
            json!({"tools": {"deny": ["agent.delegate"]}})
        );
    }

    fn health(id: &str, status: &str) -> Value {
        json!({
            "frameworkId": id,
            "implementation": "claude_code",
            "status": status,
            "protocol": "p",
            "credentialModes": ["api-key"],
            "capabilities": [],
            "checkedAt": "2026-12-26T00:00:00.000000Z",
            "repoConfigPaths": [],
        })
    }

    #[test]
    fn health_is_the_best_word_and_unknown_when_nothing_parses() {
        let id = AgentFrameworkId::parse("claude-code").unwrap();
        let (h, d, u) = (
            health("claude-code", "healthy"),
            health("claude-code", "degraded"),
            health("claude-code", "unavailable"),
        );
        assert_eq!(best_health(&id, &[]), "unknown");
        assert_eq!(best_health(&id, &[&u]), "unavailable");
        assert_eq!(best_health(&id, &[&u, &d]), "degraded");
        assert_eq!(best_health(&id, &[&d, &h, &u]), "healthy");
        assert_eq!(best_health(&id, &[&h]), "healthy");
        assert_eq!(best_health(&id, &[&d]), "degraded");
        // A value that does not parse, or names another framework, never lifts the result.
        let junk = [
            json!("healthy"),
            json!({"status": "healthy"}),
            json!(null),
            health("codex", "healthy"),
            health("claude-code", "great"),
        ];
        let refs: Vec<&Value> = junk.iter().collect();
        assert_eq!(best_health(&id, &refs), "unknown");
        let mut with_d = refs.clone();
        with_d.push(&d);
        assert_eq!(best_health(&id, &with_d), "degraded");
    }

    #[test]
    fn the_lost_race_for_a_version_is_409_and_any_other_store_error_is_500() {
        let unique = |c: &str| StoreError::UniqueViolation {
            constraint: c.to_owned(),
        };
        let e = creation_error(unique(wb_store::agents::VERSION_CONSTRAINT));
        assert_eq!(field(&e), (409, "conflict.concurrent_change", None));
        for other in [
            unique("agent_definition_pkey"),
            StoreError::Unavailable("down".into()),
            StoreError::Other("x".into()),
        ] {
            assert_eq!(creation_error(other).status.as_u16(), 500);
        }
    }

    #[test]
    fn a_raw_and_a_typed_policy_that_disagree_on_presence_fail_closed() {
        let typed = DefaultPolicy::default();
        for (raw, typed) in [
            (None, Some(&typed)),
            (Some(json!(null)), Some(&typed)),
            (Some(json!({})), None),
        ] {
            let e = checked_policy(raw.as_ref(), typed).unwrap_err();
            assert_eq!(
                field(&e),
                (422, "input.unprocessable", Some("defaultPolicy"))
            );
        }
        assert_eq!(checked_policy(None, None).unwrap(), None);
        assert_eq!(checked_policy(Some(&json!(null)), None).unwrap(), None);
    }

    #[test]
    fn has_nul_looks_in_strings_keys_and_nesting() {
        assert!(has_nul(&json!("a\u{0}")));
        assert!(has_nul(&json!({"a": [{"b": "\u{0}"}]})));
        assert!(has_nul(&json!({"a\u{0}": 1})));
        assert!(!has_nul(&json!({"a": ["\\u0000", 1, null, true]})));
    }
}

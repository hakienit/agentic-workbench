//! The OpenAPI 3.1 document (C5), built from `routes::ROUTES` and the DTOs of `dto.rs`.
//!
//! `render` output is byte-identical on every run:
//! - `utoipa` keeps its extension maps (`x-permission`, `x-permission-condition`) in a `HashMap`,
//!   whose iteration order is random. `document` therefore serialises to `serde_json::Value`, sorts
//!   every object by key explicitly (`sorted`), then pretty-prints. It does not rely on the order of
//!   `serde_json::Map`, which a crate enabling `preserve_order` would change.
//! - Arrays keep the order they were built in, which is deterministic (table order, `X::ALL` order).

use serde_json::Value;
use utoipa::OpenApi;
use utoipa::openapi::extensions::Extensions;
use utoipa::openapi::path::{
    HttpMethod, Operation, OperationBuilder, Parameter, ParameterBuilder, ParameterIn, Paths,
};
use utoipa::openapi::request_body::{RequestBody, RequestBodyBuilder};
use utoipa::openapi::schema::{KnownFormat, ObjectBuilder, SchemaFormat, Type};
use utoipa::openapi::security::SecurityRequirement;
use utoipa::openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::openapi::{
    ContentBuilder, InfoBuilder, Ref, RefOr, Required, ResponseBuilder, ResponsesBuilder, Schema,
};

use super::dto::*;
use super::routes::{Body, Method, ROUTES, RouteSpec};

const SESSION: &str = "sessionCookie";
const METRICS: &str = "metricsBearer";
const JSON: &str = "application/json";

#[derive(OpenApi)]
#[openapi(components(schemas(
    ErrorResponse,
    ErrorBody,
    LoginRequest,
    UserDto,
    UserPage,
    ChangePasswordRequest,
    CreateUserRequest,
    ResetPasswordRequest,
    MembershipDto,
    MembershipPage,
    PutMemberRequest,
    AuditRecordDto,
    AuditRecordPage,
    OrganizationDto,
    WorkspaceDto,
    ProjectDto,
    CreateOrganizationRequest,
    CreateWorkspaceRequest,
    CreateProjectRequest,
    OrganizationPage,
    WorkspacePage,
    ProjectPage,
    WorkflowRunDto,
    WorkflowTaskDto,
    AgentExecutionDto,
    SubmitRunRequest,
    EventSourceDto,
    EventDto,
    EventPage,
    EvidenceDto,
    EvidencePage,
    CreateNodeEnrollmentRequest,
    NodeEnrollmentDto,
    NodeDto,
    NodePage,
    ActivateNodeRequest,
    SetNodeRootfulRuntimeRequest,
    AgentFrameworkDto,
    AgentFrameworkPage,
    CreateAgentDefinitionRequest,
    AgentDefinitionDto,
    AgentDefinitionPage,
    CreateWorkflowDefinitionRequest,
    WorkflowDefinitionDto,
    WorkflowDefinitionPage,
)))]
struct ApiDoc;

fn schema_ref(name: &str) -> RefOr<Schema> {
    RefOr::Ref(Ref::from_schema_name(name))
}

fn string_schema() -> ObjectBuilder {
    ObjectBuilder::new().schema_type(Type::String)
}

fn json_content(schema: RefOr<Schema>) -> utoipa::openapi::Content {
    ContentBuilder::new().schema(Some(schema)).build()
}

fn body_schema(body: Body) -> Option<(String, RefOr<Schema>)> {
    match body {
        Body::None => None,
        Body::Generic => Some((
            JSON.to_owned(),
            ObjectBuilder::new()
                .schema_type(Type::Object)
                .build()
                .into(),
        )),
        Body::Schema(name) => Some((JSON.to_owned(), schema_ref(name))),
        Body::Raw(media_type) => {
            let schema = if media_type == "application/octet-stream" {
                string_schema()
                    .format(Some(SchemaFormat::KnownFormat(KnownFormat::Binary)))
                    .build()
            } else {
                string_schema().build()
            };
            Some((media_type.to_owned(), schema.into()))
        }
    }
}

fn path_param(name: &str) -> Parameter {
    // Every path parameter is an id, except the provider name of the provider-key routes.
    let schema = if name == "provider" {
        string_schema()
    } else {
        string_schema().format(Some(SchemaFormat::Custom("uuid".to_owned())))
    };
    ParameterBuilder::new()
        .name(name)
        .parameter_in(ParameterIn::Path)
        .required(Required::True)
        .schema(Some(schema.build()))
        .build()
}

fn list_params() -> [Parameter; 2] {
    [
        ParameterBuilder::new()
            .name("limit")
            .parameter_in(ParameterIn::Query)
            .description(Some("Page size. Default 50."))
            .schema(Some(
                ObjectBuilder::new()
                    .schema_type(Type::Integer)
                    .minimum(Some(1))
                    .default(Some(Value::from(50))),
            ))
            .build(),
        ParameterBuilder::new()
            .name("cursor")
            .parameter_in(ParameterIn::Query)
            .description(Some(
                "Opaque cursor from `nextCursor` of the previous page.",
            ))
            .schema(Some(string_schema()))
            .build(),
    ]
}

fn idempotency_param() -> Parameter {
    ParameterBuilder::new()
        .name("Idempotency-Key")
        .parameter_in(ParameterIn::Header)
        .required(Required::True)
        .description(Some(
            "A repeat with the same key and body returns the same run; a different body is a 409.",
        ))
        .schema(Some(string_schema().build()))
        .build()
}

fn error_response(description: &str) -> ResponseBuilder {
    ResponseBuilder::new()
        .description(description)
        .content(JSON, json_content(schema_ref("ErrorResponse")))
}

fn header(text: &str) -> utoipa::openapi::Header {
    utoipa::openapi::HeaderBuilder::new()
        .schema(string_schema())
        .description(Some(text))
        .build()
}

fn success_response(r: &RouteSpec) -> ResponseBuilder {
    let mut b = ResponseBuilder::new().description(match r.success {
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        _ => "OK",
    });
    if let Some((media_type, schema)) = body_schema(r.response) {
        b = b.content(media_type, json_content(schema));
    }
    match r.operation_id {
        "login" => {
            b = b.header(
                "Set-Cookie",
                header(
                    "`wb_session`: HttpOnly, SameSite=Lax, and Secure unless WB_PUBLIC_URL is http on loopback (08 section 11).",
                ),
            );
        }
        "getEvidenceContent" => {
            // 02 section 6.2 also names a content-hash header; its name is not fixed yet.
            b = b
                .header(
                    "Content-Disposition",
                    header("Always `attachment` (08 section 11)."),
                )
                .header("X-Content-Type-Options", header("Always `nosniff`."))
                .header(
                    "Content-Security-Policy",
                    header("Always `sandbox; default-src 'none'`."),
                );
        }
        _ => {}
    }
    b
}

/// The status matrix of `docs/specs/WB-003-tasks.md` 2.9, from the predicates of `RouteSpec`.
fn responses(r: &RouteSpec) -> utoipa::openapi::Responses {
    let mut b = ResponsesBuilder::new().response(r.success.to_string(), success_response(r));
    let errors = [
        (r.answers_400(), "400", "Invalid request"),
        (
            r.answers_401(),
            "401",
            "Not signed in, or the credentials were refused",
        ),
        (
            r.answers_403(),
            "403",
            "The caller lacks the permission, or the Origin of the request is not allowed",
        ),
        (
            r.answers_404(),
            "404",
            "Not found, or not visible to the caller",
        ),
        (
            r.answers_409(),
            "409",
            match r.operation_id {
                "enableNode" => {
                    "State conflict: `conflict.concurrent_change` (the node is not disabled) or \
                     `conflict.reenroll_required` (the system disabled the node and it has not been \
                     enrolled again since; its key may have been copied)"
                }
                "setNodeRootfulRuntime" => {
                    "State conflict: `conflict.concurrent_change` (`accepted` is true and the node \
                     does not report `isolation/container` with `rootless = false`; nothing is stored)"
                }
                _ => {
                    "State conflict: duplicate, last organization admin, invalid state transition, \
                     or Idempotency-Key reused with another body"
                }
            },
        ),
        (
            r.answers_422(),
            "422",
            "The body has the declared shape, but a value breaks a rule of the definition: \
             `input.unprocessable`, and `field` names the path of the bad field, for example `spec.tasks`",
        ),
        (r.answers_413(), "413", "Request body too large"),
        (
            r.answers_415(),
            "415",
            "Content type is not application/json",
        ),
        (r.answers_421(), "421", "Host not served"),
        (r.answers_500(), "500", "Internal error"),
        (
            r.answers_503(),
            "503",
            "Not ready: the failed checks are named in the message",
        ),
    ];
    for (on, code, description) in errors {
        if on {
            b = b.response(code, error_response(description));
        }
    }
    if r.answers_429() {
        b = b.response(
            "429",
            error_response("Too many attempts").header(
                "Retry-After",
                utoipa::openapi::HeaderBuilder::new()
                    .schema(ObjectBuilder::new().schema_type(Type::Integer))
                    .description(Some("Seconds to wait before the next attempt."))
                    .build(),
            ),
        );
    }
    b.build()
}

fn request_body(r: &RouteSpec) -> Option<RequestBody> {
    let (media_type, schema) = body_schema(r.request)?;
    Some(
        RequestBodyBuilder::new()
            .content(media_type, json_content(schema))
            .required(Some(Required::True))
            .build(),
    )
}

fn operation(r: &RouteSpec) -> Operation {
    let mut params: Vec<Parameter> = r.path_params().map(path_param).collect();
    if r.list {
        params.extend(list_params());
    }
    if r.idempotency_key {
        params.push(idempotency_param());
    }

    let mut extensions = Extensions::default();
    extensions.insert(
        "x-permission".to_owned(),
        Value::String(r.permission.as_str().to_owned()),
    );
    if let Some(condition) = r.condition {
        extensions.insert(
            "x-permission-condition".to_owned(),
            Value::String(condition.to_owned()),
        );
    }

    // An empty requirement list marks a route that needs no credential.
    let security = match r.permission {
        super::routes::Permission::Public => Vec::new(),
        super::routes::Permission::MetricsBearer => {
            vec![SecurityRequirement::new(METRICS, Vec::<String>::new())]
        }
        _ => vec![SecurityRequirement::new(SESSION, Vec::<String>::new())],
    };

    OperationBuilder::new()
        .operation_id(Some(r.operation_id))
        .tag(r.tag)
        .parameters(Some(params))
        .request_body(request_body(r))
        .responses(responses(r))
        .securities(Some(security))
        .extensions(Some(extensions))
        .build()
}

fn http_method(m: Method) -> HttpMethod {
    match m {
        Method::Get => HttpMethod::Get,
        Method::Post => HttpMethod::Post,
        Method::Put => HttpMethod::Put,
        Method::Delete => HttpMethod::Delete,
    }
}

/// Returns `v` with every object rebuilt in key order (bytewise), recursively. Array order is kept.
pub fn sorted(v: Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

/// The document as a JSON value, keys sorted.
pub fn document() -> Value {
    let mut doc = ApiDoc::openapi();
    doc.info = InfoBuilder::new()
        .title("AI Agentic Testing Workbench API")
        .version("1")
        .description(Some(
            "Control plane API for the UI (docs/p0/02 section 6). Each operation names its rule in \
             `x-permission` (docs/p0/08 section 2).",
        ))
        .build();

    let mut paths = Paths::new();
    for r in ROUTES {
        paths.add_path_operation(r.path, vec![http_method(r.method)], operation(r));
    }
    doc.paths = paths;

    let components = doc.components.get_or_insert_with(Default::default);
    components.add_security_scheme(
        SESSION,
        SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new("wb_session"))),
    );
    components.add_security_scheme(
        METRICS,
        SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer).build()),
    );

    sorted(serde_json::to_value(&doc).expect("an OpenAPI document serialises to JSON"))
}

/// What `wb-server openapi` prints: 2-space pretty JSON with a trailing newline.
pub fn render() -> String {
    let mut text =
        serde_json::to_string_pretty(&document()).expect("a JSON value serialises to a string");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeSet, HashSet};

    const METHODS: [&str; 4] = ["get", "post", "put", "delete"];

    fn operations(doc: &Value) -> Vec<(String, String, &Value)> {
        let mut out = Vec::new();
        for (path, item) in doc["paths"].as_object().unwrap() {
            for (key, op) in item.as_object().unwrap() {
                assert!(
                    METHODS.contains(&key.as_str()),
                    "{path}: unexpected key {key}"
                );
                out.push((key.to_uppercase(), path.clone(), op));
            }
        }
        out
    }

    #[test]
    fn document_is_openapi_3_1_with_68_operations_and_one_permission_each() {
        let doc = document();
        assert_eq!(doc["openapi"], "3.1.0");
        let ops = operations(&doc);
        assert_eq!(ops.len(), 68);
        let keys: HashSet<_> = ops.iter().map(|(m, p, _)| (m.clone(), p.clone())).collect();
        assert_eq!(keys.len(), 68);
        let expected: HashSet<_> = ROUTES
            .iter()
            .map(|r| (r.method.as_str().to_owned(), r.path.to_owned()))
            .collect();
        assert_eq!(keys, expected);
        for (m, p, op) in ops {
            let op = op.as_object().unwrap();
            let perms: Vec<_> = op.keys().filter(|k| *k == "x-permission").collect();
            assert_eq!(perms.len(), 1, "{m} {p}");
            assert!(op["x-permission"].is_string(), "{m} {p}");
            let label = op["x-permission"].as_str().unwrap();
            assert!(
                super::super::routes::Permission::ALL
                    .iter()
                    .any(|x| x.as_str() == label),
                "{m} {p}: {label}"
            );
            let extra: Vec<_> = op
                .keys()
                .filter(|k| k.starts_with("x-") && *k != "x-permission")
                .collect();
            assert!(
                extra.iter().all(|k| *k == "x-permission-condition"),
                "{m} {p}"
            );
        }
    }

    #[test]
    fn error_responses_follow_the_contract_rules() {
        let doc = document();
        for (m, p, op) in operations(&doc) {
            let r = ROUTES
                .iter()
                .find(|r| r.method.as_str() == m && r.path == p)
                .unwrap();
            let got: BTreeSet<_> = op["responses"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            let mut want = BTreeSet::from([r.success.to_string()]);
            for (code, on) in [
                ("400", r.answers_400()),
                ("401", r.answers_401()),
                ("403", r.answers_403()),
                ("404", r.answers_404()),
                ("409", r.answers_409()),
                ("413", r.answers_413()),
                ("415", r.answers_415()),
                ("422", r.answers_422()),
                ("421", r.answers_421()),
                ("429", r.answers_429()),
                ("500", r.answers_500()),
                ("503", r.answers_503()),
            ] {
                if on {
                    want.insert(code.to_owned());
                }
            }
            assert_eq!(got, want, "{m} {p}");
            let error = &op["responses"]["401"];
            if r.answers_401() {
                assert_eq!(
                    error["content"][JSON]["schema"]["$ref"],
                    "#/components/schemas/ErrorResponse"
                );
            }
        }
    }

    #[test]
    fn login_429_declares_retry_after_and_only_login_has_a_429() {
        let doc = document();
        let ok = &doc["paths"]["/api/v1/auth/login"]["post"]["responses"]["429"];
        assert_eq!(ok["headers"]["Retry-After"]["schema"]["type"], "integer");
        assert_eq!(
            ok["content"][JSON]["schema"]["$ref"],
            "#/components/schemas/ErrorResponse"
        );
        let with_429 = operations(&doc)
            .into_iter()
            .filter(|(_, _, op)| op["responses"].get("429").is_some())
            .count();
        assert_eq!(with_429, 1);
    }

    #[test]
    fn change_my_password_is_route_67_with_a_204_and_a_typed_body() {
        let doc = document();
        let op = &doc["paths"]["/api/v1/me/password"]["post"];
        assert_eq!(op["operationId"], "changeMyPassword");
        assert_eq!(op["x-permission"], "authenticated");
        assert_eq!(op["tags"], serde_json::json!(["auth"]));
        assert_eq!(
            op["requestBody"]["content"][JSON]["schema"]["$ref"],
            "#/components/schemas/ChangePasswordRequest"
        );
        assert!(op["responses"]["204"].get("content").is_none());
        let schema = &doc["components"]["schemas"]["ChangePasswordRequest"];
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(
            schema["required"],
            serde_json::json!(["currentPassword", "newPassword"])
        );
    }

    #[test]
    fn typed_bodies_of_part_a_and_b_user_member_and_audit_routes() {
        let doc = document();
        let schema_of = |path: &str, method: &str, status: &str| {
            doc["paths"][path][method]["responses"][status]["content"][JSON]["schema"]["$ref"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        let ref_of = |name: &str| format!("#/components/schemas/{name}");
        assert_eq!(schema_of("/api/v1/me", "get", "200"), ref_of("UserDto"));
        assert_eq!(schema_of("/api/v1/users", "get", "200"), ref_of("UserPage"));
        assert_eq!(schema_of("/api/v1/users", "post", "201"), ref_of("UserDto"));
        assert_eq!(
            schema_of("/api/v1/users/{userId}/disable", "post", "200"),
            ref_of("UserDto")
        );
        assert_eq!(
            schema_of("/api/v1/users/{userId}/reset-password", "post", "200"),
            ref_of("UserDto")
        );
        assert_eq!(
            schema_of("/api/v1/audit-records", "get", "200"),
            ref_of("AuditRecordPage")
        );
        for scope in ["organizations", "workspaces", "projects"] {
            let members = format!("/api/v1/{scope}/{{id}}/members");
            let member = format!("/api/v1/{scope}/{{id}}/members/{{userId}}");
            assert_eq!(schema_of(&members, "get", "200"), ref_of("MembershipPage"));
            assert_eq!(schema_of(&member, "put", "200"), ref_of("MembershipDto"));
            assert_eq!(
                doc["paths"][&member]["put"]["requestBody"]["content"][JSON]["schema"]["$ref"],
                ref_of("PutMemberRequest")
            );
            assert!(
                doc["paths"][&member]["delete"]["responses"]["204"]
                    .get("content")
                    .is_none()
            );
        }
        let schemas = &doc["components"]["schemas"];
        assert_eq!(
            schemas["UserDto"]["properties"]["status"]["enum"],
            serde_json::json!(["active", "disabled"])
        );
        assert!(
            schemas["UserDto"]["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == "status")
        );
        assert_eq!(
            schemas["PutMemberRequest"]["properties"]["role"]["enum"],
            serde_json::json!(["admin", "maintainer", "operator", "viewer"])
        );
        assert_eq!(
            schemas["PutMemberRequest"]["properties"]["role"]["type"],
            "string"
        );
        let membership = schemas["MembershipDto"]["required"].as_array().unwrap();
        for f in [
            "userId",
            "email",
            "displayName",
            "role",
            "organizationId",
            "createdAt",
        ] {
            assert!(membership.iter().any(|x| x == f), "{f}");
        }
        for f in ["workspaceId", "projectId"] {
            assert!(!membership.iter().any(|x| x == f), "{f}");
        }
        let audit = schemas["AuditRecordDto"]["properties"].as_object().unwrap();
        for f in [
            "id",
            "chainSeq",
            "organizationId",
            "occurredAt",
            "actorType",
            "actorId",
            "action",
            "targetType",
            "targetId",
            "outcome",
            "correlationId",
            "details",
            "clientIp",
        ] {
            assert!(audit.contains_key(f), "{f}");
        }
        assert!(!audit.contains_key("hash") && !audit.contains_key("prevHash"));
        assert_eq!(audit["chainSeq"]["type"], "integer");
        assert_eq!(
            audit["outcome"]["enum"],
            serde_json::json!(["success", "denied", "error"])
        );
    }

    /// Entry 9 of the change procedure (WB-011-tasks 2.1): the six definition and framework routes
    /// carry named schemas, 422 stands on the two `create` routes alone, and the texts about a reused
    /// `Idempotency-Key` are those of before.
    #[test]
    fn definition_routes_have_named_schemas_and_the_422_stands_on_two_of_them() {
        let doc = document();
        let ref_of = |name: &str| format!("#/components/schemas/{name}");
        let req = |path: &str| {
            doc["paths"][path]["post"]["requestBody"]["content"][JSON]["schema"]["$ref"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        let res = |path: &str, method: &str, status: &str| {
            doc["paths"][path][method]["responses"][status]["content"][JSON]["schema"]["$ref"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        let agents = "/api/v1/projects/{projectId}/agent-definitions";
        let flows = "/api/v1/projects/{projectId}/workflow-definitions";
        assert_eq!(req(agents), ref_of("CreateAgentDefinitionRequest"));
        assert_eq!(res(agents, "post", "201"), ref_of("AgentDefinitionDto"));
        assert_eq!(res(agents, "get", "200"), ref_of("AgentDefinitionPage"));
        assert_eq!(
            res("/api/v1/agent-definitions/{id}", "get", "200"),
            ref_of("AgentDefinitionDto")
        );
        assert_eq!(req(flows), ref_of("CreateWorkflowDefinitionRequest"));
        assert_eq!(res(flows, "post", "201"), ref_of("WorkflowDefinitionDto"));
        assert_eq!(res(flows, "get", "200"), ref_of("WorkflowDefinitionPage"));
        assert_eq!(
            res("/api/v1/agent-frameworks", "get", "200"),
            ref_of("AgentFrameworkPage")
        );
        // 422 with the error body, on the two create routes and on no other operation.
        for path in [agents, flows] {
            assert_eq!(res(path, "post", "422"), ref_of("ErrorResponse"), "{path}");
            let text = doc["paths"][path]["post"]["responses"]["422"]["description"]
                .as_str()
                .unwrap();
            assert!(text.contains("input.unprocessable"), "{text}");
            // a body that is not the declared shape stays a 400
            assert!(doc["paths"][path]["post"]["responses"].get("400").is_some());
        }
        let with_422: Vec<_> = ROUTES
            .iter()
            .filter(|r| {
                doc["paths"][r.path][r.method.as_str().to_lowercase()]["responses"]
                    .get("422")
                    .is_some()
            })
            .map(|r| r.operation_id)
            .collect();
        assert_eq!(
            with_422,
            ["createAgentDefinition", "createWorkflowDefinition"]
        );
        // No route of these six keeps the generic body.
        for r in ROUTES {
            if r.tag == "agents" || r.tag == "workflows" {
                assert_ne!(r.response, Body::Generic, "{}", r.operation_id);
                assert_ne!(r.request, Body::Generic, "{}", r.operation_id);
            }
        }
        // The two texts about a reused key are right and stay.
        let submit = &doc["paths"]["/api/v1/projects/{projectId}/workflow-runs"]["post"];
        assert_eq!(
            submit["responses"]["409"]["description"],
            "State conflict: duplicate, last organization admin, invalid state transition, \
             or Idempotency-Key reused with another body"
        );
        let header = submit["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "Idempotency-Key")
            .unwrap();
        assert_eq!(
            header["description"],
            "A repeat with the same key and body returns the same run; a different body is a 409."
        );
        assert_eq!(
            operations(&doc).len(),
            68,
            "the route of WB-012 is the one added since the definitions"
        );
    }

    /// WB-012 3.4: one PUT, a boolean body, no condition, 204, and the 409 says when.
    #[test]
    fn the_rootful_route_is_a_put_with_a_boolean_body_and_a_204() {
        let doc = document();
        let op = &doc["paths"]["/api/v1/nodes/{nodeId}/rootful-runtime"]["put"];
        assert_eq!(op["operationId"], "setNodeRootfulRuntime");
        assert_eq!(op["x-permission"], "node.enroll_shared");
        assert!(op.get("x-permission-condition").is_none());
        let responses = op["responses"].as_object().unwrap();
        assert!(responses["204"].get("content").is_none());
        assert!(!responses.contains_key("200"));
        for code in ["400", "401", "403", "404", "409"] {
            assert!(responses.contains_key(code), "{code}");
        }
        assert!(
            responses["409"]["description"]
                .as_str()
                .unwrap()
                .contains("rootless = false")
        );
        assert_eq!(
            op["requestBody"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/SetNodeRootfulRuntimeRequest"
        );
        let body = &doc["components"]["schemas"]["SetNodeRootfulRuntimeRequest"];
        assert_eq!(body["additionalProperties"], false);
        assert_eq!(body["required"], serde_json::json!(["accepted"]));
        assert_eq!(body["properties"]["accepted"]["type"], "boolean");
    }

    #[test]
    fn definition_schemas_have_the_fields_of_wb_011_2_1() {
        let doc = document();
        let schemas = &doc["components"]["schemas"];
        for name in [
            "CreateAgentDefinitionRequest",
            "CreateWorkflowDefinitionRequest",
            "WorkflowSpec",
            "WorkflowTaskSpec",
            "RetrySpec",
            "RetryClassSpec",
            "BackoffSpec",
            "CancelSpec",
            "ApprovalSpec",
            "DefaultPolicy",
            "PolicyFilesystem",
            "PolicyNetwork",
            "PolicyNetworkHost",
            "PolicyShell",
            "PolicyTools",
            "PolicySubagents",
            "PolicyLimits",
        ] {
            assert_eq!(schemas[name]["additionalProperties"], false, "{name}");
        }
        assert_eq!(
            property_names(&schemas["CreateAgentDefinitionRequest"]),
            [
                "name",
                "frameworkId",
                "promptTemplate",
                "tools",
                "outputSchema",
                "defaultPolicy",
                "model"
            ]
            .into_iter()
            .map(str::to_owned)
            .collect()
        );
        assert_eq!(
            schemas["CreateAgentDefinitionRequest"]["required"],
            serde_json::json!(["name", "frameworkId", "promptTemplate", "tools"])
        );
        let agent = &schemas["AgentDefinitionDto"];
        for f in [
            "id",
            "organizationId",
            "workspaceId",
            "projectId",
            "version",
            "createdBy",
            "createdAt",
        ] {
            assert!(
                agent["required"].as_array().unwrap().iter().any(|x| x == f),
                "{f}"
            );
        }
        assert_eq!(
            schemas["CreateWorkflowDefinitionRequest"]["required"],
            serde_json::json!(["name", "spec"])
        );
        let spec = &schemas["WorkflowSpec"]["properties"]["tasks"];
        assert_eq!(spec["minItems"], 1, "at least one task");
        let task = &schemas["WorkflowTaskSpec"];
        assert_eq!(
            task["required"],
            serde_json::json!(["taskKey", "agentDefinitionId"]),
            "dependsOn, idempotent and requiredEvidence have defaults"
        );
        assert_eq!(
            property_names(task),
            [
                "taskKey",
                "agentDefinitionId",
                "dependsOn",
                "idempotent",
                "requiredEvidence",
                "timeoutMs",
                "retry",
                "cancel",
                "approval"
            ]
            .into_iter()
            .map(str::to_owned)
            .collect()
        );
        assert_eq!(property_names(&schemas["PolicyLimits"]).len(), 10);
        assert_eq!(
            schemas["AgentFrameworkDto"]["properties"]["health"]["enum"],
            serde_json::json!(["healthy", "degraded", "unavailable", "unknown"])
        );
        // `AgentExecutionDto` gains one optional field.
        let execution = &schemas["AgentExecutionDto"];
        assert!(
            execution["properties"]
                .get("leftOutShellCommands")
                .is_some()
        );
        assert!(
            !execution["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == "leftOutShellCommands")
        );
    }

    #[test]
    fn run_submit_has_the_required_header_and_202() {
        let doc = document();
        let op = &doc["paths"]["/api/v1/projects/{projectId}/workflow-runs"]["post"];
        let header = op["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "Idempotency-Key")
            .unwrap();
        assert_eq!(header["in"], "header");
        assert_eq!(header["required"], true);
        assert!(op["responses"].get("202").is_some());
        assert_eq!(
            op["requestBody"]["content"][JSON]["schema"]["$ref"],
            "#/components/schemas/SubmitRunRequest"
        );
        // D16: the key is a required property of the run, not of the request body.
        let run = &doc["components"]["schemas"]["WorkflowRunDto"];
        assert!(
            run["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == "idempotencyKey")
        );
        let request = &doc["components"]["schemas"]["SubmitRunRequest"];
        assert!(request["properties"].get("idempotencyKey").is_none());
    }

    #[test]
    fn every_ref_resolves_to_a_component() {
        fn refs(v: &Value, out: &mut BTreeSet<String>) {
            match v {
                Value::Object(m) => {
                    for (k, v) in m {
                        if k == "$ref" {
                            out.insert(v.as_str().unwrap().to_owned());
                        }
                        refs(v, out);
                    }
                }
                Value::Array(a) => a.iter().for_each(|v| refs(v, out)),
                _ => {}
            }
        }
        let doc = document();
        let mut found = BTreeSet::new();
        refs(&doc, &mut found);
        assert!(!found.is_empty());
        for r in found {
            let name = r.strip_prefix("#/components/schemas/").expect(&r);
            assert!(doc["components"]["schemas"].get(name).is_some(), "{r}");
        }
    }

    #[test]
    fn event_dto_follows_d8() {
        let doc = document();
        let event = &doc["components"]["schemas"]["EventDto"];
        let props = event["properties"].as_object().unwrap();
        let types = props["eventType"]["enum"].as_array().unwrap();
        assert_eq!(types.len(), 27);
        assert!(types.iter().any(|t| t == "EXECUTION_STARTED"));
        assert!(!types.iter().any(|t| t == "NODE_HEARTBEAT"));
        assert!(
            !types
                .iter()
                .any(|t| t.as_str().unwrap().starts_with("EVENT_TYPE_"))
        );
        assert_eq!(
            props["disposition"]["enum"],
            serde_json::json!(["accepted", "fenced"])
        );
        for int in ["sequence", "fence", "schemaVersion"] {
            assert_eq!(props[int]["type"], "integer", "{int}");
        }
        for ts in ["occurredAt", "recordedAt"] {
            assert_eq!(props[ts]["format"], "date-time", "{ts}");
        }
        assert_eq!(
            props["source"]["$ref"],
            "#/components/schemas/EventSourceDto"
        );
        let source = &doc["components"]["schemas"]["EventSourceDto"]["properties"];
        assert!(source.get("type").is_some() && source.get("id").is_some());
        assert_eq!(props["payload"]["type"], "object");
        assert!(
            event["required"]
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f != "causationId")
        );
    }

    #[test]
    fn state_enums_come_from_the_domain() {
        let doc = document();
        let props = &doc["components"]["schemas"]["WorkflowRunDto"]["properties"];
        let names = |v: &Value| -> Vec<String> {
            v["enum"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_str().unwrap().to_owned())
                .collect()
        };
        let want: Vec<String> = wb_domain::state::WorkflowRunState::ALL
            .iter()
            .map(|s| s.as_str().to_owned())
            .collect();
        assert_eq!(names(&props["state"]), want);
    }

    #[test]
    fn requests_reject_unknown_fields_and_responses_carry_no_secret_field() {
        let doc = document();
        for name in [
            "LoginRequest",
            "SubmitRunRequest",
            "CreateProjectRequest",
            "ChangePasswordRequest",
            "CreateUserRequest",
            "ResetPasswordRequest",
            "PutMemberRequest",
        ] {
            assert_eq!(
                doc["components"]["schemas"][name]["additionalProperties"], false,
                "{name}"
            );
        }
        let text = render().to_lowercase();
        for banned in [
            "passwordhash",
            "password_hash",
            "tokensecret",
            "secretvalue",
        ] {
            assert!(!text.contains(banned), "{banned}");
        }
    }

    #[test]
    fn public_routes_declare_no_security_and_others_one_scheme() {
        let doc = document();
        assert_eq!(
            doc["paths"]["/healthz"]["get"]["security"],
            serde_json::json!([])
        );
        assert_eq!(
            doc["paths"]["/metrics"]["get"]["security"],
            serde_json::json!([{ "metricsBearer": [] }])
        );
        assert_eq!(
            doc["paths"]["/api/v1/me"]["get"]["security"],
            serde_json::json!([{ "sessionCookie": [] }])
        );
        assert_eq!(
            doc["components"]["securitySchemes"]["sessionCookie"]["name"],
            "wb_session"
        );
    }

    #[test]
    fn sorted_orders_keys_at_every_level_and_keeps_array_order() {
        let mut inner = serde_json::Map::new();
        inner.insert("b".into(), Value::from(1));
        inner.insert("a".into(), Value::from(2));
        let mut outer = serde_json::Map::new();
        outer.insert("z".into(), Value::Object(inner));
        outer.insert("m".into(), serde_json::json!([3, 1, 2, {"y": 0, "x": 0}]));
        let text = serde_json::to_string(&sorted(Value::Object(outer))).unwrap();
        assert_eq!(text, r#"{"m":[3,1,2,{"x":0,"y":0}],"z":{"a":2,"b":1}}"#);
    }

    #[test]
    fn render_is_stable_pretty_and_ends_with_one_newline() {
        let first = render();
        for _ in 0..10 {
            assert_eq!(render(), first);
        }
        assert!(first.ends_with("}\n") && !first.ends_with("\n\n"));
        assert!(first.starts_with("{\n  \""));
        // Top-level keys are in sorted order in the text itself.
        let at = |k: &str| first.find(&format!("\n  \"{k}\":")).unwrap();
        assert!(at("components") < at("info"));
        assert!(at("info") < at("openapi"));
        assert!(at("openapi") < at("paths"));
        // Within one operation: `x-permission` follows `tags`, `security` and the rest, sorted.
        let ops = first.find("\"operationId\": \"login\"").unwrap();
        let tail = &first[ops..];
        assert!(tail.find("\"requestBody\"").unwrap() < tail.find("\"x-permission\"").unwrap());
    }
    /// WB-008 2.8 (change-procedure entry 4): the six node routes carry named schemas.
    #[test]
    fn node_routes_have_the_typed_bodies_and_statuses_of_wb_008_2_8() {
        let doc = document();
        let ref_of = |name: &str| format!("#/components/schemas/{name}");
        let req = |path: &str| {
            doc["paths"][path]["post"]["requestBody"]["content"][JSON]["schema"]["$ref"]
                .as_str()
                .map(str::to_owned)
        };
        let res = |path: &str, method: &str, status: &str| {
            doc["paths"][path][method]["responses"][status]["content"][JSON]["schema"]["$ref"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        let enroll = "/api/v1/node-enrollments";
        assert_eq!(req(enroll), Some(ref_of("CreateNodeEnrollmentRequest")));
        assert_eq!(res(enroll, "post", "201"), ref_of("NodeEnrollmentDto"));
        assert!(
            doc["paths"][enroll]["post"]["responses"]
                .get("200")
                .is_none()
        );
        // The new 404 (the organization, workspace or node is not visible), with the error body.
        assert_eq!(
            res(enroll, "post", "404"),
            ref_of("ErrorResponse"),
            "createNodeEnrollment answers 404"
        );
        assert_eq!(res("/api/v1/nodes", "get", "200"), ref_of("NodePage"));
        assert_eq!(
            res("/api/v1/nodes/{nodeId}", "get", "200"),
            ref_of("NodeDto")
        );
        let activate = "/api/v1/nodes/{nodeId}/activate";
        assert_eq!(req(activate), Some(ref_of("ActivateNodeRequest")));
        assert_eq!(res(activate, "post", "200"), ref_of("NodeDto"));
        for action in ["disable", "enable"] {
            let path = format!("/api/v1/nodes/{{nodeId}}/{action}");
            assert_eq!(req(&path), None, "{action} takes no body");
            assert_eq!(res(&path, "post", "200"), ref_of("NodeDto"), "{action}");
        }
        // The new code is named on the 409 of enableNode, and only there.
        let conflict = |path: &str| {
            doc["paths"][path]["post"]["responses"]["409"]["description"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        assert!(conflict("/api/v1/nodes/{nodeId}/enable").contains("conflict.reenroll_required"),);
        assert!(!conflict("/api/v1/nodes/{nodeId}/disable").contains("reenroll_required"));
        // The operation count (the 68th is `setNodeRootfulRuntime`) and every permission label of the
        // node routes.
        assert_eq!(operations(&doc).len(), 68);
        let perm = |path: &str, method: &str| {
            doc["paths"][path][method]["x-permission"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(perm(enroll, "post"), "node.enroll_personal");
        assert_eq!(perm(activate, "post"), "node.enroll_shared");
        assert_eq!(perm("/api/v1/nodes", "get"), "node.read");
        assert_eq!(perm("/api/v1/nodes/{nodeId}", "get"), "node.read");
        assert_eq!(
            perm("/api/v1/nodes/{nodeId}/disable", "post"),
            "node.revoke"
        );
        assert_eq!(perm("/api/v1/nodes/{nodeId}/enable", "post"), "node.revoke");
    }

    /// 404 is declared on `createNodeEnrollment` and on no other route without a path parameter
    /// except `getMetrics`.
    #[test]
    fn the_new_404_belongs_to_create_node_enrollment_alone() {
        let without_param: Vec<_> = ROUTES
            .iter()
            .filter(|r| !r.has_path_param() && r.answers_404())
            .map(|r| r.operation_id)
            .collect();
        assert_eq!(without_param, ["createNodeEnrollment", "getMetrics"]);
    }

    fn property_names(schema: &Value) -> BTreeSet<String> {
        schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    }

    /// 8A-25: no certificate or token material in `NodeDto`; its fields are exactly those of 2.8,
    /// all required, and the ones that can be unknown are nullable (present with `null`).
    #[test]
    fn node_dto_holds_exactly_the_fields_of_2_8_all_required_and_no_secret_material() {
        let doc = document();
        let schema = &doc["components"]["schemas"]["NodeDto"];
        let want: BTreeSet<String> = [
            "id",
            "organizationId",
            "workspaceId",
            "name",
            "kind",
            "ownerUserId",
            "status",
            "pubkeySha256",
            "daemonVersion",
            "os",
            "arch",
            "capacityTotal",
            "capacityUsed",
            "lastHeartbeatAt",
            "enrolledAt",
            "disabledAutomatically",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        assert_eq!(property_names(schema), want);
        let required: BTreeSet<String> = schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(required, want, "every field is present in every answer");
        for field in [
            "workspaceId",
            "ownerUserId",
            "pubkeySha256",
            "daemonVersion",
            "os",
            "arch",
            "lastHeartbeatAt",
            "enrolledAt",
        ] {
            let ty = &schema["properties"][field]["type"];
            assert!(
                ty.as_array().is_some_and(|t| t.iter().any(|x| x == "null")),
                "{field} is nullable: {ty}"
            );
        }
        for field in [
            "id",
            "organizationId",
            "name",
            "kind",
            "status",
            "capacityTotal",
            "capacityUsed",
            "disabledAutomatically",
        ] {
            let ty = &schema["properties"][field]["type"];
            assert!(!ty.is_array(), "{field} is not nullable: {ty}");
        }
        assert_eq!(
            schema["properties"]["status"]["enum"],
            serde_json::json!(["pending", "online", "unreachable", "disabled"])
        );
        assert_eq!(
            schema["properties"]["kind"]["enum"],
            serde_json::json!(["personal", "shared"])
        );
        assert_eq!(
            schema["properties"]["disabledAutomatically"]["type"],
            "boolean"
        );
        // No credential-shaped word anywhere in the schema.
        let text = schema.to_string().to_lowercase();
        for word in [
            "token",
            "secret",
            "serial",
            "certificate",
            "csr",
            "pem",
            "private",
            "password",
        ] {
            assert!(!text.contains(word), "NodeDto mentions {word}");
        }
    }

    #[test]
    fn node_enrollment_dto_and_the_two_requests_have_the_fields_of_2_8() {
        let doc = document();
        let schemas = &doc["components"]["schemas"];
        let enrollment = &schemas["NodeEnrollmentDto"];
        assert_eq!(
            property_names(enrollment),
            [
                "token",
                "kind",
                "organizationId",
                "workspaceId",
                "reenrollNodeId",
                "expiresAt"
            ]
            .into_iter()
            .map(str::to_owned)
            .collect()
        );
        assert_eq!(enrollment["required"].as_array().unwrap().len(), 6);
        for field in ["workspaceId", "reenrollNodeId"] {
            assert!(
                enrollment["properties"][field]["type"]
                    .as_array()
                    .is_some_and(|t| t.iter().any(|x| x == "null")),
                "{field}"
            );
        }
        let create = &schemas["CreateNodeEnrollmentRequest"];
        assert_eq!(create["additionalProperties"], false, "no other field");
        assert_eq!(
            property_names(create),
            ["kind", "organizationId", "workspaceId", "reenrollNodeId"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        );
        assert_eq!(
            create["required"],
            serde_json::json!(["kind", "organizationId"])
        );
        assert_eq!(
            create["properties"]["kind"]["enum"],
            serde_json::json!(["personal", "shared"])
        );
        let activate = &schemas["ActivateNodeRequest"];
        assert_eq!(activate["additionalProperties"], false);
        assert_eq!(activate["required"], serde_json::json!(["pubkeySha256"]));
        assert_eq!(
            activate["properties"]["pubkeySha256"]["pattern"],
            "^[0-9a-f]{64}$"
        );
        assert_eq!(
            schemas["NodePage"]["required"],
            serde_json::json!(["items"]),
            "paging as the other lists: nextCursor is absent on the last page"
        );
        assert_eq!(
            schemas["NodePage"]["properties"]["items"]["items"]["$ref"],
            "#/components/schemas/NodeDto"
        );
    }
}

//! Q-07 and WB-003 Q-01: OpenAPI contract tests (A-27, A-28, 3B-29 declared statuses).
//!
//! The expected table below is transcribed by hand from `docs/p0/02` section 6.2 (routes) and
//! `docs/p0/08` section 2 (rules), in the shape of `docs/specs/WB-001-tasks.md` 2.16. It is NOT
//! read from `crates/wb-server/src/api/routes.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

use serde_json::Value;

const API: &str = "/api/v1";
const SCOPES: [&str; 3] = ["organizations", "workspaces", "projects"];

/// One expected operation: method, path, the single `x-permission` label, and whether the row
/// carries an `x-permission-condition`.
type Row = (String, String, &'static str, bool);

fn row(method: &str, path: &str, permission: &'static str, condition: bool) -> Row {
    (method.to_owned(), path.to_owned(), permission, condition)
}

/// The 66 rows of 2.16, `POST /me/password` of WB-003 (PM-4 (a)) and the rootful acceptance of
/// WB-012 3.4: 68 rows.
fn expected() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut add = |method: &str, path: &str, permission: &'static str, condition: bool| {
        let path = if path.starts_with('/') && !matches!(path, "/healthz" | "/readyz" | "/metrics")
        {
            format!("{API}{path}")
        } else {
            path.to_owned()
        };
        rows.push(row(method, &path, permission, condition));
    };

    // 1 to 3: auth and me (08 §2: login public, logout, me: any signed-in user).
    add("post", "/auth/login", "public", false);
    add("post", "/auth/logout", "authenticated", false);
    add("get", "/me", "authenticated", false);
    // 67 (WB-003, PM-4 (a), 02 §6.2: any signed-in user, current password needed).
    add("post", "/me/password", "authenticated", false);
    // 4 to 10: organizations, workspaces, projects.
    add("get", "/organizations", "authenticated", true); // filtered by membership
    add("post", "/organizations", "org.create", false);
    add(
        "get",
        "/organizations/{orgId}/workspaces",
        "scope.read",
        false,
    );
    add(
        "post",
        "/organizations/{orgId}/workspaces",
        "org.manage",
        false,
    );
    add("get", "/workspaces/{wsId}/projects", "scope.read", false);
    add("get", "/projects/{projectId}", "scope.read", false);
    add(
        "post",
        "/workspaces/{wsId}/projects",
        "project.create",
        false,
    );
    // 11 to 14: users.
    add("get", "/users", "user.manage", false);
    add("post", "/users", "user.manage", false);
    add("post", "/users/{userId}/disable", "user.manage", false);
    add(
        "post",
        "/users/{userId}/reset-password",
        "user.manage",
        false,
    );
    // 15 to 23: members at three scopes.
    for scope in SCOPES {
        add(
            "get",
            &format!("/{scope}/{{id}}/members"),
            "scope.read",
            false,
        );
    }
    for scope in SCOPES {
        add(
            "put",
            &format!("/{scope}/{{id}}/members/{{userId}}"),
            "member.manage",
            false,
        );
    }
    for scope in SCOPES {
        add(
            "delete",
            &format!("/{scope}/{{id}}/members/{{userId}}"),
            "member.manage",
            false,
        );
    }
    // 24 to 30: nodes.
    add("post", "/node-enrollments", "node.enroll_personal", true);
    add(
        "post",
        "/nodes/{nodeId}/activate",
        "node.enroll_shared",
        false,
    );
    add("get", "/nodes", "node.read", true);
    add("get", "/nodes/{nodeId}", "node.read", true);
    add("post", "/nodes/{nodeId}/disable", "node.revoke", true);
    add("post", "/nodes/{nodeId}/enable", "node.revoke", true);
    // WB-012 3.4: `setNodeRootfulRuntime`.
    add(
        "put",
        "/nodes/{nodeId}/rootful-runtime",
        "node.enroll_shared",
        false,
    );
    add("get", "/nodes/{nodeId}/trust-grants", "node.owner", false);
    // 31 to 34: agents.
    add("get", "/agent-frameworks", "authenticated", false);
    add(
        "get",
        "/projects/{projectId}/agent-definitions",
        "scope.read",
        false,
    );
    add("get", "/agent-definitions/{id}", "scope.read", false);
    add(
        "post",
        "/projects/{projectId}/agent-definitions",
        "agent.edit",
        false,
    );
    // 35 to 40: execution policy at three scopes.
    for scope in SCOPES {
        add(
            "get",
            &format!("/{scope}/{{id}}/execution-policy"),
            "scope.read",
            false,
        );
    }
    for scope in SCOPES {
        add(
            "put",
            &format!("/{scope}/{{id}}/execution-policy"),
            "policy.edit",
            // D40: only the organization scope is admin only; workspace and project are plain
            // `policy.edit` (02 §6.2 row 204, 08 §2).
            scope == "organizations",
        );
    }
    // 41 to 46: secrets.
    add("get", "/provider-keys", "secret.write", false);
    add("put", "/provider-keys/{provider}", "secret.write", false);
    add("delete", "/provider-keys/{provider}", "secret.write", false);
    add(
        "get",
        "/projects/{projectId}/git-credential",
        "secret.write_project",
        false,
    );
    add(
        "put",
        "/projects/{projectId}/git-credential",
        "secret.write_project",
        false,
    );
    add(
        "delete",
        "/projects/{projectId}/git-credential",
        "secret.write_project",
        false,
    );
    // 47 to 48: workflow definitions.
    add(
        "get",
        "/projects/{projectId}/workflow-definitions",
        "scope.read",
        false,
    );
    add(
        "post",
        "/projects/{projectId}/workflow-definitions",
        "agent.edit",
        false,
    );
    // 49 to 55: runs.
    add(
        "post",
        "/projects/{projectId}/workflow-runs",
        "run.submit",
        false,
    );
    add(
        "get",
        "/projects/{projectId}/workflow-runs",
        "run.read",
        false,
    );
    add("get", "/workflow-runs/{runId}", "run.read", false);
    add("post", "/workflow-runs/{runId}/cancel", "run.cancel", false);
    add("get", "/workflow-runs/{runId}/events", "run.read", false);
    add("get", "/workflow-runs/{runId}/stream", "run.read", false);
    add(
        "post",
        "/workflow-tasks/{taskId}/resolve",
        "task.retry_suspended",
        false,
    );
    // 56 to 58: approvals.
    add("get", "/approvals", "run.read", false);
    add("post", "/approvals/{id}/grant", "approval.decide", false);
    add("post", "/approvals/{id}/reject", "approval.decide", false);
    // 59 to 61: evidence.
    add(
        "get",
        "/workflow-runs/{runId}/evidence",
        "evidence.read",
        false,
    );
    add("get", "/evidence/{evidenceId}", "evidence.read", false);
    add(
        "get",
        "/evidence/{evidenceId}/content",
        "evidence.read",
        false,
    );
    // 62 to 66 of 2.16: audit, openapi, operations (the last three are outside the /api/v1 prefix).
    add("get", "/audit-records", "audit.read", false);
    add("get", "/openapi.json", "authenticated", false);
    add("get", "/healthz", "public", false);
    add("get", "/readyz", "public", false);
    add("get", "/metrics", "metrics.bearer", false);

    rows
}

/// Permission names of 08 §2 plus the four non-permission labels of 2.16.
const LABELS: [&str; 25] = [
    "public",
    "authenticated",
    "node.owner",
    "metrics.bearer",
    "org.create",
    "org.manage",
    "project.create",
    "user.manage",
    "scope.read",
    "member.manage",
    "node.enroll_personal",
    "node.enroll_shared",
    "node.read",
    "node.revoke",
    "agent.edit",
    "policy.edit",
    "secret.write",
    "secret.write_project",
    "run.submit",
    "run.read",
    "run.cancel",
    "evidence.read",
    "audit.read",
    "approval.decide",
    "task.retry_suspended",
];

const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

fn run_openapi() -> Vec<u8> {
    let output = Command::new(env!("CARGO_BIN_EXE_wb-server"))
        .arg("openapi")
        .output()
        .expect("spawn wb-server openapi");
    assert!(
        output.status.success(),
        "wb-server openapi exited with {:?}: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn parse(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("wb-server openapi prints JSON")
}

/// Every (method, path) -> operation object of the document.
fn operations(doc: &Value) -> BTreeMap<(String, String), &Value> {
    let paths = doc["paths"].as_object().expect("paths is an object");
    let mut ops = BTreeMap::new();
    for (path, item) in paths {
        for (key, op) in item.as_object().expect("path item is an object") {
            if METHODS.contains(&key.as_str()) {
                ops.insert((key.clone(), path.clone()), op);
            }
        }
    }
    ops
}

/// `{scope}` form of a path without the prefix, so the three scoped copies share one entry.
fn shape(path: &str) -> String {
    let path = path.strip_prefix(API).unwrap_or(path);
    for scope in SCOPES {
        if let Some(rest) = path.strip_prefix(&format!("/{scope}/{{id}}")) {
            return format!("/{{scope}}/{{id}}{rest}");
        }
    }
    path.to_owned()
}

/// Operations whose request has a JSON body, transcribed from 02 §6.2 and WB-003 2.15 (not read
/// from `routes.rs`).
const WITH_BODY: [(&str, &str); 20] = [
    ("post", "/auth/login"),
    ("post", "/me/password"),
    ("post", "/organizations"),
    ("post", "/organizations/{orgId}/workspaces"),
    ("post", "/workspaces/{wsId}/projects"),
    ("post", "/users"),
    ("post", "/users/{userId}/reset-password"),
    ("put", "/{scope}/{id}/members/{userId}"),
    ("post", "/node-enrollments"),
    ("post", "/nodes/{nodeId}/activate"),
    ("put", "/nodes/{nodeId}/rootful-runtime"),
    ("post", "/projects/{projectId}/agent-definitions"),
    ("put", "/{scope}/{id}/execution-policy"),
    ("put", "/provider-keys/{provider}"),
    ("put", "/projects/{projectId}/git-credential"),
    ("post", "/projects/{projectId}/workflow-definitions"),
    ("post", "/projects/{projectId}/workflow-runs"),
    ("post", "/workflow-tasks/{taskId}/resolve"),
    ("post", "/approvals/{id}/grant"),
    ("post", "/approvals/{id}/reject"),
];

/// Collection routes (`limit`, `cursor`), same source.
const LISTS: [&str; 16] = [
    "/agent-frameworks",
    "/approvals",
    "/audit-records",
    "/nodes",
    "/nodes/{nodeId}/trust-grants",
    "/organizations",
    "/organizations/{orgId}/workspaces",
    "/{scope}/{id}/members",
    "/projects/{projectId}/agent-definitions",
    "/projects/{projectId}/workflow-definitions",
    "/projects/{projectId}/workflow-runs",
    "/provider-keys",
    "/users",
    "/workflow-runs/{runId}/events",
    "/workflow-runs/{runId}/evidence",
    "/workspaces/{wsId}/projects",
];

fn has_body(method: &str, path: &str) -> bool {
    let key = shape(path);
    WITH_BODY.iter().any(|(m, p)| *m == method && *p == key)
}

fn is_list(method: &str, path: &str) -> bool {
    method == "get" && LISTS.contains(&shape(path).as_str())
}

/// Error and refusal statuses declared on an operation, by the matrix of WB-003 2.9, computed from
/// the transcribed row alone.
fn expected_statuses(method: &str, path: &str, permission: &str) -> BTreeSet<&'static str> {
    let login = method == "post" && path == format!("{API}/auth/login");
    let metrics = path == "/metrics";
    let readyz = path == "/readyz";
    let not_get = method != "get";
    let mut want = BTreeSet::from(["421", "500"]);
    let mut add_if = |cond: bool, status: &'static str| {
        if cond {
            want.insert(status);
        }
    };
    add_if(has_body(method, path) || is_list(method, path), "400");
    add_if(permission != "public" || login, "401");
    add_if(
        !matches!(permission, "public" | "authenticated" | "metrics.bearer") || not_get,
        "403",
    );
    // WB-008-tasks 2.8: `createNodeEnrollment` alone also answers 404 (a scope the caller cannot see).
    let node_enrollment = method == "post" && path == format!("{API}/node-enrollments");
    add_if(path.contains('{') || metrics || node_enrollment, "404");
    add_if(not_get, "409");
    // 02 §6.1 (2026-12-26): 422 `input.unprocessable` on the two routes that create a definition.
    let creates_a_definition = method == "post"
        && [
            "/projects/{projectId}/agent-definitions",
            "/projects/{projectId}/workflow-definitions",
        ]
        .contains(&shape(path).as_str());
    add_if(creates_a_definition, "422");
    add_if(not_get, "413");
    add_if(not_get, "415");
    add_if(login, "429");
    add_if(readyz, "503");
    want
}

/// 3B-29 (declared): per operation, the 4xx and 5xx statuses are exactly those of the matrix.
#[test]
fn t3b29_declared_error_statuses_follow_the_matrix() {
    let doc = parse(&run_openapi());
    let ops = operations(&doc);
    let mut bad = Vec::new();
    for (method, path, permission, _) in expected() {
        let Some(op) = ops.get(&(method.clone(), path.clone())) else {
            bad.push(format!("{method} {path}: absent"));
            continue;
        };
        let got: BTreeSet<&str> = op["responses"]
            .as_object()
            .expect("responses is an object")
            .keys()
            .map(String::as_str)
            .filter(|s| s.starts_with('4') || s.starts_with('5'))
            .collect();
        let want = expected_statuses(&method, &path, permission);
        if got != want {
            bad.push(format!(
                "{method} {path} ({permission}): want {want:?}, got {got:?}"
            ));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// 3B-29: a declared refusal carries the one error body, never a bare description.
#[test]
fn t3b29_every_declared_error_is_the_error_response() {
    let doc = parse(&run_openapi());
    let mut bad = Vec::new();
    for ((method, path), op) in operations(&doc) {
        for (status, response) in op["responses"].as_object().expect("responses") {
            if !(status.starts_with('4') || status.starts_with('5')) {
                continue;
            }
            let reference = response["content"]["application/json"]["schema"]["$ref"].as_str();
            if reference != Some("#/components/schemas/ErrorResponse") {
                bad.push(format!("{method} {path} {status}: schema {reference:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// 3B-29: login's 429 names the `Retry-After` header, and no other operation declares 429.
#[test]
fn t3b29_login_429_declares_retry_after() {
    let doc = parse(&run_openapi());
    let ops = operations(&doc);
    let login = ops
        .get(&("post".to_owned(), format!("{API}/auth/login")))
        .expect("login present");
    let header = &login["responses"]["429"]["headers"]["Retry-After"];
    assert!(
        header.is_object(),
        "429 of login has no Retry-After header: {header}"
    );
    assert!(
        header["schema"].is_object(),
        "Retry-After carries a schema: {header}"
    );
    let others: Vec<_> = ops
        .iter()
        .filter(|(key, op)| {
            **key != ("post".to_owned(), format!("{API}/auth/login"))
                && op["responses"].get("429").is_some()
        })
        .map(|(key, _)| key)
        .collect();
    assert!(others.is_empty(), "429 declared outside login: {others:?}");
}

/// The transcribed body and list sets agree with the document's own `requestBody` and `limit`
/// parameters, so the matrix test above cannot pass on a wrong transcription.
#[test]
fn t3b29_transcribed_body_and_list_sets_match_the_document() {
    let doc = parse(&run_openapi());
    let ops = operations(&doc);
    let mut bad = Vec::new();
    for (method, path, ..) in expected() {
        let Some(op) = ops.get(&(method.clone(), path.clone())) else {
            continue;
        };
        if op.get("requestBody").is_some() != has_body(&method, &path) {
            bad.push(format!("{method} {path}: requestBody disagrees"));
        }
        let limit = op["parameters"]
            .as_array()
            .is_some_and(|p| p.iter().any(|x| x["name"] == "limit"));
        if limit != is_list(&method, &path) {
            bad.push(format!("{method} {path}: limit parameter disagrees"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Row 67 (WB-003, B-02): `changeMyPassword`, tag `auth`, typed body, 204.
#[test]
fn t3b29_row_67_change_my_password_shape() {
    let doc = parse(&run_openapi());
    let ops = operations(&doc);
    let op = ops
        .get(&("post".to_owned(), format!("{API}/me/password")))
        .expect("POST /api/v1/me/password present");
    assert_eq!(op["operationId"], "changeMyPassword");
    assert_eq!(op["tags"][0], "auth");
    assert_eq!(op["x-permission"], "authenticated");
    assert_eq!(
        op["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ChangePasswordRequest"
    );
    assert!(
        op["responses"].get("204").is_some(),
        "success status is 204"
    );
}

#[test]
fn a27_transcribed_table_has_67_distinct_rows() {
    let rows = expected();
    assert_eq!(
        rows.len(),
        68,
        "2.16 lists 66 routes, WB-003 and WB-012 add one each"
    );
    let keys: BTreeSet<_> = rows.iter().map(|(m, p, ..)| (m, p)).collect();
    assert_eq!(keys.len(), 68, "no duplicate (method, path) in the table");
    for (_, _, permission, _) in &rows {
        assert!(LABELS.contains(permission), "unknown label {permission}");
    }
}

#[test]
fn a27_document_is_openapi_3_1() {
    let doc = parse(&run_openapi());
    assert_eq!(doc["openapi"], "3.1.0");
}

#[test]
fn a27_method_path_set_equals_the_route_table() {
    let doc = parse(&run_openapi());
    let actual: BTreeSet<(String, String)> = operations(&doc).into_keys().collect();
    let want: BTreeSet<(String, String)> =
        expected().into_iter().map(|(m, p, ..)| (m, p)).collect();

    let missing: Vec<_> = want.difference(&actual).collect();
    let extra: Vec<_> = actual.difference(&want).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "missing from document: {missing:?}\nnot in the route table: {extra:?}"
    );
    assert_eq!(actual.len(), 68);
}

#[test]
fn a27_every_operation_has_exactly_one_x_permission() {
    let doc = parse(&run_openapi());
    let ops = operations(&doc);
    let mut bad = Vec::new();
    for ((method, path), op) in &ops {
        let obj = op.as_object().expect("operation is an object");
        let permission_keys: Vec<_> = obj
            .keys()
            .filter(|k| k.starts_with("x-permission") && *k != "x-permission-condition")
            .collect();
        if permission_keys != ["x-permission"] {
            bad.push(format!("{method} {path}: keys {permission_keys:?}"));
            continue;
        }
        match obj["x-permission"].as_str() {
            Some(label)
                if !label.is_empty()
                    && !label.contains(char::is_whitespace)
                    && !label.contains(',')
                    && LABELS.contains(&label) => {}
            other => bad.push(format!("{method} {path}: x-permission {other:?}")),
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn a27_each_operation_carries_the_label_of_its_row() {
    let doc = parse(&run_openapi());
    let ops = operations(&doc);
    let mut bad = Vec::new();
    for (method, path, permission, condition) in expected() {
        let Some(op) = ops.get(&(method.clone(), path.clone())) else {
            bad.push(format!("{method} {path}: absent"));
            continue;
        };
        if op["x-permission"] != permission {
            bad.push(format!(
                "{method} {path}: want {permission}, got {}",
                op["x-permission"]
            ));
        }
        if condition {
            let text = op["x-permission-condition"].as_str().unwrap_or("");
            if text.is_empty() {
                bad.push(format!("{method} {path}: missing x-permission-condition"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// D40: the extra condition on `PUT .../execution-policy` belongs to the organization row only.
#[test]
fn a27_d40_policy_condition_only_on_the_organization_put() {
    let doc = parse(&run_openapi());
    let ops = operations(&doc);
    let org = ops
        .get(&(
            "put".to_owned(),
            format!("{API}/organizations/{{id}}/execution-policy"),
        ))
        .expect("PUT organizations execution-policy present");
    assert_eq!(
        org["x-permission-condition"].as_str(),
        Some("organization scope admin only"),
        "organization row keeps its condition text"
    );
    for scope in ["workspaces", "projects"] {
        let path = format!("{API}/{scope}/{{id}}/execution-policy");
        let op = ops
            .get(&("put".to_owned(), path.clone()))
            .unwrap_or_else(|| panic!("PUT {path} present"));
        assert_eq!(op["x-permission"], "policy.edit", "PUT {path}");
        assert!(
            op.get("x-permission-condition").is_none(),
            "PUT {path} must not carry x-permission-condition, got {}",
            op["x-permission-condition"]
        );
    }
}

/// D40: the conditions are the seven of the amended 02 §6.2 / 08 §2, no more, no fewer.
#[test]
fn a27_d40_exactly_the_expected_rows_carry_a_condition() {
    let doc = parse(&run_openapi());
    let actual: BTreeSet<(String, String)> = operations(&doc)
        .into_iter()
        .filter(|(_, op)| op.get("x-permission-condition").is_some())
        .map(|(key, _)| key)
        .collect();
    let want: BTreeSet<(String, String)> = expected()
        .into_iter()
        .filter(|(.., condition)| *condition)
        .map(|(method, path, ..)| (method, path))
        .collect();
    assert_eq!(want.len(), 7, "amended table has seven condition rows");
    assert_eq!(actual, want);
}

#[test]
fn a28_output_is_byte_identical_to_the_committed_file() {
    let committed = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/openapi.json"))
        .expect("read crates/wb-server/openapi.json");
    let output = run_openapi();
    assert!(
        output == committed,
        "wb-server openapi differs from crates/wb-server/openapi.json ({} vs {} bytes); \
         regenerate with `cargo run -q -p wb-server -- openapi > crates/wb-server/openapi.json`",
        output.len(),
        committed.len()
    );
}

#[test]
fn a28_two_runs_are_identical() {
    let first = run_openapi();
    let second = run_openapi();
    assert!(first == second, "two runs of wb-server openapi differ");
}

#[test]
fn a28_output_is_two_space_pretty_json_with_one_trailing_newline() {
    let output = run_openapi();
    let text = String::from_utf8(output).expect("utf-8");
    assert!(text.ends_with("}\n") && !text.ends_with("\n\n"));
    let doc: Value = serde_json::from_str(&text).expect("json");
    let expected = serde_json::to_string_pretty(&doc).expect("pretty") + "\n";
    assert_eq!(text, expected, "pretty-printed with 2 spaces and a newline");
}

#[test]
fn contract_wb_server_without_arguments_exits_2_with_usage() {
    let output = Command::new(env!("CARGO_BIN_EXE_wb-server"))
        .output()
        .expect("spawn wb-server");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("usage: wb-server"));
}

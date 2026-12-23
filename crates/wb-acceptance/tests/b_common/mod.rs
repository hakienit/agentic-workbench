//! Helpers shared by the part B test files of WB-003 (task Q-04). A test file includes them with
//! `mod a_common; mod b_common; mod support;`. `a_common` (server, login, users, audit chain) is
//! reused as is; it has no organization, workspace, project or membership helper, so those live
//! here. Nothing here changes `support/` or `a_common`.
//!
//! How to run the part B tests by hand (the same binary `scripts/check.sh` builds, D-01):
//!
//! ```text
//! cargo build -p wb-server --features failpoints --target-dir target/wb-acceptance
//! export WB_SERVER_BIN="$PWD/target/wb-acceptance/debug/wb-server"
//! . "$(bash scripts/pg-test-cluster.sh env | sed 's/^source //')"
//! cargo test -p wb-acceptance --test b_tenancy --test b_members --test b_input \
//!     --test b_routes --test b_at01
//! ```
//!
//! Two tests need the `failpoints` build above (a default build ignores `WB_FAILPOINTS`, and those
//! tests then fail with a message that says so): `t3b07_...` (b_tenancy) and
//! `t3b29_500_...` (b_routes). `t3b29_503_...` runs the shared cluster behind a small TCP
//! forwarder, as `a_postgres_down.rs` does; it starts and stops no cluster.
//!
//! Roles are seeded with SQL as the database owner (`grant`) in the tests of `b_tenancy` and
//! `b_input`, so a failure of the tenancy routes does not depend on the member routes. `b_members`
//! grants through the HTTP routes where the route is not what the test proves.
#![allow(
    dead_code,
    unused_imports,
    reason = "every part B file includes this module and uses a subset of it"
)]

pub use crate::a_common::*;
use crate::support::db::{Session, TestDb};
use crate::support::{Client, Response, Server, ServerOpts};

/// Fixed UUIDs for "an id that exists nowhere" (the `uuid` dev-dependency has no generator).
pub const UNKNOWN_ID: &str = "00000000-0000-4000-8000-0000000000aa";
pub const OTHER_ID: &str = "00000000-0000-4000-8000-0000000000bb";

pub fn status(r: &Response) -> u16 {
    r.status.as_u16()
}

/// 8-4-4-4-12 hexadecimal digits.
pub fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(n, p)| p.len() == *n && p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// One test world: a database with one installation admin, a server on it, the owner session and
/// the admin's signed-in client. Field order is drop order: the server goes first, the database
/// last. Every test ends with `w.server.finish().await`.
pub struct World {
    pub server: Server,
    pub owner: Session,
    pub admin: Client,
    pub admin_id: String,
    pub db: TestDb,
}

pub async fn world() -> World {
    world_with(|o| o).await
}

pub async fn world_with(tweak: impl FnOnce(ServerOpts) -> ServerOpts) -> World {
    let (db, server) = admin_server(tweak).await;
    let owner = db.owner().await;
    let admin = admin_client(&server).await;
    let me = admin.get(&format!("{API}/me")).send().await;
    assert_eq!(status(&me), 200, "GET /me: {}", me.text());
    let admin_id = me.json()["id"].as_str().expect("UserDto.id").to_string();
    World {
        server,
        owner,
        admin,
        admin_id,
        db,
    }
}

impl World {
    /// `POST /users` as the installation admin, then a signed-in client for the new user.
    pub async fn user(&self, name: &str) -> (String, Client) {
        let email = format!("{name}@example.test");
        let id = create_user(&self.server, &self.admin, &email, USER_PW).await;
        let client = signed_in(&self.server, &email, USER_PW).await;
        (id, client)
    }

    /// Seeds a membership row as the database owner (no route involved).
    pub async fn grant(
        &self,
        user: &str,
        org: &str,
        workspace: Option<&str>,
        project: Option<&str>,
        role: &str,
    ) {
        grant(&self.owner, user, org, workspace, project, role).await;
    }

    pub async fn count(&self, sql: &str) -> i64 {
        count(&self.owner, sql).await
    }
}

fn lit(v: Option<&str>) -> String {
    match v {
        Some(id) => {
            assert!(is_uuid(id), "not a UUID: {id}");
            format!("'{id}'::uuid")
        }
        None => "NULL".to_string(),
    }
}

/// `INSERT INTO membership` as the database owner. The ids come from server answers and test
/// constants, and `lit` checks they are UUIDs.
pub async fn grant(
    owner: &Session,
    user: &str,
    org: &str,
    workspace: Option<&str>,
    project: Option<&str>,
    role: &str,
) {
    let sql = format!(
        "INSERT INTO membership (id, user_id, organization_id, workspace_id, project_id, role)
         VALUES (gen_random_uuid(), {}, {}, {}, {}, '{role}')",
        lit(Some(user)),
        lit(Some(org)),
        lit(workspace),
        lit(project)
    );
    owner
        .execute(sql.as_str(), &[])
        .await
        .unwrap_or_else(|e| panic!("cannot seed a membership: {e}"));
}

/// Number of `membership` rows of `user` at exactly this scope.
pub async fn membership_rows(
    owner: &Session,
    user: &str,
    org: &str,
    workspace: Option<&str>,
    project: Option<&str>,
) -> i64 {
    count(
        owner,
        &format!(
            "SELECT count(*) FROM membership WHERE user_id = {} AND organization_id = {}
               AND workspace_id IS NOT DISTINCT FROM {} AND project_id IS NOT DISTINCT FROM {}",
            lit(Some(user)),
            lit(Some(org)),
            lit(workspace),
            lit(project)
        ),
    )
    .await
}

/// The roles of `user` at exactly this scope (one element when the unique key holds).
pub async fn membership_roles(
    owner: &Session,
    user: &str,
    org: &str,
    workspace: Option<&str>,
    project: Option<&str>,
) -> Vec<String> {
    texts(
        owner,
        &format!(
            "SELECT role FROM membership WHERE user_id = {} AND organization_id = {}
               AND workspace_id IS NOT DISTINCT FROM {} AND project_id IS NOT DISTINCT FROM {}",
            lit(Some(user)),
            lit(Some(org)),
            lit(workspace),
            lit(project)
        ),
    )
    .await
}

/// Number of organization-level admin rows of `org`.
pub async fn org_admin_rows(owner: &Session, org: &str) -> i64 {
    count(
        owner,
        &format!(
            "SELECT count(*) FROM membership WHERE organization_id = {} AND workspace_id IS NULL
               AND project_id IS NULL AND role = 'admin'",
            lit(Some(org))
        ),
    )
    .await
}

/// `count(*)` of each table, in order.
pub async fn table_counts(owner: &Session, tables: &[&str]) -> Vec<i64> {
    let mut out = Vec::new();
    for t in tables {
        out.push(count(owner, &format!("SELECT count(*) FROM {t}")).await);
    }
    out
}

pub async fn audit_total(owner: &Session) -> i64 {
    count(owner, "SELECT count(*) FROM audit_record").await
}

/// Records of `action` with `outcome`, as `(actor_id, actor_type, target_id, organization_id)`.
pub async fn audit_of(
    owner: &Session,
    action: &str,
    outcome: &str,
) -> Vec<(Option<String>, String, Option<String>, Option<String>)> {
    owner
        .query(
            format!(
                "SELECT actor_id::text, actor_type, target_id, organization_id::text
                 FROM audit_record WHERE action = '{action}' AND outcome = '{outcome}'
                 ORDER BY chain_seq"
            )
            .as_str(),
            &[],
        )
        .await
        .unwrap_or_else(|e| panic!("cannot read audit_record: {e}"))
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
        .collect()
}

/// The text of `GET /metrics` (needs `ServerOpts::metrics_token(METRICS_TOKEN)`).
pub async fn metrics_text(server: &Server) -> String {
    let r = server
        .client()
        .get("/metrics")
        .header("authorization", &format!("Bearer {METRICS_TOKEN}"))
        .send()
        .await;
    assert_eq!(status(&r), 200, "GET /metrics: {}", r.text());
    r.text()
}

/// Every `wb_authz_denied_total{action="..."}` series of `GET /metrics` (D-2), as `(action, value)`
/// in the order of the text.
pub async fn authz_denied_series(server: &Server) -> Vec<(String, u64)> {
    metrics_text(server)
        .await
        .lines()
        .filter_map(|l| l.strip_prefix("wb_authz_denied_total{action=\""))
        .map(|rest| {
            let (action, value) = rest
                .split_once("\"} ")
                .unwrap_or_else(|| panic!("not a series line: {rest}"));
            let n = value
                .trim()
                .parse()
                .unwrap_or_else(|_| panic!("value is not a number: {value}"));
            (action.to_string(), n)
        })
        .collect()
}

/// `wb_authz_denied_total{action="<action>"}`; panics when the series is absent (every one of the
/// twelve is rendered at 0 when unused).
pub async fn authz_denied(server: &Server, action: &str) -> u64 {
    authz_denied_series(server)
        .await
        .into_iter()
        .find(|(a, _)| a == action)
        .unwrap_or_else(|| panic!("no wb_authz_denied_total series for {action}"))
        .1
}

// ---------------------------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------------------------

pub async fn send(
    c: &Client,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Response {
    let req = c.request(method, path);
    match body {
        Some(b) => req.json(&b).send().await,
        None => req.send().await,
    }
}

fn entity_body(slug: &str) -> serde_json::Value {
    serde_json::json!({"slug": slug, "name": format!("Name of {slug}")})
}

pub async fn create_org(c: &Client, slug: &str) -> Response {
    send(
        c,
        "POST",
        &format!("{API}/organizations"),
        Some(entity_body(slug)),
    )
    .await
}

pub async fn create_ws(c: &Client, org: &str, slug: &str) -> Response {
    send(
        c,
        "POST",
        &format!("{API}/organizations/{org}/workspaces"),
        Some(entity_body(slug)),
    )
    .await
}

pub async fn create_project(c: &Client, ws: &str, slug: &str) -> Response {
    send(
        c,
        "POST",
        &format!("{API}/workspaces/{ws}/projects"),
        Some(entity_body(slug)),
    )
    .await
}

fn created_id(r: &Response, what: &str) -> String {
    assert_eq!(status(r), 201, "create {what}: {}", r.text());
    let id = r.json()["id"]
        .as_str()
        .expect("DTO.id is a string")
        .to_string();
    assert!(is_uuid(&id), "{what}: id is not a UUID: {id}");
    id
}

/// Creates an organization and returns its id (asserts 201).
pub async fn mk_org(c: &Client, slug: &str) -> String {
    created_id(&create_org(c, slug).await, "organization")
}

pub async fn mk_ws(c: &Client, org: &str, slug: &str) -> String {
    created_id(&create_ws(c, org, slug).await, "workspace")
}

pub async fn mk_project(c: &Client, ws: &str, slug: &str) -> String {
    created_id(&create_project(c, ws, slug).await, "project")
}

/// `scope` is `organizations`, `workspaces` or `projects`.
pub fn members_path(scope: &str, id: &str) -> String {
    format!("{API}/{scope}/{id}/members")
}

pub async fn put_member(c: &Client, scope: &str, id: &str, user: &str, role: &str) -> Response {
    send(
        c,
        "PUT",
        &format!("{}/{user}", members_path(scope, id)),
        Some(serde_json::json!({ "role": role })),
    )
    .await
}

pub async fn delete_member(c: &Client, scope: &str, id: &str, user: &str) -> Response {
    send(
        c,
        "DELETE",
        &format!("{}/{user}", members_path(scope, id)),
        None,
    )
    .await
}

pub async fn get(c: &Client, path: &str) -> Response {
    c.get(path).send().await
}

/// Most pages `walk` follows before it fails: a `nextCursor` that never ends must not hang a test.
const WALK_MAX_PAGES: usize = 1000;

/// The ids of every item of a list route, followed through `nextCursor` with `limit`.
pub async fn walk(c: &Client, path: &str, limit: u32) -> Vec<String> {
    let mut ids = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..WALK_MAX_PAGES {
        let mut url = format!("{path}?limit={limit}");
        if let Some(cur) = &cursor {
            url.push_str(&format!("&cursor={cur}"));
        }
        let r = get(c, &url).await;
        assert_eq!(status(&r), 200, "GET {url}: {}", r.text());
        let page = r.json();
        for item in page["items"].as_array().expect("items is an array") {
            ids.push(item["id"].as_str().expect("item.id").to_string());
        }
        match page["nextCursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => return ids,
        }
    }
    panic!(
        "GET {path}?limit={limit}: no last page after {WALK_MAX_PAGES} pages (a nextCursor that never ends)"
    );
}

pub fn ids_of(page: &serde_json::Value, key: &str) -> Vec<String> {
    page["items"]
        .as_array()
        .unwrap_or_else(|| panic!("no `items` array in {page}"))
        .iter()
        .map(|i| {
            i[key]
                .as_str()
                .unwrap_or_else(|| panic!("no `{key}` in {i}"))
                .to_string()
        })
        .collect()
}

//! WB-003 part B, tenancy, input and concurrency: 3B-19 to 3B-23 (limits of T-7: slug
//! `^[a-z][a-z0-9-]{0,62}$`, name 1 to 200 characters after trimming, description at most 2000, no
//! control or bidi characters, body at most 64 KiB, page `limit` 1 to 200 with default 50).
//!
//! Every refusal case is sent by an authorised actor, because authorisation comes before body
//! validation (contract 2.10 step 7): an unauthorised caller would get 403 or 404 and the test would
//! prove nothing about the input.

mod a_common;
mod b_common;
mod support;

use b_common::*;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use support::{Client, Response, admin_create};

const ENTITIES: [&str; 3] = ["organization", "workspace", "project"];

/// A create route and the parents it needs.
struct Targets {
    org_path: String,
    ws_path: String,
    project_path: String,
}

impl Targets {
    fn path(&self, entity: &str) -> &str {
        match entity {
            "organization" => &self.org_path,
            "workspace" => &self.ws_path,
            _ => &self.project_path,
        }
    }
}

async fn post_raw(c: &Client, path: &str, content_type: Option<&str>, body: &[u8]) -> Response {
    let req = c.request("POST", path).body(body);
    match content_type {
        Some(ct) => req.header("content-type", ct).send().await,
        None => req.send().await,
    }
}

async fn post_json(c: &Client, path: &str, body: &Value) -> Response {
    c.request("POST", path).json(body).send().await
}

/// An organization and a workspace to post into, and the three create paths.
async fn targets(w: &World, tag: &str) -> (Targets, String, String) {
    let org = mk_org(&w.admin, &format!("{tag}-org")).await;
    let ws = mk_ws(&w.admin, &org, &format!("{tag}-ws")).await;
    let t = Targets {
        org_path: format!("{API}/organizations"),
        ws_path: format!("{API}/organizations/{org}/workspaces"),
        project_path: format!("{API}/workspaces/{ws}/projects"),
    };
    (t, org, ws)
}

async fn rows(w: &World) -> (Vec<i64>, i64) {
    (
        table_counts(&w.owner, &["organization", "workspace", "project"]).await,
        audit_total(&w.owner).await,
    )
}

// ---------------------------------------------------------------------------------------------
// 3B-19
// ---------------------------------------------------------------------------------------------

/// 3B-19: Given a `POST` body that names `organizationId` or `workspaceId` (own or another tenant's),
/// when it is sent to the workspace or project create route, then the answer is 400 for the unknown
/// field (`field` names it) and no row exists. The caller is an `admin` of organization A only;
/// organization B is another tenant.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b19_a_body_that_names_a_parent_id_is_refused_with_400() {
    let w = world().await;
    let org_a = mk_org(&w.admin, "tenant-a").await;
    let ws_a = mk_ws(&w.admin, &org_a, "ws-a").await;
    let org_b = mk_org(&w.admin, "tenant-b").await;
    let ws_b = mk_ws(&w.admin, &org_b, "ws-b").await;
    let (user, client) = w.user("admin-of-a").await;
    w.grant(&user, &org_a, None, None, "admin").await;
    let before = rows(&w).await;

    let cases = [
        (
            "workspace route",
            format!("{API}/organizations/{org_a}/workspaces"),
        ),
        ("project route", format!("{API}/workspaces/{ws_a}/projects")),
    ];
    for (route, path) in cases {
        for (field, value) in [
            ("organizationId", &org_a),
            ("organizationId", &org_b),
            ("workspaceId", &ws_a),
            ("workspaceId", &ws_b),
        ] {
            let r = post_json(
                &client,
                &path,
                &json!({"slug": "smuggled", "name": "Smuggled", field: value}),
            )
            .await;
            assert_eq!(status(&r), 400, "{route}: {field}={value}: {}", r.text());
            assert_eq!(
                error_of(&r),
                ("input.invalid".to_string(), Some(field.to_string())),
                "{route}: {field}={value}"
            );
        }
    }
    assert_eq!(rows(&w).await, before, "a refused body wrote a row");
    assert_eq!(
        w.count("SELECT count(*) FROM workspace WHERE slug = 'smuggled'")
            .await
            + w.count("SELECT count(*) FROM project WHERE slug = 'smuggled'")
                .await,
        0
    );
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-20
// ---------------------------------------------------------------------------------------------

fn assert_duplicate(r: &Response, what: &str) {
    assert_eq!(status(r), 409, "{what}: {}", r.text());
    assert_eq!(
        error_of(r),
        ("conflict.duplicate".to_string(), Some("slug".to_string())),
        "{what}"
    );
}

/// 3B-20: Given an existing organization, workspace or project slug, when the same slug is created
/// again in the same parent, or in another parent (per case), then the answer is 409 with the
/// duplicate code of T-15, and 201. Organization slugs are unique across the installation, so an
/// organization has no "another parent": a second installation admin gets 409 too. The "another
/// parent" case is proved for workspaces (another organization) and for projects (another workspace
/// of the same organization, and a workspace of another organization).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b20_a_duplicate_slug_is_409_in_the_same_parent_and_201_in_another() {
    let w = world().await;

    // Organization: unique across the installation.
    let org_1 = mk_org(&w.admin, "dup").await;
    let before = table_counts(&w.owner, &["organization"]).await;
    assert_duplicate(
        &create_org(&w.admin, "dup").await,
        "organization, same installation",
    );
    let out = admin_create(&w.db, "second.admin@example.test", ADMIN_PW).await;
    assert!(out.status.success(), "second admin: {}", output_text(&out));
    let second = signed_in(&w.server, "second.admin@example.test", ADMIN_PW).await;
    assert_duplicate(
        &create_org(&second, "dup").await,
        "organization, other installation admin",
    );
    assert_eq!(
        table_counts(&w.owner, &["organization"]).await,
        before,
        "a 409 wrote an organization"
    );

    // Workspace: unique in its organization.
    let org_2 = mk_org(&w.admin, "dup-other-org").await;
    let ws_1 = mk_ws(&w.admin, &org_1, "same-ws").await;
    assert_duplicate(
        &create_ws(&w.admin, &org_1, "same-ws").await,
        "workspace, same organization",
    );
    let ws_other_org = create_ws(&w.admin, &org_2, "same-ws").await;
    assert_eq!(
        status(&ws_other_org),
        201,
        "workspace, another organization: {}",
        ws_other_org.text()
    );
    let ws_2 = ws_other_org.json()["id"].as_str().unwrap().to_string();
    assert_eq!(
        w.count("SELECT count(*) FROM workspace WHERE slug = 'same-ws'")
            .await,
        2,
        "one per organization"
    );

    // Project: unique in its workspace.
    let ws_sibling = mk_ws(&w.admin, &org_1, "sibling-ws").await;
    let _project = mk_project(&w.admin, &ws_1, "same-project").await;
    assert_duplicate(
        &create_project(&w.admin, &ws_1, "same-project").await,
        "project, same workspace",
    );
    for (what, ws) in [
        ("another workspace of the organization", &ws_sibling),
        ("a workspace of another organization", &ws_2),
    ] {
        let r = create_project(&w.admin, ws, "same-project").await;
        assert_eq!(status(&r), 201, "project, {what}: {}", r.text());
    }
    assert_eq!(
        w.count("SELECT count(*) FROM project WHERE slug = 'same-project'")
            .await,
        3
    );
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-21
// ---------------------------------------------------------------------------------------------

/// 3B-21: Given two identical creates of one slug sent at the same time, when both finish, then
/// exactly one answers 201 and the other 409. Five rounds per entity, each on a fresh slug.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t3b21_two_concurrent_identical_creates_make_one_row() {
    let w = world().await;
    let (t, _org, _ws) = targets(&w, "race").await;
    for entity in ENTITIES {
        for round in 0..5 {
            let slug = format!("race-{round}");
            let body = json!({"slug": slug, "name": format!("Race {round}")});
            let path = t.path(entity);
            let (a, b) = tokio::join!(
                post_json(&w.admin, path, &body),
                post_json(&w.admin, path, &body)
            );
            let mut statuses = [status(&a), status(&b)];
            statuses.sort_unstable();
            assert_eq!(
                statuses,
                [201, 409],
                "{entity} round {round}: a: {} b: {}",
                a.text(),
                b.text()
            );
            let loser = if status(&a) == 409 { &a } else { &b };
            assert_duplicate(loser, &format!("{entity} round {round}"));
            assert_eq!(
                w.count(&format!(
                    "SELECT count(*) FROM {entity} WHERE slug = '{slug}'"
                ))
                .await,
                1,
                "{entity} round {round}: exactly one row"
            );
        }
    }
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-22
// ---------------------------------------------------------------------------------------------

/// An `https` URL of exactly `len` bytes (D29: at most 2048).
fn repo_url_of_len(len: usize) -> String {
    let head = "https://example.test/";
    format!("{head}{}", "a".repeat(len - head.len()))
}

fn pad_to(json_text: &str, len: usize) -> Vec<u8> {
    assert!(json_text.len() <= len);
    let mut bytes = json_text.as_bytes().to_vec();
    bytes.resize(len, b' ');
    bytes
}

/// 3B-22: Given an empty, whitespace-only, over-long or bidi-or-control-character `slug` or `name`, a
/// body that is not valid UTF-8, a body over the size limit, or a body that is not JSON (per case),
/// when it is sent to a create route, then the answer is 400 with the `field` named, 400, 413 and
/// 415, and no row exists. Run on the three create routes. "Not JSON" is both a content type that is
/// not JSON (415) and JSON text that does not parse (400). Boundary values of T-7 are tried on both
/// sides: slug 63 and 64, name 200 and 201 characters, body 65536 and 65537 bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b22_malformed_input_is_refused_and_writes_no_row() {
    let w = world().await;
    let (t, _org, _ws) = targets(&w, "input").await;
    let before = rows(&w).await;

    for entity in ENTITIES {
        let path = t.path(entity);
        let ok_slug = "valid-slug";
        let ok_name = "Valid name";

        // 400 with the field named.
        let bad_slugs: Vec<(&str, String)> = vec![
            ("empty slug", String::new()),
            ("whitespace-only slug", "   ".to_string()),
            ("slug of 64 characters", "a".repeat(64)),
            ("slug with an upper case letter", "Upper".to_string()),
            ("slug that starts with a digit", "1abc".to_string()),
            ("slug with an underscore", "a_b".to_string()),
            ("slug with a space", "a b".to_string()),
            ("slug with a bidi override", "ab\u{202e}cd".to_string()),
            ("slug with a control character", "ab\u{0007}cd".to_string()),
        ];
        for (what, slug) in bad_slugs {
            let r = post_json(&w.admin, path, &json!({"slug": slug, "name": ok_name})).await;
            assert_eq!(status(&r), 400, "{entity}: {what}: {}", r.text());
            assert_eq!(
                error_of(&r),
                ("input.invalid".to_string(), Some("slug".to_string())),
                "{entity}: {what}"
            );
        }
        let bad_names: Vec<(&str, String)> = vec![
            ("empty name", String::new()),
            ("whitespace-only name", " \t ".to_string()),
            ("name of 201 characters", "a".repeat(201)),
            ("name of 201 two-byte characters", "\u{e9}".repeat(201)),
            (
                "name of 201 characters between spaces",
                format!("  {}  ", "a".repeat(201)),
            ),
            ("name with a bidi override", "Name\u{202e}".to_string()),
            ("name with a bidi isolate", "\u{2066}Name".to_string()),
            ("name with a NUL", "Na\u{0000}me".to_string()),
            ("name with a bell", "Na\u{0007}me".to_string()),
            ("name with a newline", "Na\nme".to_string()),
            ("name with DEL", "Na\u{007f}me".to_string()),
        ];
        for (what, name) in bad_names {
            let r = post_json(&w.admin, path, &json!({"slug": ok_slug, "name": name})).await;
            assert_eq!(status(&r), 400, "{entity}: {what}: {}", r.text());
            assert_eq!(
                error_of(&r),
                ("input.invalid".to_string(), Some("name".to_string())),
                "{entity}: {what}"
            );
        }
        for (what, body, field) in [
            ("missing slug", json!({"name": ok_name}), "slug"),
            ("missing name", json!({"slug": ok_slug}), "name"),
        ] {
            let r = post_json(&w.admin, path, &body).await;
            assert_eq!(status(&r), 400, "{entity}: {what}: {}", r.text());
            assert_eq!(
                error_of(&r),
                ("input.invalid".to_string(), Some(field.to_string())),
                "{entity}: {what}"
            );
        }
        if entity == "project" {
            for (what, body, field) in [
                (
                    "description of 2001 characters",
                    json!({"slug": ok_slug, "name": ok_name, "description": "d".repeat(2001)}),
                    "description",
                ),
                (
                    "http repoUrl",
                    json!({"slug": ok_slug, "name": ok_name, "repoUrl": "http://example.test/r.git"}),
                    "repoUrl",
                ),
                (
                    "repoUrl with user info",
                    json!({"slug": ok_slug, "name": ok_name, "repoUrl": "https://user:pw@example.test/r.git"}),
                    "repoUrl",
                ),
                (
                    "repoUrl with a fragment",
                    json!({"slug": ok_slug, "name": ok_name, "repoUrl": "https://example.com/r.git#x"}),
                    "repoUrl",
                ),
                (
                    "repoUrl with a query string (a token can hide there)",
                    json!({"slug": ok_slug, "name": ok_name, "repoUrl": "https://example.com/r.git?private_token=abc"}),
                    "repoUrl",
                ),
                (
                    "repoUrl with a bidi override",
                    json!({"slug": ok_slug, "name": ok_name, "repoUrl": "https://example.com/r\u{202e}.git"}),
                    "repoUrl",
                ),
                (
                    "repoUrl with an unclosed bracket host",
                    json!({"slug": ok_slug, "name": ok_name, "repoUrl": "https://[/x"}),
                    "repoUrl",
                ),
                (
                    "repoUrl of 2049 bytes",
                    json!({"slug": ok_slug, "name": ok_name, "repoUrl": repo_url_of_len(2049)}),
                    "repoUrl",
                ),
            ] {
                let r = post_json(&w.admin, path, &body).await;
                assert_eq!(status(&r), 400, "{entity}: {what}: {}", r.text());
                assert_eq!(
                    error_of(&r),
                    ("input.invalid".to_string(), Some(field.to_string())),
                    "{entity}: {what}"
                );
            }
        }

        // 400 without a field: invalid UTF-8, JSON text that does not parse, JSON of the wrong shape.
        let invalid_utf8: Vec<u8> =
            [&b"{\"slug\":\"valid-slug\",\"name\":\"\xff\xfe\"}"[..]].concat();
        for (what, bytes) in [
            ("body that is not valid UTF-8", invalid_utf8),
            (
                "JSON text that does not parse",
                b"this is not json".to_vec(),
            ),
            ("truncated JSON", b"{\"slug\":\"valid-slug\"".to_vec()),
            ("JSON array", b"[]".to_vec()),
            ("JSON null", b"null".to_vec()),
            (
                "a number in place of the name",
                b"{\"slug\":\"valid-slug\",\"name\":7}".to_vec(),
            ),
        ] {
            let r = post_raw(&w.admin, path, Some("application/json"), &bytes).await;
            assert_eq!(status(&r), 400, "{entity}: {what}: {}", r.text());
            assert_eq!(
                error_of(&r),
                ("input.invalid".to_string(), None),
                "{entity}: {what}"
            );
        }

        // 415: a body whose content type is not JSON.
        let valid = serde_json::to_vec(&json!({"slug": ok_slug, "name": ok_name})).unwrap();
        for (what, ct) in [
            ("text/plain", Some("text/plain")),
            ("form encoding", Some("application/x-www-form-urlencoded")),
            ("no content type", None),
        ] {
            let r = post_raw(&w.admin, path, ct, &valid).await;
            assert_eq!(status(&r), 415, "{entity}: {what}: {}", r.text());
            assert_eq!(
                error_of(&r).0,
                "request.unsupported_media_type",
                "{entity}: {what}"
            );
        }
        // A charset parameter is allowed: the body then fails on its slug, not on its type.
        let bad_slug_body = br#"{"slug":"BAD","name":"Valid name"}"#;
        let r = post_raw(
            &w.admin,
            path,
            Some("application/json; charset=utf-8"),
            bad_slug_body,
        )
        .await;
        assert_eq!(status(&r), 400, "{entity}: charset parameter: {}", r.text());
        assert_eq!(
            error_of(&r).1.as_deref(),
            Some("slug"),
            "{entity}: charset parameter"
        );

        // 413: the limit is 64 KiB. 65536 bytes pass the limit (and fail on the slug); 65537 do not.
        let at_limit = pad_to(r#"{"slug":"BAD","name":"x"}"#, 65536);
        let r = post_raw(&w.admin, path, Some("application/json"), &at_limit).await;
        assert_eq!(
            status(&r),
            400,
            "{entity}: body of exactly 65536 bytes: {}",
            r.text()
        );
        assert_eq!(
            error_of(&r).1.as_deref(),
            Some("slug"),
            "{entity}: body of 65536 bytes"
        );
        let over = pad_to(r#"{"slug":"BAD","name":"x"}"#, 65537);
        let r = post_raw(&w.admin, path, Some("application/json"), &over).await;
        assert_eq!(
            status(&r),
            413,
            "{entity}: body of 65537 bytes: {}",
            r.text()
        );
        assert_eq!(
            error_of(&r),
            ("request.too_large".to_string(), None),
            "{entity}: 65537 bytes"
        );
    }
    assert_eq!(
        rows(&w).await,
        before,
        "a refused input wrote a row or an audit record"
    );
    w.server.finish().await;
}

/// 3B-22, the other side of each boundary: the longest slug (63) and name (200 characters, counted as
/// characters not bytes), a name that is trimmed, and a description of exactly 2000 characters are
/// accepted. The stored name is the trimmed one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b22_values_on_the_limit_are_accepted_and_the_name_is_stored_trimmed() {
    let w = world().await;
    let (t, org, ws) = targets(&w, "limits").await;
    let long_slug = format!("a{}", "b".repeat(62));
    assert_eq!(long_slug.len(), 63);
    let long_name = "\u{e9}".repeat(200);

    for entity in ENTITIES {
        let r = post_json(
            &w.admin,
            t.path(entity),
            &json!({"slug": long_slug, "name": long_name}),
        )
        .await;
        assert_eq!(
            status(&r),
            201,
            "{entity}: slug 63, name 200 characters: {}",
            r.text()
        );
        assert_eq!(r.json()["slug"], long_slug.as_str());
        assert_eq!(r.json()["name"], long_name.as_str());
    }
    let r = post_json(
        &w.admin,
        t.path("project"),
        &json!({"slug": "trimmed", "name": "  Padded name \t", "description": "d".repeat(2000)}),
    )
    .await;
    assert_eq!(
        status(&r),
        201,
        "trimmed name, description of 2000: {}",
        r.text()
    );
    assert_eq!(
        r.json()["name"],
        "Padded name",
        "the answer carries the trimmed name"
    );
    // A repoUrl of exactly 2048 bytes (the limit) and an ordinary one with a port and a path.
    for (slug, url) in [
        ("url-at-limit", repo_url_of_len(2048)),
        (
            "url-with-port",
            "https://git.example.test:8443/o/r.git".to_string(),
        ),
    ] {
        let r = post_json(
            &w.admin,
            t.path("project"),
            &json!({"slug": slug, "name": "Url", "repoUrl": url}),
        )
        .await;
        assert_eq!(status(&r), 201, "{slug}: {}", r.text());
        assert_eq!(r.json()["repoUrl"], url.as_str(), "{slug}");
    }
    assert_eq!(
        texts(&w.owner, "SELECT name FROM project WHERE slug = 'trimmed'").await,
        vec!["Padded name"],
        "the stored name is trimmed"
    );
    let _ = (org, ws);
    w.server.finish().await;
}

// ---------------------------------------------------------------------------------------------
// 3B-23
// ---------------------------------------------------------------------------------------------

/// 3B-23: Given 120 organizations visible to the caller, when `GET /organizations?limit=50` is
/// followed through `nextCursor`, or called with `limit=0`, a `limit` above the maximum, or a cursor
/// that is not from a previous answer (per case), then the walk returns 120 distinct items in 3
/// pages, and the other cases answer 400.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3b23_pagination_walks_120_organizations_in_three_pages() {
    let w = world().await;
    let mut created = Vec::new();
    for i in 0..120 {
        created.push(mk_org(&w.admin, &format!("page-{i:03}")).await);
    }
    let path = format!("{API}/organizations");

    // The walk: pages of 50, 50 and 20, `nextCursor` on the first two only.
    let mut seen: Vec<String> = Vec::new();
    let mut sizes = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let url = match &cursor {
            Some(c) => format!("{path}?limit=50&cursor={c}"),
            None => format!("{path}?limit=50"),
        };
        let r = get(&w.admin, &url).await;
        assert_eq!(status(&r), 200, "GET {url}: {}", r.text());
        let page = r.json();
        sizes.push(page["items"].as_array().expect("items").len());
        seen.extend(ids_of(&page, "id"));
        match page["nextCursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
        assert!(sizes.len() < 10, "the walk does not end: {sizes:?}");
    }
    assert_eq!(sizes, vec![50, 50, 20], "three pages");
    let mut distinct = seen.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), 120, "120 distinct items");
    let mut expected = created.clone();
    expected.sort();
    assert_eq!(
        distinct, expected,
        "the walk returned exactly the organizations created"
    );
    let mut ascending = seen.clone();
    ascending.sort();
    assert_eq!(seen, ascending, "the list is in id order (contract 2.15)");

    // Sizes: the default, the maximum, one.
    let r = get(&w.admin, &path).await;
    assert_eq!(
        r.json()["items"].as_array().unwrap().len(),
        50,
        "default limit is 50"
    );
    assert!(
        r.json()["nextCursor"].is_string(),
        "default page is full, so nextCursor is present"
    );
    let r = get(&w.admin, &format!("{path}?limit=200")).await;
    assert_eq!(status(&r), 200, "limit=200 is the maximum: {}", r.text());
    assert_eq!(r.json()["items"].as_array().unwrap().len(), 120);
    assert!(
        r.json()["nextCursor"].is_null(),
        "no nextCursor on the last page"
    );
    let r = get(&w.admin, &format!("{path}?limit=1")).await;
    assert_eq!(r.json()["items"].as_array().unwrap().len(), 1);
    assert!(r.json()["nextCursor"].is_string());

    // 400 on every refused limit and cursor, with the field named.
    let eight_bytes = URL_SAFE_NO_PAD.encode([0u8, 0, 0, 0, 0, 0, 0, 1]);
    let seventeen_bytes = URL_SAFE_NO_PAD.encode([7u8; 17]);
    let refused: Vec<(&str, String, &str)> = vec![
        ("limit=0", "limit=0".into(), "limit"),
        ("limit=201", "limit=201".into(), "limit"),
        ("limit=1000000", "limit=1000000".into(), "limit"),
        ("limit=-1", "limit=-1".into(), "limit"),
        ("limit=abc", "limit=abc".into(), "limit"),
        ("limit=1.5", "limit=1.5".into(), "limit"),
        ("empty limit", "limit=".into(), "limit"),
        ("limit twice", "limit=5&limit=6".into(), "limit"),
        (
            "cursor that is not base64url",
            "cursor=not-a-cursor!".into(),
            "cursor",
        ),
        ("empty cursor", "cursor=".into(), "cursor"),
        ("cursor of 3 bytes", "cursor=AAAA".into(), "cursor"),
        (
            "cursor of 8 bytes (an audit cursor)",
            format!("cursor={eight_bytes}"),
            "cursor",
        ),
        (
            "cursor of 17 bytes",
            format!("cursor={seventeen_bytes}"),
            "cursor",
        ),
        (
            "percent-encoded cursor",
            "cursor=%41%41%41%41".into(),
            "cursor",
        ),
    ];
    for (what, query, field) in refused {
        let r = get(&w.admin, &format!("{path}?{query}")).await;
        assert_eq!(status(&r), 400, "{what}: {}", r.text());
        assert_eq!(
            error_of(&r),
            ("input.invalid".to_string(), Some(field.to_string())),
            "{what}"
        );
    }
    w.server.finish().await;
}

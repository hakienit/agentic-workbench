//! WB-012 part B, the server half of the acceptance of a rootful container runtime (08 section 6.4;
//! 12B-03 to 12B-05, 12B-20, 12B-21a, 12B-22), against a real `wb-server serve`. The node is a
//! certificate of the test: it enrolls and reports its runtime as the daemon does.
//!
//! 12B-21b, "the node stays out of dispatch until an admin accepts it again", is NOT RUN: there is
//! no dispatcher yet. It comes with 12B-08 (WB-011 part B). How run: see `n_common/mod.rs`.

mod a_common;
mod b_common;
mod n_common;
mod support;

use std::io::Write as _;
use std::time::Duration;

use a_common::{poll, texts};
use b_common::*;
use n_common::world;
use n_common::*;
use serde_json::{Value, json};
use support::node_client::{self as nc, ClientId};
use support::{Client, Response};
use wb_proto::pb;

const KINDS: [&str; 2] = ["shared", "personal"];
const ACCEPTED: &str = "node.rootful_runtime_accepted";
const REVOKED: &str = "node.rootful_runtime_revoked";

async fn member(w: &World, org: &str, name: &str, role: &str) -> (String, Client) {
    let (id, client) = w.user(name).await;
    w.grant(&id, org, None, None, role).await;
    (id, client)
}

/// A node enrolled with a token of `minter`, who owns it when it is personal.
async fn node(w: &World, minter: &Client, org: &str, kind: &str) -> (String, ClientId) {
    let token = mint(w, minter, kind, org).await;
    enroll_raw(w, &token, "machine").await
}

/// The node connects and reports a container runtime that runs as root, in the shape the daemon
/// reports it, and leaves again.
async fn report_rootful(w: &World, node: &str, identity: &ClientId) {
    let value =
        json!({ "runtime": "docker", "version": "27.3.1", "rootless": false, "images": {} });
    let hello = pb::daemon_message::Body::Hello(pb::Hello {
        protocol_version: 1,
        binary_version: env!("CARGO_PKG_VERSION").to_string(),
        boot_id: uuid::Uuid::now_v7().to_string(),
        capabilities: vec![pb::Capability {
            key: "isolation/container".to_owned(),
            value: Some(serde_json::from_value(value).expect("a Value")),
        }],
        capacity: Some(pb::Capacity {
            max_workers: 1,
            ..Default::default()
        }),
        ..Default::default()
    });
    let channel = nc::channel(w.server.node_port(), &ca_pem(w).await, Some(identity))
        .await
        .expect("an issued certificate");
    let _session = nc::Session::open(&channel, vec![hello])
        .await
        .unwrap_or_else(|s| panic!("Connect refused: {:?} {}", s.code(), s.message()));
    let sql = format!(
        "SELECT count(*)::text FROM node_capability
         WHERE node_id = '{node}' AND key = 'isolation/container'"
    );
    poll(
        "the reported capability",
        Duration::from_secs(20),
        || async { texts(&w.owner, &sql).await == ["1"] },
    )
    .await;
}

/// `PUT /nodes/{nodeId}/rootful-runtime`.
async fn put(c: &Client, node: &str, accepted: bool) -> Response {
    let url = format!("{API}/nodes/{node}/rootful-runtime");
    send(c, "PUT", &url, Some(json!({ "accepted": accepted }))).await
}

/// Status and error code of a refusal.
fn refused(r: &Response) -> (u16, String) {
    let body: Value = r.json();
    let code = body["error"]["code"].as_str().unwrap_or_default();
    (status(r), code.to_string())
}

/// Who accepted, as stored: `-` for nobody. Fails on a row with one column of the two.
async fn accepted_by(w: &World, node: &str) -> String {
    let sql = format!(
        "SELECT CASE WHEN rootful_accepted_at IS NULL AND rootful_accepted_by IS NULL THEN '-'
                     WHEN rootful_accepted_at IS NULL THEN 'no time'
                     ELSE coalesce(rootful_accepted_by::text, 'no user') END
         FROM execution_node WHERE id = '{node}'"
    );
    texts(&w.owner, &sql).await.pop().expect("the node")
}

/// The audit records of the two actions on this node: `action target actor_type actor outcome`.
async fn records(w: &World, node: &str) -> Vec<String> {
    let sql = format!(
        "SELECT concat_ws(' ', action, target_type, actor_type, actor_id, outcome)
         FROM audit_record WHERE target_id = '{node}' AND action LIKE 'node.rootful%'
         ORDER BY chain_seq"
    );
    texts(&w.owner, &sql).await
}

fn record(action: &str, user: &str, outcome: &str) -> String {
    format!("{action} execution_node user {user} {outcome}")
}

/// 12B-03: the installation admin accepts the rootful runtime a node reports: stored, one record.
/// Per kind of node.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t12b03_an_installation_admin_accepts_the_rootful_runtime_of_a_node() {
    let w = world().await;
    let org = org(&w, "b03").await;
    let (_, owner) = member(&w, &org, "owner", "maintainer").await;
    for kind in KINDS {
        let minter = if kind == "shared" { &w.admin } else { &owner };
        let (id, identity) = node(&w, minter, &org, kind).await;
        // The server takes the word of the node, not of the request.
        let early = put(&w.admin, &id, true).await;
        assert_eq!(
            refused(&early),
            (409, "conflict.concurrent_change".to_string()),
            "{kind}: before the node reported its runtime"
        );
        assert_eq!(accepted_by(&w, &id).await, "-", "{kind}");
        assert_eq!(records(&w, &id).await, Vec::<String>::new(), "{kind}");

        report_rootful(&w, &id, &identity).await;
        let r = put(&w.admin, &id, true).await;
        assert_eq!(status(&r), 204, "{kind}: {}", r.text());
        assert_eq!(accepted_by(&w, &id).await, w.admin_id, "{kind}");
        let want = vec![record(ACCEPTED, &w.admin_id, "success")];
        assert_eq!(records(&w, &id).await, want, "{kind}");
    }
    w.server.finish().await;
}

/// 12B-04: who sees the node without the installation right gets 403, nothing is stored and the
/// refusal is audited. Per caller, each asking once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t12b04_a_user_without_the_right_gets_403_and_one_denied_record() {
    let w = world().await;
    let org = org(&w, "b04").await;
    let owner = member(&w, &org, "owner", "maintainer").await;
    let viewer = member(&w, &org, "viewer", "viewer").await;
    let org_admin = member(&w, &org, "org-admin", "admin").await;
    let (id, identity) = node(&w, &owner.1, &org, "personal").await;
    report_rootful(&w, &id, &identity).await;
    let mut want = Vec::new();
    for (who, (user, client)) in [
        ("viewer", &viewer),
        ("organization admin", &org_admin),
        ("owner of the node", &owner),
    ] {
        let r = put(client, &id, true).await;
        assert_eq!(
            refused(&r),
            (403, "auth.forbidden".to_string()),
            "{who}: {}",
            r.text()
        );
        assert_eq!(accepted_by(&w, &id).await, "-", "{who}");
        want.push(record(ACCEPTED, user, "denied"));
        assert_eq!(records(&w, &id).await, want, "{who}");
    }
    // Control: the node and the request are in order.
    let r = put(&w.admin, &id, true).await;
    assert_eq!(status(&r), 204, "{}", r.text());
    w.server.finish().await;
}

/// 12B-05: who cannot see the node gets 404 and nothing is stored. Per caller, also an installation
/// admin who is no member of the organization.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t12b05_a_user_who_cannot_see_the_node_gets_404() {
    let w = world().await;
    let other = org(&w, "b05-other").await;
    let (_, stranger) = member(&w, &other, "stranger", "admin").await;
    // Who creates an organization is its admin: take that membership away again.
    let org = mk_org(&w.admin, "b05").await;
    let sql = format!(
        "DELETE FROM membership WHERE user_id = '{}' AND organization_id = '{org}'",
        w.admin_id
    );
    w.owner.batch_execute(&sql).await.expect("the membership");
    let (_, owner) = member(&w, &org, "owner", "maintainer").await;
    let (id, identity) = node(&w, &owner, &org, "personal").await;
    report_rootful(&w, &id, &identity).await;
    for (who, client) in [
        ("another organization", &stranger),
        ("installation admin without membership", &w.admin),
    ] {
        let r = put(client, &id, true).await;
        assert_eq!(
            refused(&r),
            (404, "not_found".to_string()),
            "{who}: {}",
            r.text()
        );
        assert_eq!(accepted_by(&w, &id).await, "-", "{who}");
        assert_eq!(records(&w, &id).await, Vec::<String>::new(), "{who}");
    }
    // Control: the 404 was about what the caller sees.
    admin_member(&w, &org).await;
    let r = put(&w.admin, &id, true).await;
    assert_eq!(status(&r), 204, "{}", r.text());
    w.server.finish().await;
}

/// 12B-20: removing the acceptance clears it with one record; each request sent twice writes once.
/// Per kind of node.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t12b20_removing_the_acceptance_clears_it_with_one_record() {
    let w = world().await;
    let org = org(&w, "b20").await;
    for kind in KINDS {
        let (id, identity) = node(&w, &w.admin, &org, kind).await;
        report_rootful(&w, &id, &identity).await;
        for n in 1..=2 {
            let r = put(&w.admin, &id, true).await;
            assert_eq!(status(&r), 204, "{kind}: accept {n}: {}", r.text());
        }
        let mut want = vec![record(ACCEPTED, &w.admin_id, "success")];
        assert_eq!(records(&w, &id).await, want, "{kind}: accepted twice");
        want.push(record(REVOKED, &w.admin_id, "success"));
        for n in 1..=2 {
            let r = put(&w.admin, &id, false).await;
            assert_eq!(status(&r), 204, "{kind}: remove {n}: {}", r.text());
            assert_eq!(accepted_by(&w, &id).await, "-", "{kind}: remove {n}");
            assert_eq!(records(&w, &id).await, want, "{kind}: remove {n}");
        }
    }
    w.server.finish().await;
}

/// 12B-21a: a new enrollment clears the acceptance in the transaction that clears the activation.
/// Per kind of node (a personal node has no activation to clear).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t12b21a_a_new_enrollment_clears_the_acceptance_with_the_activation() {
    // Past the capture of the test harness: the summary shows it.
    writeln!(
        std::io::stderr(),
        "NOT RUN: 12B-21b the node stays out of dispatch: no dispatcher yet (WB-011 part B)"
    )
    .expect("stderr");
    let w = world().await;
    let org = org(&w, "b21").await;
    // Which transaction changed the two, seen by the database itself.
    w.owner
        .batch_execute(
            "CREATE TABLE t12b21_log (node uuid, tx bigint);
             CREATE FUNCTION t12b21_log() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER AS
             $$ BEGIN INSERT INTO t12b21_log VALUES (NEW.id, txid_current()); RETURN NEW; END $$;
             CREATE TRIGGER t12b21_log AFTER UPDATE ON execution_node FOR EACH ROW
             WHEN (OLD.rootful_accepted_at IS DISTINCT FROM NEW.rootful_accepted_at
                   OR OLD.activated_at IS DISTINCT FROM NEW.activated_at)
             EXECUTE FUNCTION t12b21_log();",
        )
        .await
        .expect("the log of the test");
    for kind in KINDS {
        let (id, identity) = node(&w, &w.admin, &org, kind).await;
        let active = format!(
            "SELECT (activated_at IS NOT NULL)::text FROM execution_node WHERE id = '{id}'"
        );
        if kind == "shared" {
            let key = format!("SELECT pubkey_sha256 FROM execution_node WHERE id = '{id}'");
            let hash = texts(&w.owner, &key).await.pop().expect("the key");
            let url = format!("{API}/nodes/{id}/activate");
            let body = json!({ "pubkeySha256": hash });
            let r = send(&w.admin, "POST", &url, Some(body)).await;
            assert_eq!(status(&r), 200, "activate: {}", r.text());
            assert_eq!(texts(&w.owner, &active).await, ["true"]);
        }
        report_rootful(&w, &id, &identity).await;
        let r = put(&w.admin, &id, true).await;
        assert_eq!(status(&r), 204, "{kind}: {}", r.text());
        let clear = format!("DELETE FROM t12b21_log WHERE node = '{id}'");
        w.owner.batch_execute(&clear).await.expect("the log");

        let again = ask_token(&w.admin, kind, &org, None, Some(&id)).await;
        let (same, _) = enroll_raw(&w, &token_of(&w, &again), "machine").await;
        assert_eq!(same, id, "a re-enrollment keeps the node");
        assert_eq!(accepted_by(&w, &id).await, "-", "{kind}");
        assert_eq!(texts(&w.owner, &active).await, ["false"], "{kind}");
        let transactions =
            format!("SELECT count(DISTINCT tx)::text FROM t12b21_log WHERE node = '{id}'");
        assert_eq!(texts(&w.owner, &transactions).await, ["1"], "{kind}");
    }
    w.server.finish().await;
}

/// 12B-22: the removal asked by who lacks the right (403, audited) and by who cannot see the node
/// (404): nothing changes. Per caller.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t12b22_a_removal_without_the_right_or_the_view_changes_nothing() {
    let w = world().await;
    let other = org(&w, "b22-other").await;
    let (_, stranger) = member(&w, &other, "stranger", "admin").await;
    let org = org(&w, "b22").await;
    let (viewer_id, viewer) = member(&w, &org, "viewer", "viewer").await;
    let (id, identity) = node(&w, &w.admin, &org, "shared").await;
    report_rootful(&w, &id, &identity).await;
    let r = put(&w.admin, &id, true).await;
    assert_eq!(status(&r), 204, "{}", r.text());
    let mut want = vec![record(ACCEPTED, &w.admin_id, "success")];

    let r = put(&stranger, &id, false).await;
    assert_eq!(refused(&r), (404, "not_found".to_string()), "{}", r.text());
    assert_eq!(accepted_by(&w, &id).await, w.admin_id, "not visible");
    assert_eq!(records(&w, &id).await, want, "not visible");

    let r = put(&viewer, &id, false).await;
    assert_eq!(
        refused(&r),
        (403, "auth.forbidden".to_string()),
        "{}",
        r.text()
    );
    assert_eq!(accepted_by(&w, &id).await, w.admin_id, "not permitted");
    // Refused before the body is read: the name of the accept action (WB-012-tasks 3.4).
    want.push(record(ACCEPTED, &viewer_id, "denied"));
    assert_eq!(records(&w, &id).await, want, "not permitted");

    // Control: the same request from the admin removes it.
    let r = put(&w.admin, &id, false).await;
    assert_eq!(status(&r), 204, "{}", r.text());
    assert_eq!(accepted_by(&w, &id).await, "-");
    w.server.finish().await;
}

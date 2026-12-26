//! WB-008 part A, registration of a machine (task A-06): 8A-03 to 8A-20, 8A-25, 8A-26, 8A-31,
//! 8A-32 and 8A-35, against the real `wb-server serve` and the real `wb-daemon enroll`. The
//! criteria of the listener itself are in `n_gateway.rs`, 8A-27 in `c_seed_scan.rs`; 8A-28 is a
//! check of `scripts/stack-check.sh`.
//!
//! One server allows 10 `Enroll` calls per minute and address, so every test has its own server and
//! makes at most 10. How to run: see `n_common/mod.rs`.

mod a_common;
mod b_common;
mod n_common;
mod support;

use std::io::Write as _;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::sync::Arc;

use b_common::*;
use n_common::world;
use n_common::*;
use rcgen::{
    CertificateParams, DnType, ExtendedKeyUsagePurpose, KeyPair, KeyUsagePurpose, PublicKeyData,
    SanType,
};
use serde_json::Value;
use support::daemon::{Daemon, token_secret};
use support::node_client::{self as nc, Leaf, TestCa};
use wb_proto::pb::node_gateway_client::NodeGatewayClient;
use x509_parser::certification_request::X509CertificationRequest;
use x509_parser::prelude::{FromDer as _, GeneralName, ParsedExtension};

const ROLES: [&str; 2] = ["local", "hosted"];

fn configs() -> [(bool, &'static str); 2] {
    [(false, ROLES[0]), (true, ROLES[1])]
}

async fn tokens(w: &World) -> i64 {
    w.count("SELECT count(*) FROM enrollment_token").await
}

/// One text column of one row.
async fn one_text(w: &World, sql: &str) -> String {
    let mut rows = texts(&w.owner, sql).await;
    assert_eq!(rows.len(), 1, "one row expected: {sql}");
    rows.pop().unwrap()
}

// ---- tokens ----

/// 8A-03: a member creates a `personal` token; the database holds only the SHA-256 of the secret
/// part, with kind, owner and an expiry of 1 hour.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a03_a_personal_token_is_stored_as_the_hash_of_its_secret_for_one_hour() {
    for (hosted, cfg) in configs() {
        let w = world_in(hosted).await;
        let org = org(&w, "a03").await;
        let (member, client) = w.user("member03").await;
        w.grant(&member, &org, None, None, "operator").await;

        let r = ask_token(&client, "personal", &org, None, None).await;
        let token = token_of(&w, &r);
        assert_eq!(r.header("cache-control"), Some("no-store"), "{cfg}");
        assert_eq!(r.json()["kind"], "personal", "{cfg}");
        assert_eq!(tokens(&w).await, 1, "{cfg}");

        let secret = token_secret(&token);
        let row = one_text(
            &w,
            "SELECT concat_ws('|', token_hash, node_kind, owner_user_id::text,
                    extract(epoch FROM expires_at - created_at)::bigint::text,
                    (used_at IS NULL)::text)
             FROM enrollment_token",
        )
        .await;
        let want = format!("{}|personal|{member}|3600|true", lower_hex_sha256(secret));
        assert!(
            row == want,
            "{cfg}: the stored row is not the hash, kind, owner and 1 hour"
        );
        let whole = one_text(&w, "SELECT to_jsonb(t)::text FROM enrollment_token t").await;
        assert!(
            !whole.contains(&secret[..16]),
            "{cfg}: the row holds the secret part"
        );
        w.server.finish().await;
    }
}

/// 8A-04: every successful creation writes one `node.token_created` record that names the creator
/// and holds no part of the secret.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a04_each_token_has_one_audit_record_with_its_creator_and_no_secret() {
    for (hosted, cfg) in configs() {
        let w = world_in(hosted).await;
        let org = org(&w, "a04").await;
        let (member, client) = w.user("member04").await;
        w.grant(&member, &org, None, None, "viewer").await;

        let made = [
            (mint(&w, &client, "personal", &org).await, member.clone()),
            (mint(&w, &w.admin, "shared", &org).await, w.admin_id.clone()),
        ];
        let records = texts(
            &w.owner,
            "SELECT to_jsonb(a)::text FROM audit_record a
             WHERE action = 'node.token_created' ORDER BY chain_seq",
        )
        .await;
        assert_eq!(records.len(), made.len(), "{cfg}: one record per token");
        for (record, (token, creator)) in records.iter().zip(&made) {
            let json: Value = serde_json::from_str(record).expect("JSON");
            assert_eq!(json["actor_id"], creator.as_str(), "{cfg}");
            assert_eq!(json["actor_type"], "user", "{cfg}");
            assert_eq!(json["outcome"], "success", "{cfg}");
            assert_eq!(json["organization_id"], org.as_str(), "{cfg}");
            let secret = token_secret(token);
            let hash = lower_hex_sha256(secret);
            assert!(
                !record.contains(&secret[..16]) && !record.contains(&hash[..16]),
                "{cfg}: the record holds part of the secret or of its hash"
            );
        }
        w.server.finish().await;
    }
}

/// 8A-05: a user who is not an installation admin asks for a `shared` token: 403 and no token.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a05_a_shared_token_needs_an_installation_admin() {
    for (hosted, cfg) in configs() {
        let w = world_in(hosted).await;
        let org = org(&w, "a05").await;
        for role in ["admin", "maintainer", "operator", "viewer"] {
            let (id, client) = w.user(&format!("{role}05")).await;
            w.grant(&id, &org, None, None, role).await;
            let r = ask_token(&client, "shared", &org, None, None).await;
            assert_eq!(status(&r), 403, "{cfg} organization {role}");
        }
        assert_eq!(tokens(&w).await, 0, "{cfg}: no token exists");
        // Control: the same request of the installation admin works.
        mint(&w, &w.admin, "shared", &org).await;
        assert_eq!(tokens(&w).await, 1, "{cfg}");
        w.server.finish().await;
    }
}

/// 8A-06: an organization or workspace the caller cannot see: 404 and no token, per kind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a06_a_token_for_a_scope_the_caller_cannot_see_is_not_found() {
    for (hosted, cfg) in configs() {
        let w = world_in(hosted).await;
        let own = org(&w, "a06own").await;
        let other = org(&w, "a06other").await;
        let w1 = mk_ws(&w.admin, &own, "w1").await;
        let w2 = mk_ws(&w.admin, &own, "w2").await;
        let foreign = mk_ws(&w.admin, &other, "w3").await;
        let (id, client) = w.user("member06").await;
        w.grant(&id, &own, Some(&w1), None, "admin").await;

        for kind in ["personal", "shared"] {
            for (what, org, ws) in [
                ("an organization of others", other.as_str(), None),
                ("no such organization", UNKNOWN_ID, None),
                (
                    "a workspace of the organization",
                    own.as_str(),
                    Some(w2.as_str()),
                ),
                (
                    "a workspace of others",
                    other.as_str(),
                    Some(foreign.as_str()),
                ),
                (
                    "a workspace of another organization",
                    own.as_str(),
                    Some(foreign.as_str()),
                ),
                ("no such workspace", own.as_str(), Some(OTHER_ID)),
            ] {
                let r = ask_token(&client, kind, org, ws, None).await;
                assert_eq!(status(&r), 404, "{cfg} {kind}: {what}");
            }
        }
        assert_eq!(tokens(&w).await, 0, "{cfg}: no token exists");
        // Control: the visible workspace works.
        let r = ask_token(&client, "personal", &own, Some(&w1), None).await;
        token_of(&w, &r);
        w.server.finish().await;
    }
}

/// 8A-07: a re-enrollment token is for the owner of a `personal` node and for an installation admin
/// of a `shared` node; everybody else gets 403, or 404 when they cannot see the node.
/// The owner of a personal node who has lost every membership still sees it (8A-25), and gets 404
/// for a re-enrollment token (PM, 2026-12-22).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a07_only_the_owner_or_the_installation_admin_gets_a_reenrollment_token() {
    for (hosted, cfg) in configs() {
        let w = world_in(hosted).await;
        let org = org(&w, "a07").await;
        let (owner_id, owner) = w.user("owner07").await;
        w.grant(&owner_id, &org, None, None, "operator").await;
        let (org_admin_id, org_admin) = w.user("orgadmin07").await;
        w.grant(&org_admin_id, &org, None, None, "admin").await;
        let (member_id, member) = w.user("member07").await;
        w.grant(&member_id, &org, None, None, "operator").await;
        let (_, outsider) = w.user("outsider07").await;
        // An installation admin without any membership.
        let (second_id, second) = w.user("second07").await;
        w.owner
            .execute(
                format!(
                    "UPDATE app_user SET is_installation_admin = true WHERE id = '{second_id}'"
                )
                .as_str(),
                &[],
            )
            .await
            .expect("make a second installation admin");

        let (personal, _) = enroll_raw(&w, &mint(&w, &owner, "personal", &org).await, "p").await;
        let (shared, _) = enroll_raw(&w, &mint(&w, &w.admin, "shared", &org).await, "s").await;
        let before = tokens(&w).await;

        for (node, kind, who, client, want) in [
            (
                &personal,
                "personal",
                "an organization admin",
                &org_admin,
                403,
            ),
            (&personal, "personal", "another member", &member, 403),
            (
                &personal,
                "personal",
                "the installation admin",
                &w.admin,
                403,
            ),
            (&personal, "personal", "an outsider", &outsider, 404),
            (
                &personal,
                "personal",
                "an installation admin outside",
                &second,
                404,
            ),
            (&shared, "shared", "an organization admin", &org_admin, 403),
            (&shared, "shared", "a member", &member, 403),
            (&shared, "shared", "an outsider", &outsider, 404),
            (
                &shared,
                "shared",
                "an installation admin outside",
                &second,
                404,
            ),
        ] {
            let r = ask_token(client, kind, &org, None, Some(node)).await;
            assert_eq!(status(&r), want, "{cfg}: {kind} node, {who}");
        }
        assert_eq!(tokens(&w).await, before, "{cfg}: no token was made");

        for (node, kind, client) in [
            (&personal, "personal", &owner),
            (&shared, "shared", &w.admin),
        ] {
            let r = ask_token(client, kind, &org, None, Some(node)).await;
            token_of(&w, &r);
            assert_eq!(r.json()["reenrollNodeId"], node.as_str(), "{cfg}: control");
        }

        let removed = w
            .owner
            .execute(
                format!("DELETE FROM membership WHERE user_id = '{owner_id}'").as_str(),
                &[],
            )
            .await
            .expect("remove the membership");
        assert!(removed > 0, "no membership was removed");
        let before = tokens(&w).await;
        let seen = get(&owner, &format!("{API}/nodes/{personal}")).await;
        assert_eq!(status(&seen), 200, "{cfg}: the owner still sees the node");
        let r = ask_token(&owner, "personal", &org, None, Some(&personal)).await;
        assert_eq!(status(&r), 404, "{cfg}: the owner without a membership");
        assert_eq!(tokens(&w).await, before, "{cfg}: no token was made");
        w.server.finish().await;
    }
}

// ---- the daemon ----

fn mode(path: &std::path::Path) -> u32 {
    std::fs::metadata(path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
        .mode()
        & 0o7777
}

/// SHA-256 of the DER `SubjectPublicKeyInfo` of a PEM key.
fn key_hash(key_pem: &str) -> String {
    let key = KeyPair::from_pem(key_pem).expect("key.pem is a key");
    nc::sha256_hex(&key.subject_public_key_info())
}

/// 8A-08: the token on stdin or in `--token-file`: key, certificate and CA are stored with mode
/// 0600, and the printed public key hash is the one stored for the node.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a08_enroll_stores_the_identity_and_prints_the_stored_key_hash() {
    let w = world().await;
    let org = org(&w, "a08").await;
    for from_file in [false, true] {
        let case = if from_file { "--token-file" } else { "stdin" };
        let token = mint(&w, &w.admin, "personal", &org).await;
        let d = daemon(&w);
        let out = if from_file {
            d.enroll_from_file(&token).await
        } else {
            d.enroll(&token).await
        };
        assert_eq!(out.status.code(), Some(0), "{case}: {}", text_of(&out));
        for name in ["key.pem", "cert.pem", "ca.pem"] {
            assert_eq!(mode(&d.identity(name)), 0o600, "{case}: {name}");
        }
        assert_eq!(mode(&d.data_dir), 0o700, "{case}: data directory");

        let node = field(&out, "node_id");
        let printed = field(&out, "pubkey_sha256");
        let stored = one_text(
            &w,
            &format!("SELECT pubkey_sha256 FROM execution_node WHERE id = '{node}'"),
        )
        .await;
        assert_eq!(printed, stored, "{case}");
        assert_eq!(printed, key_hash(&d.read_identity("key.pem")), "{case}");
        let cert = nc::ders(&d.read_identity("cert.pem"));
        let (_, cert) = x509_parser::parse_x509_certificate(&cert[0]).expect("certificate");
        assert_eq!(printed, nc::sha256_hex(cert.public_key().raw), "{case}");
        assert_eq!(
            fingerprint(&d.read_identity("ca.pem")),
            token_payload(&token)["ca_sha256"],
            "{case}: the stored CA is the pinned one"
        );

        let st = d.status().await;
        assert_eq!(st.status.code(), Some(0), "{case}: {}", text_of(&st));
        assert_eq!(field(&st, "node_id"), node, "{case}");
        assert_eq!(field(&st, "pubkey_sha256"), printed, "{case}");
    }
    w.server.finish().await;
}

/// 8A-09: after enrollment the node is `online` when `personal` and `pending` when `shared`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a09_a_personal_node_is_online_and_a_shared_node_pending() {
    for (hosted, cfg) in configs() {
        let w = world_in(hosted).await;
        let org = org(&w, "a09").await;
        for (kind, want) in [("personal", "online"), ("shared", "pending")] {
            let token = mint(&w, &w.admin, kind, &org).await;
            let (_d, node) = enrolled_daemon(&w, &token).await;
            let r = get(&w.admin, &format!("{API}/nodes/{node}")).await;
            assert_eq!(status(&r), 200, "{cfg} {kind}: {}", r.text());
            assert_eq!(r.json()["status"], want, "{cfg} {kind}");
            assert_eq!(r.json()["kind"], kind, "{cfg} {kind}");
        }
        w.server.finish().await;
    }
}

/// 8A-10: `NODE_REGISTERED` is event 1 of the `node` stream of the node.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a10_node_registered_is_the_first_event_of_the_node_stream() {
    let w = world().await;
    let org = org(&w, "a10").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (_d, node) = enrolled_daemon(&w, &token).await;
    let events = texts(
        &w.owner,
        &format!(
            "SELECT concat_ws('|', e.seq::text, e.event_type, s.kind, s.last_seq::text)
             FROM event_stream s JOIN platform_event e ON e.stream_id = s.stream_id
             WHERE s.node_id = '{node}' ORDER BY e.seq"
        ),
    )
    .await;
    assert_eq!(events, ["1|NODE_REGISTERED|node|1"]);
    w.server.finish().await;
}

/// 8A-11: one `node.enrolled` record names the node.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a11_one_audit_record_of_the_enrollment_names_the_node() {
    let w = world().await;
    let org = org(&w, "a11").await;
    let token = mint(&w, &w.admin, "shared", &org).await;
    let (_d, node) = enrolled_daemon(&w, &token).await;
    let records = audit_of(&w.owner, "node.enrolled", "success").await;
    assert_eq!(records.len(), 1, "{records:?}");
    let (actor, actor_type, target, organization) = records[0].clone();
    assert_eq!(target.as_deref(), Some(node.as_str()));
    assert_eq!(actor.as_deref(), Some(node.as_str()));
    assert_eq!(actor_type, "node");
    assert_eq!(organization.as_deref(), Some(org.as_str()));
    w.server.finish().await;
}

/// 8A-12: a token as a command argument is a usage error, and nothing is sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a12_a_token_as_an_argument_is_a_usage_error_and_sends_nothing() {
    let sink = Sink::start().await;
    let token = sink.token();
    let d = lone_daemon();
    let dir = d.data_dir.to_str().unwrap().to_string();
    let joined = format!("--token-file={token}");
    let cases: [Vec<&str>; 5] = [
        vec!["enroll", "--data-dir", &dir, &token],
        vec!["enroll", &token, "--data-dir", &dir],
        vec!["enroll", "--data-dir", &dir, "--token", &token],
        vec!["enroll", "--data-dir", &dir, "--token-file", &token],
        vec!["enroll", "--data-dir", &dir, &joined],
    ];
    for (i, args) in cases.iter().enumerate() {
        // The token also on stdin: a command that ignores the argument would connect with it.
        let out = d.exec(args, Some(&format!("{token}\n"))).await;
        assert_eq!(out.status.code(), Some(2), "case {i}");
        assert!(
            !text_of(&out).contains(token_secret(&token)),
            "case {i}: the output repeats the token"
        );
        assert!(!d.identity("key.pem").exists(), "case {i}");
    }
    assert_eq!(sink.connections().await, 0, "something was sent");
    // Control: the same token on stdin does connect to the sink.
    let out = d.enroll(&token).await;
    assert_eq!(out.status.code(), Some(1), "{}", text_of(&out));
    assert!(
        sink.connections().await > 0,
        "the control made no connection"
    );
    d.assert_clean_logs();
}

fn identity_bytes(d: &Daemon) -> Vec<(String, Vec<u8>)> {
    files_below(&d.data_dir.join("identity"))
        .into_iter()
        .map(|name| {
            let bytes = std::fs::read(d.identity(&name)).expect("identity file");
            (name, bytes)
        })
        .collect()
}

/// 8A-13: an enrolled daemon refuses `enroll` without `--force` and keeps its identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a13_enroll_without_force_keeps_the_stored_identity() {
    let w = world().await;
    let org = org(&w, "a13").await;
    let first = mint(&w, &w.admin, "personal", &org).await;
    let (d, _) = enrolled_daemon(&w, &first).await;
    let before = identity_bytes(&d);
    assert_eq!(before.len(), 4, "key, certificate, CA and node.toml");

    let second = mint(&w, &w.admin, "personal", &org).await;
    let out = d.enroll(&second).await;
    assert_eq!(out.status.code(), Some(1), "{}", text_of(&out));
    assert!(
        text_of(&out).contains("already enrolled"),
        "{}",
        text_of(&out)
    );
    assert!(identity_bytes(&d) == before, "the stored identity changed");
    assert!(!token_used(&w, &second).await, "the token was sent");
    assert_eq!(node_count(&w).await, 1);
    w.server.finish().await;
}

// ---- Enroll ----

/// 8A-14: a used or an expired token gets no certificate and makes no node.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a14_a_used_or_expired_token_gets_no_certificate() {
    let w = world().await;
    let org = org(&w, "a14").await;
    let used = mint(&w, &w.admin, "personal", &org).await;
    enroll_raw(&w, &used, "first").await;
    let expired = mint(&w, &w.admin, "personal", &org).await;
    let hash = lower_hex_sha256(token_secret(&expired));
    let changed = w
        .owner
        .execute(
            format!(
                "UPDATE enrollment_token SET expires_at = now() - interval '1 second'
                 WHERE token_hash = '{hash}'"
            )
            .as_str(),
            &[],
        )
        .await
        .expect("expire the token");
    assert_eq!(changed, 1);

    for (case, token) in [("used", &used), ("expired", &expired)] {
        let r = enroll_call(&w, request(token, nc::csr().1, "again")).await;
        assert_eq!(refusal(r), refused_token(), "{case}");
        assert_eq!(node_count(&w).await, 1, "{case}: no node is created");
    }
    assert!(!token_used(&w, &expired).await);
    w.server.finish().await;
}

/// 8A-15: two daemons with one token at once: exactly one receives a certificate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t8a15_of_two_daemons_with_one_token_exactly_one_enrolls() {
    let w = world().await;
    let org = org(&w, "a15").await;
    for round in 1..=4 {
        let token = mint(&w, &w.admin, "personal", &org).await;
        let (a, b) = (daemon(&w), daemon(&w));
        let (x, y) = tokio::join!(a.enroll(&token), b.enroll(&token));
        let mut codes = [x.status.code(), y.status.code()];
        codes.sort();
        assert_eq!(
            codes,
            [Some(0), Some(1)],
            "round {round}: {} / {}",
            text_of(&x),
            text_of(&y)
        );
        let identities = [&a, &b]
            .iter()
            .filter(|d| d.identity("cert.pem").exists())
            .count();
        assert_eq!(identities, 1, "round {round}: one certificate");
        assert_eq!(node_count(&w).await, round, "round {round}: one node more");
    }
    w.server.finish().await;
}

/// 8A-16: an unused token whose creator has since been disabled is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a16_the_token_of_a_disabled_creator_is_refused() {
    let w = world().await;
    let org = org(&w, "a16").await;
    let (gone_id, gone) = w.user("gone16").await;
    w.grant(&gone_id, &org, None, None, "admin").await;
    let (kept_id, kept) = w.user("kept16").await;
    w.grant(&kept_id, &org, None, None, "admin").await;
    let refused = mint(&w, &gone, "personal", &org).await;
    let good = mint(&w, &kept, "personal", &org).await;

    let r = send(
        &w.admin,
        "POST",
        &format!("{API}/users/{gone_id}/disable"),
        None,
    )
    .await;
    assert_eq!(status(&r), 200, "disable: {}", r.text());
    let r = enroll_call(&w, request(&refused, nc::csr().1, "gone")).await;
    assert_eq!(refusal(r), refused_token());
    assert_eq!(node_count(&w).await, 0);
    assert!(!token_used(&w, &refused).await);
    enroll_raw(&w, &good, "kept").await;
    w.server.finish().await;
}

fn leaf(ca: &TestCa, sans: Vec<SanType>, usages: Vec<ExtendedKeyUsagePurpose>) -> (String, String) {
    let id = ca.sign(Leaf {
        sans,
        usages,
        expired: false,
    });
    (id.cert_pem, id.key_pem)
}

fn ip(last: u8) -> SanType {
    SanType::IpAddress(std::net::IpAddr::from([127, 0, 0, last]))
}

/// 8A-17: a server whose CA is not the pinned one, or whose certificate has another host name or
/// no `serverAuth`, gets no `Enroll`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a17_the_token_goes_only_to_the_pinned_server() {
    use ExtendedKeyUsagePurpose::{ClientAuth, ServerAuth};
    let pinned = Arc::new(TestCa::new());
    let other = Arc::new(TestCa::new());
    let server_auth = || vec![ServerAuth];
    let chain = |(leaf, key): (String, String), ca: &TestCa| (format!("{leaf}{}", ca.pem), key);
    let cases = [
        (
            "another CA",
            chain(leaf(&other, vec![ip(1)], server_auth()), &other),
        ),
        (
            "the pinned CA certificate with a leaf it did not sign",
            chain(leaf(&other, vec![ip(1)], server_auth()), &pinned),
        ),
        (
            "another address",
            chain(leaf(&pinned, vec![ip(2)], server_auth()), &pinned),
        ),
        (
            "another name",
            chain(
                leaf(
                    &pinned,
                    vec![SanType::DnsName("other.example".try_into().unwrap())],
                    server_auth(),
                ),
                &pinned,
            ),
        ),
        (
            "clientAuth only",
            chain(leaf(&pinned, vec![ip(1)], vec![ClientAuth]), &pinned),
        ),
        // The control: a correct server receives the `Enroll`.
        (
            "correct",
            chain(leaf(&pinned, vec![ip(1)], server_auth()), &pinned),
        ),
        // Last, so that every case above is proved when it fails: no `serverAuth` because there
        // is no usage extension at all, which a standard TLS verifier lets through.
        (
            "no usage extension",
            chain(leaf(&pinned, vec![ip(1)], vec![]), &pinned),
        ),
    ];
    let node = "0195c3a0-0000-7000-8000-000000000001";
    for (case, (chain_pem, key_pem)) in cases {
        let plane = FakePlane::start(chain_pem, key_pem, pinned.clone(), node).await;
        let d = lone_daemon();
        let out = d
            .enroll(&forged_token(&plane.url, &fingerprint(&pinned.pem), 1))
            .await;
        let (code, enrolls) = if case == "correct" { (0, 1) } else { (1, 0) };
        assert_eq!(out.status.code(), Some(code), "{case}: {}", text_of(&out));
        assert_eq!(plane.enrolls(), enrolls, "{case}: Enroll calls");
        assert_eq!(d.identity("key.pem").exists(), code == 0, "{case}");
    }
    lone_daemon().assert_clean_logs();
}

/// 8A-18: a key that is not P-256, a request over 4 KiB, a host name over 255 bytes or with control
/// characters: no node, and the token is used up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a18_a_bad_request_creates_no_node_and_uses_up_the_token() {
    let w = world().await;
    let org = org(&w, "a18").await;
    let p384 = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).expect("P-384");
    let big = nc::big_csr(4096);
    assert!(big.len() < 15 * 1024, "under the body cap of 8A-36");
    let long = "h".repeat(256);
    let cases = [
        (
            "a P-384 key",
            nc::csr_of(CertificateParams::default(), &p384),
            "host",
        ),
        ("a request over 4 KiB", big, "host"),
        ("a host name of 256 bytes", nc::csr().1, long.as_str()),
        ("a line feed in the host name", nc::csr().1, "ho\nst"),
        ("a C1 control character", nc::csr().1, "ho\u{9b}st"),
    ];
    let mut last = String::new();
    for (case, der, hostname) in cases {
        let token = mint(&w, &w.admin, "personal", &org).await;
        let r = enroll_call(&w, request(&token, der, hostname)).await;
        assert_eq!(
            refusal(r),
            (tonic::Code::InvalidArgument, "bad_request".to_string()),
            "{case}"
        );
        assert_eq!(node_count(&w).await, 0, "{case}: no node is created");
        assert!(token_used(&w, &token).await, "{case}: the token is used up");
        last = token;
    }
    let r = enroll_call(&w, request(&last, nc::csr().1, "host")).await;
    assert_eq!(refusal(r), refused_token(), "a used up token");
    // Control, the boundary: 255 bytes pass.
    let token = mint(&w, &w.admin, "personal", &org).await;
    enroll_raw(&w, &token, &"h".repeat(255)).await;
    assert_eq!(node_count(&w).await, 1);
    w.server.finish().await;
}

/// 8A-19: a request that asks for another name, another usage and CA rights gets a certificate
/// with `urn:wb:node:<id>`, `clientAuth`, `CA:false` and 7 days only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a19_nothing_of_the_request_but_its_key_reaches_the_certificate() {
    let w = world().await;
    let org = org(&w, "a19").await;
    let token = mint(&w, &w.admin, "personal", &org).await;

    let key = nc::p256();
    let mut asked = CertificateParams::new(vec!["evil.example".to_string()]).expect("names");
    asked
        .subject_alt_names
        .push(nc::uri("urn:wb:node:00000000-0000-4000-8000-0000000000aa"));
    asked.distinguished_name.push(DnType::CommonName, "evil");
    asked.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    asked.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    asked.custom_extensions = vec![nc::ca_extension()];
    let der = nc::csr_of(asked, &key);
    {
        // The request does ask for these, or the test proves nothing.
        let (_, csr) = X509CertificationRequest::from_der(&der).expect("request");
        let asked: Vec<_> = csr.requested_extensions().expect("extensions").collect();
        let has = |f: &dyn Fn(&ParsedExtension) -> bool| asked.iter().any(|e| f(e));
        assert!(has(&|e| matches!(
            e,
            ParsedExtension::SubjectAlternativeName(_)
        )));
        assert!(has(
            &|e| matches!(e, ParsedExtension::ExtendedKeyUsage(u) if u.server_auth)
        ));
        assert!(has(
            &|e| matches!(e, ParsedExtension::KeyUsage(u) if u.key_cert_sign())
        ));
        assert!(has(
            &|e| matches!(e, ParsedExtension::BasicConstraints(b) if b.ca)
        ));
    }

    let answer = enroll_call(&w, request(&token, der, "host"))
        .await
        .unwrap_or_else(|s| panic!("Enroll refused: {:?} {}", s.code(), s.message()));
    let der = nc::ders(&answer.client_certificate_pem);
    let (_, cert) = x509_parser::parse_x509_certificate(&der[0]).expect("certificate");
    assert_eq!(cert.public_key().raw, key.subject_public_key_info());
    assert_eq!(cert.subject().iter().count(), 0, "no name of the request");
    let san = cert.subject_alternative_name().unwrap().expect("a SAN");
    let urn = format!("urn:wb:node:{}", answer.node_id);
    assert!(
        matches!(san.value.general_names.as_slice(), [GeneralName::URI(u)] if *u == urn),
        "{:?}",
        san.value.general_names
    );
    let eku = cert.extended_key_usage().unwrap().expect("usages").value;
    assert!(eku.client_auth && !eku.server_auth && !eku.any && eku.other.is_empty());
    assert!(
        cert.basic_constraints()
            .unwrap()
            .is_none_or(|b| !b.value.ca)
    );
    assert!(
        cert.key_usage()
            .unwrap()
            .is_none_or(|u| !u.value.key_cert_sign())
    );
    let validity = cert.validity();
    assert_eq!(
        validity.not_after.timestamp() - validity.not_before.timestamp(),
        7 * 86_400
    );
    w.server.finish().await;
}

/// Another source address is not held by the limit of 127.0.0.1. It needs a second loopback
/// address: Linux has all of 127.0.0.0/8, macOS has 127.0.0.1 only unless an alias is added.
async fn second_address_has_its_own_limit(w: &World, org: &str, wrong: &str) {
    let second = std::net::Ipv4Addr::new(127, 0, 0, 2);
    if std::net::TcpListener::bind((second, 0)).is_err() {
        not_run(
            "8A-20 second source address: no 127.0.0.2 here (unit test \
             address_limit_is_per_address_and_rounds_retry_after_up of wb-server throttle.rs)",
        );
        return;
    }
    let channel = nc::TlsClient::new(&ca_pem(w).await, None)
        .with_source(second)
        .channel(w.server.node_port())
        .await
        .expect("a connection from 127.0.0.2");
    let mut client = NodeGatewayClient::new(channel);
    let r = client.enroll(request(wrong, nc::csr().1, "host")).await;
    assert_eq!(
        refusal(r),
        refused_token(),
        "the second address is not limited"
    );
    let token = mint(w, &w.admin, "personal", org).await;
    client
        .enroll(request(&token, nc::csr().1, "host"))
        .await
        .unwrap_or_else(|s| panic!("Enroll from 127.0.0.2: {:?} {}", s.code(), s.message()));
    let r = enroll_call(w, request(wrong, nc::csr().1, "host")).await;
    assert_eq!(
        r.err().map(|s| s.code()),
        Some(tonic::Code::ResourceExhausted)
    );
}

/// 8A-20: at the limit of 10 calls a minute, a call with a valid token is refused and the token
/// stays unused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a20_the_call_over_the_rate_limit_leaves_its_token_unused() {
    let mut w = world().await;
    let org = org(&w, "a20").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let wrong = forged_token("https://127.0.0.1:1", &"0".repeat(64), 9);
    for call in 1..=10 {
        let r = enroll_call(&w, request(&wrong, nc::csr().1, "host")).await;
        assert_eq!(
            refusal(r),
            refused_token(),
            "call {call} is within the limit"
        );
    }
    let r = enroll_call(&w, request(&token, nc::csr().1, "host")).await;
    assert_eq!(
        refusal(r),
        (tonic::Code::ResourceExhausted, "rate_limited".to_string())
    );
    assert!(!token_used(&w, &token).await);
    assert_eq!(node_count(&w).await, 0);
    second_address_has_its_own_limit(&w, &org, &wrong).await;
    // The counter is in memory: after a restart the same token still works.
    w.server.restart().await;
    enroll_raw(&w, &token, "host").await;
    w.server.finish().await;
}

// ---- reading nodes ----

/// The properties of a schema of the committed OpenAPI document.
fn schema_fields(name: &str) -> Vec<String> {
    let text =
        std::fs::read_to_string(repo_file("crates/wb-server/openapi.json")).expect("openapi");
    let doc: Value = serde_json::from_str(&text).expect("JSON");
    doc["components"]["schemas"][name]["properties"]
        .as_object()
        .unwrap_or_else(|| panic!("no schema {name}"))
        .keys()
        .cloned()
        .collect()
}

/// 8A-25: the list holds only the nodes of the caller's organizations, with name, kind and status
/// and no certificate or token material.
/// The owner of a personal node sees it without a membership, in the list and by id, and gets 404
/// for a re-enrollment token; enrolling a shared node gives no such right (PM, 2026-12-22).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a25_the_node_list_holds_the_nodes_of_the_callers_organizations_only() {
    let allowed = schema_fields("NodeDto");
    for name in &allowed {
        let low = name.to_ascii_lowercase();
        assert!(
            !["cert", "serial", "token", "secret", "csr"]
                .iter()
                .any(|bad| low.contains(bad)),
            "NodeDto has the field `{name}`"
        );
    }
    for (hosted, cfg) in configs() {
        let w = world_in(hosted).await;
        let a = org(&w, "a25a").await;
        let b = org(&w, "a25b").await;
        let (viewer_a_id, viewer_a) = w.user("viewera").await;
        w.grant(&viewer_a_id, &a, None, None, "viewer").await;
        let (viewer_b_id, viewer_b) = w.user("viewerb").await;
        w.grant(&viewer_b_id, &b, None, None, "viewer").await;
        let (_, nobody) = w.user("nobody").await;

        let mut made = Vec::new();
        let mut secrets = Vec::new();
        for (name, kind, org) in [
            ("alpha", "personal", &a),
            ("beta", "shared", &a),
            ("gamma", "shared", &b),
        ] {
            let token = mint(&w, &w.admin, kind, org).await;
            let (id, identity) = enroll_raw(&w, &token, name).await;
            secrets.push(token_secret(&token).to_string());
            secrets.push(identity.cert_pem.lines().nth(1).unwrap().to_string());
            made.push(id);
        }
        secrets.extend(texts(&w.owner, "SELECT cert_serial FROM execution_node").await);

        let r = get(&viewer_a, &format!("{API}/nodes")).await;
        assert_eq!(status(&r), 200, "{cfg}: {}", r.text());
        let page = r.json();
        assert_eq!(
            ids_of(&page, "id"),
            [made[0].clone(), made[1].clone()],
            "{cfg}"
        );
        let items = page["items"].as_array().unwrap();
        for (item, (name, kind, state)) in items.iter().zip([
            ("alpha", "personal", "online"),
            ("beta", "shared", "pending"),
        ]) {
            assert_eq!(item["name"], name, "{cfg}");
            assert_eq!(item["kind"], kind, "{cfg}");
            assert_eq!(item["status"], state, "{cfg}");
            assert_eq!(item["organizationId"], a.as_str(), "{cfg}");
            for field in item.as_object().unwrap().keys() {
                assert!(
                    allowed.contains(field),
                    "{cfg}: undocumented field `{field}`"
                );
            }
        }
        let text = r.text();
        assert!(!text.contains("BEGIN "), "{cfg}: a PEM block");
        for (i, secret) in secrets.iter().enumerate() {
            assert!(
                !text.contains(secret.as_str()),
                "{cfg}: secret material {i}"
            );
        }
        assert_eq!(
            walk(&viewer_a, &format!("{API}/nodes"), 1).await,
            made[..2],
            "{cfg}"
        );
        assert_eq!(
            walk(&viewer_b, &format!("{API}/nodes"), 1).await,
            made[2..],
            "{cfg}"
        );
        assert!(
            walk(&nobody, &format!("{API}/nodes"), 50).await.is_empty(),
            "{cfg}"
        );
        let r = get(&w.server.client(), &format!("{API}/nodes")).await;
        assert_eq!(status(&r), 401, "{cfg}: not signed in");

        // A user who enrolls a personal node and a shared one, then loses the membership. Only an
        // installation admin can enroll a shared node.
        let (gone_id, gone) = w.user("gone25").await;
        w.grant(&gone_id, &a, None, None, "operator").await;
        w.owner
            .execute(
                format!("UPDATE app_user SET is_installation_admin = true WHERE id = '{gone_id}'")
                    .as_str(),
                &[],
            )
            .await
            .expect("installation admin");
        let token = mint(&w, &gone, "personal", &a).await;
        let (mine, _) = enroll_raw(&w, &token, "mine").await;
        let token = mint(&w, &gone, "shared", &a).await;
        let (shared, _) = enroll_raw(&w, &token, "ours").await;
        let removed = w
            .owner
            .execute(
                format!("DELETE FROM membership WHERE user_id = '{gone_id}'").as_str(),
                &[],
            )
            .await
            .expect("remove the membership");
        assert!(removed > 0, "no membership was removed");

        let listed = walk(&gone, &format!("{API}/nodes"), 1).await;
        assert_eq!(
            listed,
            std::slice::from_ref(&mine),
            "{cfg}: the own personal node only"
        );
        let r = get(&gone, &format!("{API}/nodes/{mine}")).await;
        assert_eq!(
            status(&r),
            200,
            "{cfg}: own personal node by id: {}",
            r.text()
        );
        assert_eq!(r.json()["id"], mine.as_str(), "{cfg}");
        assert_eq!(r.json()["ownerUserId"], gone_id.as_str(), "{cfg}");
        for (what, node) in [
            ("the enrolled shared node", &shared),
            ("another personal node", &made[0]),
        ] {
            let r = get(&gone, &format!("{API}/nodes/{node}")).await;
            assert_eq!(status(&r), 404, "{cfg}: {what}");
        }
        for (node, kind) in [(&mine, "personal"), (&shared, "shared")] {
            let r = ask_token(&gone, kind, &a, None, Some(node)).await;
            assert_eq!(status(&r), 404, "{cfg}: re-enrollment token, {kind} node");
        }
        w.server.finish().await;
    }
}

/// 8A-26: a node the caller cannot see is not found, as a node that does not exist.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a26_a_node_the_caller_cannot_see_is_not_found() {
    for (hosted, cfg) in configs() {
        let w = world_in(hosted).await;
        let a = org(&w, "a26a").await;
        let b = org(&w, "a26b").await;
        let token = mint(&w, &w.admin, "shared", &a).await;
        let (node, _) = enroll_raw(&w, &token, "node").await;
        let (id, client) = w.user("other26").await;
        w.grant(&id, &b, None, None, "admin").await;

        let hidden = get(&client, &format!("{API}/nodes/{node}")).await;
        let unknown = get(&client, &format!("{API}/nodes/{UNKNOWN_ID}")).await;
        assert_eq!(status(&hidden), 404, "{cfg}");
        assert_eq!(status(&unknown), 404, "{cfg}");
        assert_eq!(
            error_of(&hidden),
            error_of(&unknown),
            "{cfg}: the same answer"
        );
        assert!(!hidden.text().contains(&node), "{cfg}");
        // Control: with a membership the same request answers.
        w.grant(&id, &a, None, None, "viewer").await;
        let r = get(&client, &format!("{API}/nodes/{node}")).await;
        assert_eq!(status(&r), 200, "{cfg}: {}", r.text());
        assert_eq!(r.json()["id"], node.as_str(), "{cfg}");
        w.server.finish().await;
    }
}

// ---- the daemon again ----

fn no_identity(d: &Daemon, case: &str) {
    let found: Vec<String> = files_below(&d.data_dir)
        .into_iter()
        .filter(|f| {
            ["key.pem", "cert.pem", "ca.pem", "node.toml"]
                .iter()
                .any(|n| f.ends_with(n))
        })
        .collect();
    assert!(found.is_empty(), "{case}: identity files {found:?}");
}

/// 8A-31: a token URL that is not a plain `https` address, or an answer whose node id is not a
/// UUID: `enroll` fails and writes no identity file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a31_a_bad_url_or_node_id_writes_no_identity() {
    let sink = Sink::start().await;
    let port = sink.port;
    for url in [
        format!("http://127.0.0.1:{port}"),
        format!("127.0.0.1:{port}"),
        format!("https://127.0.0.1:{port}/"),
        format!("https://127.0.0.1:{port}/path"),
        format!("https://127.0.0.1:{port}?a=1"),
        format!("https://127.0.0.1:{port}#part"),
        format!("https://user@127.0.0.1:{port}"),
        format!("https://[::1]:{port}"),
        "https://127.0.0.1:0".to_string(),
        "https://127.0.0.1:65536".to_string(),
    ] {
        let d = lone_daemon();
        let out = d.enroll(&forged_token(&url, &"0".repeat(64), 1)).await;
        assert_eq!(out.status.code(), Some(2), "{url}: {}", text_of(&out));
        no_identity(&d, &url);
    }
    assert_eq!(sink.connections().await, 0, "a bad URL was connected to");

    let ca = Arc::new(TestCa::new());
    let (leaf_pem, key) = leaf(&ca, vec![ip(1)], vec![ExtendedKeyUsagePurpose::ServerAuth]);
    for (node, code) in [
        ("not-a-uuid", 1),
        ("../../escape", 1),
        ("", 1),
        // Control: the same fake server with a UUID is accepted.
        ("0195c3a0-0000-7000-8000-000000000001", 0),
    ] {
        let chain = format!("{leaf_pem}{}", ca.pem);
        let plane = FakePlane::start(chain, key.clone(), ca.clone(), node).await;
        let d = lone_daemon();
        let out = d
            .enroll(&forged_token(&plane.url, &fingerprint(&ca.pem), 1))
            .await;
        assert_eq!(out.status.code(), Some(code), "`{node}`: {}", text_of(&out));
        assert_eq!(plane.enrolls(), 1, "`{node}`");
        if code != 0 {
            no_identity(&d, node);
        }
    }
    lone_daemon().assert_clean_logs();
}

/// 8A-32: an unused token whose creator has since lost the permission or the scope it needs is
/// refused and no node exists.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a32_the_token_of_a_creator_without_the_right_is_refused() {
    let w = world().await;
    let org = org(&w, "a32").await;
    let ws = mk_ws(&w.admin, &org, "w1").await;
    let mut made = Vec::new();
    for name in ["leaves", "leavesws", "demoted", "outside", "kept"] {
        let (id, client) = w.user(&format!("{name}32")).await;
        let scope = (name == "leavesws").then_some(ws.as_str());
        w.grant(&id, &org, scope, None, "admin").await;
        if matches!(name, "demoted" | "outside") {
            w.owner
                .execute(
                    format!("UPDATE app_user SET is_installation_admin = true WHERE id = '{id}'")
                        .as_str(),
                    &[],
                )
                .await
                .expect("installation admin");
        }
        made.push((id, client));
    }
    let [leaves, leaves_ws, demoted, outside, kept] = &made[..] else {
        unreachable!("five users")
    };
    let t_leaves = mint(&w, &leaves.1, "personal", &org).await;
    let t_ws = token_of(
        &w,
        &ask_token(&leaves_ws.1, "personal", &org, Some(&ws), None).await,
    );
    let t_demoted = mint(&w, &demoted.1, "shared", &org).await;
    let t_outside = mint(&w, &outside.1, "shared", &org).await;
    let t_kept = mint(&w, &kept.1, "personal", &org).await;
    // A re-enrollment token of the owner of a node.
    let first = mint(&w, &leaves.1, "personal", &org).await;
    let (node, _) = enroll_raw(&w, &first, "owned").await;
    let t_again = token_of(
        &w,
        &ask_token(&leaves.1, "personal", &org, None, Some(&node)).await,
    );
    let serial = format!("SELECT cert_serial FROM execution_node WHERE id = '{node}'");
    let serial_before = one_text(&w, &serial).await;

    for sql in [
        format!(
            "DELETE FROM membership WHERE user_id IN ('{}', '{}', '{}')",
            leaves.0, leaves_ws.0, outside.0
        ),
        format!(
            "UPDATE app_user SET is_installation_admin = false WHERE id = '{}'",
            demoted.0
        ),
    ] {
        w.owner.execute(sql.as_str(), &[]).await.expect("revoke");
    }

    for (case, token) in [
        ("organization membership removed", &t_leaves),
        ("workspace membership removed", &t_ws),
        ("no longer an installation admin", &t_demoted),
        ("an installation admin without the scope", &t_outside),
        ("the owner of the node without the scope", &t_again),
    ] {
        let r = enroll_call(&w, request(token, nc::csr().1, "host")).await;
        assert_eq!(refusal(r), refused_token(), "{case}");
        assert_eq!(node_count(&w).await, 1, "{case}: no node is made");
        assert!(
            !token_used(&w, token).await,
            "{case}: the token stays unused"
        );
    }
    assert_eq!(
        one_text(&w, &serial).await,
        serial_before,
        "the node is unchanged"
    );
    // Control: a creator who kept the right.
    enroll_raw(&w, &t_kept, "kept").await;
    w.server.finish().await;
}

/// The texts of the start checks of `enroll` and `run`; the first is the one for root.
const START_REFUSALS: [&str; 4] = [
    "refusing to run as root",
    "is not a real directory",
    "is owned by another user",
    "is open to group or others",
];

/// A line the harness of cargo does not capture.
fn not_run(what: &str) {
    let _ = writeln!(std::io::stderr(), "NOT RUN: {what}");
}

/// `enroll` and `run` on `dir` must both exit 1 with `why` and make no connection.
async fn both_refuse(d: &Daemon, sink: &Sink, dir: &std::path::Path, why: &str, case: &str) {
    let dir = dir.to_str().expect("UTF-8");
    for command in ["enroll", "run"] {
        let out = d
            .exec(
                &[command, "--data-dir", dir],
                Some(&format!("{}\n", sink.token())),
            )
            .await;
        assert_eq!(
            out.status.code(),
            Some(1),
            "{case} {command}: {}",
            text_of(&out)
        );
        // `run` also exits 1 on a good directory (no identity): the message tells the two apart.
        assert!(
            text_of(&out).contains(why),
            "{case} {command}: {}",
            text_of(&out)
        );
    }
    assert_eq!(sink.connections().await, 0, "{case}: a connection was made");
}

/// 8A-35: a data directory that is a symlink, has another owner or is open to group or others,
/// or a root user: `enroll` and `run` exit without connecting. The root user needs a run as root;
/// anywhere else that case is printed as NOT RUN.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a35_a_bad_data_directory_or_root_stops_before_any_connection() {
    let sink = Sink::start().await;
    let d = lone_daemon();
    d.seed_token(&sink.token());
    let is_root = std::fs::metadata(&d.root)
        .expect("root of the daemon")
        .uid()
        == 0;
    if is_root {
        let dir = d.data_dir.clone();
        both_refuse(&d, &sink, &dir, START_REFUSALS[0], "a root user").await;
        d.assert_clean_logs();
        // The line `scripts/root-refusal-check.sh` looks for (2.15): the root case ran and passed.
        let _ = writeln!(std::io::stderr(), "RAN AS ROOT: 8A-35");
        not_run("8A-35 symlink, open and other-owner directories: the tests run as root");
        return;
    }
    let open = |name: &str, mode: u32| {
        let dir = d.root.join(name);
        std::fs::create_dir(&dir).expect("mkdir");
        std::fs::set_permissions(&dir, PermissionsExt::from_mode(mode)).expect("chmod");
        dir
    };
    let good = open("good", 0o700);
    let link = d.root.join("link");
    symlink(&good, &link).expect("symlink");
    both_refuse(&d, &sink, &link, "not a real directory", "a symlink").await;
    both_refuse(
        &d,
        &sink,
        &link.join(""),
        "not a real directory",
        "a symlink with a final slash",
    )
    .await;
    assert!(files_below(&good).is_empty(), "written through the link");
    for mode in [0o750, 0o705, 0o770, 0o701] {
        let dir = open(&format!("open{mode:o}"), mode);
        both_refuse(
            &d,
            &sink,
            &dir,
            "open to group or others",
            &format!("mode {mode:o}"),
        )
        .await;
    }
    // A directory of root that nobody can write as this user.
    both_refuse(
        &d,
        &sink,
        std::path::Path::new("/usr"),
        "owned by another user",
        "another owner",
    )
    .await;
    not_run("8A-35 root user: needs Linux as root (unit test of wb-daemon covers the check)");

    // Control: the good directory lets both commands pass the checks.
    let dir = good.to_str().unwrap();
    let out = d.exec(&["run", "--data-dir", dir], None).await;
    let text = text_of(&out);
    assert_eq!(out.status.code(), Some(1), "{text}");
    for refusal in START_REFUSALS {
        assert!(!text.contains(refusal), "{text}");
    }
    // It stopped behind the start checks, for the missing identity (2.11).
    assert!(
        text.contains("not enrolled: run wb-daemon enroll first"),
        "{text}"
    );
    assert_eq!(
        sink.connections().await,
        0,
        "`run` without an identity connected"
    );
    let out = d
        .exec(
            &["enroll", "--data-dir", dir],
            Some(&format!("{}\n", sink.token())),
        )
        .await;
    assert_eq!(out.status.code(), Some(1), "{}", text_of(&out));
    assert!(
        sink.connections().await > 0,
        "the control made no connection"
    );
    d.assert_clean_logs();
}

// ---- WB-012: a re-enrollment ends the sessions of the old certificate ----

fn heartbeat(max_workers: u32) -> wb_proto::pb::daemon_message::Body {
    wb_proto::pb::daemon_message::Body::Heartbeat(wb_proto::pb::Heartbeat {
        capacity: Some(wb_proto::pb::Capacity {
            max_workers,
            ..Default::default()
        }),
        ..Default::default()
    })
}

/// A session of the node, after `Welcome`. It sends nothing on its own.
async fn session(w: &World, identity: &nc::ClientId) -> nc::Session {
    use wb_proto::pb;
    let channel = nc::channel(w.server.node_port(), &ca_pem(w).await, Some(identity))
        .await
        .expect("an issued certificate");
    let hello = pb::daemon_message::Body::Hello(pb::Hello {
        protocol_version: 1,
        binary_version: env!("CARGO_PKG_VERSION").to_string(),
        boot_id: uuid::Uuid::now_v7().to_string(),
        capacity: Some(pb::Capacity {
            max_workers: 1,
            ..Default::default()
        }),
        ..Default::default()
    });
    let mut session = nc::Session::open(&channel, vec![hello])
        .await
        .unwrap_or_else(|s| panic!("Connect refused: {:?} {}", s.code(), s.message()));
    match session.next().await {
        Ok(Some(pb::ControlMessage {
            body: Some(pb::control_message::Body::Welcome(_)),
        })) => session,
        other => panic!("a Welcome expected, got {other:?}"),
    }
}

/// Enrolls the node again. Returns the new identity and the moment the answer arrived, which is
/// just after the commit.
async fn enroll_again(w: &World, org: &str, node: &str) -> (nc::ClientId, std::time::Instant) {
    let r = ask_token(&w.admin, "personal", org, None, Some(node)).await;
    let token = token_of(w, &r);
    let (key, der) = nc::csr();
    let answer = enroll_call(w, request(&token, der, "machine"))
        .await
        .unwrap_or_else(|s| panic!("Enroll refused: {:?} {}", s.code(), s.message()));
    let at = std::time::Instant::now();
    assert_eq!(answer.node_id, node, "a re-enrollment keeps the node");
    let identity = nc::ClientId {
        cert_pem: answer.client_certificate_pem,
        key_pem: key.serialize_pem(),
    };
    (identity, at)
}

/// Waits for the end of `old`, at most `within` after `since`, without a message from the node:
/// the heartbeat interval of this world is 60 s.
async fn superseded_within(
    old: &mut nc::Session,
    since: std::time::Instant,
    within: std::time::Duration,
) -> std::time::Duration {
    let limit = within.saturating_sub(since.elapsed());
    let end = tokio::time::timeout(limit, old.next())
        .await
        .expect("the session of the old certificate was not closed in time");
    let took = since.elapsed();
    let status = end.expect_err("a refusal that ends the stream");
    assert_eq!(
        (status.code(), status.message()),
        (tonic::Code::Unauthenticated, "certificate_superseded")
    );
    took
}

/// Sends a heartbeat of this capacity and waits until the server has stored it.
async fn answers(w: &World, session: &nc::Session, node: &str, max_workers: u32) {
    assert!(
        session.send(heartbeat(max_workers)).await,
        "the stream ended"
    );
    let sql = format!("SELECT capacity_total::text FROM execution_node WHERE id = '{node}'");
    let want = [max_workers.to_string()];
    let limit = std::time::Duration::from_secs(20);
    a_common::poll("the heartbeat stored", limit, || async {
        a_common::texts(&w.owner, &sql).await == want
    })
    .await;
}

async fn not_disabled(w: &World, node: &str) {
    let sql = format!("SELECT status FROM execution_node WHERE id = '{node}'");
    assert_eq!(a_common::texts(&w.owner, &sql).await, ["online"]);
}

/// 12B-01: a re-enrollment closes the open, idle session of the old certificate within 2 s.
///
/// Its second case, a session of the current certificate that is open while the server checks
/// again, cannot be forced from outside (certificate 2 exists only after `Enroll` answered, and the
/// check has started by then). It is the unit test `node_gateway::session::tests::
/// a_recheck_signals_past_a_held_node_lock_and_a_failed_check_ends_the_session` ("an accepted
/// check"). Here: a session of certificate 2 works and the node is not disabled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t12b01_a_re_enrollment_closes_the_session_of_the_old_certificate_within_2_s() {
    let w = world().await;
    let org = org(&w, "b01").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (id, first) = enroll_raw(&w, &token, "machine").await;
    let mut old = session(&w, &first).await;

    let (second, committed) = enroll_again(&w, &org, &id).await;
    let two_seconds = std::time::Duration::from_secs(2);
    let took = superseded_within(&mut old, committed, two_seconds).await;
    // Past the capture of the test harness: the time is shown also when the test passes.
    writeln!(
        std::io::stderr(),
        "12B-01: the old session ended {took:?} after the answer of Enroll"
    )
    .expect("stderr");

    let new = session(&w, &second).await;
    answers(&w, &new, &id, 7).await;
    not_disabled(&w, &id).await;
    w.server.finish().await;
}

/// 12B-02: the re-enrollment of node Y leaves the session of node X open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t12b02_a_re_enrollment_of_one_node_leaves_the_session_of_another_open() {
    let w = world().await;
    let org = org(&w, "b02").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (x, x_identity) = enroll_raw(&w, &token, "machine-x").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (y, y_identity) = enroll_raw(&w, &token, "machine-y").await;
    let mut of_x = session(&w, &x_identity).await;
    let mut of_y = session(&w, &y_identity).await;

    let (_, committed) = enroll_again(&w, &org, &y).await;
    // Control: the sessions of the enrolled node were told. The 2 s bound is 12B-01's.
    superseded_within(&mut of_y, committed, std::time::Duration::from_secs(20)).await;
    tokio::time::sleep_until((committed + std::time::Duration::from_secs(2)).into()).await;
    let quiet = tokio::time::timeout(std::time::Duration::from_millis(100), of_x.next()).await;
    assert!(quiet.is_err(), "the session of X got {quiet:?}");
    answers(&w, &of_x, &x, 5).await;
    not_disabled(&w, &x).await;
    w.server.finish().await;
}

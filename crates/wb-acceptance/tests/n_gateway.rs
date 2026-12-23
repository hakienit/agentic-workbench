//! WB-008 part A, the start of `serve` and the node listener (task A-06): 8A-01, 8A-02, 8A-21 to
//! 8A-24, 8A-29, 8A-30, 8A-33, 8A-34 and 8A-36 to 8A-38, against the real `wb-server serve`. The registration criteria are in
//! `n_enroll.rs`. How to run: see `n_common/mod.rs`.

mod a_common;
mod b_common;
mod n_common;
mod support;

use std::net::TcpListener;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use b_common::*;
use n_common::*;
use n_common::{world, world_with};
use rcgen::{ExtendedKeyUsagePurpose, SanType};
use support::db::{TestDb, check_local_url, connect, guarded_url};
use support::node_client::{self as nc, ClientId, Leaf, TestCa, TlsClient};
use support::server::{admin_create_with, workspace_root};
use support::server::{key_dir, sanitize, write_key_file};
use support::{Server, ServerOpts, finish_commands, master_key_hex, serve_once};
use tokio::io::AsyncReadExt;
use tonic::transport::Channel;
use tonic::{Code, Status};
use wb_proto::pb;
use wb_proto::pb::node_gateway_client::NodeGatewayClient;

const NODE: &str = "0195c3a0-0000-7000-8000-000000000001";

/// A path no method has. With a node certificate it passes the layer and answers `UNIMPLEMENTED`,
/// with an expired one `certificate_expired`; it reaches no database, so a loop on it stays outside
/// the request budget of a node (2.13, part B).
const GONE: &str = "/workbench.node.v1.NodeGateway/Gone";

/// Two listeners of the test on the ports the server is told to use: a server that binds before it
/// refuses fails with "address in use" instead of the reason the test expects.
fn held(opts: ServerOpts) -> (ServerOpts, [TcpListener; 2]) {
    let http = TcpListener::bind("127.0.0.1:0").expect("a port");
    let grpc = TcpListener::bind("127.0.0.1:0").expect("a port");
    let opts = opts
        .env("WB_HTTP_ADDR", &http.local_addr().unwrap().to_string())
        .env("WB_GRPC_ADDR", &grpc.local_addr().unwrap().to_string());
    (opts, [http, grpc])
}

/// `serve` must exit non-zero, its output must hold `names`, and it must never have started.
/// Returns the output for further checks.
async fn refuses_to_start(opts: ServerOpts, names: &str, case: &str) -> String {
    let (opts, _held) = held(opts);
    let out = serve_once(&opts).await;
    let text = output_text(&out);
    assert!(!out.status.success(), "{case}: serve exited 0");
    assert!(
        text.contains(names),
        "{case}: `{names}` is not named: {text}"
    );
    assert!(!has_startup_line(&text), "{case}: it started");
    text
}

fn key_path(db: &TestDb, name: &str) -> PathBuf {
    key_dir().join(format!("{}-{name}.key", sanitize(&db.name)))
}

/// 8A-01: a missing or unusable `WB_NODE_GATEWAY_URL` or `WB_MASTER_KEY_FILE`: exit before a
/// bind, naming the variable and never its value.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a01_serve_refuses_to_start_without_a_usable_url_and_master_key() {
    const URL: &str = "WB_NODE_GATEWAY_URL";
    const KEY: &str = "WB_MASTER_KEY_FILE";
    let db = TestDb::create().await;
    migrate_db(&db).await;
    let base = || ServerOpts::for_db(&db).no_migrate();

    for name in [URL, KEY] {
        refuses_to_start(base().unset(name), name, "missing").await;
    }
    for value in [
        "",
        "marker-host",
        "http://marker-host:8443",
        "https://marker-host:8443/",
        "https://marker-host/marker-path",
        "https://marker-host?marker=1",
        "https://marker-user@marker-host",
        "https://marker-host:0",
    ] {
        let case = format!("URL case {value:?}");
        let text = refuses_to_start(base().env(URL, value), URL, &case).await;
        assert!(!text.contains("marker-"), "{case}: the value is printed");
    }

    let hex = master_key_hex(&db.name);
    let file = |name: &str, content: &str| {
        let path = key_path(&db, name);
        write_key_file(&path, content, 0o600);
        path.display().to_string()
    };
    let cases = [
        ("empty value", String::new()),
        ("relative path", "marker-dir/master.key".to_string()),
        (
            "no such file",
            "/nonexistent/marker-dir/master.key".to_string(),
        ),
        ("a directory", key_dir().display().to_string()),
        ("63 characters", file("short", &hex[..63])),
        ("65 characters", file("long", &format!("{hex}a"))),
        ("upper case", file("upper", &hex.to_uppercase())),
        ("two line feeds", file("lf", &format!("{hex}\n\n"))),
        ("not hex", file("nothex", &format!("g{}", &hex[1..]))),
        ("empty file", file("empty", "")),
    ];
    for (case, value) in &cases {
        let text = refuses_to_start(base().env(KEY, value), KEY, case).await;
        assert!(
            !text.contains("marker-dir") && !text.contains(&hex[1..17]),
            "{case}: the value or the content is printed"
        );
        assert!(
            value.len() < 8 || !text.contains(value.as_str()),
            "{case}: the path is printed"
        );
    }

    // Control: the same key with one final line feed starts.
    let server = Server::start(
        base()
            .one_attempt()
            .env(KEY, &file("good", &format!("{hex}\n"))),
    )
    .await;
    server.finish().await;
}

fn is_p256(der: &[u8]) -> bool {
    let (_, cert) = x509_parser::parse_x509_certificate(der).expect("certificate");
    let algorithm = &cert.public_key().algorithm;
    algorithm.algorithm.to_id_string() == "1.2.840.10045.2.1"
        && algorithm
            .parameters
            .as_ref()
            .and_then(|p| p.clone().oid().ok())
            .is_some_and(|curve| curve.to_id_string() == "1.2.840.10045.3.1.7")
}

/// 8A-02: two servers start at once on an empty database: one active CA, its key stored only
/// encrypted under the master key.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t8a02_two_servers_at_once_make_one_ca_sealed_under_the_master_key() {
    for round in 1..=3 {
        let db = TestDb::create().await;
        migrate_db(&db).await;
        // One start per server: a retry would hide the server that lost the race.
        let opts = || ServerOpts::for_db(&db).no_migrate().one_attempt();
        let (a, b) = tokio::join!(Server::start(opts()), Server::start(opts()));
        let owner = db.owner().await;
        assert_eq!(
            count(&owner, "SELECT count(*) FROM pki_ca").await,
            1,
            "round {round}: CA rows"
        );
        let stored = nc::unseal_ca(&owner, &master_key_hex(&db.name)).await;
        let ca_der = nc::ders(&stored.cert_pem).remove(0);
        assert_eq!(stored.fingerprint, nc::sha256_hex(&ca_der), "round {round}");
        for server in [&a, &b] {
            let chain = nc::presented_chain(server.node_port(), "127.0.0.1").await;
            assert!(
                chain.last() == Some(&ca_der),
                "round {round}: another CA is served"
            );
        }
        // The unsealed key is the key of the certificate.
        let key = rcgen::KeyPair::try_from(stored.key_der.as_slice()).expect("PKCS#8");
        let (_, cert) = x509_parser::parse_x509_certificate(&ca_der).expect("CA");
        assert_eq!(
            cert.public_key().raw,
            rcgen::PublicKeyData::subject_public_key_info(&key),
            "round {round}"
        );
        assert!(
            rcgen::KeyPair::try_from(stored.key_ciphertext.as_slice()).is_err(),
            "round {round}: the stored bytes are a key"
        );
        // Nowhere else in clear: `finish` scans the dump (bytea is hex there) and the logs.
        let der_hex: String = stored.key_der.iter().map(|b| format!("{b:02x}")).collect();
        a.seed("CA private key, DER in hex", &der_hex[72..136]);
        for line in key
            .serialize_pem()
            .lines()
            .filter(|l| !l.starts_with("-----"))
        {
            if line.len() >= 16 {
                a.seed("CA private key, PEM", line);
            }
        }
        a.finish().await;
        b.finish().await;
    }
}

// ---- who may call ----

fn not_enroll() -> Vec<String> {
    let methods: Vec<String> = nc::gateway_methods()
        .into_iter()
        .filter(|m| !m.ends_with("/Enroll"))
        .collect();
    assert_eq!(methods.len(), 4, "{methods:?}");
    methods
}

const UNKNOWN_PATHS: [&str; 7] = [
    "/workbench.node.v1.NodeGateway/Gone",
    "/workbench.node.v1.NodeGateway/Enroll/",
    "/workbench.node.v1.NodeGateway/enroll",
    "/evil.v1.NodeGateway/Enroll",
    "/grpc.health.v1.Health/Check",
    "/Enroll",
    "/",
];

fn certificate_required() -> Result<(i32, String), String> {
    Ok((
        Code::Unauthenticated as i32,
        "certificate_required".to_string(),
    ))
}

/// One call on a connection of its own: from part B on a refusal of the layer or of the accept
/// check closes the connection (2.7).
async fn call_once(
    port: u16,
    ca_pem: &str,
    id: Option<&ClientId>,
    path: &str,
) -> Result<(i32, String), String> {
    let channel = nc::channel(port, ca_pem, id).await?;
    nc::raw_call(&channel, path).await
}

/// 8A-21: without a client certificate every method but `Enroll`, and every unknown path, is
/// `UNAUTHENTICATED`; with the check switched off (test build) the calls get through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a21_without_a_certificate_only_enroll_is_reachable() {
    let paths: Vec<String> = not_enroll()
        .into_iter()
        .chain(UNKNOWN_PATHS.map(str::to_string))
        .collect();
    for check_off in [false, true] {
        let w = world_with(|o| {
            if check_off {
                o.failpoints("node.auth_layer_off")
            } else {
                o
            }
        })
        .await;
        let (port, ca) = (w.server.node_port(), ca_pem(&w).await);
        for path in &paths {
            let answer = call_once(port, &ca, None, path).await;
            if check_off {
                let (code, _) = answer.unwrap_or_else(|e| panic!("control {path}: {e}"));
                assert_ne!(code, Code::Unauthenticated as i32, "control: {path}");
            } else {
                assert_eq!(answer, certificate_required(), "{path}");
            }
        }
        // `Enroll` passes the check and reaches its handler.
        let enroll = "/workbench.node.v1.NodeGateway/Enroll";
        let (code, message) = call_once(port, &ca, None, enroll)
            .await
            .expect("Enroll answers");
        assert_ne!(code, Code::Unauthenticated as i32, "{message}");
        w.server.finish().await;
    }
}

/// 8A-22: a certificate of the right CA without a node name or without the usage extension is
/// `UNAUTHENTICATED` on every method but `Enroll`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a22_a_certificate_without_a_node_name_or_usage_is_unauthenticated() {
    use ExtendedKeyUsagePurpose::ClientAuth;
    let w = world().await;
    let stored = unsealed(&w).await;
    let urn = |id: &str| nc::uri(&format!("urn:wb:node:{id}"));
    let cases: [(&str, Vec<SanType>, Vec<ExtendedKeyUsagePurpose>); 7] = [
        ("no name", vec![], vec![ClientAuth]),
        (
            "a DNS name only",
            vec![SanType::DnsName("node.example".try_into().unwrap())],
            vec![ClientAuth],
        ),
        (
            "another URN",
            vec![nc::uri(&format!("urn:wb:user:{NODE}"))],
            vec![ClientAuth],
        ),
        (
            "a node URN without a UUID",
            vec![urn("node-1")],
            vec![ClientAuth],
        ),
        (
            "two node names",
            vec![urn(NODE), urn(UNKNOWN_ID)],
            vec![ClientAuth],
        ),
        ("no usage extension", vec![urn(NODE)], vec![]),
        ("no name and no usage", vec![], vec![]),
    ];
    for (case, sans, usages) in cases {
        let id = stored.ca.sign(Leaf {
            sans,
            usages,
            expired: false,
        });
        for path in not_enroll() {
            // A certificate that TLS did not accept would give a connection error here.
            let answer = call_once(w.server.node_port(), &stored.cert_pem, Some(&id), &path).await;
            assert_eq!(answer, certificate_required(), "{case}: {path}");
        }
    }
    // Control: the certificate the test makes with both passes the layer. The service answers it.
    // The node is not in the database.
    let id = stored.ca.sign(Leaf::node(NODE));
    let fetch = "/workbench.node.v1.NodeGateway/FetchSecret";
    let (_, reason) = call_once(w.server.node_port(), &stored.cert_pem, Some(&id), fetch)
        .await
        .expect("a good certificate");
    assert_eq!(reason, "certificate_superseded");
    // Control: the certificate of an enrolled node is served.
    let org = org(&w, "a22").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (_, id) = enroll_raw(&w, &token, "host").await;
    let channel = nc::channel(w.server.node_port(), &stored.cert_pem, Some(&id))
        .await
        .expect("an issued certificate");
    assert_eq!(fetch_secret(&channel).await, not_dispatched());
    w.server.finish().await;
}

async fn fetch_secret(channel: &Channel) -> (Code, String) {
    refusal(
        NodeGatewayClient::new(channel.clone())
            .fetch_secret(pb::FetchSecretRequest {
                execution_id: NODE.to_string(),
                fence: 1,
                secret_ref_id: NODE.to_string(),
            })
            .await,
    )
}

async fn upload_artifact(channel: &Channel) -> (Code, String) {
    let header = pb::ArtifactHeader {
        execution_id: NODE.to_string(),
        fence: 1,
        ..Default::default()
    };
    let chunk = pb::ArtifactChunk {
        content: Some(pb::artifact_chunk::Content::Header(header)),
    };
    refusal(
        NodeGatewayClient::new(channel.clone())
            .upload_artifact(tonic::codegen::tokio_stream::iter([chunk]))
            .await,
    )
}

fn not_dispatched() -> (Code, String) {
    (Code::PermissionDenied, "not_dispatched".to_string())
}

fn certificate_expired() -> Result<(i32, String), String> {
    Ok((
        Code::Unauthenticated as i32,
        "certificate_expired".to_string(),
    ))
}

/// 8A-23: a certificate of another CA, an expired one or a server-only one: the TLS connection
/// fails and no handler runs, `Enroll` included. An issued certificate that expires is shut out on
/// an open connection and on a resumed session too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a23_a_bad_client_certificate_reaches_no_handler() {
    // A short life for the certificate of the last part (test build, 2.2). The other parts do not
    // issue one that matters.
    const TTL: u64 = 20;
    let w = world_with(|o| o.env("WB_TEST_NODE_CERT_TTL_SECONDS", &TTL.to_string())).await;
    let org = org(&w, "a23").await;
    let port = w.server.node_port();
    let stored = unsealed(&w).await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let cases: [(&str, ClientId); 3] = [
        ("another CA", TestCa::new().sign(Leaf::node(NODE))),
        (
            "expired",
            stored.ca.sign(Leaf {
                expired: true,
                ..Leaf::node(NODE)
            }),
        ),
        (
            "server only",
            stored.ca.sign(Leaf {
                usages: vec![ExtendedKeyUsagePurpose::ServerAuth],
                ..Leaf::node(NODE)
            }),
        ),
    ];
    for (case, id) in &cases {
        let why = TlsClient::new(&stored.cert_pem, Some(id))
            .probe(port, "127.0.0.1")
            .await
            .expect_err(case);
        assert!(why.contains("alert"), "{case}: not a TLS alert: {why}");
        for path in nc::gateway_methods() {
            if let Ok(channel) = nc::channel(port, &stored.cert_pem, Some(id)).await {
                let answer = nc::raw_call(&channel, &path).await;
                assert!(answer.is_err(), "{case}: {path} answered {answer:?}");
            }
        }
        // `Enroll` with a good token: the handler would use it up.
        if let Ok(channel) = nc::channel(port, &stored.cert_pem, Some(id)).await {
            let answer: Result<_, Status> = NodeGatewayClient::new(channel)
                .enroll(request(&token, nc::csr().1, "host"))
                .await;
            assert!(answer.is_err(), "{case}: Enroll answered");
        }
        assert!(
            !token_used(&w, &token).await,
            "{case}: the Enroll handler ran"
        );
    }
    assert_eq!(node_count(&w).await, 0);
    assert_eq!(
        w.count("SELECT count(*) FROM audit_record WHERE action = 'secret.denied'")
            .await,
        0,
        "the FetchSecret handler ran"
    );

    // An issued certificate, used before and after its end.
    let (d, node) = enrolled_daemon(&w, &token).await;
    let identity = identity_of(&d);
    let client = TlsClient::new(&stored.cert_pem, Some(&identity));
    let open = client.channel(port).await.expect("a valid certificate");
    assert_eq!(fetch_secret(&open).await, not_dispatched());
    let second = client.channel(port).await.expect("a second connection");
    assert_eq!(fetch_secret(&second).await, not_dispatched());
    assert!(client.resumed(), "control: this client resumes its session");
    assert_eq!(client.connects(), 2);
    // From part B on the first refusal closes its connection (2.7). So: one open connection for each
    // method, from a second client with its own count.
    let holder = TlsClient::new(&stored.cert_pem, Some(&identity));
    let mut waiting = Vec::new();
    for path in not_enroll() {
        let channel = holder.channel(port).await.expect("an open connection");
        assert_eq!(fetch_secret(&channel).await, not_dispatched(), "{path}");
        waiting.push((path, channel));
    }

    let first = std::sync::Mutex::new(None);
    poll(
        "the open connection to lose its expired certificate",
        Duration::from_secs(TTL + 60),
        || async {
            let answer = nc::raw_call(&open, GONE).await;
            let served = matches!(&answer,
                Ok((code, _)) if *code == Code::Unimplemented as i32);
            if !served {
                *first.lock().unwrap() = Some(answer);
            }
            !served
        },
    )
    .await;
    assert_eq!(
        first.into_inner().unwrap(),
        Some(certificate_expired()),
        "the first refused answer on the open connection"
    );
    assert_eq!(
        client.connects(),
        2,
        "that answer came on the open connection"
    );
    let not_after = format!(
        "SELECT count(*) FROM execution_node WHERE id = '{node}' AND cert_expires_at <= now()"
    );
    assert_eq!(w.count(&not_after).await, 1, "shut out before its end");
    for (path, channel) in &waiting {
        let answer = nc::raw_call(channel, path).await;
        assert_eq!(answer, certificate_expired(), "open: {path}");
    }
    assert_eq!(holder.connects(), waiting.len(), "no connection was remade");
    // A new connection of the same client resumes its session: no certificate check in TLS.
    for path in not_enroll() {
        let resumed = client.channel(port).await.expect("a resumed connection");
        assert!(client.resumed(), "{path}: the session was not resumed");
        let answer = nc::raw_call(&resumed, &path).await;
        assert_eq!(answer, certificate_expired(), "resumed: {path}");
    }
    // A client without that session gets no connection at all.
    // TLS counts in whole seconds, so it still accepts in the last second of the certificate.
    poll(
        "a new connection to be refused in TLS",
        Duration::from_secs(30),
        || async {
            // A new client each time: one that once got in would resume its session.
            let fresh = TlsClient::new(&stored.cert_pem, Some(&identity));
            matches!(fresh.probe(port, "127.0.0.1").await, Err(e) if e.contains("alert"))
        },
    )
    .await;
    w.server.finish().await;
}

/// 8A-24: a valid node certificate and no execution sent to it: `FetchSecret` and
/// `UploadArtifact` are `PERMISSION_DENIED`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a24_a_node_without_an_execution_gets_no_secret_and_uploads_nothing() {
    let w = world().await;
    let org = org(&w, "a24").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, node) = enrolled_daemon(&w, &token).await;
    let channel = nc::channel(
        w.server.node_port(),
        &d.read_identity("ca.pem"),
        Some(&identity_of(&d)),
    )
    .await
    .expect("the identity of the daemon");
    assert_eq!(
        fetch_secret(&channel).await,
        not_dispatched(),
        "FetchSecret"
    );
    assert_eq!(
        upload_artifact(&channel).await,
        not_dispatched(),
        "UploadArtifact"
    );
    let records = audit_of(&w.owner, "secret.denied", "denied").await;
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0].0.as_deref(), Some(node.as_str()));
    assert_eq!(records[0].1, "node");
    w.server.finish().await;
}

// ---- readiness and the listener certificate ----

/// 8A-29: with the CA not loaded or the listener down (forced in a test build) `/readyz` is 503
/// and names the check.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a29_readyz_names_the_node_check_that_fails() {
    for (failpoint, check) in [
        (None, None),
        (Some("node.ca_not_loaded"), Some("node_ca")),
        (Some("node.listener_down"), Some("node_listener")),
    ] {
        let w = world_with(|o| match failpoint {
            Some(name) => o.failpoints(name),
            None => o,
        })
        .await;
        let r = get(&w.server.client(), "/readyz").await;
        match check {
            None => assert_eq!(status(&r), 200, "control: {}", r.text()),
            Some(check) => {
                assert_eq!(status(&r), 503, "{check}: {}", r.text());
                let body = r.json();
                assert_eq!(body["error"]["code"], "service.not_ready", "{check}");
                assert_eq!(body["error"]["message"], check);
            }
        }
        w.server.finish().await;
    }
}

/// 8A-30: the listener presents its leaf and then the CA of the token, both P-256; the leaf has
/// usage `serverAuth` only and the host of `WB_NODE_GATEWAY_URL` as its one name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a30_the_listener_certificate_is_server_auth_only_for_the_gateway_host() {
    use x509_parser::prelude::GeneralName;
    for (host, gateway) in [
        ("127.0.0.1", None),
        ("gateway.example", Some("https://gateway.example:9443")),
    ] {
        let w = world_with(|o| match gateway {
            Some(url) => o.env("WB_NODE_GATEWAY_URL", url),
            None => o,
        })
        .await;
        let org = org(&w, "a30").await;
        let token = mint(&w, &w.admin, "personal", &org).await;
        let pinned = token_payload(&token)["ca_sha256"].clone();
        let chain = nc::presented_chain(w.server.node_port(), host).await;
        assert_eq!(chain.len(), 2, "{host}: the leaf, then the CA");
        assert_eq!(
            pinned,
            nc::sha256_hex(&chain[1]).as_str(),
            "{host}: the CA of the token"
        );
        assert!(is_p256(&chain[0]), "{host}: the key of the leaf");
        assert!(is_p256(&chain[1]), "{host}: the key of the CA");

        let (_, leaf) = x509_parser::parse_x509_certificate(&chain[0]).expect("leaf");
        let eku = leaf.extended_key_usage().unwrap().expect("usages").value;
        assert!(eku.server_auth && !eku.client_auth && !eku.any && eku.other.is_empty());
        assert!(!eku.code_signing && !eku.email_protection);
        assert!(!eku.time_stamping && !eku.ocsp_signing);
        assert!(
            leaf.basic_constraints()
                .unwrap()
                .is_none_or(|b| !b.value.ca)
        );
        let san = leaf.subject_alternative_name().unwrap().expect("a name");
        match san.value.general_names.as_slice() {
            [GeneralName::IPAddress(a)] if gateway.is_none() => assert_eq!(*a, [127, 0, 0, 1]),
            [GeneralName::DNSName(n)] if gateway.is_some() => assert_eq!(*n, host),
            other => panic!("{host}: names {other:?}"),
        }
        // Signed by that CA: a standard client that trusts only it accepts the chain.
        TlsClient::new(&ca_pem(&w).await, None)
            .probe(w.server.node_port(), host)
            .await
            .unwrap_or_else(|e| panic!("{host}: {e}"));
        w.server.finish().await;
    }
}

// ---- start checks ----

/// The warnings of level `warn` that name the variable, in the stdout files not in `before`.
fn key_warnings(server: &Server, before: &[PathBuf]) -> usize {
    stdout_logs(server.log_dir())
        .into_iter()
        .filter(|p| !before.contains(p))
        .map(|p| {
            std::fs::read_to_string(p)
                .expect("log")
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .filter(|v| {
                    v["level"] == "warn"
                        && v["msg"]
                            .as_str()
                            .is_some_and(|m| m.contains("WB_MASTER_KEY_FILE"))
                })
                .count()
        })
        .sum()
}

fn stdout_logs(dir: &std::path::Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .expect("log directory")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with(".stdout.log"))
        .collect()
}

/// 8A-33: a master key file that group or others can write stops `serve`; one that only others
/// can read starts it with one warning.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a33_the_mode_of_the_master_key_file_is_checked() {
    let db = TestDb::create().await;
    migrate_db(&db).await;
    let with_mode = |mode: u32| {
        let path = key_path(&db, &format!("mode{mode:o}"));
        write_key_file(&path, &master_key_hex(&db.name), mode);
        ServerOpts::for_db(&db)
            .no_migrate()
            .env("WB_MASTER_KEY_FILE", &path.display().to_string())
    };
    for mode in [0o620, 0o602, 0o622, 0o660, 0o666] {
        let case = format!("mode {mode:o}");
        refuses_to_start(with_mode(mode), "WB_MASTER_KEY_FILE", &case).await;
    }
    for (mode, warnings) in [(0o600, 0), (0o400, 0), (0o604, 1), (0o644, 1)] {
        let opts = with_mode(mode).one_attempt();
        let logs = support::server::workspace_root()
            .join("target/wb-acceptance/logs")
            .join(sanitize(std::thread::current().name().unwrap()));
        let before = stdout_logs(&logs);
        let server = Server::start(opts).await;
        assert_eq!(key_warnings(&server, &before), warnings, "mode {mode:o}");
        server.finish().await;
    }
}

/// 8A-34: a stored CA certificate or fingerprint that does not match the key stops `serve` before
/// any bind, and no second CA is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a34_a_stored_ca_that_does_not_match_stops_serve_before_any_bind() {
    let db = TestDb::create().await;
    migrate_db(&db).await;
    let opts = || ServerOpts::for_db(&db).no_migrate().one_attempt();
    Server::start(opts()).await.finish().await;
    let owner = db.owner().await;
    let row = owner
        .query_one("SELECT cert_pem, fingerprint_sha256 FROM pki_ca", &[])
        .await
        .expect("the CA");
    let (cert, fingerprint_of_cert): (String, String) = (row.get(0), row.get(1));
    let other = TestCa::new().pem;
    let store = async |cert: &str, fp: &str| {
        let n = owner
            .execute(
                "UPDATE pki_ca SET cert_pem = $1, fingerprint_sha256 = $2",
                &[&cert, &fp],
            )
            .await
            .expect("change the CA row");
        assert_eq!(n, 1);
    };
    for (case, cert_now, fp_now) in [
        ("another fingerprint", cert.clone(), "0".repeat(64)),
        (
            "another certificate",
            other.clone(),
            fingerprint_of_cert.clone(),
        ),
        (
            "another certificate with its fingerprint",
            other.clone(),
            fingerprint(&other),
        ),
    ] {
        store(&cert_now, &fp_now).await;
        refuses_to_start(opts(), "stored CA", case).await;
        assert_eq!(
            count(&owner, "SELECT count(*) FROM pki_ca").await,
            1,
            "{case}"
        );
    }
    // Control: the row as it was starts.
    store(&cert, &fingerprint_of_cert).await;
    Server::start(opts()).await.finish().await;
}

// ---- the database URL from a file, and the database role ----

const URL_VAR: &str = "WB_DATABASE_URL";
const URL_FILE_VAR: &str = "WB_DATABASE_URL_FILE";

/// A file of the key directory (outside the logs the seed scan reads).
fn url_file(db: &TestDb, name: &str, content: &[u8], mode: u32) -> String {
    let path = key_dir().join(format!("{}-{name}.url", sanitize(&db.name)));
    let _ = std::fs::remove_file(&path);
    std::fs::write(&path, content).expect("write the URL file");
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(mode))
        .expect("chmod");
    path.display().to_string()
}

/// `url` made exactly `len` bytes long with a parameter the server ignores.
fn padded(url: &str, len: usize) -> String {
    let separator = if url.contains('?') { '&' } else { '?' };
    let mut long = format!("{url}{separator}application_name=");
    long.push_str(&"a".repeat(len - long.len()));
    long
}

/// Options that give `serve` and `admin create` the file and no `WB_DATABASE_URL`.
fn from_file(db: &TestDb, path: &str) -> ServerOpts {
    ServerOpts::for_db(db)
        .no_migrate()
        .unset(URL_VAR)
        .env(URL_FILE_VAR, path)
}

/// 8A-37, the server half (the compose half is `scripts/stack-check.sh`): the URL from a file
/// works for `serve` and `admin create`; both or neither variable, or a bad file, refuse before
/// any bind, naming the variable and never the path or the content.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a37_the_database_url_can_come_from_a_file_and_bad_input_refuses() {
    let db = TestDb::create().await;
    migrate_db(&db).await;
    let good = url_file(&db, "good", db.app_url.as_bytes(), 0o600);
    let with_url = || ServerOpts::for_db(&db).no_migrate();

    let neither = "WB_DATABASE_URL: is required (or WB_DATABASE_URL_FILE)";
    let both = "WB_DATABASE_URL_FILE: must not be set together with WB_DATABASE_URL";
    // The texts of 2.1 for the file and its content.
    let file = |rule: &str| format!("{URL_FILE_VAR}: {rule}");
    let absolute = "must be an absolute path";
    let regular = "must be a readable regular file";
    let writable = "must not be writable by group or others";
    let size = "must be at most 4096 bytes";
    let one_line = "must hold one line of UTF-8 text, with at most one final LF";
    let empty = "must not be an empty file";
    // No rule of the file: the content is taken, and a later check names the variable.
    let later = "";
    let rules = [absolute, regular, writable, size, one_line, empty];
    let mut cases: Vec<(&str, ServerOpts, String, String)> = vec![
        (
            "neither",
            with_url().unset(URL_VAR),
            neither.to_string(),
            String::new(),
        ),
        (
            "both",
            with_url().env(URL_FILE_VAR, &good),
            both.to_string(),
            good.clone(),
        ),
        (
            "both, an empty file name",
            with_url().env(URL_FILE_VAR, ""),
            both.to_string(),
            String::new(),
        ),
        (
            "both, an empty URL",
            with_url().env(URL_VAR, "").env(URL_FILE_VAR, &good),
            both.to_string(),
            good.clone(),
        ),
        (
            "an empty URL",
            with_url().env(URL_VAR, ""),
            "WB_DATABASE_URL: is required".to_string(),
            String::new(),
        ),
        (
            "an empty file name",
            from_file(&db, ""),
            file("is required"),
            String::new(),
        ),
    ];

    let dir = key_dir().join(format!("{}-marker-dir.url", sanitize(&db.name)));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let fifo = key_dir().join(format!("{}-fifo.url", sanitize(&db.name)));
    let _ = std::fs::remove_file(&fifo);
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo");
    let url = db.app_url.as_bytes();
    // The good file, by a path relative to the working directory the server inherits.
    let inside = std::path::Path::new(&good)
        .strip_prefix(workspace_root())
        .expect("the key directory is in the workspace");
    let relative = format!("../../{}", inside.display());
    assert!(
        std::path::Path::new(&relative).is_file(),
        "control: {relative}"
    );
    let files = [
        ("a relative path", relative.clone(), absolute),
        (
            "no such file",
            "/nonexistent/marker-dir/database.url".to_string(),
            regular,
        ),
        ("a directory", dir.display().to_string(), regular),
        ("a FIFO", fifo.display().to_string(), regular),
        (
            "writable by the group",
            url_file(&db, "g", url, 0o620),
            writable,
        ),
        (
            "writable by others",
            url_file(&db, "o", url, 0o602),
            writable,
        ),
        (
            "4097 bytes",
            url_file(&db, "long", padded(&db.app_url, 4097).as_bytes(), 0o600),
            size,
        ),
        ("an empty file", url_file(&db, "empty", b"", 0o600), empty),
        ("a line feed only", url_file(&db, "lf", b"\n", 0o600), empty),
        (
            "two final line feeds",
            url_file(&db, "lf2", format!("{}\n\n", db.app_url).as_bytes(), 0o600),
            one_line,
        ),
        (
            "not UTF-8",
            url_file(&db, "bytes", b"postgres://marker-\xff\xfe", 0o600),
            one_line,
        ),
        (
            "not a URL",
            url_file(&db, "text", b"marker-not-a-url", 0o600),
            later,
        ),
        // Passes the file rules and fails at the connection: the later error names the file too.
        (
            "an unreachable database",
            url_file(
                &db,
                "away",
                b"postgres://marker-user:marker-pw-9931@127.0.0.1:1/marker-db",
                0o600,
            ),
            later,
        ),
    ];
    for (case, path, rule) in files {
        cases.push((case, from_file(&db, &path), file(rule), path));
    }

    let password = url_password(&db.app_url);
    let silent = |text: &str, path: &str, case: &str| {
        assert!(
            !text.contains("marker-") && !text.contains("postgres://"),
            "{case}: the content is printed"
        );
        assert!(!text.contains(&password), "{case}: the password is printed");
        assert!(
            path.is_empty() || !text.contains(path),
            "{case}: the path is printed"
        );
    };
    let owner = db.owner().await;
    for (case, opts, expected, path) in cases {
        let out = admin_create_with(&opts, ADMIN_EMAIL, ADMIN_PW).await;
        let text = output_text(&out);
        silent(&text, &path, case);
        assert!(!out.status.success(), "admin create, {case}: it exited 0");
        assert!(text.contains(&expected), "admin create, {case}: {text}");
        let (opts, _held) = held(opts);
        let out = serve_once(&opts).await;
        let text = output_text(&out);
        silent(&text, &path, case);
        assert!(!out.status.success(), "{case}: serve exited 0");
        assert!(text.contains(&expected), "{case}: {text}");
        if expected == file(later) {
            assert!(!rules.iter().any(|r| text.contains(r)), "{case}: {text}");
        }
        assert!(!has_startup_line(&text), "{case}: it started");
        // "is required" alone is the text of an empty variable, not of a missing one.
        if case == "an empty URL" {
            assert!(
                !text.contains("(or WB_DATABASE_URL_FILE)"),
                "{case}: {text}"
            );
        }
        finish_commands(&opts).await;
    }
    assert_eq!(count(&owner, "SELECT count(*) FROM app_user").await, 0);

    // Good files: `admin create`, then `serve` on the same database.
    let opts = from_file(&db, &good);
    let out = admin_create_with(&opts, ADMIN_EMAIL, ADMIN_PW).await;
    assert!(out.status.success(), "{}", output_text(&out));
    assert_eq!(count(&owner, "SELECT count(*) FROM app_user").await, 1);
    let lf = format!("{}\n", db.app_url);
    for (case, path) in [
        ("mode 600", good.clone()),
        (
            "one final line feed",
            url_file(&db, "good-lf", lf.as_bytes(), 0o600),
        ),
        ("readable by others", url_file(&db, "good-644", url, 0o644)),
        (
            "4096 bytes",
            url_file(
                &db,
                "good-long",
                padded(&db.app_url, 4096).as_bytes(),
                0o400,
            ),
        ),
    ] {
        let server = Server::start(from_file(&db, &path).one_attempt()).await;
        let r = login(&server, &server.client(), ADMIN_EMAIL, ADMIN_PW).await;
        assert_eq!(r.status.as_u16(), 200, "{case}: {}", r.text());
        server.finish().await;
    }
}

fn url_password(url: &str) -> String {
    let config: tokio_postgres::Config = url.parse().expect("a database URL");
    String::from_utf8(config.get_password().expect("a password").to_vec()).expect("UTF-8")
}

/// Drops the roles of a case. Declared before the `TestDb`, so it drops after the database that
/// holds what the roles own or were granted.
struct Roles {
    super_url: String,
    names: Vec<String>,
}

impl Drop for Roles {
    fn drop(&mut self) {
        let (url, names) = (self.super_url.clone(), std::mem::take(&mut self.names));
        let dropped = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime")
                .block_on(async move {
                    let session = connect(&url).await;
                    for name in names {
                        session
                            .batch_execute(&format!("DROP ROLE IF EXISTS {name}"))
                            .await
                            .unwrap_or_else(|e| panic!("cannot drop role {name}: {e}"));
                    }
                });
        })
        .join();
        if !std::thread::panicking() {
            dropped.expect("the roles of the case are dropped");
        }
    }
}

/// `url` with another user and password.
fn as_role(url: &str, role: &str, password: &str) -> String {
    let (_, rest) = url.split_once('@').expect("user@host");
    let url = format!("postgres://{role}:{password}@{rest}");
    check_local_url("role URL", &url).unwrap_or_else(|why| panic!("{why}"));
    url
}

/// 8A-38: a role that is or can become a superuser, can create roles, owns the database, the
/// schema of `audit_record` or the table, or can change it, by itself or through a role it is a member of: `serve` refuses before any bind and before it
/// writes a row. `{r}` is the role of the URL, `{g}` a second role, `{db}` the database.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t8a38_serve_refuses_a_database_role_that_could_change_the_audit_log() {
    const SUPER: &str = "is a superuser";
    const BECOME: &str = "can become a superuser";
    const ROLES: &str = "can create roles";
    const DATABASE: &str = "owns the database";
    const SCHEMA: &str = "owns the schema of audit_record";
    const TABLE: &str = "owns audit_record";
    const CHANGE: &str = "can change audit_record";
    // A missing variable fails the test; it is never skipped.
    let super_url = guarded_url("WB_TEST_SUPER_DATABASE_URL", |v| std::env::var(v).ok())
        .unwrap_or_else(|why| panic!("{why}"));
    let super_password = url_password(&super_url);

    // `None`: a control, `serve` starts.
    let cases: [(&str, Option<&str>, &[&str]); 24] = [
        ("control: a member of wb_app", None, &[]),
        (
            "control: a member of a role without rights",
            None,
            &[
                "CREATE ROLE {g} NOLOGIN",
                "GRANT {g} TO {r} WITH INHERIT FALSE",
            ],
        ),
        ("superuser", Some(SUPER), &["ALTER ROLE {r} SUPERUSER"]),
        (
            "superuser through a role",
            Some(SUPER),
            &[
                "CREATE ROLE {g} NOLOGIN SUPERUSER",
                "GRANT {g} TO {r} WITH INHERIT FALSE",
            ],
        ),
        (
            "database owner",
            Some(DATABASE),
            &["ALTER DATABASE {db} OWNER TO {r}"],
        ),
        (
            "database owner through a role",
            Some(DATABASE),
            &["GRANT wb_owner TO {r} WITH INHERIT FALSE"],
        ),
        (
            "table owner",
            Some(TABLE),
            &["ALTER TABLE audit_record OWNER TO {r}"],
        ),
        (
            "table owner through a role",
            Some(TABLE),
            &[
                "CREATE ROLE {g} NOLOGIN",
                "ALTER TABLE audit_record OWNER TO {g}",
                "GRANT {g} TO {r}",
            ],
        ),
        (
            "UPDATE",
            Some(CHANGE),
            &["GRANT UPDATE ON audit_record TO {r}"],
        ),
        (
            "DELETE",
            Some(CHANGE),
            &["GRANT DELETE ON audit_record TO {r}"],
        ),
        (
            "TRUNCATE",
            Some(CHANGE),
            &["GRANT TRUNCATE ON audit_record TO {r}"],
        ),
        (
            "UPDATE of one column",
            Some(CHANGE),
            &["GRANT UPDATE (details) ON audit_record TO {r}"],
        ),
        (
            "UPDATE through an inherited role",
            Some(CHANGE),
            &[
                "CREATE ROLE {g} NOLOGIN",
                "GRANT UPDATE ON audit_record TO {g}",
                "GRANT {g} TO {r}",
            ],
        ),
        (
            "UPDATE through a role reached by SET ROLE only",
            Some(CHANGE),
            &[
                "CREATE ROLE {g} NOLOGIN",
                "GRANT UPDATE ON audit_record TO {g}",
                "GRANT {g} TO {r} WITH INHERIT FALSE",
            ],
        ),
        (
            "DELETE through a role reached by SET ROLE only",
            Some(CHANGE),
            &[
                "CREATE ROLE {g} NOLOGIN",
                "GRANT DELETE ON audit_record TO {g}",
                "GRANT {g} TO {r} WITH INHERIT FALSE",
            ],
        ),
        (
            "TRUNCATE through a role reached by SET ROLE only",
            Some(CHANGE),
            &[
                "CREATE ROLE {g} NOLOGIN",
                "GRANT TRUNCATE ON audit_record TO {g}",
                "GRANT {g} TO {r} WITH INHERIT FALSE",
            ],
        ),
        (
            "one column through a role reached by SET ROLE only",
            Some(CHANGE),
            &[
                "CREATE ROLE {g} NOLOGIN",
                "GRANT UPDATE (details) ON audit_record TO {g}",
                "GRANT {g} TO {r} WITH INHERIT FALSE",
            ],
        ),
        (
            "pg_execute_server_program",
            Some(BECOME),
            &["GRANT pg_execute_server_program TO {r}"],
        ),
        (
            "pg_write_server_files through a role",
            Some(BECOME),
            &[
                "CREATE ROLE {g} NOLOGIN",
                "GRANT pg_write_server_files TO {g}",
                "GRANT {g} TO {r} WITH INHERIT FALSE",
            ],
        ),
        ("CREATEROLE", Some(ROLES), &["ALTER ROLE {r} CREATEROLE"]),
        (
            "CREATEROLE through a role",
            Some(ROLES),
            &[
                "CREATE ROLE {g} NOLOGIN CREATEROLE",
                "GRANT {g} TO {r} WITH INHERIT FALSE",
            ],
        ),
        (
            "schema owner",
            Some(SCHEMA),
            &["ALTER SCHEMA public OWNER TO {r}"],
        ),
        (
            "schema owner through a role",
            Some(SCHEMA),
            &[
                "CREATE ROLE {g} NOLOGIN",
                "ALTER SCHEMA public OWNER TO {g}",
                "GRANT {g} TO {r} WITH INHERIT FALSE",
            ],
        ),
        // The likely mistake: the owner URL given to `serve`.
        ("the owner role itself", Some(DATABASE), &[]),
    ];

    for (n, (case, rule, setup)) in cases.into_iter().enumerate() {
        let mut roles = Roles {
            super_url: super_url.clone(),
            names: Vec::new(),
        };
        let mut db = TestDb::create().await;
        migrate_db(&db).await;
        let r = format!("wb_t_role_a38_{n}_{}", db.name);
        let g = format!("{r}_via");
        roles.names = vec![r.clone(), g.clone()];
        let password = lower_hex_sha256(&format!("{r}:{:?}", Instant::now()))[..32].to_string();
        let (base, _) = super_url.rsplit_once('/').expect("a database in the URL");
        let superuser = connect(&format!("{base}/{}", db.name)).await;
        db.super_cleanup(&format!("ALTER DATABASE {} OWNER TO wb_owner", db.name));
        support::scan::seeds_for(&db.name).add("superuser password", &super_password);
        superuser
            .batch_execute(&format!(
                "CREATE ROLE {r} LOGIN PASSWORD '{password}' IN ROLE wb_app"
            ))
            .await
            .unwrap_or_else(|e| panic!("{case}: cannot create the role: {e}"));
        for sql in setup {
            let sql = sql
                .replace("{r}", &r)
                .replace("{g}", &g)
                .replace("{db}", &db.name);
            superuser
                .batch_execute(&sql)
                .await
                .unwrap_or_else(|e| panic!("{case}: {sql}: {e}"));
        }
        let mut opts = ServerOpts::for_db(&db).no_migrate().one_attempt();
        opts.app_url = if case == "the owner role itself" {
            db.owner_url.clone()
        } else {
            as_role(&db.app_url, &r, &password)
        };
        // Counted as superuser: in the ownership cases wb_owner cannot read the table any more.
        let rows = "SELECT (SELECT count(*) FROM audit_record) + (SELECT count(*) FROM pki_ca)";
        assert_eq!(count(&superuser, rows).await, 0, "{case}: before");
        match rule {
            None => {
                Server::start(opts).await.finish().await;
                // The control of the row count: a start does write.
                assert!(
                    count(&superuser, rows).await > 0,
                    "{case}: no row was written"
                );
            }
            Some(rule) => {
                let expected = format!("{URL_VAR}: the database role {rule}");
                let role_url = opts.app_url.clone();
                let (opts_held, _held) = held(opts);
                let out = serve_once(&opts_held).await;
                let text = output_text(&out);
                // Before any assert that prints the output.
                for secret in [role_url.as_str(), &url_password(&role_url), "postgres://"] {
                    assert!(!text.contains(secret), "{case}: the URL is printed");
                }
                assert!(!out.status.success(), "{case}: serve exited 0");
                assert!(text.contains(&expected), "{case}: {text}");
                assert!(!has_startup_line(&text), "{case}: it started");
                assert_eq!(
                    count(&superuser, rows).await,
                    0,
                    "{case}: a row was written"
                );
                // The secret scan dumps the database as wb_owner: give the table back first.
                superuser
                    .batch_execute("ALTER TABLE audit_record OWNER TO wb_owner")
                    .await
                    .expect("restore the owner of audit_record");
                finish_commands(&opts_held).await;
            }
        }
    }

    // The same refusal with the URL from a file names the file variable.
    let db = TestDb::create().await;
    migrate_db(&db).await;
    let path = url_file(&db, "owner", db.owner_url.as_bytes(), 0o600);
    let opts = from_file(&db, &path);
    support::scan::seeds_for(&db.name).add("owner URL password", &url_password(&db.owner_url));
    let expected = format!("{URL_FILE_VAR}: the database role {DATABASE}");
    let (opts, _held) = held(opts);
    let out = serve_once(&opts).await;
    let text = output_text(&out);
    assert!(
        !text.contains("postgres://") && !text.contains(&path),
        "the URL or the path is printed"
    );
    assert!(!out.status.success(), "serve exited 0");
    assert!(text.contains(&expected), "{text}");
    finish_commands(&opts).await;
}

// ---- limits ----

/// The time from `since` until the server closes `tcp`; panics when it stays open.
async fn closed_after(mut tcp: impl tokio::io::AsyncRead + Unpin, since: Instant) -> Duration {
    let mut rest = Vec::new();
    // End of stream or a reset: both are closed.
    let _ = tokio::time::timeout(Duration::from_secs(60), tcp.read_to_end(&mut rest))
        .await
        .expect("the server does not close the connection");
    since.elapsed()
}

async fn tcp(port: u16) -> tokio::net::TcpStream {
    tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect to the node port")
}

/// 8A-36: a handshake of more than 10 s, a connection over the cap of 256 and an `Enroll` body over
/// 16 KiB are closed or refused, and the connected node is still served on its connection.
/// `Connect` is not built in part A, so the connected node is an open mTLS connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t8a36_the_limits_of_the_listener_spare_the_connected_node() {
    use tokio::io::AsyncWriteExt;
    // From part B on one address has a cap of its own (2.1): raised to the global 256, so that this
    // test still measures the global one. Part A does not know the variable.
    // Heartbeat 1 s: a node may make 140 calls per minute (2.13), so two nodes certify 255
    // connections.
    let w = world_with(|o| {
        o.metrics_token(METRICS_TOKEN)
            .env("WB_NODE_CONNECTIONS_PER_ADDRESS", "256")
            .env("WB_HEARTBEAT_MS", "1000")
    })
    .await;
    let org = org(&w, "a36").await;
    let port = w.server.node_port();
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (d, _) = enrolled_daemon(&w, &token).await;
    let (ca, identity) = (d.read_identity("ca.pem"), identity_of(&d));
    let node = TlsClient::new(&ca, Some(&identity));
    let connected = node.channel(port).await.expect("the node connects");
    // Within 30 s of the connect: the connection is certified from here and stays.
    assert_eq!(fetch_secret(&connected).await, not_dispatched());

    // A handshake that never ends: nothing sent, or the start of a TLS record only. The clock
    // starts before the connect, so it starts before the clock of the server.
    let since = Instant::now();
    let silent = tcp(port).await;
    let mut partial = tcp(port).await;
    partial.write_all(&[0x16, 0x03, 0x01]).await.expect("write");
    let (silent, partial) = tokio::join!(closed_after(silent, since), closed_after(partial, since));
    for (case, after) in [("silent", silent), ("partial hello", partial)] {
        // The limit is 10 s. The upper bound leaves 5 s for a slow runner.
        assert!(
            after >= Duration::from_millis(9_500) && after < Duration::from_secs(15),
            "{case}: closed after {after:?}"
        );
    }
    assert_eq!(
        fetch_secret(&connected).await,
        not_dispatched(),
        "after the handshake limit"
    );

    // The cap: the connected node and 255 more, each certified by an accepted `FetchSecret` so that
    // none ends by itself. A second node takes every other one.
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (_, second) = enroll_raw(&w, &token, "host").await;
    let fillers = [
        TlsClient::new(&ca, Some(&second)),
        TlsClient::new(&ca, Some(&identity)),
    ];
    let mut others = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(120);
    while others.len() < 255 {
        // A place of a closed connection may be freed a moment late: then try again.
        let answered = match fillers[others.len() % 2].channel(port).await {
            Ok(channel) => (fetch_secret(&channel).await == not_dispatched()).then_some(channel),
            Err(_) => None,
        };
        match answered {
            Some(channel) => others.push(channel),
            None => assert!(
                Instant::now() < deadline,
                "only {} connections",
                others.len()
            ),
        }
    }
    let refused = metric(&w.server, "wb_node_connections_refused_total").await;
    let since = Instant::now();
    let after = closed_after(tcp(port).await, since).await;
    assert!(
        after < Duration::from_secs(8),
        "number 257 was open for {after:?}"
    );
    poll(
        "the refusal to be counted",
        Duration::from_secs(10),
        || async { metric(&w.server, "wb_node_connections_refused_total").await > refused },
    )
    .await;
    assert_eq!(
        fetch_secret(&connected).await,
        not_dispatched(),
        "at the cap"
    );
    drop(others);
    // Control: it was the cap; with the places free a new connection is served.
    let new = TlsClient::new(&ca, Some(&identity));
    poll("a place to be free", Duration::from_secs(30), || async {
        new.probe(port, "127.0.0.1").await.is_ok()
    })
    .await;

    // A body over 16 KiB: refused, and the token stays unused.
    let token = mint(&w, &w.admin, "personal", &org).await;
    let r = enroll_call(&w, request(&token, nc::big_csr(16 * 1024), "host")).await;
    assert_eq!(
        refusal(r),
        (Code::InvalidArgument, "bad_request".to_string())
    );
    assert!(!token_used(&w, &token).await);
    assert_eq!(
        fetch_secret(&connected).await,
        not_dispatched(),
        "after the big body"
    );

    assert_eq!(
        node.connects(),
        1,
        "the node was served on its first connection"
    );
    w.server.finish().await;
}

/// The same 16 KiB cap on every unary method and on an unknown path called with a certificate
/// (security fix after wave A2; no criterion names it).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn node_a_body_over_16_kib_is_refused_on_every_unary_method() {
    let w = world().await;
    // An enrolled node: from part B on the certificate of an unknown node is refused (2.10).
    let org = org(&w, "a16k").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (_, id) = enroll_raw(&w, &token, "host").await;
    let channel = nc::channel(w.server.node_port(), &ca_pem(&w).await, Some(&id))
        .await
        .expect("a node certificate");
    let bad = Ok((Code::InvalidArgument as i32, "bad_request".to_string()));
    for path in [
        "/workbench.node.v1.NodeGateway/FetchSecret",
        "/workbench.node.v1.NodeGateway/RenewCertificate",
        GONE,
    ] {
        let over = nc::raw_call_sized(&channel, path, 17 * 1024).await;
        assert_eq!(over, bad, "{path}");
        let under = nc::raw_call_sized(&channel, path, 15 * 1024).await;
        assert!(under.is_ok() && under != bad, "{path}: {under:?}");
    }
    w.server.finish().await;
}

/// The 30 s limit with the real default (gap of 8A-36, no criterion of its own): a connection with
/// no request of a node certificate is closed, one that made such a call stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn node_a_connection_without_a_certified_request_is_closed_after_30_seconds() {
    let w = world().await;
    let org = org(&w, "a30s").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (_, id) = enroll_raw(&w, &token, "host").await;
    let (port, ca) = (w.server.node_port(), ca_pem(&w).await);
    let node = TlsClient::new(&ca, Some(&id));
    let served = node.channel(port).await.expect("the node connects");
    assert_eq!(fetch_secret(&served).await, not_dispatched());

    // The clock starts before the connects, so before the clocks of the server.
    let since = Instant::now();
    let anonymous = TlsClient::new(&ca, None)
        .silent(port)
        .await
        .expect("TLS without a certificate");
    let quiet = node.silent(port).await.expect("TLS with a certificate");
    let (anonymous, quiet) =
        tokio::join!(closed_after(anonymous, since), closed_after(quiet, since));
    for (case, after) in [("no certificate", anonymous), ("no request", quiet)] {
        assert!(
            after >= Duration::from_secs(29) && after < Duration::from_secs(40),
            "{case}: closed after {after:?}"
        );
    }
    assert_eq!(fetch_secret(&served).await, not_dispatched(), "after 30 s");
    assert_eq!(node.connects(), 1, "served on its first connection");
    w.server.finish().await;
}

/// WB-008 2.13 from C-01b on: a connection counts as certified when the accept check passed, so
/// one that only calls an unknown path is closed after 30 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn node_a_connection_that_only_calls_an_unknown_path_is_closed_after_30_seconds() {
    let w = world().await;
    let org = org(&w, "a30u").await;
    let token = mint(&w, &w.admin, "personal", &org).await;
    let (_, id) = enroll_raw(&w, &token, "host").await;
    let gone = TlsClient::new(&ca_pem(&w).await, Some(&id));
    // The clock starts before the connect, so before the clock of the server.
    let since = Instant::now();
    let unknown = gone
        .channel(w.server.node_port())
        .await
        .expect("the node connects");
    let call = nc::raw_call(&unknown, GONE).await;
    assert_eq!(call.map(|(code, _)| code), Ok(Code::Unimplemented as i32));
    // Calls go on until the client has had to connect again: they certify nothing.
    poll(
        "the server to close it",
        Duration::from_secs(45),
        || async {
            let _ = nc::raw_call(&unknown, GONE).await;
            gone.connects() > 1
        },
    )
    .await;
    let after = since.elapsed();
    assert!(after >= Duration::from_secs(29), "closed after {after:?}");
    w.server.finish().await;
}

async fn metric(server: &Server, name: &str) -> u64 {
    metrics_text(server)
        .await
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{name} ")))
        .unwrap_or_else(|| panic!("no metric {name}"))
        .trim()
        .parse()
        .expect("a number")
}

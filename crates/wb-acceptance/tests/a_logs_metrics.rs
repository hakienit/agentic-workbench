//! WB-003 part A, logs and metrics: 3A-32 and 3A-33. Every other test of this suite also runs the
//! JSON-line check, through `Server::finish`; this file checks the fields of 2.16 by name.

mod a_common;
mod support;

use a_common::*;
use serde_json::Value;
use support::db::TestDb;
use support::server::{finish_commands, serve_once};
use support::{Response, Server, ServerOpts};

fn status(r: &Response) -> u16 {
    r.status.as_u16()
}

/// `YYYY-MM-DDTHH:MM:SS.mmmZ`: RFC 3339 UTC with millisecond precision (docs/p0/09 section 6).
fn is_ts(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 24
        && b[23] == b'Z'
        && [
            (4, b'-'),
            (7, b'-'),
            (10, b'T'),
            (13, b':'),
            (16, b':'),
            (19, b'.'),
        ]
        .iter()
        .all(|(i, c)| b[*i] == *c)
        && b.iter()
            .enumerate()
            .all(|(i, c)| [4, 7, 10, 13, 16, 19, 23].contains(&i) || c.is_ascii_digit())
}

/// 3A-32: Given one run of the Part A and B tests, when every line of the server's stdout is
/// parsed, then each line is one JSON object with `ts`, `level`, `service`, `version`,
/// `instance_id`, `kind`, `msg` and `target`. This test makes the server log several kinds of
/// request (an answer, a 401, a 404, a 421, a login) and checks every line it wrote.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a32_every_stdout_line_is_a_json_log_object() {
    let (_db, mut server) = admin_server(|o| o).await;
    let c = server.client();
    assert_eq!(status(&c.get("/healthz").send().await), 200);
    assert_eq!(status(&c.get("/api/v1/me").send().await), 401);
    assert_eq!(status(&c.get("/no/such/route").send().await), 404);
    assert_eq!(
        status(
            &c.get("/healthz")
                .header("host", "evil.example")
                .send()
                .await
        ),
        421
    );
    assert_eq!(
        status(&login(&server, &c, ADMIN_EMAIL, ADMIN_PW).await),
        200
    );
    assert_eq!(
        status(
            &login(
                &server,
                &server.client(),
                ADMIN_EMAIL,
                "wrong-password-log-1"
            )
            .await
        ),
        401
    );
    let exit = server.stop().await;
    assert!(
        exit.success(),
        "SIGTERM must end the server with exit 0, got {exit}"
    );

    let mut files: Vec<_> = std::fs::read_dir(server.log_dir())
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("server-") && n.ends_with(".stdout.log"))
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "the server wrote no stdout file");

    let (mut lines, mut kinds) = (0, std::collections::BTreeSet::new());
    for path in &files {
        let text = std::fs::read_to_string(path).expect("stdout is UTF-8");
        for (n, line) in text.lines().enumerate() {
            let place = format!("{}:{}", path.file_name().unwrap().to_string_lossy(), n + 1);
            let v: Value =
                serde_json::from_str(line).unwrap_or_else(|e| panic!("{place}: not JSON ({e})"));
            let obj = v
                .as_object()
                .unwrap_or_else(|| panic!("{place}: not a JSON object"));
            for key in [
                "ts",
                "level",
                "service",
                "version",
                "instance_id",
                "kind",
                "msg",
                "target",
            ] {
                assert!(
                    obj.get(key).is_some_and(Value::is_string),
                    "{place}: field `{key}` is missing or not a string"
                );
            }
            assert!(
                is_ts(obj["ts"].as_str().unwrap()),
                "{place}: `ts` is not RFC 3339 UTC with milliseconds"
            );
            assert_eq!(obj["service"], "wb-server", "{place}");
            assert!(
                ["error", "warn", "info", "debug", "trace"]
                    .contains(&obj["level"].as_str().unwrap()),
                "{place}: level"
            );
            assert!(
                uuid::Uuid::parse_str(obj["instance_id"].as_str().unwrap()).is_ok(),
                "{place}: instance_id is a UUID"
            );
            kinds.insert(obj["kind"].as_str().unwrap().to_string());
            lines += 1;
        }
    }
    assert!(lines > 0, "the server logged nothing");
    for kind in ["startup", "access"] {
        assert!(
            kinds.contains(kind),
            "no `{kind}` line among kinds {kinds:?}"
        );
    }
    server.finish().await;
}

/// 3A-33: Given `WB_METRICS_TOKEN` empty, set with a wrong bearer token, or set with the right one
/// (per case), when `GET /metrics` is called, then the answer is 404, 401, or 200 in Prometheus
/// text containing `wb_http_requests_total` and `wb_auth_logins_total`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a33_metrics_need_the_bearer_token() {
    // Case 1: token empty. 404, with or without an Authorization header.
    let (db, server) = admin_server(|o| o).await;
    let c = server.client();
    let r = c.get("/metrics").send().await;
    assert_eq!(status(&r), 404, "no token configured: {}", r.text());
    let r = c
        .get("/metrics")
        .header("authorization", "Bearer anything-at-all-1")
        .send()
        .await;
    assert_eq!(
        status(&r),
        404,
        "no token configured, header sent: {}",
        r.text()
    );
    server.finish().await;

    // Cases 2 and 3: a token is set. It has 40 characters: the server refuses fewer than 32.
    let token = METRICS_TOKEN;
    assert_eq!(token.chars().count(), 40);
    let server = Server::start(ServerOpts::for_db(&db).metrics_token(token)).await;
    let c = server.client();
    assert_eq!(
        status(&login(&server, &c, ADMIN_EMAIL, ADMIN_PW).await),
        200,
        "a login for the counters"
    );

    let r = c.get("/metrics").send().await;
    assert_eq!(status(&r), 401, "no Authorization header: {}", r.text());
    // Wrong tokens of any length: shorter, equal and longer than the right one, and nothing at all.
    let wrong_long = "wrong-metrics-token-55".repeat(9);
    let wrong_same_length = format!("{}x", &token[..39]);
    assert_eq!(wrong_same_length.chars().count(), token.chars().count());
    seed(&server, "wrong metrics token", &wrong_long);
    seed(
        &server,
        "same-length wrong metrics token",
        &wrong_same_length,
    );
    for header in [
        format!("Bearer {wrong_long}"),
        format!("Bearer {wrong_same_length}"),
        format!("Bearer {}", &token[..39]),
        format!("Bearer {}", &token[..31]),
        "Bearer x".to_string(),
        "Bearer ".to_string(),
        "Bearer".to_string(),
        format!("Basic {token}"),
        format!("Bearer {token}x"),
        token.to_string(),
    ] {
        let r = c
            .get("/metrics")
            .header("authorization", &header)
            .send()
            .await;
        assert_eq!(
            status(&r),
            401,
            "a wrong credential must be refused: {}",
            r.text()
        );
    }

    let r = c
        .get("/metrics")
        .header("authorization", &format!("Bearer {token}"))
        .send()
        .await;
    assert_eq!(status(&r), 200, "the right token: {}", r.text());
    let content_type = r.header("content-type").unwrap_or("").to_string();
    assert!(
        content_type.starts_with("text/plain"),
        "Prometheus text, got `{content_type}`"
    );
    let body = r.text();
    assert!(
        body.contains("wb_http_requests_total"),
        "wb_http_requests_total is missing"
    );
    assert!(
        body.contains("wb_auth_logins_total"),
        "wb_auth_logins_total is missing"
    );
    // D-2: the third family, one series per write action, all rendered (at 0 when unused).
    assert!(
        body.contains("# TYPE wb_authz_denied_total counter\n"),
        "wb_authz_denied_total is missing"
    );
    assert_eq!(
        body.lines()
            .filter(|l| l.starts_with("wb_authz_denied_total{action=\""))
            .count(),
        13,
        "thirteen wb_authz_denied_total series"
    );
    assert!(
        body.contains("wb_authz_denied_total{action=\"node.rootful_runtime_accepted\"}"),
        "the series of WB-012 3.4 is missing"
    );
    assert!(
        body.lines()
            .any(|l| l.starts_with("wb_auth_logins_total{") && l.contains("outcome=\"ok\"")),
        "the login of this test is counted under outcome=\"ok\""
    );
    assert!(
        !body.contains(token),
        "the metrics must not print the token"
    );
    server.finish().await;
}

/// 3A-33, contract 2.3 (R-h): Given `WB_METRICS_TOKEN` of 31 characters, when `serve` starts, then it
/// exits 1 naming `WB_METRICS_TOKEN`, before any listener is bound, and never prints the value. The
/// 32-character boundary is the other side: the 40-character token of the test above starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3a33_serve_refuses_a_metrics_token_of_31_characters() {
    let db = TestDb::create().await;
    let short = &METRICS_TOKEN[..31];
    assert_eq!(short.chars().count(), 31);
    // The address is chosen here, so "no listener" can be checked on it afterwards.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let opts = ServerOpts::for_db(&db)
        .metrics_token(short)
        .env("WB_HTTP_ADDR", &format!("127.0.0.1:{port}"));
    let out = serve_once(&opts).await;
    let text = output_text(&out);
    assert_eq!(
        out.status.code(),
        Some(1),
        "serve must exit 1, got {:?}: {text}",
        out.status
    );
    assert!(
        text.contains("WB_METRICS_TOKEN"),
        "the error must name WB_METRICS_TOKEN, got: {text}"
    );
    assert!(
        !text.contains(short),
        "the refusal must not print the token: {text}"
    );
    assert!(
        !has_startup_line(&text),
        "serve logged a startup line, so it had bound a listener: {text}"
    );
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err(),
        "something listens on {port} after the refused start"
    );
    finish_commands(&opts).await;
}

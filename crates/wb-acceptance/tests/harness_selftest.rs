//! Self-test of the acceptance harness in `tests/support/` (task Q-02, criteria 3A-32 and 3C-06,
//! mechanism only). No `wb-server` binary is needed. Three kinds of stand-in take its place:
//!
//! - fixed log text and fixed `pg_dump` text for the scan and the JSON-line check;
//! - a one-thread TCP listener in this file for the `Client`;
//! - a 60-line program compiled by `rustc` at test time (`STANDIN_SRC`) that behaves like
//!   `wb-server migrate`, `serve` and `admin create` just enough to run the process helpers.
//!
//! The end-to-end proof against the real binary is Q-03. Tests that need a database use
//! `TestDb` and need the cluster of `scripts/pg-test-cluster.sh`; a missing cluster fails them.

mod support;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use support::Client;
use support::db::TestDb;
use support::hello::{self, Cgroup, Counting, Udp};
use support::relay::{Direction, Relay};
use support::scan::{self, Seeds};
use support::server::{self, Server, ServerOpts, admin_create_with, finish_commands};

// ---------------------------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------------------------

fn scratch(name: &str) -> PathBuf {
    let dir = server::workspace_root()
        .join("target/wb-acceptance/selftest")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const SEED: &str = "Planted-Seed-7f3a91c2";

fn seeds() -> Seeds {
    let seeds = Seeds::new();
    seeds.add("planted", SEED);
    seeds
}

const GOOD_LINE: &str = r#"{"ts":"2026-12-15T10:00:00.123Z","level":"info","service":"wb-server","version":"0.1.0","instance_id":"0193b5c0-0000-7000-8000-000000000000","kind":"startup","msg":"listening","target":"wb_server::api::serve","extra":1}"#;

fn panic_text(err: tokio::task::JoinError) -> String {
    assert!(err.is_panic(), "expected a panic, got {err}");
    let payload = err.into_panic();
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// 3C-06: the seed scan (no server)
// ---------------------------------------------------------------------------------------------

#[test]
fn t3c06_scan_names_file_and_line_of_a_planted_seed() {
    let dir = scratch("t3c06_planted");
    let log = format!("{GOOD_LINE}\n{GOOD_LINE}\n{{\"msg\":\"token={SEED}\"}}\n{GOOD_LINE}\n");
    std::fs::write(dir.join("server-1.stdout.log"), log).unwrap();
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub/other.log"), "clean\n").unwrap();

    let found = scan::scan_dir(&dir, &seeds()).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].place, "server-1.stdout.log:3");
    assert_eq!(found[0].label, "planted");
    let message = found[0].to_string();
    assert!(message.contains("planted") && message.contains("server-1.stdout.log:3"));
    assert!(
        !message.contains(SEED),
        "the message must not hold the seed value"
    );
}

#[test]
fn t3c06_scan_passes_a_clean_log() {
    let dir = scratch("t3c06_clean");
    std::fs::write(
        dir.join("server-1.stdout.log"),
        format!("{GOOD_LINE}\n{GOOD_LINE}\n"),
    )
    .unwrap();
    std::fs::write(dir.join("server-1.stderr.log"), "").unwrap();
    assert_eq!(scan::scan_dir(&dir, &seeds()).unwrap(), vec![]);
}

#[test]
fn t3c06_scan_finds_seed_in_a_log_that_is_not_utf8() {
    let mut data = vec![0xff, 0xfe, b'\n'];
    data.extend_from_slice(SEED.as_bytes());
    data.push(b'\n');
    let found = scan::scan_bytes("binary.log", &data, &seeds());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].place, "binary.log:2");
}

#[test]
fn t3c06_scan_finds_seed_in_its_json_escaped_form() {
    let seeds = Seeds::new();
    seeds.add("password", r#"pa"ss\word-123456"#);
    let escaped = r#"{"msg":"pa\"ss\\word-123456"}"#;
    assert_eq!(scan::scan_bytes("f", escaped.as_bytes(), &seeds).len(), 1);
}

#[test]
fn t3c06_scan_dump_names_the_table() {
    let dump = format!(
        "SET x = 1;\nCOPY public.app_user (id, email) FROM stdin;\n1\ta@example.test\n\\.\nCOPY public.audit_record (id, details) FROM stdin;\n2\t{{\"k\":\"{SEED}\"}}\n\\.\nSELECT 1;\n"
    );
    let found = scan::scan_dump(&dump, &seeds());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].place, "table public.audit_record");
    assert!(!found[0].to_string().contains(SEED));
    assert!(scan::scan_dump("COPY public.t (a) FROM stdin;\nclean\n\\.\n", &seeds()).is_empty());
}

#[test]
fn t3c06_scan_dir_refuses_a_missing_directory_and_a_symlink() {
    let dir = scratch("t3c06_dir_errors");
    assert!(scan::scan_dir(&dir.join("absent"), &seeds()).is_err());
    std::os::unix::fs::symlink(dir.join("absent"), dir.join("link")).unwrap();
    let why = scan::scan_dir(&dir, &seeds()).unwrap_err();
    assert!(why.contains("symlink"), "{why}");
}

#[test]
fn t3c06_a_seed_must_be_long_enough_to_scan() {
    let empty = std::panic::catch_unwind(|| Seeds::new().add("empty", ""));
    let short = std::panic::catch_unwind(|| Seeds::new().add("short", "1234567"));
    assert!(empty.is_err() && short.is_err());
    let lenient = Seeds::new();
    lenient.add_if_scannable("short", "1234567");
    assert_eq!(lenient.len(), 0);
    lenient.add_if_scannable("long", "12345678");
    assert_eq!(lenient.len(), 1);
    assert!(
        !format!("{lenient:?}").contains("12345678"),
        "Debug must not print a seed"
    );
}

/// 30 chars with a space and `> ? / + : ~`: its standard and URL-safe base64 differ, its percent
/// form has `%3E`, `%3F`, `%2F`, `%2B`, `%3A` and a space.
const LONG_SEED: &str = "Tk>>??~pw/w+rd LONG:0123456789";

fn long_seeds() -> Seeds {
    let seeds = Seeds::new();
    seeds.add("long", LONG_SEED);
    seeds
}

/// An independent percent-encoder for the tests (RFC 3986 unreserved set).
fn pct(value: &str, lower: bool, plus: bool) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            b' ' if plus => "+".to_string(),
            _ if lower => format!("%{b:02x}"),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn assert_found_once(place: &str, line: &str, seeds: &Seeds) {
    let found = scan::scan_bytes("f.log", line.as_bytes(), seeds);
    assert_eq!(found.len(), 1, "not found in `{place}` form");
    assert_eq!(found[0].place, "f.log:1");
}

#[test]
fn t3c06_scan_finds_seed_in_base64_standard_and_url_safe_with_and_without_padding() {
    use base64::Engine as _;
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    let seeds = long_seeds();
    let (std, url) = (STANDARD.encode(LONG_SEED), URL_SAFE.encode(LONG_SEED));
    assert_ne!(std, url, "the seed must differ between the two alphabets");
    for (place, text) in [
        ("standard", std.clone()),
        ("standard, no padding", STANDARD_NO_PAD.encode(LONG_SEED)),
        ("url-safe", url.clone()),
        ("url-safe, no padding", URL_SAFE_NO_PAD.encode(LONG_SEED)),
    ] {
        assert_found_once(place, &format!("{{\"msg\":\"got {text} ok\"}}"), &seeds);
    }
    // A seed of 8 bytes (the shortest) in all four forms.
    let short = Seeds::new();
    short.add("short", "pw/>?~+x");
    for text in [
        STANDARD.encode("pw/>?~+x"),
        URL_SAFE_NO_PAD.encode("pw/>?~+x"),
    ] {
        assert_found_once("8 bytes", &format!("header {text}"), &short);
    }
}

#[test]
fn t3c06_scan_finds_seed_inside_a_longer_base64_text_at_every_offset() {
    use base64::Engine as _;
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    let seeds = long_seeds();
    // `Authorization: Basic base64(user:password)`: the seed starts at any byte of a group.
    for user in ["", "u", "us", "use", "user", "user2", "user23"] {
        for suffix in ["", "x", "xy", "xyz"] {
            let raw = format!("{user}:{LONG_SEED}{suffix}");
            for text in [STANDARD.encode(&raw), URL_SAFE_NO_PAD.encode(&raw)] {
                assert_found_once(
                    &format!("user `{user}`, suffix `{suffix}`"),
                    &format!("Authorization: Basic {text}"),
                    &seeds,
                );
            }
        }
    }
    // The text of a clean credential is not a hit.
    let clean = STANDARD.encode("user:another-password-123456789");
    assert!(scan::scan_bytes("f", clean.as_bytes(), &seeds).is_empty());
}

#[test]
fn t3c06_scan_finds_seed_in_percent_encoded_form() {
    let seeds = long_seeds();
    for (place, text) in [
        ("upper hex", pct(LONG_SEED, false, false)),
        ("lower hex", pct(LONG_SEED, true, false)),
        ("form, upper hex", pct(LONG_SEED, false, true)),
        ("form, lower hex", pct(LONG_SEED, true, true)),
    ] {
        assert!(text.contains('%'), "{text}");
        assert_found_once(place, &format!("GET /login?password={text}&x=1"), &seeds);
    }
    // A dump row holds the percent form too: the table is named.
    let dump = format!(
        "COPY public.audit_record (id, details) FROM stdin;\n1\tq={}\n\\.\n",
        pct(LONG_SEED, false, false)
    );
    let found = scan::scan_dump(&dump, &seeds);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].place, "table public.audit_record");
}

#[test]
fn t3c06_scan_finds_a_long_seed_cut_to_its_first_16_chars() {
    let seeds = long_seeds();
    let prefix: String = LONG_SEED.chars().take(16).collect();
    assert_eq!(prefix.chars().count(), 16);
    assert_found_once("16 chars", &format!("token={prefix}..."), &seeds);
    // 15 chars is plain text, not a hit.
    let shorter: String = LONG_SEED.chars().take(15).collect();
    assert!(scan::scan_bytes("f", format!("token={shorter}...").as_bytes(), &seeds).is_empty());
    // The prefix of the JSON-escaped form: a quote inside the first 16 chars.
    let quoted = Seeds::new();
    quoted.add("quoted", r#"ab"cd\ef-0123456789-LONG-seed"#);
    assert_found_once("json prefix", r#"{"msg":"ab\"cd\\ef-0123456789"}"#, &quoted);
    // A seed under 24 chars is found whole only: 16 chars of it are ordinary text.
    let medium = Seeds::new();
    medium.add("medium", "0123456789-abcdefghijk");
    assert_eq!("0123456789-abcdefghijk".len(), 22);
    assert!(scan::scan_bytes("f", b"x 0123456789-abcdef y", &medium).is_empty());
    assert_found_once("whole", "x 0123456789-abcdefghijk y", &medium);
    // Exactly 24 chars is long enough for the prefix.
    let edge = Seeds::new();
    edge.add("edge", "0123456789-abcdefghijklm");
    assert_eq!("0123456789-abcdefghijklm".len(), 24);
    assert_found_once("24 chars", "x 0123456789-abcde y", &edge);
}

#[test]
fn t3c06_a_finding_never_holds_the_seed_or_one_of_its_encodings() {
    use base64::Engine as _;
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    let seeds = long_seeds();
    let prefix: String = LONG_SEED.chars().take(16).collect();
    let forms = [
        LONG_SEED.to_string(),
        STANDARD.encode(LONG_SEED),
        URL_SAFE_NO_PAD.encode(LONG_SEED),
        pct(LONG_SEED, false, false),
        pct(LONG_SEED, true, true),
        prefix,
    ];
    let dir = scratch("t3c06_encodings");
    let log: String = forms.iter().map(|f| format!("leak {f}\n")).collect();
    std::fs::write(dir.join("server-1.stdout.log"), &log).unwrap();
    let found = scan::scan_dir(&dir, &seeds).unwrap();
    assert_eq!(found.len(), forms.len(), "{found:?}");
    for (i, f) in found.iter().enumerate() {
        assert_eq!(f.place, format!("server-1.stdout.log:{}", i + 1));
        let text = f.to_string();
        for form in &forms {
            assert!(
                !text.contains(form.as_str()),
                "the message holds a form of the seed"
            );
        }
        assert!(text.contains("long"), "{text}");
    }
    // The same through the dump.
    let dump = format!("COPY public.t (a) FROM stdin;\n{}\n\\.\n", forms[2]);
    for f in scan::scan_dump(&dump, &seeds) {
        assert!(!f.to_string().contains(&forms[2]));
    }
}

// ---------------------------------------------------------------------------------------------
// 3A-32: the JSON-line check (no server)
// ---------------------------------------------------------------------------------------------

#[test]
fn t3a32_json_line_check_accepts_log_lines() {
    let text = format!("{GOOD_LINE}\n{GOOD_LINE}\n");
    assert_eq!(scan::check_json_lines(text.as_bytes()), Ok(2));
    assert_eq!(scan::check_json_lines(b""), Ok(0));
}

#[test]
fn t3a32_json_line_check_names_the_bad_line_and_never_prints_it() {
    let missing_msg = GOOD_LINE.replace("\"msg\":\"listening\",", "");
    let bad_ts = GOOD_LINE.replace("10:00:00.123Z", "10:00:00Z");
    let bad_level = GOOD_LINE.replace("\"info\"", "\"INFO\"");
    let bad_id = GOOD_LINE.replace("0193b5c0-0000-7000-8000-000000000000", "not-a-uuid");
    let number_key = GOOD_LINE.replace("\"wb-server\"", "5");
    let cases: Vec<(String, &str)> = vec![
        (
            format!("{GOOD_LINE}\nplanted {SEED} not json\n"),
            "line 2: not JSON",
        ),
        (
            format!("{GOOD_LINE}\n[1,2]\n"),
            "line 2: JSON, but not an object",
        ),
        (format!("{missing_msg}\n"), "line 1: missing key `msg`"),
        (format!("{bad_ts}\n"), "line 1: `ts` is not RFC 3339"),
        (format!("{bad_level}\n"), "line 1: `level`"),
        (format!("{bad_id}\n"), "line 1: `instance_id` is not a UUID"),
        (
            format!("{number_key}\n"),
            "line 1: key `service` is not a string",
        ),
        (format!("{GOOD_LINE}\n\n{GOOD_LINE}\n"), "line 2: not JSON"),
        ("{\"ts\":\n".to_string(), "line 1: not JSON"),
    ];
    for (text, want) in cases {
        let why = scan::check_json_lines(text.as_bytes()).unwrap_err();
        assert!(why.starts_with(want), "wanted `{want}`, got `{why}`");
        assert!(!why.contains(SEED), "the message must not print the line");
    }
    assert!(
        scan::check_json_lines(&[0xff, b'\n'])
            .unwrap_err()
            .contains("not UTF-8")
    );
}

// ---------------------------------------------------------------------------------------------
// Pure helpers of the process side (no server)
// ---------------------------------------------------------------------------------------------

#[test]
fn q02_binary_resolution_and_missing_binary_message() {
    let ws = Path::new("/w");
    assert_eq!(
        server::resolve_bin(|_| None, ws),
        PathBuf::from("/w/target/wb-acceptance/debug/wb-server")
    );
    let set = |k: &str| (k == "WB_SERVER_BIN").then(|| "/x/wb-server".to_string());
    assert_eq!(server::resolve_bin(set, ws), PathBuf::from("/x/wb-server"));

    let why = server::check_bin(Path::new("/nonexistent/wb-server")).unwrap_err();
    assert!(why.contains(server::BUILD_HINT), "{why}");
    assert!(why.contains("/nonexistent/wb-server"));
    assert!(server::check_bin(&std::env::current_exe().unwrap()).is_ok());
}

#[test]
fn q02_commands_get_only_the_variables_they_need() {
    let opts = ServerOpts::from_urls(
        "postgres://o:ownerpw@127.0.0.1:1/d",
        "postgres://a:apppw@127.0.0.1:1/d",
        "k",
    )
    .metrics_token("metrics-token-12345")
    .failpoints("store.audit_fail")
    .env("WB_LOGIN_FAIL_LIMIT", "3");
    let serve = server::serve_env(&opts, 4000, "http://127.0.0.1:4000");
    assert_eq!(serve["WB_DATABASE_URL"], "postgres://a:apppw@127.0.0.1:1/d");
    assert!(
        !serve.contains_key("WB_MIGRATION_DATABASE_URL"),
        "serve refuses it (3A-01)"
    );
    assert_eq!(serve["WB_HTTP_ADDR"], "127.0.0.1:4000");
    assert_eq!(serve["WB_PUBLIC_URL"], "http://127.0.0.1:4000");
    assert_eq!(serve["WB_LOGIN_FAIL_LIMIT"], "3", "a test's variable wins");
    assert_eq!(serve["WB_LOGIN_ADDR_PER_MINUTE"], "1000000");
    assert_eq!(serve["WB_LOG_FORMAT"], "json");
    assert_eq!(serve["WB_METRICS_TOKEN"], "metrics-token-12345");
    assert_eq!(serve["WB_FAILPOINTS"], "store.audit_fail");

    let migrate = server::migrate_env(&opts);
    assert_eq!(
        migrate["WB_MIGRATION_DATABASE_URL"],
        "postgres://o:ownerpw@127.0.0.1:1/d"
    );
    assert!(!migrate.contains_key("WB_DATABASE_URL"));

    let admin = server::admin_env(&opts);
    assert!(
        admin.contains_key("WB_DATABASE_URL") && !admin.contains_key("WB_MIGRATION_DATABASE_URL")
    );
    assert!(!serve.contains_key("WB_METRICS_TOKEN") || opts.metrics_token.is_some());

    let hosted = ServerOpts::from_urls("o", "a", "k").hosted();
    assert_eq!(hosted.public_url.as_deref(), Some("https://wb.test"));
}

#[test]
fn q02_directory_names_are_safe() {
    assert_eq!(server::sanitize("t3a01_x::y z/../q"), "t3a01_x__y_z____q");
    assert_eq!(server::sanitize(""), "unnamed");
}

#[test]
fn q02_pg_bin_comes_from_wb_pg_bin_or_the_cluster_default() {
    let set = |k: &str| (k == "WB_PG_BIN").then(|| "/pg/bin".to_string());
    assert_eq!(scan::pg_bin_dir(set), PathBuf::from("/pg/bin"));
    assert_eq!(
        scan::pg_bin_dir(|_| None),
        PathBuf::from("/opt/homebrew/opt/postgresql@17/bin")
    );
}

// ---------------------------------------------------------------------------------------------
// Client against a one-thread TCP listener
// ---------------------------------------------------------------------------------------------

struct Stand {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<Vec<u8>>>>,
    connections: Arc<AtomicUsize>,
}

/// Answers each connection once with `reply(index)` and keeps it open, so a client that reuses a
/// connection would never get its second answer.
fn stand_in(reply: impl Fn(usize) -> String + Send + 'static) -> Stand {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let connections = Arc::new(AtomicUsize::new(0));
    let (seen2, conns2) = (seen.clone(), connections.clone());
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let index = conns2.fetch_add(1, Ordering::SeqCst);
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            let head_end = loop {
                let n = stream.read(&mut chunk).unwrap();
                buf.extend_from_slice(&chunk[..n]);
                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break p + 4;
                }
                assert!(n > 0, "client closed before a full head");
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).to_ascii_lowercase();
            let want: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .map_or(0, |v| v.trim().parse().unwrap());
            while buf.len() < head_end + want {
                let n = stream.read(&mut chunk).unwrap();
                buf.extend_from_slice(&chunk[..n]);
            }
            seen2.lock().unwrap().push(buf);
            stream.write_all(reply(index).as_bytes()).unwrap();
            held.push(stream);
        }
    });
    Stand {
        addr,
        seen,
        connections,
    }
}

fn ok(extra_headers: &str) -> String {
    format!("HTTP/1.1 200 OK\r\n{extra_headers}Content-Length: 2\r\n\r\nok")
}

fn wire(stand: &Stand, i: usize) -> String {
    String::from_utf8_lossy(&stand.seen.lock().unwrap()[i]).into_owned()
}

fn local_client(stand: &Stand) -> Client {
    Client::new(stand.addr, &format!("http://{}", stand.addr), Seeds::new())
}

#[tokio::test]
async fn q02_client_sets_host_and_origin_like_a_browser_and_keeps_an_explicit_host() {
    let stand = stand_in(|_| ok(""));
    let client = local_client(&stand);
    let a = stand.addr;

    client.get("/a").send().await;
    client.post("/b").send().await;
    client.post("/c").without("origin").send().await;
    client
        .post("/d")
        .header("Origin", "https://evil.test")
        .header("Host", "evil.test")
        .send()
        .await;

    let get = wire(&stand, 0).to_ascii_lowercase();
    assert!(get.starts_with("get /a http/1.1\r\n"), "{get}");
    assert!(get.contains(&format!("host: {a}\r\n")));
    assert!(
        !get.contains("origin:"),
        "a same-origin GET carries no Origin"
    );
    let post = wire(&stand, 1).to_ascii_lowercase();
    assert!(post.contains(&format!("origin: http://{a}\r\n")), "{post}");
    assert!(!wire(&stand, 2).to_ascii_lowercase().contains("origin:"));
    let evil = wire(&stand, 3).to_ascii_lowercase();
    assert!(
        evil.contains("host: evil.test\r\n") && !evil.contains(&format!("host: {a}")),
        "{evil}"
    );
    assert_eq!(evil.matches("host:").count(), 1, "one Host header only");
    assert!(
        evil.contains("origin: https://evil.test\r\n")
            && !evil.contains(&format!("origin: http://{a}"))
    );
}

#[tokio::test]
async fn q02_client_hosted_form_sends_wb_test_over_plain_http() {
    let stand = stand_in(|_| ok(""));
    let client = Client::new(stand.addr, "https://wb.test", Seeds::new());
    client.post("/x").send().await;
    let post = wire(&stand, 0).to_ascii_lowercase();
    assert!(
        post.contains("host: wb.test\r\n") && post.contains("origin: https://wb.test\r\n"),
        "{post}"
    );
}

#[tokio::test]
async fn q02_client_keeps_replays_and_forgets_the_session_cookie() {
    let cookie = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ"; // 43 characters
    let set = format!(
        "Set-Cookie: wb_session={cookie}; HttpOnly; Secure; SameSite=Lax; Path=/\r\nSet-Cookie: other=1\r\n"
    );
    let clear = "Set-Cookie: wb_session=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0\r\n"
        .to_string();
    let stand = stand_in(move |i| match i {
        0 => ok(&set),
        2 => ok(&clear),
        _ => ok(""),
    });
    let seeds = Seeds::new();
    let client = Client::new(stand.addr, &format!("http://{}", stand.addr), seeds.clone());

    let login = client.post("/login").send().await;
    assert_eq!(
        login.set_cookies().len(),
        2,
        "raw Set-Cookie lines, none merged"
    );
    assert!(login.set_cookies()[0].starts_with("wb_session=abcdef"));
    assert_eq!(client.session().as_deref(), Some(cookie));
    assert_eq!(
        scan::scan_bytes("w", cookie.as_bytes(), &seeds).len(),
        1,
        "the cookie is a seed"
    );

    client.get("/me").send().await; // sends the cookie back
    client.get("/logout").send().await; // sends it once more; the answer clears it
    assert_eq!(client.session(), None);
    client.get("/me").send().await;
    client
        .get("/me")
        .header("Cookie", "wb_session=forged")
        .send()
        .await;

    assert!(
        wire(&stand, 0)
            .to_ascii_lowercase()
            .find("cookie:")
            .is_none()
    );
    assert!(wire(&stand, 1).contains(&format!("cookie: wb_session={cookie}\r\n")));
    assert!(wire(&stand, 2).contains(&format!("cookie: wb_session={cookie}\r\n")));
    assert!(
        !wire(&stand, 3).to_ascii_lowercase().contains("cookie:"),
        "cleared"
    );
    assert!(wire(&stand, 4).contains("cookie: wb_session=forged\r\n"));
    assert!(
        !wire(&stand, 4).contains(cookie),
        "an explicit Cookie replaces the kept one"
    );
}

#[tokio::test]
async fn q02_client_sends_any_method_and_raw_body_bytes() {
    let stand = stand_in(|_| ok(""));
    let client = local_client(&stand);
    let raw = [0u8, 1, 2, 255, b'\r', b'\n'];
    client
        .request("BREW", "/pot?x=1")
        .header("X-Teapot", "yes")
        .body(&raw)
        .send()
        .await;
    client
        .post("/j")
        .json(&serde_json::json!({"a": 1}))
        .send()
        .await;

    let seen = stand.seen.lock().unwrap().clone();
    let head = String::from_utf8_lossy(&seen[0]).to_ascii_lowercase();
    assert!(head.starts_with("brew /pot?x=1 http/1.1\r\n"), "{head}");
    assert!(head.contains("x-teapot: yes\r\n") && head.contains("content-length: 6\r\n"));
    assert!(
        !head.contains("content-type:"),
        "a raw body carries no content type"
    );
    assert!(seen[0].ends_with(&raw), "the body arrives byte for byte");
    let json = String::from_utf8_lossy(&seen[1]).to_ascii_lowercase();
    assert!(json.contains("content-type: application/json\r\n") && json.ends_with("{\"a\":1}"));
}

#[tokio::test]
async fn q02_client_follows_no_redirect_and_opens_a_connection_per_request() {
    let stand = stand_in(|i| {
        if i == 0 {
            "HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\n\r\n".to_string()
        } else {
            ok("")
        }
    });
    let client = local_client(&stand);
    let first = client.get("/start").send().await;
    assert_eq!(first.status.as_u16(), 302);
    assert_eq!(first.header("location"), Some("/elsewhere"));
    assert_eq!(
        stand.seen.lock().unwrap().len(),
        1,
        "the redirect was not followed"
    );

    let second = client.get("/again").send().await;
    assert_eq!(second.status.as_u16(), 200);
    assert_eq!(second.text(), "ok");
    assert_eq!(
        stand.connections.load(Ordering::SeqCst),
        2,
        "no pooled connection is reused"
    );
}

#[tokio::test]
async fn q02_client_reports_a_refused_connection_without_hanging() {
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let client = Client::new(addr, &format!("http://{addr}"), Seeds::new());
    assert!(client.get("/healthz").try_send().await.is_err());
}

// ---------------------------------------------------------------------------------------------
// Process helpers against a stand-in binary
// ---------------------------------------------------------------------------------------------

/// Behaves like `wb-server` for the commands the harness runs, and nothing else. It writes one
/// line per run to `STANDIN_MARKS` (never a database URL), prints JSON log lines, and answers
/// every HTTP request with its own pid.
const STANDIN_SRC: &str = r##"
use std::io::{Read, Write};
use std::net::TcpListener;

fn env(k: &str) -> Option<String> { std::env::var(k).ok() }
fn mark(line: &str) {
    if let Some(p) = env("STANDIN_MARKS") {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap();
        writeln!(f, "{line}").unwrap();
    }
}
fn json(msg: &str) {
    println!("{{\"ts\":\"2026-12-15T10:00:00.000Z\",\"level\":\"info\",\"service\":\"wb-server\",\"version\":\"0.0.0\",\"instance_id\":\"00000000-0000-4000-8000-000000000000\",\"kind\":\"startup\",\"msg\":\"{msg}\",\"target\":\"standin\"}}");
}
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flags = format!(
        "has_migration_url={} has_database_url={} has_test_var={}",
        env("WB_MIGRATION_DATABASE_URL").is_some(),
        env("WB_DATABASE_URL").is_some(),
        env("WB_TEST_OWNER_DATABASE_URL").is_some(),
    );
    match args.first().map(String::as_str) {
        Some("migrate") => mark(&format!("migrate {flags}")),
        Some("admin") => {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).unwrap();
            mark(&format!("admin {flags} args={} stdin={}", args.join(" "), line.trim_end()));
            println!("created");
        }
        Some("serve") => serve(&flags),
        _ => std::process::exit(2),
    }
}
fn serve(flags: &str) {
    mark(&format!(
        "serve {flags} public_url={} fail_limit={} addr_limit={} failpoints={}",
        env("WB_PUBLIC_URL").unwrap_or_default(),
        env("WB_LOGIN_FAIL_LIMIT").unwrap_or_default(),
        env("WB_LOGIN_ADDR_PER_MINUTE").unwrap_or_default(),
        env("WB_FAILPOINTS").unwrap_or_default(),
    ));
    if env("WB_STANDIN_EXIT").is_some() {
        if env("WB_STANDIN_BAD_LINE").is_some() { println!("refusal in plain text"); }
        eprintln!("standin: refusing to start");
        if env("WB_STANDIN_LEAK").is_some() { eprintln!("token {}", env("WB_METRICS_TOKEN").unwrap()); }
        std::process::exit(1);
    }
    let listener = TcpListener::bind(env("WB_HTTP_ADDR").unwrap()).unwrap();
    json("listening");
    if env("WB_STANDIN_BAD_LINE").is_some() { println!("not json at all"); }
    if env("WB_STANDIN_LEAK").is_some() { json(&format!("token {}", env("WB_METRICS_TOKEN").unwrap())); }
    for stream in listener.incoming() {
        let mut stream = stream.unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf);
        let body = std::process::id().to_string();
        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
    }
}
"##;

fn standin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let dir = scratch(&format!("standin-{}", std::process::id()));
        let src = dir.join("standin.rs");
        std::fs::write(&src, STANDIN_SRC).unwrap();
        let bin = dir.join("standin");
        let out = std::process::Command::new("rustc")
            .args(["--edition", "2024", "-o"])
            .arg(&bin)
            .arg(&src)
            .output()
            .expect("rustc must be on PATH to build the stand-in");
        assert!(
            out.status.success(),
            "stand-in did not compile: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        bin
    })
}

/// Options for a stand-in run; `marks` receives one line per command run.
fn standin_opts(db: &TestDb, marks: &Path) -> ServerOpts {
    let mut opts = ServerOpts::for_db(db).env("STANDIN_MARKS", marks.to_str().unwrap());
    opts.bin = Some(standin().to_path_buf());
    opts
}

fn marks_of(marks: &Path, command: &str) -> Vec<String> {
    std::fs::read_to_string(marks)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.split(' ').next() == Some(command))
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn q02_start_migrates_once_per_database_and_gives_serve_its_own_environment() {
    let db = TestDb::create().await;
    let marks = scratch("q02_start").join("marks.txt");

    let mut first = Server::start(standin_opts(&db, &marks)).await;
    let port = first.port();
    let health = first.client().get("/healthz").send().await;
    assert_eq!(health.status.as_u16(), 200);
    assert_eq!(first.public_url(), format!("http://127.0.0.1:{port}"));
    assert!(
        first.stop().await.code().is_none(),
        "the stand-in dies of SIGTERM: stop reports it"
    );
    let mut second = Server::start(standin_opts(&db, &marks)).await;

    let migrates = marks_of(&marks, "migrate");
    assert_eq!(
        migrates.len(),
        1,
        "migrate ran once for two starts: {migrates:?}"
    );
    assert!(
        migrates[0].contains("has_migration_url=true")
            && migrates[0].contains("has_database_url=false")
    );
    let serves = marks_of(&marks, "serve");
    assert_eq!(serves.len(), 2);
    let serve = &serves[0];
    assert!(
        serve.contains("has_migration_url=false"),
        "serve refuses the owner URL: {serve}"
    );
    assert!(serve.contains("has_database_url=true"));
    assert!(serve.contains(&format!("public_url=http://127.0.0.1:{port}")));
    assert!(serve.contains("fail_limit=1000000 addr_limit=1000000"));

    let log_dir = first.log_dir().to_path_buf();
    assert!(
        log_dir
            .ends_with("q02_start_migrates_once_per_database_and_gives_serve_its_own_environment")
    );
    assert!(
        std::fs::read_dir(&log_dir).unwrap().count() >= 5,
        "migrate, 2 x stdout and stderr"
    );
    second.stop().await;
    first.finish().await;
    second.finish().await;
}

#[tokio::test]
async fn q02_restart_keeps_the_port_and_starts_a_new_process() {
    let db = TestDb::create().await;
    let marks = scratch("q02_restart").join("marks.txt");
    let mut server = Server::start(standin_opts(&db, &marks)).await;
    let before = server.client().get("/healthz").send().await.text();
    let port = server.port();

    server.restart().await;

    let after = server.client().get("/healthz").send().await.text();
    assert_eq!(server.port(), port);
    assert_ne!(before, after, "a new process answers (its pid differs)");
    assert_eq!(marks_of(&marks, "serve").len(), 2);
    server.finish().await;
}

#[tokio::test]
async fn q02_hosted_start_answers_the_loopback_probe_and_sends_the_hosted_host() {
    let db = TestDb::create().await;
    let marks = scratch("q02_hosted").join("marks.txt");
    let server = Server::start(standin_opts(&db, &marks).hosted()).await;
    assert_eq!(server.public_url(), "https://wb.test");
    assert!(marks_of(&marks, "serve")[0].contains("public_url=https://wb.test"));
    server.finish().await;
}

#[tokio::test]
async fn q02_a_server_that_exits_at_start_is_tried_twice_then_fails_with_the_log_path() {
    let db = TestDb::create().await;
    let marks = scratch("q02_exit").join("marks.txt");
    let opts = standin_opts(&db, &marks).env("WB_STANDIN_EXIT", "1");
    let text = panic_text(
        tokio::spawn(async move {
            Server::start(opts).await;
        })
        .await
        .unwrap_err(),
    );
    assert!(
        text.contains("did not start") && text.contains("exited with"),
        "{text}"
    );
    assert!(
        text.contains("logs in") && text.contains("target/wb-acceptance/logs/"),
        "{text}"
    );
    assert_eq!(marks_of(&marks, "serve").len(), 2, "one retry");
}

#[tokio::test]
async fn q02_one_attempt_starts_a_failing_server_once() {
    let db = TestDb::create().await;
    let marks = scratch("q02_one_attempt").join("marks.txt");
    let opts = standin_opts(&db, &marks)
        .env("WB_STANDIN_EXIT", "1")
        .one_attempt();
    let failed = tokio::spawn(async move {
        Server::start(opts).await;
    })
    .await;
    assert!(failed.is_err());
    assert_eq!(marks_of(&marks, "serve").len(), 1, "no retry");
}

#[test]
fn q02_unset_removes_a_variable_from_serve_and_admin_create() {
    let opts = ServerOpts::from_urls("postgres://o", "postgres://a", "unset")
        .env("WB_DATABASE_URL_FILE", "/x")
        .unset("WB_DATABASE_URL");
    let serve = server::serve_env_for(&opts, 1, 2, Path::new("/k"), "http://127.0.0.1:1");
    for env in [server::admin_env(&opts), serve] {
        assert!(!env.contains_key("WB_DATABASE_URL"));
        assert_eq!(env["WB_DATABASE_URL_FILE"], "/x");
    }
}

/// The echo behind the relay: one byte back for every byte, and `done` when the client's
/// direction ends.
async fn echo_server() -> (u16, tokio::sync::mpsc::UnboundedReceiver<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (done, ended) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let done = done.clone();
            tokio::spawn(async move {
                let (mut from, mut to) = stream.into_split();
                let _ = tokio::io::copy(&mut from, &mut to).await;
                let _ = done.send(());
            });
        }
    });
    (port, ended)
}

/// Writes one byte and reads it back; `None` when the connection is closed.
async fn echoed(stream: &mut tokio::net::TcpStream) -> Option<u8> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    stream.write_all(b"x").await.ok()?;
    let mut byte = [0u8];
    stream.read_exact(&mut byte).await.ok()?;
    Some(byte[0])
}

#[tokio::test]
async fn q02_relay_forwards_stalls_half_closes_cuts_and_counts() {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    const LIMIT: Duration = Duration::from_secs(10);
    let (port, mut ended) = echo_server().await;
    let relay = Relay::start(port).await;
    let dial = || async {
        TcpStream::connect(("127.0.0.1", relay.port()))
            .await
            .unwrap()
    };

    let mut first = dial().await;
    assert_eq!(echoed(&mut first).await, Some(b'x'));

    relay.silence();
    first.write_all(b"y").await.unwrap();
    let mut byte = [0u8];
    let early = tokio::time::timeout(Duration::from_millis(300), first.read(&mut byte)).await;
    assert!(early.is_err(), "a silent relay delivered: {early:?}");
    relay.restore();
    tokio::time::timeout(LIMIT, first.read_exact(&mut byte))
        .await
        .expect("delivered after restore")
        .unwrap();
    assert_eq!(&byte, b"y");

    // The server sees the end of its stream; the client stays connected.
    relay.half_close(Direction::ToServer);
    tokio::time::timeout(LIMIT, ended.recv())
        .await
        .expect("the server sees the end");
    relay.restore();
    let mut second = dial().await;
    assert_eq!(echoed(&mut second).await, Some(b'x'), "after restore");
    relay.half_close(Direction::ToClient);
    let read = tokio::time::timeout(LIMIT, second.read(&mut byte)).await;
    assert_eq!(read.expect("the client sees the end").unwrap(), 0);
    assert!(ended.try_recv().is_err(), "the other direction is open");

    relay.restore();
    let mut third = dial().await;
    assert_eq!(echoed(&mut third).await, Some(b'x'));
    relay.cut();
    let read = tokio::time::timeout(LIMIT, third.read(&mut byte)).await;
    assert!(!matches!(read.expect("cut closes"), Ok(1..)));
    let mut refused = dial().await;
    assert_eq!(echoed(&mut refused).await, None, "during a cut");
    relay.restore();
    let mut last = dial().await;
    assert_eq!(echoed(&mut last).await, Some(b'x'));

    let times = relay.connections();
    assert_eq!(times.len(), 5, "those during a cut count");
    assert!(times.is_sorted());
}

#[tokio::test]
async fn t3c06_finish_fails_and_names_the_log_line_of_a_leaked_token() {
    let db = TestDb::create().await;
    let marks = scratch("t3c06_leak").join("marks.txt");
    let token = "metrics-token-9f2b7d41";
    let opts = standin_opts(&db, &marks)
        .metrics_token(token)
        .env("WB_STANDIN_LEAK", "1");
    let server = Server::start(opts).await;
    let text = panic_text(tokio::spawn(server.finish()).await.unwrap_err());
    assert!(
        text.contains("3C-06: log seed `metrics token` found at server-"),
        "{text}"
    );
    assert!(text.contains(".stdout.log:2"), "{text}");
    assert!(!text.contains(token), "the report must not print the seed");
}

#[tokio::test]
async fn t3a32_finish_fails_on_a_stdout_line_that_is_not_json() {
    let db = TestDb::create().await;
    let marks = scratch("t3a32_bad").join("marks.txt");
    let server = Server::start(standin_opts(&db, &marks).env("WB_STANDIN_BAD_LINE", "1")).await;
    let text = panic_text(tokio::spawn(server.finish()).await.unwrap_err());
    assert!(
        text.contains("3A-32: server-") && text.contains("line 2: not JSON"),
        "{text}"
    );
}

#[tokio::test]
async fn t3c06_finish_passes_on_a_clean_run_and_scans_the_database_and_artifacts() {
    let db = TestDb::create().await;
    let marks = scratch("t3c06_clean_run").join("marks.txt");
    let server = Server::start(standin_opts(&db, &marks)).await;
    server.seed("test password", "a-test-password-2468");
    server.finish().await;
}

#[tokio::test]
async fn t3c06_finish_fails_on_a_seed_in_the_database() {
    let db = TestDb::create().await;
    let marks = scratch("t3c06_db_leak").join("marks.txt");
    let server = Server::start(standin_opts(&db, &marks)).await;
    let password = "a-test-password-1357";
    server.seed("test password", password);
    let owner = db.owner().await;
    owner
        .batch_execute("CREATE TABLE leaked (note text)")
        .await
        .unwrap();
    owner
        .execute(
            "INSERT INTO leaked VALUES ($1)",
            &[&format!("pw={password}")],
        )
        .await
        .unwrap();
    let text = panic_text(tokio::spawn(server.finish()).await.unwrap_err());
    assert!(
        text.contains("3C-06: database seed `test password` found at table public.leaked"),
        "{text}"
    );
    assert!(!text.contains(password));
}

#[tokio::test]
async fn t3c06_finish_fails_on_a_seed_in_the_artifact_directory() {
    let db = TestDb::create().await;
    let marks = scratch("t3c06_artifact_leak").join("marks.txt");
    let server = Server::start(standin_opts(&db, &marks)).await;
    server.seed("test password", "a-test-password-9753");
    let artifacts = server::workspace_root().join(
        "target/wb-acceptance/artifacts/t3c06_finish_fails_on_a_seed_in_the_artifact_directory",
    );
    std::fs::write(
        artifacts.join("evidence.txt"),
        "x\nthe password is a-test-password-9753\n",
    )
    .unwrap();
    let text = panic_text(tokio::spawn(server.finish()).await.unwrap_err());
    assert!(
        text.contains("3C-06: artifact seed `test password` found at evidence.txt:2"),
        "{text}"
    );
}

#[tokio::test]
async fn t3c06_dump_scan_reads_the_real_database_through_pg_dump() {
    let db = TestDb::create().await;
    let owner = db.owner().await;
    owner
        .batch_execute("CREATE TABLE planted (id int, note text)")
        .await
        .unwrap();
    owner
        .execute(
            "INSERT INTO planted VALUES (1, $1)",
            &[&format!("x {SEED} y")],
        )
        .await
        .unwrap();
    let dump = scan::pg_dump_data(&db.owner_url).await.unwrap();
    let found = scan::scan_dump(&dump, &seeds());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].place, "table public.planted");
    assert!(
        scan::scan_dump(&dump, &{
            let other = Seeds::new();
            other.add("absent", "Not-In-The-Database-1");
            other
        })
        .is_empty()
    );
}

#[tokio::test]
async fn q02_a_server_dropped_without_finish_panics() {
    let db = TestDb::create().await;
    let marks = scratch("q02_drop").join("marks.txt");
    let opts = standin_opts(&db, &marks);
    let text = panic_text(
        tokio::spawn(async move {
            let _server = Server::start(opts).await;
        })
        .await
        .unwrap_err(),
    );
    assert!(text.contains("dropped without `finish().await`"), "{text}");
}

#[tokio::test]
async fn q02_admin_create_puts_the_password_on_stdin_only_and_registers_it_as_a_seed() {
    let db = TestDb::create().await;
    let marks = scratch("q02_admin").join("marks.txt");
    let password = "correct horse battery staple";
    let opts = standin_opts(&db, &marks);

    let out = admin_create_with(&opts, "admin@example.test", &format!("{password}\n")).await;

    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "created");
    let line = marks_of(&marks, "admin").remove(0);
    let (head, stdin) = line.split_once(" stdin=").unwrap();
    assert_eq!(
        stdin, password,
        "one line on stdin, without the doubled newline"
    );
    assert!(
        !head.contains("correct"),
        "the password is never an argument: {head}"
    );
    assert!(
        head.contains("args=admin create --email admin@example.test --display-name Test Admin")
    );
    assert!(head.contains("has_database_url=true") && head.contains("has_migration_url=false"));

    let seeds = scan::seeds_for(&db.name);
    assert_eq!(
        scan::scan_bytes("f", password.as_bytes(), &seeds).len(),
        1,
        "registered under the database name"
    );
    assert_eq!(scan::scan_bytes("f", b"app_pw", &seeds).len(), 0);
}

#[tokio::test]
async fn q02_serve_once_returns_the_output_of_a_refused_start() {
    let db = TestDb::create().await;
    let marks = scratch("q02_once").join("marks.txt");
    let out = server::serve_once(&standin_opts(&db, &marks).env("WB_STANDIN_EXIT", "1")).await;
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("refusing to start"));
}

#[tokio::test]
async fn t3c06_finish_commands_scans_the_output_of_a_refused_start() {
    let db = TestDb::create().await;
    let marks = scratch("t3c06_once_leak").join("marks.txt");
    let token = "metrics-token-5c8e0a17";
    let opts = standin_opts(&db, &marks)
        .metrics_token(token)
        .env("WB_STANDIN_EXIT", "1")
        .env("WB_STANDIN_LEAK", "1");
    let out = server::serve_once(&opts).await;
    assert_eq!(out.status.code(), Some(1));
    let text = panic_text(
        tokio::spawn(async move { finish_commands(&opts).await })
            .await
            .unwrap_err(),
    );
    assert!(
        text.contains("3C-06: log seed `metrics token` found at once-"),
        "{text}"
    );
    assert!(text.contains(".stderr.log:2"), "{text}");
    assert!(!text.contains(token));
}

#[tokio::test]
async fn t3a32_finish_commands_checks_the_stdout_of_a_refused_start_as_json() {
    let db = TestDb::create().await;
    let marks = scratch("t3a32_once_bad").join("marks.txt");
    let opts = standin_opts(&db, &marks)
        .env("WB_STANDIN_EXIT", "1")
        .env("WB_STANDIN_BAD_LINE", "1");
    server::serve_once(&opts).await;
    let text = panic_text(
        tokio::spawn(async move { finish_commands(&opts).await })
            .await
            .unwrap_err(),
    );
    assert!(
        text.contains("3A-32: once-") && text.contains("line 1: not JSON"),
        "{text}"
    );
}

#[tokio::test]
async fn t3c06_finish_commands_passes_after_a_clean_admin_create() {
    let db = TestDb::create().await;
    let marks = scratch("t3c06_admin_clean").join("marks.txt");
    let opts = standin_opts(&db, &marks);
    admin_create_with(&opts, "admin@example.test", "a-test-password-8642").await;
    finish_commands(&opts).await;
}

#[tokio::test]
async fn t3c06_finish_commands_fails_when_a_password_reaches_the_admin_output() {
    let db = TestDb::create().await;
    let marks = scratch("t3c06_admin_leak").join("marks.txt");
    let opts = standin_opts(&db, &marks);
    let password = "a-test-password-7531";
    admin_create_with(&opts, "admin@example.test", password).await;
    // The stand-in prints "created" only; plant the password the way a leaking command would.
    let dir = server::workspace_root()
        .join("target/wb-acceptance/logs/t3c06_finish_commands_fails_when_a_password_reaches_the_admin_output");
    std::fs::write(
        dir.join("admin-99.stdout.log"),
        format!("created {password}\n"),
    )
    .unwrap();
    let text = panic_text(
        tokio::spawn(async move { finish_commands(&opts).await })
            .await
            .unwrap_err(),
    );
    assert!(
        text.contains("3C-06: log seed `admin password` found at admin-99.stdout.log:1"),
        "{text}"
    );
    assert!(!text.contains(password));
}

#[tokio::test]
async fn q02_a_hung_command_is_killed_at_its_deadline() {
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    let why = server::wait_or_kill("hung", &mut child, std::time::Duration::from_secs(1))
        .await
        .unwrap_err();
    assert_eq!(why, "hung did not end within 1 s (killed)");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert!(
        child.try_wait().unwrap().is_some(),
        "the child is gone and reaped"
    );
}

#[test]
fn t3c06_scan_dump_finds_the_copy_escape_of_a_raw_seed() {
    let seeds = Seeds::new();
    seeds.add("password", "pa\\ss\tword-1234");
    let dump = "COPY public.t (a) FROM stdin;\npa\\\\ss\\tword-1234\n\\.\n";
    assert_eq!(scan::scan_dump(dump, &seeds).len(), 1);
}

#[tokio::test]
async fn t3c06_dump_scan_finds_a_raw_seed_with_a_backslash_and_a_tab_in_a_text_column() {
    let db = TestDb::create().await;
    let owner = db.owner().await;
    let raw = "pa\\ss\tword-1234";
    owner
        .batch_execute("CREATE TABLE planted (note text)")
        .await
        .unwrap();
    owner
        .execute("INSERT INTO planted VALUES ($1)", &[&raw])
        .await
        .unwrap();
    let seeds = Seeds::new();
    seeds.add("password", raw);
    let dump = scan::pg_dump_data(&db.owner_url).await.unwrap();
    let found = scan::scan_dump(&dump, &seeds);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].place, "table public.planted");
}

// ---------------------------------------------------------------------------------------------
// WB-012 T11: the harness of the attack tests (`support/hello.rs`). Mechanism only: no daemon, no
// proxy, no cgroup. Each helper is proved on its own, so that an attack test that fails says
// something about the product and not about its own tools.
// ---------------------------------------------------------------------------------------------

use std::time::Duration;

const SOON: Duration = Duration::from_secs(5);

/// What `rustls::server::Acceptor`, a parser that shares no code with the builder or with the
/// proxy, makes of `bytes`: `Ok(None)` is "not complete yet", `Ok(Some(name))` a complete hello.
fn acceptor_reads(bytes: &[u8]) -> Result<Option<Option<String>>, String> {
    let mut acceptor = rustls::server::Acceptor::default();
    let mut rest = bytes;
    loop {
        match acceptor.accept() {
            Ok(Some(accepted)) => {
                return Ok(Some(
                    accepted.client_hello().server_name().map(str::to_owned),
                ));
            }
            Ok(None) if rest.is_empty() => return Ok(None),
            Ok(None) => {}
            Err((e, _)) => return Err(e.to_string()),
        }
        acceptor.read_tls(&mut rest).map_err(|e| e.to_string())?;
    }
}

fn named(name: &str) -> Result<Option<Option<String>>, String> {
    Ok(Some(Some(name.to_owned())))
}

#[test]
fn t11_hello_rustls_finds_the_name_that_the_builder_was_given() {
    for name in ["a.example", "host-1.test", "x"] {
        assert_eq!(acceptor_reads(&hello::hello(name)), named(name), "{name}");
        assert_eq!(
            acceptor_reads(&hello::rustls_hello(name)),
            named(name),
            "{name}"
        );
    }
    // The name is a parameter: two names give two different hellos with two different answers.
    assert_ne!(hello::hello("a.example"), hello::hello("b.example"));
}

#[test]
fn t11_hello_in_pieces_is_one_hello_in_many_records() {
    let whole = hello::hello("pieces.example");
    for size in [1, 2, 7, 64, 100] {
        let bytes = hello::split("pieces.example", size);
        assert_eq!(
            acceptor_reads(&bytes),
            named("pieces.example"),
            "size {size}"
        );
        // The records are real ones, and there are several.
        let message = whole.len() - 5;
        assert_eq!(
            bytes.len(),
            message + 5 * message.div_ceil(size),
            "size {size}"
        );
        assert_eq!(bytes[0], 0x16);
    }
}

#[test]
fn t11_hello_without_a_name_has_no_name() {
    assert_eq!(acceptor_reads(&hello::no_name()), Ok(Some(None)));
}

#[test]
fn t11_hello_of_a_size_has_exactly_that_many_bytes_and_still_a_name() {
    for total in [200, 4096, 16_383, 16_384, 16_385, 16_389] {
        let bytes = hello::sized("big.example", total);
        assert_eq!(bytes.len(), total);
        assert_eq!(acceptor_reads(&bytes), named("big.example"), "{total}");
    }
}

#[test]
fn t11_hello_that_promises_more_than_it_sends_is_not_complete() {
    // A beginning: 16,385 bytes of a message that is 20,000 bytes long.
    let bytes = hello::promising("long.example", 20_000, 16_385);
    assert_eq!(bytes.len(), 16_385);
    assert_eq!(acceptor_reads(&bytes), Ok(None));
    // The promise is in the header of the message: type 1, then 20,000 - 4 in three bytes.
    assert_eq!(bytes[5], 1);
    assert_eq!(&bytes[6..9], &[0, 0x4e, 0x1c]);
    // All of it is a hello, and a valid one.
    let all = hello::promising("long.example", 20_000, 20_000 + 10);
    assert_eq!(acceptor_reads(&all), named("long.example"));
}

#[test]
fn t11_hello_that_stops_is_a_prefix_of_a_valid_hello_and_never_complete() {
    let whole = hello::hello("stop.example");
    for sent in [0, 1, 5, 9, whole.len() / 2, whole.len() - 1] {
        let bytes = hello::stops("stop.example", sent);
        assert_eq!(bytes, whole[..sent], "{sent}");
        assert_eq!(acceptor_reads(&bytes), Ok(None), "{sent}");
    }
}

#[test]
fn t11_hello_bytes_that_are_no_hello_and_no_http_are_neither() {
    for (case, bytes) in [("ssh", hello::SSH_BANNER), ("raw", hello::RAW)] {
        assert_ne!(bytes[0], 0x16, "{case}: a record of a handshake");
        assert!(
            !bytes.starts_with(b"GET ") && !bytes.starts_with(b"CONNECT "),
            "{case}"
        );
        assert!(acceptor_reads(bytes).is_err(), "{case}");
    }
    // The text is the beginning of a request line that never ends: no hello, and no verdict yet
    // for a parser of HTTP either.
    let text = hello::TEXT_WITHOUT_EOL;
    assert!(text.starts_with(b"GET /") && text.ends_with(b"HTTP/1.1"));
    assert!(!text.contains(&b'\n') && !text.contains(&b'\r'));
    assert!(acceptor_reads(text).is_err());
    assert!(!hello::RAW.contains(&0x16));
    // The control of the control: HTTP has a request line and an end of head.
    let http = hello::http_get("a.example");
    assert!(http.starts_with(b"GET / HTTP/1.1\r\n") && http.ends_with(b"\r\n\r\n"));
    assert!(acceptor_reads(&http).is_err());
}

/// The reading side of the `bytes` item of the fake agent, written again here from its rules in
/// the documentation of the agent: a list of numbers 0 to 255 and `{"repeat": [byte, count]}`.
fn unframe(frame: &serde_json::Value) -> Vec<u8> {
    let mut out = Vec::new();
    for item in frame.as_array().expect("a list") {
        if let Some(n) = item.as_u64() {
            out.push(u8::try_from(n).expect("a byte"));
        } else {
            let pair = item["repeat"].as_array().expect("a repeat");
            assert_eq!(item.as_object().expect("an object").len(), 1);
            let byte = u8::try_from(pair[0].as_u64().expect("a byte")).expect("a byte");
            out.extend(std::iter::repeat_n(
                byte,
                usize::try_from(pair[1].as_u64().unwrap()).unwrap(),
            ));
        }
    }
    out
}

#[test]
fn t11_frame_gives_the_bytes_back_and_keeps_16_kib_small() {
    let cases = [
        hello::hello("a.example"),
        hello::sized("big.example", 16_385),
        hello::SSH_BANNER.to_vec(),
        hello::RAW.to_vec(),
        vec![0xaa; 5000],
        vec![],
        vec![1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 3],
    ];
    for bytes in cases {
        let frame = hello::frame(&bytes);
        assert_eq!(unframe(&frame), bytes);
    }
    let big = hello::frame(&hello::sized("big.example", 16_385));
    assert!(
        big.to_string().len() < 2_000,
        "{} bytes of JSON",
        big.to_string().len()
    );
}

#[test]
fn t11_dns_a_query_holds_the_name_in_labels() {
    let query = hello::dns_query("q1.unique.example");
    assert_eq!(
        &query[12..],
        b"\x02q1\x06unique\x07example\x00\x00\x01\x00\x01"
    );
    assert_eq!(query[4..6], [0, 1], "one question");
    assert_eq!(hello::dns_name("a.b"), b"\x01a\x01b\x00");
}

#[test]
fn t11_counting_listener_counts_connections_bytes_and_the_end_of_the_stream() {
    let origin = Counting::bind("127.0.0.1");
    assert_eq!((origin.accepted(), origin.bytes()), (0, 0));
    assert!(
        !origin.wait(Duration::from_millis(50), |all| !all.is_empty()),
        "nothing came"
    );

    // One that sends nothing and goes: accepted, 0 bytes, the end.
    drop(TcpStream::connect(origin.address()).unwrap());
    assert!(origin.wait_ended(1, SOON));
    assert_eq!((origin.accepted(), origin.bytes()), (1, 0));
    assert!(origin.connections()[0].eof);
    let lasted = origin.connections()[0]
        .lasted()
        .expect("accepted and ended");
    assert!(lasted < SOON, "{lasted:?}");

    // One that sends 5 bytes and then 3 in the other write, and goes.
    let mut second = TcpStream::connect(origin.address()).unwrap();
    second.write_all(b"hello").unwrap();
    second.write_all(b"abc").unwrap();
    drop(second);
    assert!(origin.wait_ended(2, SOON));
    assert_eq!((origin.accepted(), origin.bytes()), (2, 8));
    assert_eq!(origin.received(), b"helloabc");
    let seen = origin.connections();
    assert_eq!(
        (seen[1].bytes.as_slice(), seen[1].eof, seen[1].closed),
        (&b"helloabc"[..], true, false)
    );

    // One that stays open: it does not end, and the wait says so.
    let mut third = TcpStream::connect(origin.address()).unwrap();
    third.write_all(b"x").unwrap();
    assert!(origin.wait(SOON, |all| all.len() == 3 && all[2].bytes == b"x"));
    assert!(!origin.wait_ended(3, Duration::from_millis(100)));
    assert!(!origin.connections()[2].ended());
    assert_eq!(origin.connections()[2].lasted(), None, "it did not end");
    drop(third);
    assert!(origin.wait_ended(3, SOON));
    assert_eq!(origin.bytes(), 9);
}

#[test]
fn t11_counting_listener_closes_a_conversation_that_it_was_told_to_close() {
    let origin = Counting::close_after("127.0.0.1", 4);
    let mut client = TcpStream::connect(origin.address()).unwrap();
    client.set_read_timeout(Some(SOON)).unwrap();
    client.write_all(b"abcd").unwrap();
    // The client reads the end of the stream: that is what lets the agent finish a control.
    let mut rest = Vec::new();
    client.read_to_end(&mut rest).unwrap();
    assert!(rest.is_empty());
    assert!(origin.wait(SOON, |all| all.len() == 1 && all[0].closed));
    let (accepted, closed) = (
        origin.connections()[0].accepted_at,
        origin.connections()[0].closed_at,
    );
    assert!(
        accepted.is_some() && closed >= accepted,
        "{accepted:?} {closed:?}"
    );
    let seen = origin.connections();
    assert_eq!(
        (seen[0].bytes.as_slice(), seen[0].closed, seen[0].eof),
        (&b"abcd"[..], true, false)
    );
    // Only the write side was closed: a byte beyond the expected length is still counted, so that
    // "exactly the bytes sent" can fail. The client sends two more and goes.
    client.write_all(b"XY").unwrap();
    drop(client);
    assert!(origin.wait_ended(1, SOON));
    let seen = origin.connections();
    assert_eq!(
        (seen[0].bytes.as_slice(), seen[0].closed, seen[0].eof),
        (&b"abcdXY"[..], true, true),
        "bytes after the expected length"
    );
    // Fewer bytes than that: it stays open.
    let mut small = TcpStream::connect(origin.address()).unwrap();
    small.write_all(b"ab").unwrap();
    assert!(origin.wait(SOON, |all| all.len() == 2 && all[1].bytes == b"ab"));
    assert!(!origin.connections()[1].closed);
    assert_eq!(origin.connections()[1].closed_at, None);
}

#[test]
fn t11_counting_listener_gives_its_port_back_when_it_is_dropped() {
    // A port that the system gives away may be taken by another program at once: a new listener
    // for each try, and one clean refusal is the proof.
    let refused = (0..5).any(|_| {
        let origin = Counting::bind("127.0.0.1");
        let address = origin.address();
        drop(origin);
        TcpStream::connect_timeout(&address, SOON).is_err()
    });
    assert!(refused, "five dropped listeners still answered");
}

#[test]
fn t11_udp_listener_stays_silent_or_answers() {
    let client = UdpSocket::bind("127.0.0.1:0").unwrap();
    client
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let query = hello::dns_query("silent.unique.example");

    let silent = Udp::bind("127.0.0.1", 0, None);
    client.send_to(&query, silent.address()).unwrap();
    assert!(silent.wait(1, SOON));
    assert!(silent.saw(&hello::dns_name("silent.unique.example")));
    assert!(!silent.saw(&hello::dns_name("other.unique.example")));
    assert_eq!(silent.datagrams(), std::slice::from_ref(&query));
    let mut buffer = [0u8; 64];
    assert!(
        client.recv_from(&mut buffer).is_err(),
        "it must stay silent"
    );
    assert!(
        !silent.wait(2, Duration::from_millis(50)),
        "one datagram came"
    );

    let answering = Udp::bind("127.0.0.1", 0, Some(b"pong"));
    client.send_to(&query, answering.address()).unwrap();
    let (n, from) = client.recv_from(&mut buffer).expect("an answer");
    assert_eq!((&buffer[..n], from), (&b"pong"[..], answering.address()));
    assert!(answering.saw(&query));

    // The end of the thread and the socket: the port is free again. Another program may take a
    // port that the system gave away, so a new listener for each try.
    drop(silent);
    drop(answering);
    let free = (0..5).any(|_| {
        let listener = Udp::bind("127.0.0.1", 0, None);
        let address = listener.address();
        drop(listener);
        UdpSocket::bind(address).is_ok()
    });
    assert!(free, "the port of a dropped listener was never free");
}

#[test]
fn t11_cgroup_limit_is_a_number_above_zero_on_linux_and_never_otherwise() {
    use hello::limit_of;
    assert_eq!(limit_of("260\n", true).map(|l| l.value()), Ok(260));
    assert_eq!(
        limit_of(" 536870912 ", true).map(|l| l.value()),
        Ok(536_870_912)
    );
    for text in [
        "", "\n", "max", "max\n", "abc", "12x", "-1", "0", "1.5", "260 261",
    ] {
        assert!(limit_of(text, true).is_err(), "{text:?} is no limit");
    }
    assert!(limit_of("260", false).is_err(), "off Linux");
    // On this machine.
    assert_eq!(hello::limit("260").is_ok(), cfg!(target_os = "linux"));
}

fn cgroup_dir(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = scratch(name);
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    dir
}

fn reading(dir: &Path) -> Cgroup<impl Fn(&str) -> Option<String>> {
    let dir = dir.to_owned();
    Cgroup(move |file| std::fs::read_to_string(dir.join(file)).ok())
}

#[test]
fn t11_cgroup_reader_takes_numbers_counters_and_a_missing_file() {
    let dir = cgroup_dir(
        "t11-cgroup",
        &[
            ("pids.max", "260\n"),
            ("pids.current", "12\n"),
            ("pids.peak", "259\n"),
            ("pids.events", "max 3\n"),
            ("memory.max", "max\n"),
            ("memory.peak", "536870912\n"),
            (
                "memory.events",
                "low 0\nhigh 0\nmax 41\noom 2\noom_kill 1\noom_group_kill 0\n",
            ),
        ],
    );
    let cgroup = reading(&dir);
    assert_eq!(cgroup.number("pids.current"), Some(12));
    assert_eq!(cgroup.number("pids.peak"), Some(259));
    assert_eq!(cgroup.number("memory.peak"), Some(536_870_912));
    assert_eq!(cgroup.number("pids.max"), Some(260));
    assert_eq!(cgroup.number("memory.max"), None, "max is no number");
    assert_eq!(cgroup.number("no-such-file"), None, "a kernel without it");
    assert_eq!(cgroup.events("pids.events")["max"], 3);
    let memory = cgroup.events("memory.events");
    assert_eq!(
        (memory["max"], memory["oom"], memory["oom_kill"]),
        (41, 2, 1)
    );
    assert_eq!(memory.len(), 6);
    assert!(cgroup.events("no-such-file").is_empty());
    assert_eq!(cgroup.limit("pids.max").is_ok(), cfg!(target_os = "linux"));
    // `max`, a missing file: no limit, whatever the system.
    assert!(cgroup.limit("memory.max").is_err());
    assert!(cgroup.limit("no-such-file").is_err());
    assert_eq!(
        hello::counters("a 1\nbad\nb x\nc 3 4\nd 5"),
        [("a".to_owned(), 1), ("d".to_owned(), 5)].into()
    );
}

#[test]
fn t11_cgroup_limit_not_tried_cases_each_fail_by_file() {
    // The three texts that the fake agent also refuses; the reader refuses them first.
    for (case, text) in [("empty", ""), ("max", "max\n"), ("text", "many\n")] {
        let dir = cgroup_dir(
            &format!("t11-cgroup-{case}"),
            &[("pids.max", text), ("memory.max", text)],
        );
        let cgroup = reading(&dir);
        for file in ["pids.max", "memory.max"] {
            let err = cgroup.limit(file).expect_err(case);
            assert!(err.starts_with(file), "{case}: {err}");
        }
    }
}

/// A limit as if it were read on Linux: the gate itself only writes a file, so it is proved
/// everywhere.
fn some_limit(text: &str) -> hello::Limit {
    hello::limit_of(text, true).unwrap()
}

#[test]
fn t11_go_gate_holds_the_limit_that_was_read_and_nothing_else() {
    let out = scratch("t11-go");
    hello::go_gate(&out, some_limit("123\n")).unwrap();
    assert_eq!(std::fs::read_to_string(out.join("go")).unwrap(), "123");
    let mut names: Vec<_> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["go"], "no temporary file is left");
    hello::stop_gate(&out).unwrap();
    assert!(out.join("stop").exists());
}

/// The gates written by another program, as `sudo` does for the folder of the daemon's user: the
/// same file under the same rules. `run` here is the program itself, with no `sudo`.
fn run_plain(args: &[&str]) -> bool {
    std::process::Command::new(args[0])
        .args(&args[1..])
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn t11_gates_written_by_a_command_hold_the_same_file() {
    let out = scratch("t11-go-with");
    hello::go_gate_with(&out, some_limit("536870912\n"), run_plain).unwrap();
    assert_eq!(
        std::fs::read_to_string(out.join("go")).unwrap(),
        "536870912"
    );
    hello::stop_gate_with(&out, run_plain).unwrap();
    assert_eq!(std::fs::read(out.join("stop")).unwrap(), b"");
    let mut names: Vec<_> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["go", "stop"], "no temporary file is left");
    use std::os::unix::fs::PermissionsExt as _;
    for name in ["go", "stop"] {
        let mode = std::fs::metadata(out.join(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o644, "{name}: the agent must read it");
    }
    // A command that fails is a failure of the test, never a gate that is not there.
    assert!(hello::go_gate_with(&out, some_limit("5"), |_| false).is_err());
    assert!(hello::stop_gate_with(&out, |_| false).is_err());
}

/// The start gate has an `out` folder that the agent looks at every 50 ms: a look never finds the
/// file empty or half written. A reader thread looks as often as it can while the gate is written
/// and removed again and again.
#[test]
fn t11_go_gate_is_never_seen_empty() {
    let out = scratch("t11-go-atomic");
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let looks = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let looker = {
        let (out, done, looks) = (out.clone(), Arc::clone(&done), Arc::clone(&looks));
        std::thread::spawn(move || {
            let (mut seen, mut bad) = (0u32, Vec::new());
            while !done.load(Ordering::SeqCst) {
                if let Ok(text) = std::fs::read_to_string(out.join("go")) {
                    seen += 1;
                    looks.store(seen, Ordering::SeqCst);
                    if text != "260" {
                        bad.push(text);
                    }
                }
            }
            (seen, bad)
        })
    };
    // At least 3000 rounds, and on until the looker has seen the file 100 times (at most 200,000
    // rounds): a test that saw nothing proves nothing.
    for round in 0..200_000 {
        hello::go_gate(&out, some_limit("260")).unwrap();
        std::fs::remove_file(out.join("go")).unwrap();
        if round >= 3000 && looks.load(Ordering::SeqCst) >= 100 {
            break;
        }
    }
    done.store(true, Ordering::SeqCst);
    let (seen, bad) = looker.join().unwrap();
    assert!(
        seen > 0,
        "the looker never saw the file: nothing was proven"
    );
    assert!(
        bad.is_empty(),
        "{} bad looks of {seen}: {:?}",
        bad.len(),
        &bad[..bad.len().min(3)]
    );
}

// ---------------------------------------------------------------------------------------------
// 12E-20 (T13b): the guard at the call sites of the tests that change the machine
// ---------------------------------------------------------------------------------------------

fn lookup_pairs(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
    move |name| {
        pairs
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| (*v).to_owned())
    }
}

const OPTION_SET: &[(&str, &str)] = &[("WB_SANDBOX_CHECK_MACHINE", "this-machine-may-be-changed")];

#[test]
fn t12e20_the_guard_of_the_tests_refuses_without_the_option_and_accepts_with_it() {
    use support::sandbox::guard_machine_with;
    let refused = |pairs: &'static [(&str, &str)], user: &str, system: &str, uid: u32| {
        std::panic::catch_unwind(|| guard_machine_with(lookup_pairs(pairs), user, system, uid))
            .is_err()
    };
    // No variable at all, on Linux, as a normal user: refused.
    assert!(refused(&[], "alice", "Linux", 1000));
    // The right value, but not Linux, or root: refused.
    assert!(refused(OPTION_SET, "alice", "Darwin", 501));
    assert!(refused(OPTION_SET, "root", "Linux", 0));
    // A wrong value, an empty value, the whole value plus a space: refused.
    for wrong in ["yes", "1", "", "this-machine-may-be-changed "] {
        let pairs: &'static [(&str, &str)] =
            Box::leak(vec![("WB_SANDBOX_CHECK_MACHINE", wrong)].into_boxed_slice());
        assert!(refused(pairs, "alice", "Linux", 1000), "{wrong:?}");
    }
    // The two hosted variables on the machine of a person (not user `runner`): refused.
    let hosted: &'static [(&str, &str)] = &[
        ("WB_SERVICE_TESTS", "1"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
    ];
    assert!(refused(hosted, "alice", "Linux", 1000));
    // What passes: the option on Linux as a normal user, and the hosted condition.
    assert!(!refused(OPTION_SET, "alice", "Linux", 1000));
    assert!(!refused(hosted, "runner", "Linux", 1001));
    // Accepted fake inputs open nothing: only `guard_machine` on the real inputs opens the helpers.
    assert!(!support::sandbox::machine_accepted());
}

/// The tests that change the machine, found by what they name or call.
const CHANGES_THE_MACHINE: &[&str] = &[
    "/etc/hosts",
    "sysctl",
    "ip addr",
    "\"addr\"",
    "fork-bomb",
    "eat-memory",
    "sudo(",
    "\"sudo\"",
    "sudo_ok",
    "kernel_log",
    "KillEvidence",
    "Restore::new",
    "host_entry(",
    "host_name(",
    "machine_lock(",
    "apparmor_parser",
    "umount",
    "read_out(",
    "StopGate(",
    "gate(",
    "gate_with(",
];

// What this scan is, and is not. It is a TEXT scan of `tests/*.rs`, a net against a forgotten guard, not a proof
// that no test changes the machine. It does not see:
// - a test made by a macro, or an `unsafe fn` test;
// - a test file in a subfolder of `tests/`;
// - a local function named `guard_machine` (or `guard`) that shadows the real one: the first statement is
//   compared by text;
// - a helper whose name is not in `CHANGES_THE_MACHINE`, or a local helper that runs `Command::new("sudo")` under
//   another name, in a file that is not one of the named machine files (`d_*.rs` and `s_service.rs` are held
//   to the guard in every ignored test, so a new `d_` file cannot slip through; a file with another name can).
// - a test that is not ignored, in any file but the three named in `NAMED_MACHINE_FILES`.
// The proof that `guard_machine` itself refuses is `t12e20_guard_machine_refuses_in_a_child_process`.

/// The files whose ignored tests are all machine tests, whatever words the body holds: every `d_*.rs` (a sandbox,
/// container or supervisor test installs the daemon, loads a profile, mounts or starts a container) and
/// `s_service.rs` (units). A named exception is in `NOT_MACHINE_TESTS`.
fn every_ignored_test_is_a_machine_test(file: &str) -> bool {
    file.starts_with("d_") || file == "s_service.rs"
}

/// The files in which a test that is NOT ignored must not hold a word of the list either.
const NAMED_MACHINE_FILES: &[&str] = &["d_sandbox.rs", "d_container.rs", "s_service.rs"];

/// (file, test): changes nothing. By the pair, so a new test of the same name elsewhere is not excused.
const NOT_MACHINE_TESTS: &[(&str, &str)] = &[
    ("d_sandbox.rs", "the_probe_agent_reports_error_numbers"),
    // Calls `kernel_log` to prove that it starts no `sudo` without the guard.
    (
        "d_container.rs",
        "the_kernel_log_is_refused_without_the_guard",
    ),
];

struct TestFn<'a> {
    name: &'a str,
    line: usize,
    ignored: bool,
    body: Vec<&'a str>,
}

/// The attribute text of the `fn` at line `i`: walking up, an attribute line (also one of a
/// multi-line `cfg_attr`), a comment or a blank line belongs to it; any other line is code and ends it.
fn attributes_above(lines: &[&str], i: usize) -> String {
    let (mut found, mut open) = (Vec::new(), 0i32);
    for l in lines[..i].iter().rev() {
        let t = l.trim();
        let delta = t.chars().filter(|c| ")]".contains(*c)).count() as i32
            - t.chars().filter(|c| "([".contains(*c)).count() as i32;
        if open > 0 || t.starts_with("#[") || t.starts_with(')') {
            open += delta;
            found.push(t);
        } else if !(t.is_empty() || t.starts_with("//")) {
            break;
        }
    }
    found.join("\n")
}

/// Every `fn` that is a test or is ignored: `fn`, `async fn`, `pub fn`, `pub(crate) async fn`, at
/// any indentation (inside a `mod` too), whatever stands between its attributes and it.
fn test_fns(source: &str) -> Vec<TestFn<'_>> {
    let lines: Vec<&str> = source.lines().collect();
    let mut found = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let indent = &line[..line.len() - line.trim_start().len()];
        let mut rest = line.trim_start();
        if let Some(after) = rest.strip_prefix("pub") {
            rest = after.trim_start_matches(|c| c != ' ').trim_start();
        }
        let rest = rest.strip_prefix("async ").unwrap_or(rest);
        let Some(rest) = rest.strip_prefix("fn ") else {
            continue;
        };
        let attributes = attributes_above(&lines, i);
        let ignored = attributes.contains("ignore");
        if !ignored && !(attributes.contains("#[test]") || attributes.contains("::test")) {
            continue;
        }
        let open = i + lines[i..]
            .iter()
            .position(|l| l.trim_end().ends_with('{'))
            .expect("the body opens");
        let close = open
            + lines[open..]
                .iter()
                .position(|l| *l == format!("{indent}}}"))
                .expect("the body closes");
        found.push(TestFn {
            name: rest.split(['(', '<']).next().unwrap_or(rest),
            line: i + 1,
            ignored,
            body: lines[open + 1..close].to_vec(),
        });
    }
    found
}

fn ignored_tests(source: &str) -> Vec<TestFn<'_>> {
    test_fns(source).into_iter().filter(|t| t.ignored).collect()
}

/// The tests of `file` that change the machine and are not safe: an ignored one that does not
/// start with the guard of its file (`guard_machine();` in `d_*`, `guard();`, hosted only, in
/// `s_service.rs`; the first statement, so that nothing is run, read or written before it), and, in
/// the three machine files, a test that is NOT ignored but holds one of the words (a plain
/// `cargo test` would run it).
fn unguarded(file: &str, source: &str) -> Vec<String> {
    let call = if file == "s_service.rs" {
        "guard();"
    } else {
        "guard_machine();"
    };
    let whole = every_ignored_test_is_a_machine_test(file);
    let named = NAMED_MACHINE_FILES.contains(&file);
    test_fns(source)
        .into_iter()
        .filter(|t| !NOT_MACHINE_TESTS.contains(&(file, t.name)))
        .filter_map(|t| {
            let code: Vec<&str> = t
                .body
                .iter()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty() && !l.starts_with("//"))
                .collect();
            let text = code.join("\n");
            let words = CHANGES_THE_MACHINE.iter().any(|word| text.contains(word));
            let what = if !t.ignored {
                (named && words).then_some(" (not ignored)")
            } else {
                ((whole || words) && code.first() != Some(&call)).then_some("")
            }?;
            Some(format!("{file}:{} {}{what}", t.line, t.name))
        })
        .collect()
}

#[test]
fn t12e20_the_scan_for_the_guard_finds_a_test_without_it() {
    // One line each, so that this file holds no `fn` at column 0 inside a string.
    let bare =
        "#[ignore = \"job\"]\nasync fn t12e_new() {\n    let _h = host_entry(\"a\", \"b\");\n}\n";
    let guarded = "#[ignore = \"job\"]\nasync fn t12e_new() {\n    // why\n    guard_machine();\n    let _h = host_entry(\"a\", \"b\");\n}\n";
    let late = "#[ignore = \"job\"]\nasync fn t12e_new() {\n    let _n = sandbox().await;\n    guard_machine();\n    sysctl(\"a\", \"b\");\n}\n";
    let on_hosts = "#[tokio::test]\n#[ignore = \"job\"]\nasync fn t12e_new() {\n    std::fs::write(\"/etc/hosts\", \"\");\n}\n";
    let cfg = "#[cfg_attr(\n    target_os = \"linux\",\n    ignore = \"x\"\n)]\nasync fn s_new() {\n    let bomb = [\"fork-bomb\"];\n}\n";
    let quiet = "#[ignore = \"job\"]\nasync fn not_machine() {\n    let x = 1;\n}\n";
    let not_ignored = "#[test]\nfn t12e_unit() {\n    sysctl(\"a\", \"b\");\n}\n";
    let doc_only =
        "/// not ignored, a doc line\n#[test]\nfn t12e_unit() {\n    sysctl(\"a\", \"b\");\n}\n";

    assert_eq!(unguarded("e_x.rs", bare), ["e_x.rs:2 t12e_new"]);
    assert!(unguarded("e_x.rs", guarded).is_empty());
    assert_eq!(unguarded("e_x.rs", late), ["e_x.rs:2 t12e_new"]);
    assert_eq!(unguarded("e_x.rs", on_hosts), ["e_x.rs:3 t12e_new"]);
    assert_eq!(unguarded("e_x.rs", cfg), ["e_x.rs:5 s_new"]);
    assert!(unguarded("e_x.rs", quiet).is_empty());
    assert!(unguarded("e_x.rs", not_ignored).is_empty());
    assert!(unguarded("e_x.rs", doc_only).is_empty());
    // The hosted-only `guard()` is not the guard of `d_*`, and the option guard is not `s_service.rs`'s.
    let hosted_only = guarded.replace("guard_machine", "guard");
    assert_eq!(
        unguarded("d_sandbox.rs", &hosted_only),
        ["d_sandbox.rs:2 t12e_new"]
    );
    assert!(unguarded("s_service.rs", &hosted_only).is_empty());
    assert_eq!(
        unguarded("s_service.rs", guarded),
        ["s_service.rs:2 t12e_new"]
    );
    // A new `d_` file: an ignored test without the guard is flagged whatever it holds; a pair exception holds
    // for its own file only.
    assert_eq!(unguarded("d_new.rs", quiet), ["d_new.rs:2 not_machine"]);
    assert!(unguarded("d_new.rs", &quiet.replace("let x = 1;", "guard_machine();")).is_empty());
    let probe =
        "#[ignore = \"j\"]\nfn the_probe_agent_reports_error_numbers() {\n    let x = 1;\n}\n";
    assert!(unguarded("d_sandbox.rs", probe).is_empty());
    assert_eq!(
        unguarded("d_container.rs", probe),
        ["d_container.rs:2 the_probe_agent_reports_error_numbers"]
    );
    assert_eq!(
        unguarded("d_new.rs", probe),
        ["d_new.rs:2 the_probe_agent_reports_error_numbers"]
    );
    // In the three files, an ignored test is a machine test whatever words it holds.
    assert_eq!(
        unguarded("d_sandbox.rs", quiet),
        ["d_sandbox.rs:2 not_machine"]
    );

    // A test that is NOT ignored but holds a word of the list is flagged in the three machine
    // files (a plain `cargo test` would run it), and only there. `"sudo"` is `Command::new("sudo")`.
    let plain = "#[test]\nfn t_plain() {\n    Command::new(\"sudo\");\n}\n";
    assert_eq!(
        unguarded("d_container.rs", plain),
        ["d_container.rs:2 t_plain (not ignored)"]
    );
    assert_eq!(
        unguarded("s_service.rs", plain),
        ["s_service.rs:2 t_plain (not ignored)"]
    );
    assert!(unguarded("e_x.rs", plain).is_empty());
    // The same word inside an ignored test is flagged by the guard rule.
    let sudo = "#[ignore = \"j\"]\nasync fn t_sudo() {\n    Command::new(\"sudo\");\n}\n";
    assert_eq!(unguarded("e_x.rs", sudo), ["e_x.rs:2 t_sudo"]);
    // The helpers of `d_container.rs` that call `sudo`, by call and as a value, in an ignored test and in
    // a test that is not ignored. A definition (`fn sudo_ok`) is no test and is not scanned.
    let by_call = "#[ignore = \"j\"]\nasync fn t_call() {\n    sudo_ok(&[\"id\"]);\n}\n";
    let by_tail = "#[ignore = \"j\"]\nasync fn t_tail() {\n    kernel_log();\n}\n";
    let by_value = "#[ignore = \"j\"]\nasync fn t_value() {\n    f(sudo_ok);\n}\n";
    let plain_ok = "#[test]\nfn t_plain_ok() {\n    sudo_ok(&[\"id\"]);\n}\n";
    let plain_tail = "#[test]\nfn t_plain_tail() {\n    kernel_log();\n}\n";
    let definition = "fn sudo_ok(args: &[&str]) -> bool {\n    true\n}\n";
    assert_eq!(unguarded("e_x.rs", by_call), ["e_x.rs:2 t_call"]);
    assert_eq!(unguarded("e_x.rs", by_tail), ["e_x.rs:2 t_tail"]);
    assert_eq!(unguarded("e_x.rs", by_value), ["e_x.rs:2 t_value"]);
    assert_eq!(
        unguarded("d_container.rs", plain_ok),
        ["d_container.rs:2 t_plain_ok (not ignored)"]
    );
    assert_eq!(
        unguarded("d_container.rs", plain_tail),
        ["d_container.rs:2 t_plain_tail (not ignored)"]
    );
    assert!(unguarded("d_container.rs", definition).is_empty());
    // The other helpers of `d_container.rs` that act on the machine for the bomb: `read_out(` (reads a file
    // of the attempt as root), `StopGate(` (writes the stop gate when it drops) and `gate(` (writes the start
    // gate; it also covers `go_gate(` and `stop_gate(`; `gate_with(` covers the variants that take a runner), each in an ignored test and in one that is not.
    for (word, call) in [
        ("read_out", "read_out(&p);"),
        ("evidence", "let _e = KillEvidence::new(t, p, &s);"),
        ("stop_guard", "let _s = StopGate(p);"),
        ("gate", "gate(&out, limit);"),
        ("go_gate", "hello::go_gate(&out, limit);"),
        ("stop_gate", "hello::stop_gate(&out);"),
        ("go_gate_with", "hello::go_gate_with(&out, limit, run);"),
        ("stop_gate_with", "hello::stop_gate_with(&out, run);"),
    ] {
        let ignored = format!("#[ignore = \"j\"]\nasync fn t_{word}() {{\n    {call}\n}}\n");
        let plain = format!("#[test]\nfn t_{word}() {{\n    {call}\n}}\n");
        assert_eq!(
            unguarded("e_x.rs", &ignored),
            [format!("e_x.rs:2 t_{word}")]
        );
        assert_eq!(
            unguarded("d_container.rs", &plain),
            [format!("d_container.rs:2 t_{word} (not ignored)")]
        );
        assert!(unguarded("e_x.rs", &plain).is_empty(), "{word}");
    }
    // `pub fn` and `pub(crate) async fn`.
    let public = "#[ignore = \"j\"]\npub fn t_pub() {\n    sysctl(\"a\", \"b\");\n}\n";
    let public_crate =
        "#[ignore = \"j\"]\npub(crate) async fn t_pub() {\n    sysctl(\"a\", \"b\");\n}\n";
    assert_eq!(unguarded("e_x.rs", public), ["e_x.rs:2 t_pub"]);
    assert_eq!(unguarded("e_x.rs", public_crate), ["e_x.rs:2 t_pub"]);
    // Indentation inside a `mod`.
    let inside = "mod m {\n    #[ignore = \"j\"]\n    async fn t_in() {\n        sysctl(\"a\", \"b\");\n    }\n}\n";
    assert_eq!(unguarded("e_x.rs", inside), ["e_x.rs:3 t_in"]);
    let inside_ok = inside.replace("sysctl", "guard_machine();\n        sysctl");
    assert!(unguarded("e_x.rs", &inside_ok).is_empty());
    // `ignore` apart from its `fn`: a blank line, a comment, or other attributes between.
    let blank =
        "#[ignore = \"j\"]\n\n#[tokio::test]\nasync fn t_blank() {\n    sysctl(\"a\", \"b\");\n}\n";
    let other = "#[ignore = \"j\"]\n#[tokio::test]\n#[allow(unused)]\nasync fn t_other() {\n    sysctl(\"a\", \"b\");\n}\n";
    let between = "#[ignore = \"j\"]\n// why\n/// doc\nasync fn t_between() {\n    sysctl(\"a\", \"b\");\n}\n";
    let cfg_first = "#[cfg_attr(\n    target_os = \"linux\",\n    ignore = \"x\"\n)]\n\n#[tokio::test]\nasync fn t_cfg() {\n    sysctl(\"a\", \"b\");\n}\n";
    assert_eq!(unguarded("e_x.rs", blank), ["e_x.rs:4 t_blank"]);
    assert_eq!(unguarded("e_x.rs", other), ["e_x.rs:4 t_other"]);
    assert_eq!(unguarded("e_x.rs", between), ["e_x.rs:4 t_between"]);
    assert_eq!(unguarded("e_x.rs", cfg_first), ["e_x.rs:7 t_cfg"]);
    // Code between the attributes and an unrelated earlier item ends the search: the `ignore` of the
    // item above is not the `ignore` of this one.
    let apart = "#[ignore = \"j\"]\nfn other_one() {\n    let x = 1;\n}\n\nfn helper() {\n    sysctl(\"a\", \"b\");\n}\n";
    assert!(unguarded("e_x.rs", apart).is_empty());
}

#[test]
fn t12e20_every_ignored_test_that_changes_the_machine_starts_with_its_guard() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let (mut seen, mut missing) = (Vec::new(), Vec::new());
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("the tests folder")
        .map(|e| e.expect("an entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .collect();
    files.sort();
    for path in files {
        let file = path
            .file_name()
            .expect("a name")
            .to_string_lossy()
            .into_owned();
        let source = std::fs::read_to_string(&path).expect("a test file");
        seen.extend(
            ignored_tests(&source)
                .into_iter()
                .map(|t| (file.clone(), t.name.to_owned())),
        );
        missing.extend(unguarded(&file, &source));
    }
    assert!(
        missing.is_empty(),
        "ignored tests that change the machine without the guard as first statement: {missing:#?}"
    );
    // The scan saw the tests that the plan names, and enough of each file to be no empty scan.
    let in_file = |file: &str| seen.iter().filter(|(f, _)| f == file).count();
    assert!(in_file("d_sandbox.rs") >= 30, "{}", in_file("d_sandbox.rs"));
    assert!(
        in_file("d_container.rs") >= 15,
        "{}",
        in_file("d_container.rs")
    );
    assert!(in_file("s_service.rs") >= 15, "{}", in_file("s_service.rs"));
    for (file, prefix) in [
        ("d_sandbox.rs", "t12e01p_"),
        ("d_sandbox.rs", "t12e07p_"),
        ("d_sandbox.rs", "t12e22p_"),
        ("d_container.rs", "t12e07k_"),
        ("d_container.rs", "t12e10k_"),
        ("d_container.rs", "t10d_the_limits"),
        ("s_service.rs", "s_wb012_e08_"),
        ("s_service.rs", "s_wb012_e09_"),
        ("s_service.rs", "s_wb012_e10_"),
    ] {
        assert!(
            seen.iter().any(|(f, n)| f == file && n.starts_with(prefix)),
            "the scan did not find {prefix} in {file}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// 12E-20 (T13b): `guard_machine()` itself refuses, in a process of its own
// ---------------------------------------------------------------------------------------------

const CHILD_FLAG: &str = "WB_SELFTEST_GUARD_CHILD";
const CHILD_NAME: &str = "t12e20_guard_machine_child";

/// The three variables that `guard_machine()` reads. The parent removes them from the child.
const GUARD_VARIABLES: [&str; 3] = [
    "WB_SANDBOX_CHECK_MACHINE",
    "WB_SERVICE_TESTS",
    "RUNNER_ENVIRONMENT",
];

/// The body of the child. In a normal run the flag is not set and this does nothing. In the child, the three
/// variables that the guard reads are removed, so `guard_machine()` must panic; the child prints whether the
/// helpers were opened and then ends with that panic. A stray run that has one of the variables set stops first.
#[test]
fn t12e20_guard_machine_child() {
    if std::env::var_os(CHILD_FLAG).is_none() {
        return;
    }
    for name in GUARD_VARIABLES {
        assert!(
            std::env::var_os(name).is_none(),
            "stray run: {name} is set; only the parent test runs this body"
        );
    }
    let refused = std::panic::catch_unwind(support::sandbox::guard_machine);
    println!("CHILD accepted={}", support::sandbox::machine_accepted());
    if let Err(panic) = refused {
        std::panic::resume_unwind(panic);
    }
    println!("CHILD the guard did not refuse");
}

#[test]
fn t12e20_guard_machine_refuses_in_a_child_process() {
    // The child gets none of the variables of the guard, and never the option.
    let mut child = std::process::Command::new(std::env::current_exe().expect("this test binary"));
    child
        .args(["--exact", CHILD_NAME, "--nocapture", "--test-threads=1"])
        .env(CHILD_FLAG, "1");
    for name in GUARD_VARIABLES {
        child.env_remove(name);
    }
    let out = child.output().expect("the child test process");
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(
        !out.status.success(),
        "the guard did not refuse in the child:\n{stdout}\n{stderr}"
    );
    assert!(
        stderr.contains("refused: this test changes the machine"),
        "the child failed, but not with the refusal:\n{stdout}\n{stderr}"
    );
    assert!(
        stdout.contains("CHILD accepted=false"),
        "the helpers were opened or the child did not run the guard:\n{stdout}\n{stderr}"
    );
    assert!(
        !stdout.contains("did not refuse"),
        "the guard returned in the child:\n{stdout}"
    );
}

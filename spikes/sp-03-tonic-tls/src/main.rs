//! SP-03 experiments. `cargo run --release [q1 q2 q3 q4 q5]` (no argument = all).
use prost::Message;
use rcgen::ExtendedKeyUsagePurpose as Eku;
use sp_03_tonic_tls::{harness::*, pb::Blob, pki::Ca, policy::Policy};
use std::{net::IpAddr, sync::atomic::Ordering, time::{Duration, Instant}};
use time::Duration as TD;
use tonic::Code;

const LO: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

fn blob(n: usize) -> Blob {
    Blob { data: vec![7u8; n] }
}
/// Blob whose protobuf-encoded length (what tonic compares to the limit) is exactly `target`.
fn blob_encoded(target: usize) -> Blob {
    for k in 1..=5 {
        let b = blob(target - 1 - k);
        if b.encoded_len() == target {
            return b;
        }
    }
    unreachable!()
}

fn opts_optional(ca: &Ca, srv: sp_03_tonic_tls::pki::Pem) -> ServerOpts {
    let mut o = ServerOpts::new(srv);
    o.client_ca = Some(ca.cert_pem.clone());
    o.optional = true;
    o.enforce_policy = true;
    o
}

#[tokio::main]
async fn main() {
    let want: Vec<String> = std::env::args().skip(1).collect();
    let run = |q: &str| want.is_empty() || want.iter().any(|w| w == q);
    if run("q1") { q1().await; }
    if run("q2") { q2().await; }
    if run("q3") { q3().await; }
    if run("q4") { q4().await; }
    if run("q5") { q5().await; }
    println!("\n=== SUMMARY ===");
    let r = RESULTS.lock().unwrap();
    for q in ["Q1", "Q2", "Q3", "Q4", "Q5"] {
        let all: Vec<_> = r.iter().filter(|(x, _, _)| x == q).collect();
        if all.is_empty() { continue; }
        let bad = all.iter().filter(|(_, _, ok)| !ok).count();
        println!("{q}: {} ({} checks, {} failed)", if bad == 0 { "PASS" } else { "FAIL" }, all.len(), bad);
    }
    if r.iter().any(|(_, _, ok)| !ok) { std::process::exit(1); }
}

// ---------------------------------------------------------------- Q1
async fn q1() {
    println!("\n=== Q1: one port, client auth optional, peer cert in handler ===");
    let q = "Q1";
    let ca = Ca::new("wb-test-ca");
    let srv = ca.server(&["localhost"], &[LO]);
    let s = start(opts_optional(&ca, srv)).await;
    let url = format!("https://127.0.0.1:{}", s.addr.port());
    let node_a = ca.node("node-A");
    let node_b = ca.node("node-B");

    let anon = connect(ClientOpts { url: url.clone(), ca_pem: &ca.cert_pem, identity: None, keepalive: None }).await.unwrap();
    let a = connect(ClientOpts { url: url.clone(), ca_pem: &ca.cert_pem, identity: Some(&node_a), keepalive: None }).await.unwrap();
    let b = connect(ClientOpts { url: url.clone(), ca_pem: &ca.cert_pem, identity: Some(&node_b), keepalive: None }).await.unwrap();

    let r = client(anon.clone()).enroll(blob(1)).await;
    let r = r.map(|x| String::from_utf8(x.into_inner().data).unwrap());
    check(q, "anonymous client reaches Enroll on the shared port", matches!(&r, Ok(m) if m.contains("peer_certs=0 san_node=none ext_node=none")), format!("{r:?}"));

    // Same channel (one TLS connection) used for several RPCs: identity visible every time.
    let mut ca_cl = client(a.clone());
    let mut seen = vec![];
    for _ in 0..2 { seen.push(String::from_utf8(ca_cl.renew_certificate(blob(1)).await.unwrap().into_inner().data).unwrap()); }
    seen.push(String::from_utf8(ca_cl.echo(blob(1)).await.map(|_| Blob { data: b"echo-ok".to_vec() }).unwrap().data).unwrap());
    let enroll = String::from_utf8(ca_cl.enroll(blob(1)).await.unwrap().into_inner().data).unwrap();
    check(q, "node-A cert: handler sees SAN via Request::peer_certs() AND layer extension on every RPC over one connection", seen[..2].iter().all(|m| m.contains("peer_certs=1 san_node=node-A ext_node=node-A")) && enroll.contains("peer_certs=1 san_node=node-A"), format!("{seen:?} enroll={enroll}"));
    note(q, "Enroll is Access::Anonymous, so the layer injects no NodeIdentity (ext_node=none) even when a cert is presented; peer_certs() still shows it");

    // Per stream: Connect (bidi) sees the identity once at stream open.
    let (tx, rx) = tokio::sync::mpsc::channel::<Blob>(4);
    let mut resp = client(a.clone()).connect(tokio_stream::wrappers::ReceiverStream::new(rx)).await.unwrap().into_inner();
    tx.send(blob(1)).await.unwrap();
    let hello = String::from_utf8(resp.message().await.unwrap().unwrap().data).unwrap();
    check(q, "node-A cert: bidi Connect stream sees the identity", hello.contains("san_node=node-A ext_node=node-A"), &hello);

    // Two identities at once, no bleed-through.
    let (mut ca2, mut cb2) = (client(a.clone()), client(b.clone()));
    let (ra, rb) = tokio::join!(ca2.renew_certificate(blob(1)), cb2.renew_certificate(blob(1)));
    let (ra, rb) = (String::from_utf8(ra.unwrap().into_inner().data).unwrap(), String::from_utf8(rb.unwrap().into_inner().data).unwrap());
    check(q, "concurrent node-A and node-B connections each see their own identity", ra.contains("node-A") && rb.contains("node-B") && !ra.contains("node-B") && !rb.contains("node-A"), format!("{ra} | {rb}"));
    drop(tx);

    // Invalid client certs must be refused at TLS, not downgraded to anonymous.
    let other = Ca::new("other-ca");
    let cases: Vec<(&str, sp_03_tonic_tls::pki::Pem, bool)> = vec![
        ("cert from another CA", other.node("node-X"), true),
        ("expired node cert", ca.node_with("node-X", vec![Eku::ClientAuth], TD::days(-1)), true),
        ("serverAuth-only EKU cert (the gateway's own kind)", ca.node_with("node-X", vec![Eku::ServerAuth], TD::days(7)), true),
        ("no EKU extension at all", ca.node_with("node-X", vec![], TD::days(7)), false),
    ];
    for (name, pem, must_reject) in cases {
        let before = s.calls();
        let c = connect(ClientOpts { url: url.clone(), ca_pem: &ca.cert_pem, identity: Some(&pem), keepalive: None }).await;
        let (stage, outcome) = match c {
            Err(e) => ("connect()", Err(chain(&e))),
            Ok(ch) => match client(ch).enroll(blob(1)).await {
                Err(e) => ("first RPC", Err(status_str(&e))),
                Ok(r) => ("-", Ok(String::from_utf8(r.into_inner().data).unwrap())),
            },
        };
        let rejected = outcome.is_err();
        let handler_ran = s.calls() != before;
        if must_reject {
            check(q, &format!("{name}: refused at TLS (not downgraded to anonymous)"), rejected && !handler_ran, format!("stage={stage} {outcome:?} handler_ran={handler_ran}"));
        } else {
            note(q, format!("{name}: TLS layer {} it; stage={stage} {outcome:?}", if rejected { "REJECTED" } else { "ACCEPTED" }));
        }
    }
}

// ---------------------------------------------------------------- Q2
async fn q2() {
    println!("\n=== Q2: application layer allows only Enroll without a client cert ===");
    let q = "Q2";
    let ca = Ca::new("wb-test-ca");
    let policy = Policy::from_descriptor();
    note(q, format!("descriptor methods: {:?}", policy.methods));
    let url = |s: &Running| format!("https://127.0.0.1:{}", s.addr.port());

    // Negative control: same server without the layer. Anonymous clients get through everywhere.
    let mut o = opts_optional(&ca, ca.server(&[], &[LO]));
    o.enforce_policy = false;
    let s0 = start(o).await;
    let ch = connect(ClientOpts { url: url(&s0), ca_pem: &ca.cert_pem, identity: None, keepalive: None }).await.unwrap();
    let r = call_path(&ch, "/spike.v1.NodeGateway/Echo", false).await;
    check(q, "CONTROL (layer off): anonymous Echo succeeds, so the layer is what blocks it", r.is_ok(), format!("{r:?}"));

    let s = start(opts_optional(&ca, ca.server(&[], &[LO]))).await;
    let anon = connect(ClientOpts { url: url(&s), ca_pem: &ca.cert_pem, identity: None, keepalive: None }).await.unwrap();
    let node = ca.node("node-A");
    let authed = connect(ClientOpts { url: url(&s), ca_pem: &ca.cert_pem, identity: Some(&node), keepalive: None }).await.unwrap();

    let mut denied = 0;
    for (path, streaming, access) in policy.methods.iter().map(|(p, s, a)| (p.clone(), *s, *a)) {
        let before = s.calls();
        let r = call_path(&anon, &path, streaming).await;
        let ran = s.calls() - before;
        let ok = match access {
            sp_03_tonic_tls::policy::Access::Anonymous => r.is_ok() && ran == 1,
            sp_03_tonic_tls::policy::Access::CertRequired => { denied += 1; matches!(&r, Err(e) if e.code() == Code::Unauthenticated) && ran == 0 }
        };
        check(q, &format!("anonymous {path} ({access:?}, streaming={streaming})"), ok, format!("{} handler_runs={ran}", match &r { Ok(m) => format!("OK {m}"), Err(e) => status_str(e) }));
    }
    check(q, "descriptor yielded at least one CertRequired method (sanity)", denied >= 1, denied);

    for path in ["/spike.v1.NodeGateway/Nope", "/other.v1.Svc/Enroll", "/spike.v1.NodeGateway/enroll", "/spike.v1.NodeGateway/Enroll/x", "/Enroll"] {
        let before = s.calls();
        let r = call_path(&anon, path, false).await;
        check(q, &format!("anonymous unknown path {path} -> UNAUTHENTICATED (fail closed), no handler"), matches!(&r, Err(e) if e.code() == Code::Unauthenticated) && s.calls() == before, format!("{:?}", r.as_ref().map_err(status_str)));
    }
    let r = call_path(&authed, "/spike.v1.NodeGateway/Nope", false).await;
    check(q, "authenticated unknown path -> UNIMPLEMENTED (reaches router)", matches!(&r, Err(e) if e.code() == Code::Unimplemented), format!("{:?}", r.as_ref().map_err(status_str)));
    for (path, streaming, _) in policy.methods.iter().map(|(p, s, a)| (p.clone(), *s, *a)) {
        let r = call_path(&authed, &path, streaming).await;
        check(q, &format!("node cert {path} allowed"), r.is_ok(), format!("{:?}", r.as_ref().map_err(status_str)));
    }
    // Valid chain + clientAuth but no urn:wb:node SAN: TLS accepts, app layer must refuse.
    let nosan = ca.leaf("x", vec![rcgen::SanType::DnsName("x.example".try_into().unwrap())], vec![Eku::ClientAuth], TD::days(7));
    let ch = connect(ClientOpts { url: url(&s), ca_pem: &ca.cert_pem, identity: Some(&nosan), keepalive: None }).await.unwrap();
    let r = call_path(&ch, "/spike.v1.NodeGateway/Echo", false).await;
    check(q, "valid-chain clientAuth cert without urn:wb:node SAN: Echo refused by the layer", matches!(&r, Err(e) if e.code() == Code::Unauthenticated), format!("{:?}", r.as_ref().map_err(status_str)));
    let r = call_path(&ch, "/spike.v1.NodeGateway/Enroll", false).await;
    check(q, "same cert on Enroll: allowed (Enroll ignores the cert)", r.is_ok(), format!("{r:?}"));
}

// ---------------------------------------------------------------- Q3
async fn q3() {
    println!("\n=== Q3: bidi stream, keepalive and long idle ===");
    let q = "Q3";
    let ca = Ca::new("wb-test-ca");
    let ka = Some((Duration::from_secs(10), Duration::from_secs(5)));
    let idle = Duration::from_secs(35);

    async fn open2(ca: &Ca, srv_ka: Option<(Duration, Duration)>, cli_ka: Option<(Duration, Duration)>) -> (Running, Proxy, tokio::sync::mpsc::Sender<Blob>, tonic::Streaming<Blob>) {
        let mut o = ServerOpts::new(ca.server(&[], &[LO]));
        o.keepalive = srv_ka;
        let s = start(o).await;
        let p = proxy(s.addr).await;
        let ch = connect(ClientOpts { url: format!("https://127.0.0.1:{}", p.addr.port()), ca_pem: &ca.cert_pem, identity: None, keepalive: cli_ka }).await.unwrap();
        let (tx, rx) = tokio::sync::mpsc::channel::<Blob>(4);
        let mut resp = client(ch).connect(tokio_stream::wrappers::ReceiverStream::new(rx)).await.unwrap().into_inner();
        tx.send(Blob { data: b"hi".to_vec() }).await.unwrap();
        let _hello = resp.message().await.unwrap().unwrap();
        let _echo = resp.message().await.unwrap().unwrap();
        (s, p, tx, resp)
    }
    async fn open(ca: &Ca, ka: Option<(Duration, Duration)>) -> (Running, Proxy, tokio::sync::mpsc::Sender<Blob>, tonic::Streaming<Blob>) {
        open2(ca, ka, ka).await
    }

    // A (keepalive on) and B (off): idle 35 s, with a server push at 32 s. Measure wire bytes while idle.
    async fn idle_run(ca: &Ca, ka: Option<(Duration, Duration)>, idle: Duration) -> (bool, bool, u64, u64) {
        let (_s, p, tx, mut resp) = open(ca, ka).await;
        tx.send(Blob { data: b"delay:32".to_vec() }).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        let (u0, d0) = (p.up.load(Ordering::SeqCst), p.down.load(Ordering::SeqCst));
        tokio::time::sleep(idle).await;
        let (u1, d1) = (p.up.load(Ordering::SeqCst), p.down.load(Ordering::SeqCst));
        let pushed = matches!(resp.message().await, Ok(Some(m)) if m.data == b"delayed");
        tx.send(Blob { data: b"after-idle".to_vec() }).await.unwrap();
        let echoed = matches!(resp.message().await, Ok(Some(m)) if m.data == b"after-idle");
        (pushed, echoed, u1 - u0, d1 - d0)
    }

    // Frozen path (bytes swallowed, sockets held open, no FIN relayed). Who notices, and when?
    // Returns (client saw error after, server handler saw stream end after).
    async fn freeze_run(ca: &Ca, srv_ka: Option<(Duration, Duration)>, cli_ka: Option<(Duration, Duration)>, wait: Duration) -> (Option<(Duration, String)>, Option<Duration>) {
        let (s, p, _tx, mut resp) = open2(ca, srv_ka, cli_ka).await;
        p.frozen.store(true, Ordering::SeqCst);
        let t = Instant::now();
        let srv_seen = async {
            while t.elapsed() < wait {
                if s.ended.load(Ordering::SeqCst) > 0 { return Some(t.elapsed()); }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            None
        };
        let cli_seen = async {
            match tokio::time::timeout(wait, resp.message()).await {
                Ok(Err(e)) => Some((t.elapsed(), status_str(&e))),
                Ok(Ok(m)) => Some((t.elapsed(), format!("unexpected message {:?}", m.map(|m| m.data.len())))),
                Err(_) => None,
            }
        };
        let (srv, cli) = tokio::join!(srv_seen, cli_seen);
        (cli, srv)
    }
    let ka_fast = Some((Duration::from_secs(5), Duration::from_secs(5)));
    let w = Duration::from_secs(30);
    let ((a, b), (c, e, d)) = tokio::join!(
        async { tokio::join!(idle_run(&ca, ka, idle), idle_run(&ca, None, idle)) },
        async { tokio::join!(freeze_run(&ca, None, ka_fast, w), freeze_run(&ca, ka_fast, None, w), freeze_run(&ca, None, None, w)) }
    );
    check(q, "A keepalive 10s/5s: stream survives 35 s idle, server push at 32 s arrives, echo works after", a.0 && a.1, format!("pushed={} echoed={} idle wire bytes up={} down={}", a.0, a.1, a.2, a.3));
    check(q, "A: keepalive actually put bytes on the idle wire (HTTP/2 PING)", a.2 > 0 && a.3 > 0, format!("up={} down={}", a.2, a.3));
    check(q, "B no keepalive: stream also survives 35 s idle on loopback (baseline)", b.0 && b.1, format!("pushed={} echoed={} idle wire bytes up={} down={}", b.0, b.1, b.2, b.3));
    note(q, format!("B idle wire bytes up={} down={} (0 means the wire was silent without keepalive)", b.2, b.3));
    println!("    C (client keepalive only) client saw: {:?}; server handler saw stream end: {:?}", c.0, c.1);
    println!("    E (server keepalive only) client saw: {:?}; server handler saw stream end: {:?}", e.0, e.1);
    println!("    D (no keepalive)          client saw: {:?}; server handler saw stream end: {:?}", d.0, d.1);
    check(q, "C client keepalive 5s/5s only, path frozen: client stream errors within interval+timeout (+slack)", matches!(&c.0, Some((t, _)) if *t <= Duration::from_secs(20)), format!("{:?}", c.0));
    check(q, "E server keepalive 5s/5s only, path frozen: server handler sees the stream end within interval+timeout (+slack)", matches!(e.1, Some(t) if t <= Duration::from_secs(20)), format!("{:?}", e.1));
    check(q, "D no keepalive anywhere, path frozen: neither side notices within 30 s", d.0.is_none() && d.1.is_none(), format!("client={:?} server={:?}", d.0, d.1));
}
// ---------------------------------------------------------------- Q4
async fn q4() {
    println!("\n=== Q4: message size limits ===");
    let q = "Q4";
    const MIB: usize = 1024 * 1024;
    let ca = Ca::new("wb-test-ca");
    let ch_for = |s: &Running| {
        let url = format!("https://127.0.0.1:{}", s.addr.port());
        let pem = ca.cert_pem.clone();
        async move { connect(ClientOpts { url, ca_pem: &pem, identity: None, keepalive: None }).await.unwrap() }
    };
    let srv = |dec: Option<usize>, enc: Option<usize>| {
        let mut o = ServerOpts::new(ca.server(&[], &[LO]));
        o.dec = dec;
        o.enc = enc;
        start(o)
    };
    let show = |r: &Result<tonic::Response<Blob>, tonic::Status>| match r { Ok(x) => format!("OK ({} bytes)", x.get_ref().data.len()), Err(e) => status_str(e) };
    let is_oor = |r: &Result<tonic::Response<Blob>, tonic::Status>, needle: &str| matches!(r, Err(e) if e.code() == Code::OutOfRange && e.message().contains(needle));

    // Defaults: nothing set anywhere.
    let s = srv(None, None).await;
    let ch = ch_for(&s).await;
    let r = client(ch.clone()).echo(blob_encoded(4 * MIB)).await;
    check(q, "defaults: message of exactly 4 MiB (4194304) passes both directions", r.is_ok(), show(&r));
    let before = s.calls();
    let r = client(ch.clone()).echo(blob_encoded(4 * MIB + 1)).await;
    check(q, "defaults: 4 MiB + 1 byte rejected by server decode with OUT_OF_RANGE (not RESOURCE_EXHAUSTED), handler not run", is_oor(&r, "decoded message length too large") && s.calls() == before, show(&r));

    // Default encode is unlimited: raise only server decode, send 5 MiB, server echoes 5 MiB.
    let s = srv(Some(16 * MIB), None).await;
    let ch = ch_for(&s).await;
    let r = client(ch.clone()).max_decoding_message_size(16 * MIB).echo(blob_encoded(5 * MIB)).await;
    check(q, "defaults: server encode is unlimited (5 MiB response went out)", r.is_ok(), show(&r));
    let r = client(ch.clone()).echo(blob_encoded(5 * MIB)).await;
    check(q, "defaults: client decode limit is 4 MiB (5 MiB response refused client-side, OUT_OF_RANGE)", is_oor(&r, "decoded message length too large"), show(&r));

    // Explicit 1 MiB both sides.
    let s = srv(Some(MIB), Some(MIB)).await;
    let ch = ch_for(&s).await;
    let exp = || client(ch.clone()).max_decoding_message_size(MIB).max_encoding_message_size(MIB);
    let r = exp().echo(blob_encoded(MIB)).await;
    check(q, "explicit 1 MiB: exactly 1 MiB passes", r.is_ok(), show(&r));
    let before = s.calls();
    let r = exp().echo(blob_encoded(MIB + 1)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    check(q, "explicit 1 MiB: client encode limit makes the unary call fail and the handler never runs", r.is_err() && s.calls() == before, show(&r));
    note(q, format!("client-side encode overflow on a UNARY call surfaces as code {:?}, NOT OUT_OF_RANGE (the encoder error aborts the h2 stream)", r.as_ref().err().map(|e| e.code())));
    let r = client(ch.clone()).max_encoding_message_size(8 * MIB).echo(blob_encoded(MIB + 1)).await;
    check(q, "explicit 1 MiB: server decode limit refuses 1 MiB + 1 (OUT_OF_RANGE), handler not run", is_oor(&r, "decoded message length too large") && s.calls() == before, show(&r));

    let s = srv(Some(8 * MIB), Some(MIB)).await;
    let ch = ch_for(&s).await;
    let r = client(ch.clone()).max_encoding_message_size(8 * MIB).max_decoding_message_size(8 * MIB).echo(blob_encoded(2 * MIB)).await;
    check(q, "explicit: server ENCODE limit 1 MiB refuses a 2 MiB response; code seen by client", matches!(&r, Err(e) if e.code() == Code::OutOfRange), show(&r));
    let s = srv(Some(8 * MIB), Some(8 * MIB)).await;
    let ch = ch_for(&s).await;
    let r = client(ch.clone()).max_encoding_message_size(8 * MIB).max_decoding_message_size(MIB).echo(blob_encoded(2 * MIB)).await;
    check(q, "explicit: client DECODE limit 1 MiB refuses a 2 MiB response (OUT_OF_RANGE)", is_oor(&r, "decoded message length too large"), show(&r));

    // Bidi stream: small, oversized, small.
    let s = srv(Some(MIB), Some(MIB)).await;
    let ch = ch_for(&s).await;
    let (tx, rx) = tokio::sync::mpsc::channel::<Blob>(4);
    let mut resp = client(ch.clone()).max_encoding_message_size(8 * MIB)
        .connect(tokio_stream::wrappers::ReceiverStream::new(rx)).await.unwrap().into_inner();
    tx.send(blob(10)).await.unwrap();
    let hello = resp.message().await;
    let m1 = resp.message().await;
    tx.send(blob_encoded(MIB + 1)).await.unwrap();
    let m2 = resp.message().await;
    tx.send(blob(10)).await.ok();
    let m3 = resp.message().await;
    println!("    stream: hello={:?} small={:?} oversized={:?} after={:?}", hello.as_ref().map(|m| m.as_ref().map(|m| m.data.len())).map_err(status_str), m1.as_ref().map(|m| m.as_ref().map(|m| m.data.len())).map_err(status_str), m2.as_ref().map(|m| m.as_ref().map(|m| m.data.len())).map_err(status_str), m3.as_ref().map(|m| m.as_ref().map(|m| m.data.len())).map_err(status_str));
    check(q, "bidi Connect: oversized message ends the stream with OUT_OF_RANGE; earlier small message was delivered", m1.is_ok() && matches!(&m2, Err(e) if e.code() == Code::OutOfRange), format!("{:?}", m2.as_ref().map(|m| m.as_ref().map(|m| m.data.len())).map_err(status_str)));
    let (tx2, rx2) = tokio::sync::mpsc::channel::<Blob>(4);
    let mut resp2 = client(ch.clone()).max_encoding_message_size(MIB)
        .connect(tokio_stream::wrappers::ReceiverStream::new(rx2)).await.unwrap().into_inner();
    tx2.send(blob(10)).await.unwrap();
    let _ = resp2.message().await;
    let _ = resp2.message().await;
    let _ = tx2.send(blob_encoded(MIB + 1)).await;
    let c1 = resp2.message().await;
    note(q, format!("bidi with CLIENT encode limit 1 MiB, oversized message sent: client sees {:?}", c1.as_ref().map(|m| m.as_ref().map(|m| m.data.len())).map_err(status_str)));
    check(q, "bidi Connect: nothing more is delivered after the error", !matches!(&m3, Ok(Some(_))), format!("{:?}", m3.as_ref().map(|m| m.as_ref().map(|m| m.data.len())).map_err(status_str)));
}

// ---------------------------------------------------------------- Q5
async fn q5() {
    println!("\n=== Q5: standard rustls verifier: chain, hostname, EKU ===");
    let q = "Q5";
    let ca = Ca::new("wb-test-ca");
    let other = Ca::new("other-ca");
    let both = |c: &Ca| c.server(&["localhost"], &[LO]);

    // (name, server cert, host in URL, must succeed, substrings (any) expected in error chain)
    let cases: Vec<(&str, sp_03_tonic_tls::pki::Pem, &str, bool, &[&str])> = vec![
        ("DNS SAN localhost, URL https://localhost", both(&ca), "localhost", true, &[]),
        ("IP SAN 127.0.0.1, URL https://127.0.0.1", both(&ca), "127.0.0.1", true, &[]),
        ("SAN mismatch (other.example, 10.9.9.9) vs URL 127.0.0.1", ca.server(&["other.example"], &["10.9.9.9".parse().unwrap()]), "127.0.0.1", false, &["notvalidforname", "not valid for name"]),
        ("IP-only SAN vs URL host localhost", ca.server(&[], &[LO]), "localhost", false, &["notvalidforname", "not valid for name"]),
        ("right SANs but EKU clientAuth only", ca.leaf("x", vec![rcgen::SanType::DnsName("localhost".try_into().unwrap()), rcgen::SanType::IpAddress(LO)], vec![Eku::ClientAuth], TD::days(7)), "127.0.0.1", false, &["invalidpurpose", "invalid purpose", "extended key usage for server authentication"]),
        ("real node cert (urn:wb:node SAN, clientAuth) as server cert", ca.node("node-A"), "127.0.0.1", false, &["invalidpurpose", "invalid purpose", "extended key usage for server authentication"]),
        ("right SANs, no EKU extension (record only)", ca.leaf("x", vec![rcgen::SanType::IpAddress(LO)], vec![], TD::days(7)), "127.0.0.1", true, &[]),
        ("right SANs + serverAuth but signed by another private CA", both(&other), "127.0.0.1", false, &["unknownissuer", "unknown issuer", "unknownca", "unknown ca"]),
        ("right SANs + serverAuth, expired", ca.leaf("x", vec![rcgen::SanType::IpAddress(LO)], vec![Eku::ServerAuth], TD::days(-1)), "127.0.0.1", false, &["expired"]),
    ];
    for (name, pem, host, must_ok, needles) in cases {
        let s = start(ServerOpts::new(pem)).await;
        let url = format!("https://{host}:{}", s.addr.port());
        let r = match connect(ClientOpts { url, ca_pem: &ca.cert_pem, identity: None, keepalive: None }).await {
            Err(e) => Err(chain(&e)),
            Ok(ch) => client(ch).echo(blob(1)).await.map(|_| ()).map_err(|e| status_str(&e)),
        };
        let chain_dbg = format!("{r:?}");
        let low = chain_dbg.to_lowercase();
        let ok = if must_ok { r.is_ok() } else { r.is_err() && needles.iter().any(|n| low.contains(n)) };
        if name.contains("record only") {
            note(q, format!("{name}: {}", if r.is_ok() { "ACCEPTED by webpki (absent EKU = any purpose)" } else { "REJECTED" }));
        } else {
            check(q, name, ok, chain_dbg);
        }
    }
}

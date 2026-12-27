//! WB-012 T19b (criterion 12C-52, event half of (a); ADR-0033 point 13; entry 11 of
//! `docs/p0/contracts/change-procedure.md`): the result reference of `EXECUTION_COMPLETED` has no
//! hash. A break-glass redaction clears the hash of `result.json` in the evidence row and in
//! `EVIDENCE_CREATED` only, so the hash must stand nowhere else.
//!
//! Two writers of the reference, one test each, against the real `wb-daemon run` of a `failpoints`
//! build (the build of `d_supervisor.rs`; it changes nothing on the machine):
//!
//! - the worker: the real `wb-worker` with `wb-fake-agent` in the mode `replay`;
//! - the daemon: the fake worker, whose `output` redaction makes larger than 64 KiB.
//!
//! These tests prove the change; the two unit tests of T19a for a result without `result.json`
//! (`an_output_above_64_kib_without_result_json_is_only_truncated` in `wb-worker`,
//! `a_grown_output_without_result_json_is_only_truncated` in `wb-daemon`) are CONTROLS, not proof:
//! they pass on the old code too. This file has no such control, because a daemon refuses a
//! successful run that has no `result.json` (`evidence.missing`).
//!
//! 12C-52 is never reported as passed by these tests: the columns of (a) need the ingest and the
//! evidence store (WB-011 parts C and E), and half (b) needs the command of WB-012 part C.

mod a_common;
mod b_common;
mod n_common;
#[path = "support/node.rs"]
mod node;
mod support;

use node::*;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use support::feed::*;
use support::server::workspace_root;
use wb_proto::Message as _;
use wb_proto::pb;
use wb_proto::pb::EventType as Kind;
use wb_proto::pb::platform_event::Payload;

/// The reference, written out in full. Nothing else: no `sha256`, no `originalBytes`.
fn reference() -> Value {
    json!({"evidencePath": "result.json", "truncated": true})
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// How often `needle` stands in `haystack`, in raw bytes, without overlap.
fn occurrences(haystack: &[u8], needle: &[u8]) -> usize {
    let (mut found, mut at) = (0, 0);
    while let Some(i) = haystack[at..]
        .windows(needle.len())
        .position(|w| w == needle)
    {
        found += 1;
        at += i + needle.len();
    }
    found
}

/// The `output` of the one `EXECUTION_COMPLETED` of the run, as JSON.
fn completed_output(ended: &Ended) -> Value {
    let all: Vec<&pb::PlatformEvent> = ended.worker.iter().chain(&ended.daemon).collect();
    let completed: Vec<&Payload> = all
        .iter()
        .filter_map(|e| e.payload.as_ref())
        .filter(|p| matches!(p, Payload::ExecutionCompleted(_)))
        .collect();
    assert_eq!(completed.len(), 1, "exactly one EXECUTION_COMPLETED");
    let Payload::ExecutionCompleted(p) = completed[0] else {
        unreachable!()
    };
    serde_json::to_value(&p.output).expect("the output as JSON")
}

/// The evidence of one run, checked the same way for both writers.
///
/// `result_json`: what the daemon must have copied, checked by hash, never by the name of a copy.
fn check_the_run(node: &Node, ended: &Ended, d: &Dispatch) {
    assert_eq!(ended.failure(), None, "the run is a success");
    assert_eq!(count(&ended.worker, Kind::ExecutionCompleted), 1);
    assert_eq!(count(&ended.daemon, Kind::ExecutionCompleted), 0);
    // The whole `output`, not parts of it.
    assert_eq!(completed_output(ended), reference());

    // H: the hash in the `EVIDENCE_CREATED` of `result.json`. Exactly one such event.
    let data = node.data();
    let results: Vec<String> = ended
        .worker
        .iter()
        .filter_map(|e| match &e.payload {
            Some(Payload::EvidenceCreated(p)) if p.logical_path == "result.json" => {
                Some(p.sha256.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 1, "one EVIDENCE_CREATED of result.json");
    let h = results[0].clone();
    assert_eq!(h.len(), 64, "a SHA-256 in hex: {h}");

    // H is the SHA-256 of the copy that the daemon keeps in `artifacts/`.
    let copies = regular_files(&data.join("artifacts").join(&d.execution));
    let same: Vec<_> = copies.iter().filter(|(_, b)| hex(b) == h).collect();
    assert_eq!(
        same.len(),
        1,
        "one copy has the hash {h}: {:?}",
        copies
            .iter()
            .map(|(p, b)| (p.display().to_string(), hex(b), b.len()))
            .collect::<Vec<_>>()
    );

    // Every stored event of every stream, the worker's and the daemon's: H is in exactly one, and
    // that one is the `EVIDENCE_CREATED` of `result.json`. A search that finds nothing fails too.
    let events: Vec<pb::PlatformEvent> =
        streams(&data).into_iter().flat_map(|s| s.events).collect();
    assert!(!events.is_empty(), "no stored event");
    let holding: Vec<&pb::PlatformEvent> = events
        .iter()
        .filter(|e| occurrences(&e.encode_to_vec(), h.as_bytes()) > 0)
        .collect();
    assert_eq!(
        holding.len(),
        1,
        "H is in {} events: {holding:#?}",
        holding.len()
    );
    assert!(
        matches!(&holding[0].payload,
            Some(Payload::EvidenceCreated(p)) if p.logical_path == "result.json"),
        "H is in another event: {:?}",
        holding[0]
    );
    assert_eq!(kind(holding[0]), Kind::EvidenceCreated);

    // The raw bytes of every segment: `streams()` stops without a word at the first record that it
    // cannot decode, so the count above could miss a record. H stands exactly once.
    let spool = regular_files(&data.join("spool"));
    let segments: Vec<_> = spool
        .iter()
        .filter(|(p, _)| p.extension().is_some_and(|e| e == "seg"))
        .collect();
    assert!(!segments.is_empty(), "no .seg file below spool/");
    let total: usize = segments
        .iter()
        .map(|(_, b)| occurrences(b, h.as_bytes()))
        .sum();
    assert_eq!(
        total,
        1,
        "H stands {total} times in the raw bytes of {} segments: {:?}",
        segments.len(),
        segments
            .iter()
            .map(|(p, b)| (p.display().to_string(), occurrences(b, h.as_bytes())))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn t12c52a_the_worker_puts_no_hash_into_the_result_reference() {
    let mut node = Node::new("").await;
    // The recording, unchanged but for the text of its last `result` line: 70,000 characters, so
    // that `output` is above 64 KiB and the worker must write the reference.
    let text = std::fs::read_to_string(recording()).expect("the recording");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let last = lines
        .iter()
        .rposition(|l| serde_json::from_str::<Value>(l).is_ok_and(|v| v["type"] == "result"))
        .expect("a result line");
    let mut result: Value = serde_json::from_str(&lines[last]).expect("JSON");
    // Digits: no rule of redaction reads them as a key.
    let long = "0".repeat(70_000);
    result["result"] = json!(long);
    lines[last] = result.to_string();
    let replay = node.root().join("long-result.jsonl");
    std::fs::write(&replay, lines.join("\n") + "\n").expect("the replay file");

    node.start(&[]);
    let d = node.command(agent(json!(["replay", replay])));
    node.dispatch(&d);
    let ended = node.closed(&d).await;
    check_the_run(&node, &ended, &d);

    // Control: the bytes of the full result are in the evidence, so the reference is a reference.
    let copies = regular_files(&node.data().join("artifacts").join(&d.execution));
    assert!(
        copies
            .iter()
            .any(|(_, b)| occurrences(b, long.as_bytes()) > 0),
        "no copy holds the full text"
    );
}

#[tokio::test]
async fn t12c52a_the_daemon_puts_no_hash_into_the_result_reference() {
    let mut node = Node::new("").await;
    // Below 64 KiB as sent, above it once every key is replaced by the longer mark (as t10b09).
    // The keys stand only in `output`: `result.json` holds none, else the daemon would redact its
    // copy and the hash of the copy would no longer be the hash that the worker announced.
    let keys = "sk-ant-aaaaaaaa ".repeat(64_500 / 16);
    // Compact, as the daemon writes JSON back: it redacts a JSON copy by its structure, so a file
    // with spaces would be copied with other bytes and its copy would not have the announced hash.
    let result_json = "{\"r\":1}";
    let steps = [
        started_event(),
        json!(["file", "result.json", result_json]),
        json!(["file", "transcript.ndjson", "{\"t\":1}\n"]),
        json!(["evidence", "result.json"]),
        json!(["evidence", "transcript.ndjson"]),
        json!(["event", "execution.completed", {"output": keys}]),
        json!(["exit", 0]),
    ];
    assert!(!result_json.contains("sk-ant"), "result.json holds no key");
    node.start_fake(&[]);
    let d = node.command(script(&steps));
    node.dispatch(&d);
    let ended = node.closed(&d).await;
    check_the_run(&node, &ended, &d);

    // Controls: the copy of `result.json` is the file as written (not redacted), and no stored byte
    // of the run holds the key, so redaction did run on the event that grew.
    let data = node.data();
    let copies = regular_files(&data.join("artifacts").join(&d.execution));
    assert!(
        copies.iter().any(|(_, b)| b == result_json.as_bytes()),
        "the copy of result.json is not the file as written"
    );
    for (path, bytes) in regular_files(&data.join("spool")) {
        assert_eq!(
            occurrences(&bytes, b"sk-ant-aaaaaaaa"),
            0,
            "a key is stored in {}",
            path.display()
        );
    }
}

/// `docs/p0/03`: the reference of §3.2 and the sentence of §4 point 8 are the new ones, and the old
/// ones are nowhere in the file. It does not ask that `sha256` is absent: the line of §3.2 names
/// the hash of the evidence row, and the section on the scan of `out/` keeps its SHA-256.
#[test]
fn t12c52a_the_adapter_spec_asks_for_no_hash_outside_the_evidence() {
    let path = workspace_root().join("docs/p0/03-agent-runtime-adapter-spec.md");
    let spec = std::fs::read_to_string(&path).expect("docs/p0/03");

    // §3.2: from its heading to the next heading of the same or a higher level.
    let from = spec.find("### 3.2 ").expect("the heading of section 3.2");
    let rest = &spec[from + 1..];
    let to = rest
        .find("\n### ")
        .into_iter()
        .chain(rest.find("\n## "))
        .min()
        .map_or(spec.len(), |n| from + 1 + n);
    let section32 = &spec[from..to];
    assert!(
        section32.contains(r#"`{"evidencePath": "result.json", "truncated": true}`"#),
        "§3.2 lacks the new reference"
    );
    assert!(
        section32.contains(r#"`{"truncated": true}`"#),
        "§3.2 lacks the reference without result.json"
    );
    assert!(
        section32.contains(
            "Hash của `result.json` chỉ có trong `EVIDENCE_CREATED` và trong hàng evidence"
        ),
        "§3.2 lacks the sentence that the hash is only in EVIDENCE_CREATED and the evidence row"
    );
    // The old reference, as one text, nowhere in the file.
    assert!(
        !spec.contains(r#"{"evidencePath": "result.json", "sha256": "...", "truncated": true}"#),
        "the old reference is still in the file"
    );

    // §4, point 8.
    let point8 = spec
        .lines()
        .find(|l| l.starts_with("8. **Giới hạn kích thước event**"))
        .expect("point 8 of section 4");
    assert!(
        point8.ends_with(
            "Phần bị cắt mang `truncated = true` và `originalBytes`; bản đầy đủ nằm trong transcript."
        ),
        "point 8 lacks the new last sentence: {point8}"
    );
    assert!(
        !spec.contains("và SHA-256 của bản đầy đủ"),
        "the old words of point 8 are still in the file"
    );
}

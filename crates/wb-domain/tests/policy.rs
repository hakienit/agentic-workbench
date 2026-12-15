//! Q-02, A-24, A-25 and A-26 (WB-001): the policy snapshot (C4) and the tier merge.
//!
//! Fixtures in `tests/fixtures/`, made independently of the crate:
//! - `policy_snapshot.json`: sets every field of `docs/p0/08` section 3, keys out of canonical order,
//!   with a control character, a quote, a backslash and non-ASCII text in strings. The quote and
//!   the backslash are in a `shell.allow` argument: D28 rejects both in paths, so no path carries them.
//! - `policy_snapshot.canonical.json`: the same document without `hash`, as RFC 8785 text, no
//!   trailing newline. Written by hand, then compared with Python's `json.dumps(sort_keys=True,
//!   separators=(",", ":"), ensure_ascii=False)` (the two agree byte for byte).
//! - `policy_snapshot.sha256`: `shasum -a 256 policy_snapshot.canonical.json`.

use std::collections::BTreeSet;
use std::fmt::Debug;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use wb_domain::policy::{
    NetworkAllow, PolicyError, PolicyLayer, PolicyRules, PolicySnapshot, RepoAgentConfig,
    ShellMode, merge,
};

const FIXTURE: &[u8] = include_bytes!("fixtures/policy_snapshot.json");
const CANONICAL: &[u8] = include_bytes!("fixtures/policy_snapshot.canonical.json");
const SHA256_FILE: &str = include_str!("fixtures/policy_snapshot.sha256");

fn fixture() -> PolicySnapshot {
    PolicySnapshot::from_json(FIXTURE).expect("the fixture parses")
}

fn fixture_value() -> Value {
    serde_json::from_slice(FIXTURE).unwrap()
}

fn parse(v: &Value) -> Result<PolicySnapshot, PolicyError> {
    PolicySnapshot::from_json(v.to_string().as_bytes())
}

/// The fixture as JSON, edited by `f`, then parsed.
fn parse_edited(f: impl FnOnce(&mut Value)) -> Result<PolicySnapshot, PolicyError> {
    let mut v = fixture_value();
    f(&mut v);
    parse(&v)
}

fn put(v: &mut Value, pointer: &str, new: Value) {
    *v.pointer_mut(pointer)
        .unwrap_or_else(|| panic!("no {pointer} in the fixture")) = new;
}

fn vector() -> String {
    SHA256_FILE
        .split_whitespace()
        .next()
        .expect("hash in the .sha256 file")
        .to_owned()
}

// ---- the leaves of 08 section 3 ------------------------------------------------------------

/// Every leaf of the YAML of `docs/p0/08` section 3, as a dotted path; `[]` marks a list of objects.
const DOC_LEAVES: &[&str] = &[
    "schemaVersion",
    "id",
    "agentExecutionId",
    "createdAt",
    "hash",
    "sources[].scope",
    "sources[].id",
    "sources[].version",
    "submitterUserId",
    "isolation",
    "credential.mode",
    "credential.provider",
    "credential.secretRef",
    "filesystem.workspace",
    "filesystem.readOnly",
    "filesystem.deny",
    "filesystem.repoAgentConfig",
    "network.allow[].host",
    "network.allow[].ports",
    "network.allowIpLiterals",
    "network.allowPrivateRanges",
    "network.allowPlainHttp",
    "shell.mode",
    "shell.allow",
    "shell.approvalTimeoutSeconds",
    "tools.allow",
    "tools.deny",
    "tools.mcpServers",
    "secrets",
    "subagents.allowed",
    "subagents.maxDepth",
    "limits.wallClockSeconds",
    "limits.toolCallTimeoutSeconds",
    "limits.memoryMb",
    "limits.maxProcesses",
    "limits.cpuCores",
    "limits.maxFileBytes",
    "limits.maxEventBytes",
    "limits.maxEvents",
    "limits.maxArtifactBytes",
    "limits.maxPolicyDenials",
];

/// Leaves that cannot take a second valid value: `schemaVersion` is 1 only, `workspace` is `rw`
/// only, `secrets` is the empty array only, and `hash` is excluded from the hash input.
const NOT_VARIABLE: &[&str] = &["schemaVersion", "filesystem.workspace", "secrets", "hash"];

fn leaves(v: &Value, path: &str, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            for (k, c) in m {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                leaves(c, &p, out);
            }
        }
        Value::Array(a) if a.iter().any(Value::is_object) => {
            for e in a {
                leaves(e, &format!("{path}[]"), out);
            }
        }
        _ => {
            out.insert(path.to_owned());
        }
    }
}

// ---- A-24 ----------------------------------------------------------------------------------

#[test]
fn a24_the_fixture_sets_every_field_of_08_section_3() {
    let mut have = BTreeSet::new();
    leaves(&fixture_value(), "", &mut have);
    let want: BTreeSet<String> = DOC_LEAVES.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(
        have, want,
        "the fixture does not set exactly the fields of 08 section 3"
    );
    // optional or nullable fields are set to a real value
    let s = fixture();
    assert!(s.credential.secret_ref.is_some());
    assert_eq!(s.sources.len(), 5);
    assert!(!s.filesystem.read_only.is_empty() && !s.filesystem.deny.is_empty());
    assert!(!s.shell.allow.is_empty() && !s.tools.mcp_servers.is_empty());
}

#[test]
fn a24_stored_form_round_trips() {
    let s = fixture();
    let stored = s.to_json();
    assert_eq!(PolicySnapshot::from_json(&stored).unwrap(), s);
    // and the stored form is a fixed point
    assert_eq!(
        PolicySnapshot::from_json(&stored).unwrap().to_json(),
        stored
    );
}

#[test]
fn a24_to_json_without_its_hash_member_equals_canonical_json() {
    let s = fixture();
    let full = String::from_utf8(s.to_json()).unwrap();
    let member = format!("\"hash\":\"{}\",", s.hash);
    assert_eq!(full.matches(&member).count(), 1, "{full}");
    assert_eq!(
        full.replacen(&member, "", 1).as_bytes(),
        s.canonical_json().as_slice()
    );
    // the other way: insert the member where `hash` sorts, before the top-level `id`
    let canonical = String::from_utf8(s.canonical_json()).unwrap();
    assert!(!canonical.contains("\"hash\""));
    assert_eq!(
        canonical.replacen("\"id\":", &format!("{member}\"id\":"), 1),
        full
    );
}

/// The canonical form has no `hash`, so it is not a complete document: not parsed back (D4).
#[test]
fn a24_the_hash_input_is_not_a_stored_document() {
    assert!(PolicySnapshot::from_json(CANONICAL).is_err());
}

// ---- A-25 ----------------------------------------------------------------------------------

#[test]
fn a25_canonical_json_equals_the_hand_written_rfc_8785_file() {
    let got = fixture().canonical_json();
    assert_eq!(
        String::from_utf8_lossy(&got),
        String::from_utf8_lossy(CANONICAL)
    );
    assert_eq!(got.as_slice(), CANONICAL);
    // the file ends at the closing brace: shasum hashes the same bytes `canonical_json` emits
    assert_eq!(CANONICAL.last(), Some(&b'}'));
    assert!(!String::from_utf8_lossy(CANONICAL).contains("\"hash\""));
}

#[test]
fn a25_the_hash_equals_the_committed_vector() {
    let hex = vector();
    assert_eq!(hex.len(), 64);
    assert!(hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    // the vector is the SHA-256 of the committed canonical file (what shasum computed) ...
    let digest = Sha256::digest(CANONICAL);
    let from_file: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(from_file, hex);
    // ... and the crate computes the same
    let s = fixture();
    assert_eq!(s.compute_hash(), format!("sha256:{hex}"));
    assert_eq!(s.hash, format!("sha256:{hex}"));
    assert!(s.hash_matches());
}

#[test]
fn a25_changing_any_field_but_hash_changes_the_hash() {
    type Edit = fn(&mut Value);
    const OTHER_ID: &str = "7f3c2a10-5b1e-4c8d-9a47-2e6d0b9f1c99";
    let edits: Vec<(&str, Edit)> = vec![
        ("id", |v| put(v, "/id", json!(OTHER_ID))),
        ("agentExecutionId", |v| {
            put(v, "/agentExecutionId", json!(OTHER_ID))
        }),
        ("createdAt", |v| {
            put(v, "/createdAt", json!("2026-12-15T09:15:30.000043Z"))
        }),
        ("submitterUserId", |v| {
            put(v, "/submitterUserId", json!(OTHER_ID))
        }),
        ("sources[].scope", |v| {
            put(v, "/sources/0/scope", json!("workspace"))
        }),
        ("sources[].id", |v| put(v, "/sources/0/id", json!(OTHER_ID))),
        ("sources[].version", |v| {
            put(v, "/sources/0/version", json!(3))
        }),
        ("isolation", |v| {
            put(v, "/isolation", json!("container"));
            // repoAgentConfig = allow needs process
            put(v, "/filesystem/repoAgentConfig", json!("ignore"));
        }),
        ("credential.mode", |v| {
            put(v, "/credential/mode", json!("cli-login"));
            // secretRef only with api-key
            put(v, "/credential/secretRef", Value::Null);
        }),
        ("credential.provider", |v| {
            put(v, "/credential/provider", json!("anthropic"))
        }),
        ("credential.secretRef", |v| {
            put(v, "/credential/secretRef", json!(OTHER_ID))
        }),
        ("filesystem.readOnly", |v| {
            put(v, "/filesystem/readOnly", json!(["/opt/data"]))
        }),
        ("filesystem.deny", |v| {
            put(v, "/filesystem/deny", json!(["/home/dev/.ssh"]))
        }),
        ("filesystem.repoAgentConfig", |v| {
            put(v, "/filesystem/repoAgentConfig", json!("ignore"));
        }),
        ("network.allow[].host", |v| {
            put(v, "/network/allow/0/host", json!("api.example.com"))
        }),
        ("network.allow[].ports", |v| {
            put(v, "/network/allow/0/ports", json!([8443]))
        }),
        ("network.allowIpLiterals", |v| {
            put(v, "/network/allowIpLiterals", json!(true))
        }),
        ("network.allowPrivateRanges", |v| {
            put(v, "/network/allowPrivateRanges", json!(true))
        }),
        ("network.allowPlainHttp", |v| {
            put(v, "/network/allowPlainHttp", json!(true))
        }),
        ("shell.mode", |v| put(v, "/shell/mode", json!("allowlist"))),
        ("shell.allow", |v| {
            put(v, "/shell/allow", json!([["git", "status"]]))
        }),
        ("shell.approvalTimeoutSeconds", |v| {
            put(v, "/shell/approvalTimeoutSeconds", json!(601))
        }),
        ("tools.allow", |v| {
            put(v, "/tools/allow", json!(["fs.read"]))
        }),
        ("tools.deny", |v| put(v, "/tools/deny", json!([]))),
        ("tools.mcpServers", |v| {
            put(v, "/tools/mcpServers", json!(["other-server"]))
        }),
        ("subagents.allowed", |v| {
            put(v, "/subagents/allowed", json!(false))
        }),
        ("subagents.maxDepth", |v| {
            put(v, "/subagents/maxDepth", json!(3))
        }),
        ("limits.wallClockSeconds", |v| {
            put(v, "/limits/wallClockSeconds", json!(1))
        }),
        ("limits.toolCallTimeoutSeconds", |v| {
            put(v, "/limits/toolCallTimeoutSeconds", json!(1))
        }),
        ("limits.memoryMb", |v| put(v, "/limits/memoryMb", json!(1))),
        ("limits.maxProcesses", |v| {
            put(v, "/limits/maxProcesses", json!(1))
        }),
        ("limits.cpuCores", |v| put(v, "/limits/cpuCores", json!(1))),
        ("limits.maxFileBytes", |v| {
            put(v, "/limits/maxFileBytes", json!(1))
        }),
        ("limits.maxEventBytes", |v| {
            put(v, "/limits/maxEventBytes", json!(1))
        }),
        ("limits.maxEvents", |v| {
            put(v, "/limits/maxEvents", json!(1))
        }),
        ("limits.maxArtifactBytes", |v| {
            put(v, "/limits/maxArtifactBytes", json!(1))
        }),
        ("limits.maxPolicyDenials", |v| {
            put(v, "/limits/maxPolicyDenials", json!(1))
        }),
    ];

    // the list covers every leaf that can vary, and no leaf twice
    let covered: BTreeSet<&str> = edits.iter().map(|(k, _)| *k).collect();
    assert_eq!(covered.len(), edits.len());
    let variable: BTreeSet<&str> = DOC_LEAVES
        .iter()
        .copied()
        .filter(|l| !NOT_VARIABLE.contains(l))
        .collect();
    assert_eq!(covered, variable);

    let base = fixture().compute_hash();
    let mut seen = BTreeSet::new();
    for (name, edit) in &edits {
        let s = parse_edited(edit).unwrap_or_else(|e| panic!("edit of {name} is invalid: {e}"));
        let h = s.compute_hash();
        assert_ne!(h, base, "changing {name} did not change the hash");
        seen.insert(h);
    }
    // and no two single-field edits collide
    assert_eq!(seen.len(), edits.len(), "hashes collide across fields");
}

/// Lists are ordered: reordering a list changes the content, so it changes the hash.
#[test]
fn a25_reordering_a_list_changes_the_hash() {
    let base = fixture().compute_hash();
    for (name, edit) in [
        (
            "sources",
            (|v: &mut Value| v["sources"].as_array_mut().unwrap().reverse()) as fn(&mut Value),
        ),
        ("tools.allow", |v| {
            v["tools"]["allow"].as_array_mut().unwrap().reverse()
        }),
        ("shell.allow", |v| {
            v["shell"]["allow"].as_array_mut().unwrap().reverse()
        }),
        ("network.allow[].ports", |v| {
            v["network"]["allow"][1]["ports"]
                .as_array_mut()
                .unwrap()
                .reverse();
        }),
    ] {
        let h = parse_edited(edit).unwrap().compute_hash();
        assert_ne!(h, base, "{name}");
    }
}

/// The hash input excludes `hash`: changing `hash` changes nothing but `hash_matches`.
#[test]
fn a25_changing_hash_does_not_change_the_hash_input() {
    let base = fixture();
    let other = format!("sha256:{}", "ab".repeat(32));
    let s = parse_edited(|v| put(v, "/hash", json!(other))).unwrap();
    assert_eq!(s.hash, other);
    assert_eq!(s.compute_hash(), base.compute_hash());
    assert_eq!(s.canonical_json(), base.canonical_json());
    assert!(!s.hash_matches(), "a wrong stored hash must not match");
    // sealing replaces the stored hash with the computed one
    let sealed = s.sealed();
    assert_eq!(sealed.hash, base.hash);
    assert!(sealed.hash_matches());
    assert_eq!(sealed, base);
}

/// The daemon checks the hash against the content: a content change with the old hash is caught.
#[test]
fn a25_content_changed_under_the_old_hash_is_detected() {
    let s = parse_edited(|v| put(v, "/limits/memoryMb", json!(1))).unwrap();
    assert_eq!(s.hash, fixture().hash, "the edit keeps the stored hash");
    assert!(!s.hash_matches());
    assert!(s.sealed().hash_matches());
}

/// The hash does not depend on the key order or the layout of the input text.
#[test]
fn a25_hash_does_not_depend_on_input_layout() {
    let compact = serde_json::to_vec(&fixture_value()).unwrap(); // keys re-sorted by serde_json
    assert_ne!(compact.as_slice(), FIXTURE);
    assert_eq!(
        PolicySnapshot::from_json(&compact).unwrap().compute_hash(),
        fixture().compute_hash()
    );
    assert_eq!(
        PolicySnapshot::from_json(&fixture().to_json())
            .unwrap()
            .compute_hash(),
        fixture().compute_hash()
    );
}

// ---- strict parsing (08 section 3; contract 2.7, D6) ---------------------------------------

#[test]
fn from_json_rejects_an_unknown_field_at_every_level() {
    for ptr in [
        "",
        "/credential",
        "/filesystem",
        "/network",
        "/network/allow/0",
        "/shell",
        "/tools",
        "/subagents",
        "/limits",
        "/sources/0",
    ] {
        let r = parse_edited(|v| {
            let target = if ptr.is_empty() {
                &mut *v
            } else {
                v.pointer_mut(ptr).unwrap()
            };
            target
                .as_object_mut()
                .unwrap()
                .insert("unexpected".into(), json!(1));
        });
        assert!(r.is_err(), "unknown field accepted at {ptr:?}");
    }
}

#[test]
fn from_json_rejects_a_missing_field() {
    for key in [
        "schemaVersion",
        "id",
        "agentExecutionId",
        "createdAt",
        "hash",
        "sources",
        "submitterUserId",
        "isolation",
        "credential",
        "filesystem",
        "network",
        "shell",
        "tools",
        "secrets",
        "subagents",
        "limits",
    ] {
        let r = parse_edited(|v| {
            v.as_object_mut().unwrap().remove(key);
        });
        assert!(r.is_err(), "missing {key} accepted");
    }
    for (ptr, key) in [
        ("/limits", "maxEvents"),
        ("/limits", "wallClockSeconds"),
        ("/shell", "mode"),
        ("/network", "allowPlainHttp"),
        ("/filesystem", "deny"),
        ("/tools", "mcpServers"),
        ("/subagents", "maxDepth"),
    ] {
        let r = parse_edited(|v| {
            v.pointer_mut(ptr)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(key);
        });
        assert!(r.is_err(), "missing {ptr}/{key} accepted");
    }
}

/// 08 section 3, SR-04: `secrets` is always empty in P0 and Validating refuses any element.
#[test]
fn from_json_accepts_an_empty_secrets_array_only() {
    assert!(parse_edited(|v| put(v, "/secrets", json!([]))).is_ok());
    for bad in [
        json!(["x"]),
        json!([{}]),
        json!([{"ref": "7f3c2a10-5b1e-4c8d-9a47-2e6d0b9f1c99"}]),
        json!([null]),
        json!(null),
        json!({}),
        json!("[]"),
    ] {
        assert!(
            parse_edited(|v| put(v, "/secrets", bad.clone())).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn from_json_accepts_only_schema_version_1() {
    for bad in [json!(0), json!(2), json!(-1), json!("1"), json!(1.5)] {
        assert!(
            parse_edited(|v| put(v, "/schemaVersion", bad.clone())).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn from_json_checks_the_hash_format_not_its_value() {
    let ok = format!("sha256:{}", "0".repeat(64));
    assert!(parse_edited(|v| put(v, "/hash", json!(ok))).is_ok());
    for bad in [
        String::new(),
        "sha256:".to_owned(),
        "0".repeat(64),
        format!("sha256:{}", "0".repeat(63)),
        format!("sha256:{}", "0".repeat(65)),
        format!("sha256:{}", "A".repeat(64)),
        format!("sha256:{}g", "0".repeat(63)),
        format!("sha512:{}", "0".repeat(64)),
        format!(" sha256:{}", "0".repeat(64)),
    ] {
        assert!(
            parse_edited(|v| put(v, "/hash", json!(bad))).is_err(),
            "{bad:?}"
        );
    }
}

/// D6: `secretRef` exactly when `credential.mode = api-key` (08 section 3 and 4).
#[test]
fn from_json_ties_secret_ref_to_api_key_mode() {
    let uuid = "7f3c2a10-5b1e-4c8d-9a47-2e6d0b9f1c51";
    let cases = [
        ("api-key", Some(uuid), true),
        ("api-key", None, false),
        ("cli-login", None, true),
        ("cli-login", Some(uuid), false),
    ];
    for (mode, secret_ref, ok) in cases {
        let r = parse_edited(|v| {
            put(v, "/credential/mode", json!(mode));
            put(
                v,
                "/credential/secretRef",
                secret_ref.map_or(Value::Null, |s| json!(s)),
            );
        });
        assert_eq!(r.is_ok(), ok, "{mode} {secret_ref:?}");
    }
    // the daemon-facing text may leave `secretRef` out: it reads as null
    let r = parse_edited(|v| {
        put(v, "/credential/mode", json!("cli-login"));
        v["credential"].as_object_mut().unwrap().remove("secretRef");
    });
    assert!(r.is_ok());
}

/// D6: `repoAgentConfig = allow` forces `isolation = process` (08 section 4).
#[test]
fn from_json_ties_repo_agent_config_allow_to_process() {
    for (isolation, repo, ok) in [
        ("process", "allow", true),
        ("process", "ignore", true),
        ("container", "ignore", true),
        ("container", "allow", false),
    ] {
        let r = parse_edited(|v| {
            put(v, "/isolation", json!(isolation));
            put(v, "/filesystem/repoAgentConfig", json!(repo));
        });
        assert_eq!(r.is_ok(), ok, "{isolation} {repo}");
    }
}

/// D6: paths are absolute, have no `..`, no NUL and at most 4096 bytes.
#[test]
fn from_json_checks_filesystem_paths() {
    let longest = format!("/{}", "a".repeat(4095));
    let too_long = format!("/{}", "a".repeat(4096));
    assert_eq!(longest.len(), 4096);
    for key in ["readOnly", "deny"] {
        let ptr = format!("/filesystem/{key}");
        for (path, ok) in [
            ("/", true),
            ("/opt/data", true),
            (longest.as_str(), true),
            (too_long.as_str(), false),
            ("", false),
            ("opt/data", false),
            ("./opt", false),
            ("..", false),
            ("/..", false),
            ("/a/..", false),
            ("/a/../b", false),
            ("/a\u{0}b", false),
            ("C:\\data", false),
        ] {
            let r = parse_edited(|v| put(v, &ptr, json!([path])));
            assert_eq!(r.is_ok(), ok, "{key} {path:?}");
        }
    }
}

/// D28: a path has no control character (U+0000-U+001F, U+007F, U+0080-U+009F), no `"`, no
/// backslash and none of the bidi and direction marks U+200E, U+200F, U+202A-U+202E, U+2066-U+2069.
/// Each class is tried at its first, last and a middle code point, and the neighbours just outside
/// the range are accepted: the set is exactly the listed one, no wider.
#[test]
fn d28_paths_reject_control_quote_backslash_and_bidi_characters() {
    let rejected: Vec<char> = ('\u{0}'..='\u{1f}')
        .chain(['\u{7f}'])
        .chain('\u{80}'..='\u{9f}')
        .chain(['"', '\\', '\u{200e}', '\u{200f}'])
        .chain('\u{202a}'..='\u{202e}')
        .chain('\u{2066}'..='\u{2069}')
        .collect();
    let accepted = [
        ' ', '\'', '(', ')', ';', '/', '~', '\u{a0}', '\u{ff}', 'é', '😀', '\u{200b}', '\u{200c}',
        '\u{200d}', '\u{202f}', '\u{2065}', '\u{206a}',
    ];
    for key in ["readOnly", "deny"] {
        let ptr = format!("/filesystem/{key}");
        for c in &rejected {
            for path in [format!("/a{c}b"), format!("/{c}"), format!("/a/{c}")] {
                let r = parse_edited(|v| put(v, &ptr, json!([path])));
                assert!(
                    matches!(r, Err(PolicyError::Invalid(_))),
                    "{key}: U+{:04X} accepted in {path:?}: {r:?}",
                    *c as u32
                );
            }
        }
        for c in accepted {
            let path = format!("/a{c}b");
            let r = parse_edited(|v| put(v, &ptr, json!([path])));
            assert!(r.is_ok(), "{key}: U+{:04X} refused: {r:?}", c as u32);
        }
        // one bad path among good ones refuses the whole list
        let r = parse_edited(|v| put(v, &ptr, json!(["/ok", "/a\"b", "/also-ok"])));
        assert!(r.is_err(), "{key}");
    }
}

/// The attack of finding 11: a path that closes an SBPL string literal and adds a rule.
#[test]
fn d28_a_path_that_would_break_out_of_an_sbpl_string_is_refused() {
    for path in [
        "/x\")\n(allow file-write* (subpath \"/",
        "/x\") (allow file-write* (subpath \"/",
        "/x\\\"",
        "/x\\",
        "/tmp/ü\"q",
        "/srv/café/\"q\"\\x",
        "/x\u{202e}gpj.exe",
    ] {
        for ptr in ["/filesystem/readOnly", "/filesystem/deny"] {
            let r = parse_edited(|v| put(v, ptr, json!([path])));
            assert!(r.is_err(), "{ptr} accepted {path:?}");
        }
    }
    // non-ASCII text stays valid, as the fixture's own paths show
    assert!(parse_edited(|v| put(v, "/filesystem/deny", json!(["/tmp/üq"]))).is_ok());
    assert!(fixture().filesystem.deny.iter().any(|p| !p.is_ascii()));
}

/// D28: `tools.allow`, `tools.deny` and `mcpServers` match `^[a-z][a-z0-9_-]*(\.[a-z0-9_-]+)*$` and
/// are at most 128 bytes (03 section 3.3: a closed lowercase dotted vocabulary).
#[test]
fn d28_tool_and_mcp_names_follow_the_closed_dotted_vocabulary() {
    let long_ok = "a".repeat(128);
    let long_bad = "a".repeat(129);
    let dotted_ok = format!("{}.{}", "a".repeat(100), "b".repeat(27)); // 128 bytes
    let dotted_bad = format!("{}.{}", "a".repeat(100), "b".repeat(28)); // 129 bytes
    assert_eq!(dotted_ok.len(), 128);
    let cases: Vec<(&str, bool)> = vec![
        ("a", true),
        ("fs.read", true),
        ("shell.exec", true),
        ("platform.docs", true),
        ("platform.my-tool_1", true),
        ("platform-docs", true),
        ("srv-1", true),
        ("a.b.c.d", true),
        ("a.0", true),
        ("a.-", true),
        ("a-", true),
        ("a_", true),
        ("a0", true),
        (long_ok.as_str(), true),
        (dotted_ok.as_str(), true),
        (long_bad.as_str(), false),
        (dotted_bad.as_str(), false),
        ("", false),
        ("Fs.read", false),
        ("fs.Read", false),
        ("FS", false),
        ("1a", false),
        ("-a", false),
        ("_a", false),
        (".a", false),
        ("a.", false),
        ("a..b", false),
        (".", false),
        ("a b", false),
        (" a", false),
        ("a ", false),
        ("a\n", false),
        ("fs.read\n", false),
        ("a\nb", false),
        ("a\tb", false),
        ("a\u{0}b", false),
        ("a\u{202e}b", false),
        ("\u{202e}a", false),
        ("a\u{200f}", false),
        ("é", false),
        ("fs.réad", false),
        ("a:b", false),
        ("a/b", false),
        ("a\\b", false),
        ("a\"b", false),
        ("a*", false),
        ("*", false),
        ("a,b", false),
    ];
    for key in ["allow", "deny", "mcpServers"] {
        let ptr = format!("/tools/{key}");
        for (name, ok) in &cases {
            let r = parse_edited(|v| put(v, &ptr, json!([name])));
            assert_eq!(r.is_ok(), *ok, "tools.{key} {name:?}: {r:?}");
            if !ok {
                assert!(matches!(r, Err(PolicyError::Invalid(_))), "{key} {name:?}");
            }
            // a bad name next to good ones refuses the list
            if !ok {
                let r = parse_edited(|v| put(v, &ptr, json!(["fs.read", name, "fs.write"])));
                assert!(r.is_err(), "tools.{key} list with {name:?}");
            }
        }
        assert!(
            parse_edited(|v| put(v, &ptr, json!([]))).is_ok(),
            "{key} empty"
        );
    }
}

/// D6: a host is an exact lowercase DNS name or `*.` plus a suffix; ports are non-empty and non-zero.
#[test]
fn from_json_checks_network_allow() {
    for (host, ok) in [
        ("api.anthropic.com", true),
        ("*.example.com", true),
        ("localhost", true),
        ("a1-b2.example.org", true),
        ("", false),
        ("API.anthropic.com", false),
        ("a_b.example.com", false),
        ("*example.com", false),
        ("*.", false),
        ("exa mple.com", false),
        ("example.com/", false),
        ("example.com:443", false),
        ("a..b", false),
    ] {
        let r = parse_edited(|v| put(v, "/network/allow/0/host", json!(host)));
        assert_eq!(r.is_ok(), ok, "host {host:?}");
    }
    for (ports, ok) in [
        (json!([443]), true),
        (json!([1, 65535]), true),
        (json!([]), false),
        (json!([0]), false),
        (json!([443, 0]), false),
        (json!([65536]), false),
        (json!([-1]), false),
    ] {
        let r = parse_edited(|v| put(v, "/network/allow/0/ports", ports.clone()));
        assert_eq!(r.is_ok(), ok, "ports {ports}");
    }
    // an empty allow list is valid: only the baseline then applies
    assert!(parse_edited(|v| put(v, "/network/allow", json!([]))).is_ok());
}

#[test]
fn from_json_checks_shell_allow_argv() {
    assert!(parse_edited(|v| put(v, "/shell/allow", json!([]))).is_ok());
    for bad in [
        json!([[]]),
        json!([["git", ""]]),
        json!([[""]]),
        json!(["git status"]),
    ] {
        assert!(
            parse_edited(|v| put(v, "/shell/allow", bad.clone())).is_err(),
            "{bad}"
        );
    }
}

/// D6: integers are at most 2^53 - 1, where JCS and plain integers agree.
#[test]
fn from_json_limits_integers_to_2_pow_53_minus_1() {
    const MAX: u64 = (1 << 53) - 1;
    for key in [
        "wallClockSeconds",
        "toolCallTimeoutSeconds",
        "memoryMb",
        "maxProcesses",
        "cpuCores",
        "maxFileBytes",
        "maxEventBytes",
        "maxEvents",
        "maxArtifactBytes",
        "maxPolicyDenials",
    ] {
        let ptr = format!("/limits/{key}");
        assert!(
            parse_edited(|v| put(v, &ptr, json!(MAX))).is_ok(),
            "{key} at the limit"
        );
        assert!(
            parse_edited(|v| put(v, &ptr, json!(MAX + 1))).is_err(),
            "{key} above"
        );
        assert!(
            parse_edited(|v| put(v, &ptr, json!(0))).is_ok(),
            "{key} zero"
        );
        assert!(
            parse_edited(|v| put(v, &ptr, json!(-1))).is_err(),
            "{key} negative"
        );
        assert!(
            parse_edited(|v| put(v, &ptr, json!(1.5))).is_err(),
            "{key} float"
        );
    }
    assert!(parse_edited(|v| put(v, "/shell/approvalTimeoutSeconds", json!(MAX + 1))).is_err());
    assert!(parse_edited(|v| put(v, "/shell/approvalTimeoutSeconds", json!(MAX))).is_ok());
}

/// D6: a snapshot travels inside `DISPATCH_TASK`, and a command is at most 1 MiB (06 section 10).
#[test]
fn from_json_limits_the_document_to_1_mib() {
    let pad = |len: usize| {
        let mut bytes = FIXTURE.to_vec();
        assert!(bytes.len() < len);
        bytes.resize(len, b' '); // trailing whitespace is valid JSON
        bytes
    };
    assert!(PolicySnapshot::from_json(&pad(1 << 20)).is_ok());
    assert!(matches!(
        PolicySnapshot::from_json(&pad((1 << 20) + 1)),
        Err(PolicyError::TooLarge)
    ));
}

#[test]
fn from_json_rejects_malformed_json_without_panicking() {
    for bad in [
        "",
        "{",
        "[]",
        "null",
        "{}",
        "\"x\"",
        "{\"schemaVersion\":1}",
        "\u{feff}{}",
    ] {
        assert!(
            PolicySnapshot::from_json(bad.as_bytes()).is_err(),
            "{bad:?}"
        );
    }
    assert!(PolicySnapshot::from_json(&[0xff, 0xfe, 0x00]).is_err());
    assert!(PolicySnapshot::from_json(&FIXTURE[..FIXTURE.len() / 2]).is_err());
}

// ---- A-26: merge ---------------------------------------------------------------------------

fn strs(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn layer() -> PolicyLayer {
    PolicyLayer::default()
}

/// Allow lists intersect over the tiers that set them, by exact element (08 section 3, D5).
/// `x` is four distinct elements.
fn check_intersection<T: Ord + Clone + Debug>(
    x: [T; 4],
    set: impl Fn(&mut PolicyLayer, Vec<T>),
    get: impl Fn(&PolicyRules) -> Option<BTreeSet<T>>,
    name: &str,
) {
    let [a, b, c, d] = x;
    let tier = |items: Vec<T>| {
        let mut l = layer();
        set(&mut l, items);
        l
    };
    let want = |items: Vec<T>| Some(items.into_iter().collect::<BTreeSet<T>>());
    let m = |layers: &[PolicyLayer]| get(&merge(layers));

    // two tiers: the common elements
    let one = tier(vec![a.clone(), b.clone(), c.clone()]);
    let two = tier(vec![b.clone(), c.clone(), d.clone()]);
    assert_eq!(
        m(&[one.clone(), two.clone()]),
        want(vec![b.clone(), c.clone()]),
        "{name}"
    );
    // order of the tiers does not matter
    assert_eq!(
        m(&[two.clone(), one.clone()]),
        want(vec![b.clone(), c.clone()]),
        "{name}"
    );
    // a third tier narrows again
    let three = tier(vec![c.clone()]);
    assert_eq!(
        m(&[one.clone(), two.clone(), three.clone()]),
        want(vec![c.clone()]),
        "{name}"
    );
    // a tier that does not set the list does not constrain it
    assert_eq!(
        m(&[layer(), one.clone(), layer()]),
        want(vec![a.clone(), b.clone(), c.clone()]),
        "{name}: unset tier"
    );
    // no tier sets it: None (the caller applies the baseline), never "everything"
    assert_eq!(m(&[layer(), layer()]), None, "{name}: no tier");
    assert_eq!(m(&[]), None, "{name}: no layers");
    // disjoint: Some(empty), "nothing allowed", which differs from None
    let disjoint = m(&[tier(vec![a.clone()]), tier(vec![d.clone()])]);
    assert_eq!(disjoint, want(vec![]), "{name}: disjoint");
    assert!(disjoint.is_some());
    // a tier that sets an empty list allows nothing
    assert_eq!(
        m(&[one.clone(), tier(vec![])]),
        want(vec![]),
        "{name}: empty tier"
    );
    // a duplicate collapses
    assert_eq!(
        m(&[
            tier(vec![a.clone(), a.clone(), b.clone()]),
            tier(vec![a.clone()])
        ]),
        want(vec![a.clone()]),
        "{name}: duplicate"
    );
    // the result is never wider than any tier
    let merged = m(&[one.clone(), two.clone()]).unwrap();
    for t in [&one, &two] {
        let own = m(std::slice::from_ref(t)).unwrap();
        assert!(merged.is_subset(&own), "{name}");
    }
}

#[test]
fn a26_allow_lists_intersect() {
    check_intersection(
        ["fs.read", "fs.write", "shell.exec", "net.fetch"].map(str::to_owned),
        |l, v| l.tools_allow = Some(v),
        |r| r.tools_allow.clone(),
        "tools.allow",
    );
    check_intersection(
        ["/a", "/b", "/c", "/d"].map(str::to_owned),
        |l, v| l.read_only = Some(v),
        |r| r.read_only.clone(),
        "filesystem.readOnly",
    );
    check_intersection(
        ["srv-1", "srv-2", "srv-3", "srv-4"].map(str::to_owned),
        |l, v| l.mcp_servers = Some(v),
        |r| r.mcp_servers.clone(),
        "tools.mcpServers",
    );
    check_intersection(
        [
            strs(&["git", "status"]),
            strs(&["git", "diff"]),
            strs(&["ls", "-la"]),
            strs(&["pwd"]),
        ],
        |l, v| l.shell_allow = Some(v),
        |r| r.shell_allow.clone(),
        "shell.allow",
    );
    let na = |host: &str, ports: &[u16]| NetworkAllow {
        host: host.to_owned(),
        ports: ports.to_vec(),
    };
    check_intersection(
        [
            na("api.example.com", &[443]),
            na("b.example.com", &[443]),
            na("c.example.com", &[443, 8443]),
            na("d.example.com", &[80]),
        ],
        |l, v| l.network_allow = Some(v),
        |r| r.network_allow.clone(),
        "network.allow",
    );
}

/// D5: elements match exactly. A wildcard is not narrowed, and a different port list is a
/// different element, so the result is narrower, never wider.
#[test]
fn a26_allow_list_match_is_exact_never_wider() {
    let na = |host: &str, ports: &[u16]| NetworkAllow {
        host: host.to_owned(),
        ports: ports.to_vec(),
    };
    let tier = |items: Vec<NetworkAllow>| PolicyLayer {
        network_allow: Some(items),
        ..layer()
    };
    let r = merge(&[
        tier(vec![na("*.example.com", &[443])]),
        tier(vec![na("a.example.com", &[443])]),
    ]);
    assert_eq!(r.network_allow, Some(BTreeSet::new()));
    let r = merge(&[
        tier(vec![na("a.example.com", &[443])]),
        tier(vec![na("a.example.com", &[443, 8443])]),
    ]);
    assert_eq!(r.network_allow, Some(BTreeSet::new()));
    let r = merge(&[
        tier(vec![na("a.example.com", &[443])]),
        tier(vec![
            na("a.example.com", &[443]),
            na("b.example.com", &[443]),
        ]),
    ]);
    assert_eq!(
        r.network_allow,
        Some(BTreeSet::from([na("a.example.com", &[443])]))
    );
    // a shell argv is matched whole, not by prefix
    let shell = |argv: &[&str]| PolicyLayer {
        shell_allow: Some(vec![strs(argv)]),
        ..layer()
    };
    let r = merge(&[shell(&["git"]), shell(&["git", "status"])]);
    assert_eq!(r.shell_allow, Some(BTreeSet::new()));
}

/// D42: `merge` sorts and deduplicates the ports of every `network.allow` element before it
/// intersects, so the same host with the same ports in another order is the same element.
#[test]
fn a26_network_ports_match_in_any_order() {
    let na = |host: &str, ports: &[u16]| NetworkAllow {
        host: host.to_owned(),
        ports: ports.to_vec(),
    };
    let tier = |items: Vec<NetworkAllow>| PolicyLayer {
        network_allow: Some(items),
        ..layer()
    };
    let one = |set: &BTreeSet<NetworkAllow>| Some(set.clone());
    let want = BTreeSet::from([na("api.anthropic.com", &[443, 8443])]);

    let org = tier(vec![na("api.anthropic.com", &[443, 8443])]);
    let project = tier(vec![na("api.anthropic.com", &[8443, 443])]);
    assert_eq!(
        merge(&[org.clone(), project.clone()]).network_allow,
        one(&want)
    );
    assert_eq!(
        merge(&[project.clone(), org.clone()]).network_allow,
        one(&want)
    );

    // duplicates collapse, and an element is normalised in a single tier too
    let dup = tier(vec![na("api.anthropic.com", &[8443, 443, 8443, 443])]);
    assert_eq!(merge(&[org.clone(), dup.clone()]).network_allow, one(&want));
    assert_eq!(merge(std::slice::from_ref(&dup)).network_allow, one(&want));
    assert_eq!(
        merge(std::slice::from_ref(&project)).network_allow,
        one(&want)
    );

    // three tiers, three orders of the same ports
    let third = tier(vec![na("api.anthropic.com", &[8443, 443])]);
    let mixed = tier(vec![na("api.anthropic.com", &[443, 8443, 443])]);
    assert_eq!(merge(&[project, third, mixed]).network_allow, one(&want));

    // normalising never widens: a different set of ports stays a different element
    let other = |ports: &[u16]| tier(vec![na("api.anthropic.com", ports)]);
    for (a, b) in [
        (&[443, 8443][..], &[443][..]),
        (&[8443, 443][..], &[443][..]),
        (&[8443, 443][..], &[8443][..]),
        (&[8443, 443][..], &[443, 8444][..]),
        (&[8443, 443][..], &[443, 8443, 80][..]),
    ] {
        for (x, y) in [(a, b), (b, a)] {
            assert_eq!(
                merge(&[other(x), other(y)]).network_allow,
                Some(BTreeSet::new()),
                "{x:?} against {y:?}"
            );
        }
    }
    // the host still has to match exactly
    assert_eq!(
        merge(&[
            tier(vec![na("a.example.com", &[443, 8443])]),
            tier(vec![na("b.example.com", &[8443, 443])]),
        ])
        .network_allow,
        Some(BTreeSet::new())
    );
    // the validation of the snapshot does not change: unsorted ports are still a valid snapshot
    assert!(parse_edited(|v| put(v, "/network/allow/1/ports", json!([8443, 443]))).is_ok());
}

/// Deny lists union over every tier that sets them (and a tier that sets none adds nothing).
#[test]
fn a26_deny_lists_union() {
    let paths = |items: &[&str]| PolicyLayer {
        deny_paths: Some(strs(items)),
        ..layer()
    };
    let r = merge(&[paths(&["/a", "/b"]), paths(&["/b", "/c"]), layer()]);
    assert_eq!(
        r.deny_paths,
        BTreeSet::from(["/a", "/b", "/c"].map(str::to_owned))
    );
    let tools = |items: &[&str]| PolicyLayer {
        tools_deny: Some(strs(items)),
        ..layer()
    };
    let r = merge(&[tools(&["agent.delegate"]), tools(&["shell.exec"]), layer()]);
    assert_eq!(
        r.tools_deny,
        BTreeSet::from(["agent.delegate", "shell.exec"].map(str::to_owned))
    );
    // a deny of one tier is never lifted by another tier that allows the tool
    let allow = PolicyLayer {
        tools_allow: Some(strs(&["agent.delegate", "fs.read"])),
        ..layer()
    };
    let r = merge(&[tools(&["agent.delegate"]), allow]);
    assert!(r.tools_deny.contains("agent.delegate"));
    // no tier sets a deny list: empty, not None (a deny list has no baseline to fall back on)
    let r = merge(&[layer(), layer()]);
    assert!(r.deny_paths.is_empty() && r.tools_deny.is_empty());
}

/// Numeric limits take the minimum of the tiers that set them.
fn check_min<T: Ord + Copy + Debug>(
    set: impl Fn(&mut PolicyLayer, Option<T>),
    get: impl Fn(&PolicyRules) -> Option<T>,
    v: [T; 3], // three distinct values, v[0] < v[1] < v[2]
    zero: T,
    name: &str,
) {
    let [lo, mid, hi] = v;
    let tier = |x: Option<T>| {
        let mut l = layer();
        set(&mut l, x);
        l
    };
    let m = |layers: &[PolicyLayer]| get(&merge(layers));
    assert_eq!(
        m(&[tier(Some(hi)), tier(Some(lo)), tier(Some(mid))]),
        Some(lo),
        "{name}"
    );
    assert_eq!(
        m(&[tier(Some(lo)), tier(Some(mid)), tier(Some(hi))]),
        Some(lo),
        "{name}"
    );
    assert_eq!(m(&[tier(Some(mid)), tier(Some(hi))]), Some(mid), "{name}");
    // a tier that sets nothing does not constrain
    assert_eq!(
        m(&[tier(None), tier(Some(hi)), tier(None)]),
        Some(hi),
        "{name}: unset tier"
    );
    assert_eq!(m(&[tier(Some(hi))]), Some(hi), "{name}: one tier");
    // equal values
    assert_eq!(
        m(&[tier(Some(mid)), tier(Some(mid))]),
        Some(mid),
        "{name}: equal"
    );
    // zero is a limit, not "unset"
    assert_eq!(
        m(&[tier(Some(zero)), tier(Some(lo))]),
        Some(zero),
        "{name}: zero"
    );
    // nothing set: None, and the caller applies the 08 section 3 default
    assert_eq!(m(&[tier(None), tier(None)]), None, "{name}: none");
    assert_eq!(m(&[]), None, "{name}: no layers");
}

#[test]
fn a26_numeric_limits_take_the_minimum() {
    let v = [10u64, 20, 30];
    check_min(
        |l, x| l.limits.wall_clock_seconds = x,
        |r| r.limits.wall_clock_seconds,
        v,
        0,
        "wallClockSeconds",
    );
    check_min(
        |l, x| l.limits.tool_call_timeout_seconds = x,
        |r| r.limits.tool_call_timeout_seconds,
        v,
        0,
        "toolCallTimeoutSeconds",
    );
    check_min(
        |l, x| l.limits.memory_mb = x,
        |r| r.limits.memory_mb,
        v,
        0,
        "memoryMb",
    );
    check_min(
        |l, x| l.limits.max_processes = x,
        |r| r.limits.max_processes,
        v,
        0,
        "maxProcesses",
    );
    check_min(
        |l, x| l.limits.cpu_cores = x,
        |r| r.limits.cpu_cores,
        v,
        0,
        "cpuCores",
    );
    check_min(
        |l, x| l.limits.max_file_bytes = x,
        |r| r.limits.max_file_bytes,
        v,
        0,
        "maxFileBytes",
    );
    check_min(
        |l, x| l.limits.max_event_bytes = x,
        |r| r.limits.max_event_bytes,
        v,
        0,
        "maxEventBytes",
    );
    check_min(
        |l, x| l.limits.max_events = x,
        |r| r.limits.max_events,
        v,
        0,
        "maxEvents",
    );
    check_min(
        |l, x| l.limits.max_artifact_bytes = x,
        |r| r.limits.max_artifact_bytes,
        v,
        0,
        "maxArtifactBytes",
    );
    check_min(
        |l, x| l.limits.max_policy_denials = x,
        |r| r.limits.max_policy_denials,
        v,
        0,
        "maxPolicyDenials",
    );
    check_min(
        |l, x| l.approval_timeout_seconds = x,
        |r| r.approval_timeout_seconds,
        v,
        0,
        "shell.approvalTimeoutSeconds",
    );
    check_min(
        |l, x| l.subagents_max_depth = x,
        |r| r.subagents_max_depth,
        [1u32, 2, 3],
        0,
        "subagents.maxDepth",
    );
}

/// A boolean that loosens is `true` only when every tier that sets it says `true` (08 section 3).
fn check_loosening(
    set: impl Fn(&mut PolicyLayer, Option<bool>),
    get: impl Fn(&PolicyRules) -> Option<bool>,
    name: &str,
) {
    let tier = |x: Option<bool>| {
        let mut l = layer();
        set(&mut l, x);
        l
    };
    let m = |xs: &[Option<bool>]| {
        let layers: Vec<_> = xs.iter().map(|x| tier(*x)).collect();
        get(&merge(&layers))
    };
    let (t, f, u) = (Some(true), Some(false), None);
    assert_eq!(m(&[t, t, t]), t, "{name}: every tier true");
    assert_eq!(m(&[t]), t, "{name}: one tier true");
    // true in one tier and unset in the others gives Some(true) (D5)
    assert_eq!(m(&[t, u, u]), t, "{name}: true, unset, unset");
    assert_eq!(m(&[u, u, t]), t, "{name}: unset, unset, true");
    // organization false and project true gives Some(false), in either order
    assert_eq!(m(&[f, t]), f, "{name}: org false, project true");
    assert_eq!(m(&[t, f]), f, "{name}: org true, project false");
    assert_eq!(m(&[t, t, f]), f, "{name}: one false among trues");
    assert_eq!(m(&[u, f, t]), f, "{name}: false with unset");
    assert_eq!(m(&[f, f]), f, "{name}: every tier false");
    assert_eq!(m(&[f]), f, "{name}: one tier false");
    // nothing set: None; the caller fills the baseline `false` (D5)
    assert_eq!(m(&[u, u]), u, "{name}: unset");
    assert_eq!(m(&[]), u, "{name}: no layers");
}

#[test]
fn a26_booleans_loosen_only_when_every_tier_allows() {
    check_loosening(
        |l, x| l.allow_ip_literals = x,
        |r| r.allow_ip_literals,
        "network.allowIpLiterals",
    );
    check_loosening(
        |l, x| l.allow_private_ranges = x,
        |r| r.allow_private_ranges,
        "network.allowPrivateRanges",
    );
    check_loosening(
        |l, x| l.allow_plain_http = x,
        |r| r.allow_plain_http,
        "network.allowPlainHttp",
    );
    check_loosening(
        |l, x| l.subagents_allowed = x,
        |r| r.subagents_allowed,
        "subagents.allowed",
    );
    // repoAgentConfig loosens like a boolean: `allow` is `true`, `ignore` is `false` (D5)
    let tier = |x: Option<RepoAgentConfig>| PolicyLayer {
        repo_agent_config: x,
        ..layer()
    };
    let m = |xs: &[Option<RepoAgentConfig>]| {
        let layers: Vec<_> = xs.iter().map(|x| tier(*x)).collect();
        merge(&layers).repo_agent_config
    };
    let (a, i) = (Some(RepoAgentConfig::Allow), Some(RepoAgentConfig::Ignore));
    assert_eq!(m(&[a, a]), a);
    assert_eq!(m(&[a, None, None]), a);
    assert_eq!(m(&[a, i]), i);
    assert_eq!(m(&[i, a]), i);
    assert_eq!(m(&[i]), i);
    assert_eq!(m(&[None, None]), None);
    assert_eq!(m(&[]), None);
}

/// D5: `shell.mode` takes the most restrictive value: deny over allowlist over approval.
#[test]
fn a26_shell_mode_is_the_most_restrictive() {
    use ShellMode::{Allowlist, Approval, Deny};
    let tier = |x: Option<ShellMode>| PolicyLayer {
        shell_mode: x,
        ..layer()
    };
    let m = |xs: &[Option<ShellMode>]| {
        let layers: Vec<_> = xs.iter().map(|x| tier(*x)).collect();
        merge(&layers).shell_mode
    };
    // rank in the doc: deny (no shell) > allowlist (violation outside the list) > approval (asks a human)
    let rank = |s: ShellMode| match s {
        Deny => 3,
        Allowlist => 2,
        Approval => 1,
    };
    let modes = [Deny, Allowlist, Approval];
    for a in modes {
        assert_eq!(m(&[Some(a)]), Some(a));
        assert_eq!(m(&[Some(a), None]), Some(a), "unset tier");
        for b in modes {
            let want = if rank(a) >= rank(b) { a } else { b };
            assert_eq!(m(&[Some(a), Some(b)]), Some(want), "{a:?} {b:?}");
            for c in modes {
                let best = [a, b, c].into_iter().max_by_key(|s| rank(*s)).unwrap();
                assert_eq!(
                    m(&[Some(a), Some(b), Some(c)]),
                    Some(best),
                    "{a:?} {b:?} {c:?}"
                );
            }
        }
    }
    assert_eq!(m(&[Some(Approval), Some(Allowlist)]), Some(Allowlist));
    assert_eq!(
        m(&[Some(Allowlist), Some(Deny), Some(Approval)]),
        Some(Deny)
    );
    assert_eq!(m(&[None, None]), None);
    assert_eq!(m(&[]), None);
}

/// No layers: nothing is set, every list is "no tier set" and every deny list is empty.
#[test]
fn a26_no_layers_constrain_nothing() {
    assert_eq!(merge(&[]), PolicyRules::default());
    assert_eq!(merge(&[layer(), layer(), layer()]), PolicyRules::default());
}

/// A realistic five-tier stack (org, workspace, project, agent, task): the merge does not depend
/// on the order of the layers, and the result is the intersection, union, minimum and
/// restriction of the tiers.
#[test]
fn a26_five_tiers_merge_and_ignore_order() {
    let org = PolicyLayer {
        tools_allow: Some(strs(&[
            "fs.read",
            "fs.write",
            "shell.exec",
            "agent.delegate",
        ])),
        tools_deny: Some(strs(&["net.raw"])),
        deny_paths: Some(strs(&["/etc"])),
        allow_plain_http: Some(false),
        allow_ip_literals: Some(true),
        shell_mode: Some(ShellMode::Approval),
        repo_agent_config: Some(RepoAgentConfig::Allow),
        approval_timeout_seconds: Some(900),
        subagents_allowed: Some(true),
        subagents_max_depth: Some(2),
        limits: wb_domain::policy::LimitsLayer {
            memory_mb: Some(8192),
            max_processes: Some(512),
            ..Default::default()
        },
        ..layer()
    };
    let workspace = PolicyLayer {
        tools_allow: Some(strs(&["fs.read", "fs.write", "shell.exec"])),
        deny_paths: Some(strs(&["/root"])),
        allow_ip_literals: Some(true),
        limits: wb_domain::policy::LimitsLayer {
            memory_mb: Some(4096),
            ..Default::default()
        },
        ..layer()
    };
    let project = PolicyLayer {
        tools_allow: Some(strs(&["fs.read", "shell.exec", "net.fetch"])),
        tools_deny: Some(strs(&["shell.exec"])),
        shell_mode: Some(ShellMode::Allowlist),
        allow_plain_http: Some(true),
        repo_agent_config: Some(RepoAgentConfig::Allow),
        approval_timeout_seconds: Some(600),
        limits: wb_domain::policy::LimitsLayer {
            max_processes: Some(128),
            ..Default::default()
        },
        ..layer()
    };
    let agent = PolicyLayer {
        tools_allow: Some(strs(&["fs.read", "shell.exec"])),
        allow_ip_literals: Some(false),
        subagents_max_depth: Some(1),
        ..layer()
    };
    let task = PolicyLayer {
        limits: wb_domain::policy::LimitsLayer {
            memory_mb: Some(2048),
            ..Default::default()
        },
        ..layer()
    };
    let tiers = [org, workspace, project, agent, task];
    let r = merge(&tiers);
    assert_eq!(
        r.tools_allow,
        Some(BTreeSet::from(["fs.read", "shell.exec"].map(str::to_owned)))
    );
    assert_eq!(
        r.tools_deny,
        BTreeSet::from(["net.raw", "shell.exec"].map(str::to_owned))
    );
    assert_eq!(
        r.deny_paths,
        BTreeSet::from(["/etc", "/root"].map(str::to_owned))
    );
    assert_eq!(r.shell_mode, Some(ShellMode::Allowlist));
    assert_eq!(r.allow_plain_http, Some(false)); // org false, project true
    assert_eq!(r.allow_ip_literals, Some(false)); // agent false
    assert_eq!(r.repo_agent_config, Some(RepoAgentConfig::Allow)); // every tier that sets it
    assert_eq!(r.approval_timeout_seconds, Some(600));
    assert_eq!(r.subagents_allowed, Some(true));
    assert_eq!(r.subagents_max_depth, Some(1));
    assert_eq!(r.limits.memory_mb, Some(2048));
    assert_eq!(r.limits.max_processes, Some(128));
    assert_eq!(r.limits.cpu_cores, None);
    assert_eq!(r.read_only, None);
    assert_eq!(r.network_allow, None);

    // every order of the five tiers gives the same result
    let mut idx: Vec<usize> = (0..tiers.len()).collect();
    let mut checked = 0;
    permute(&mut idx, 0, &mut |order| {
        let layers: Vec<PolicyLayer> = order.iter().map(|&i| tiers[i].clone()).collect();
        assert_eq!(merge(&layers), r, "order {order:?}");
        checked += 1;
    });
    assert_eq!(checked, 120);
}

fn permute(items: &mut Vec<usize>, k: usize, f: &mut impl FnMut(&[usize])) {
    if k == items.len() {
        f(items);
        return;
    }
    for i in k..items.len() {
        items.swap(k, i);
        permute(items, k + 1, f);
        items.swap(k, i);
    }
}

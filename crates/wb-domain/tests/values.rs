//! Q-02, A-16 and A-17 (WB-001): the value types of `docs/specs/WB-001-tasks.md` section 2.3.
//!
//! The expected strings come from the spec text: `personal`/`shared`, `process`/`container`,
//! `cli-login`/`api-key`, and the `AgentFrameworkId` rule `^[a-z][a-z0-9-]{0,62}$` (OQ-12).

use std::collections::BTreeSet;

use wb_domain::values::{AgentFrameworkId, CredentialMode, IsolationProfile, NodeKind};

/// Strings that no value enum accepts. Valid strings of the other enums are in here on purpose.
const NOT_ANY_VALUE: &[&str] = &[
    "",
    " ",
    "Personal",
    "PERSONAL",
    "Shared",
    "personal ",
    " personal",
    "personal\n",
    "personal\0",
    "shared\t",
    "person",
    "sharedd",
    "Process",
    "CONTAINER",
    "process ",
    "containers",
    "Cli-Login",
    "cli_login",
    "cliLogin",
    "cli login",
    "api_key",
    "apikey",
    "ApiKey",
    "api-key ",
    "null",
    "0",
    // Cyrillic small ie U+0435 inside "personal"
    "p\u{435}rsonal",
];

fn set(v: Vec<&'static str>) -> BTreeSet<&'static str> {
    v.into_iter().collect()
}

// ---- A-16 ----------------------------------------------------------------------------------

#[test]
fn a16_node_kind_values() {
    assert_eq!(
        set(NodeKind::ALL.iter().map(|v| v.as_str()).collect()),
        set(vec!["personal", "shared"])
    );
    assert_eq!(NodeKind::ALL.len(), 2);
    for (text, v) in [
        ("personal", NodeKind::Personal),
        ("shared", NodeKind::Shared),
    ] {
        assert_eq!(v.as_str(), text);
        assert_eq!(v.to_string(), text);
        assert_eq!(serde_json::to_string(&v).unwrap(), format!("\"{text}\""));
        assert_eq!(text.parse::<NodeKind>().unwrap(), v);
        assert_eq!(
            serde_json::from_str::<NodeKind>(&format!("\"{text}\"")).unwrap(),
            v
        );
    }
}

#[test]
fn a16_isolation_profile_values() {
    assert_eq!(
        set(IsolationProfile::ALL.iter().map(|v| v.as_str()).collect()),
        set(vec!["process", "container"])
    );
    assert_eq!(IsolationProfile::ALL.len(), 2);
    for (text, v) in [
        ("process", IsolationProfile::Process),
        ("container", IsolationProfile::Container),
    ] {
        assert_eq!(v.as_str(), text);
        assert_eq!(v.to_string(), text);
        assert_eq!(serde_json::to_string(&v).unwrap(), format!("\"{text}\""));
        assert_eq!(text.parse::<IsolationProfile>().unwrap(), v);
        assert_eq!(
            serde_json::from_str::<IsolationProfile>(&format!("\"{text}\"")).unwrap(),
            v
        );
    }
}

#[test]
fn a16_credential_mode_values() {
    assert_eq!(
        set(CredentialMode::ALL.iter().map(|v| v.as_str()).collect()),
        set(vec!["cli-login", "api-key"])
    );
    assert_eq!(CredentialMode::ALL.len(), 2);
    for (text, v) in [
        ("cli-login", CredentialMode::CliLogin),
        ("api-key", CredentialMode::ApiKey),
    ] {
        assert_eq!(v.as_str(), text);
        assert_eq!(v.to_string(), text);
        assert_eq!(serde_json::to_string(&v).unwrap(), format!("\"{text}\""));
        assert_eq!(text.parse::<CredentialMode>().unwrap(), v);
        assert_eq!(
            serde_json::from_str::<CredentialMode>(&format!("\"{text}\"")).unwrap(),
            v
        );
    }
}

#[test]
fn a16_any_other_string_is_rejected_by_every_value_enum() {
    for bad in NOT_ANY_VALUE {
        assert!(bad.parse::<NodeKind>().is_err(), "NodeKind {bad:?}");
        assert!(
            bad.parse::<IsolationProfile>().is_err(),
            "IsolationProfile {bad:?}"
        );
        assert!(
            bad.parse::<CredentialMode>().is_err(),
            "CredentialMode {bad:?}"
        );
        let json = serde_json::to_string(bad).unwrap();
        assert!(serde_json::from_str::<NodeKind>(&json).is_err(), "{json}");
        assert!(
            serde_json::from_str::<IsolationProfile>(&json).is_err(),
            "{json}"
        );
        assert!(
            serde_json::from_str::<CredentialMode>(&json).is_err(),
            "{json}"
        );
    }
}

#[test]
fn a16_a_valid_string_of_another_enum_is_rejected() {
    for other in ["process", "container", "cli-login", "api-key"] {
        assert!(other.parse::<NodeKind>().is_err(), "{other}");
    }
    for other in ["personal", "shared", "cli-login", "api-key"] {
        assert!(other.parse::<IsolationProfile>().is_err(), "{other}");
    }
    for other in ["personal", "shared", "process", "container"] {
        assert!(other.parse::<CredentialMode>().is_err(), "{other}");
    }
}

#[test]
fn a16_json_that_is_not_a_string_is_rejected() {
    for json in ["1", "0", "true", "null", "[\"personal\"]", "{}"] {
        assert!(serde_json::from_str::<NodeKind>(json).is_err(), "{json}");
        assert!(
            serde_json::from_str::<IsolationProfile>(json).is_err(),
            "{json}"
        );
        assert!(
            serde_json::from_str::<CredentialMode>(json).is_err(),
            "{json}"
        );
    }
}

#[test]
fn a16_the_parse_error_does_not_echo_untrusted_input() {
    let secret = "S3CR3T-input-xyz";
    let msgs = [
        secret.parse::<NodeKind>().unwrap_err().to_string(),
        secret.parse::<IsolationProfile>().unwrap_err().to_string(),
        secret.parse::<CredentialMode>().unwrap_err().to_string(),
        AgentFrameworkId::parse(secret).unwrap_err().to_string(),
    ];
    for m in msgs {
        assert!(!m.contains(secret), "{m}");
    }
}

// ---- A-17 ----------------------------------------------------------------------------------

/// The seven ids of A-39 (the value list of `docs/p0/07` section 3.3).
const SEEDED: &[&str] = &[
    "claude-code",
    "codex",
    "custom",
    "native",
    "langgraph",
    "crewai",
    "openai-agents",
];

/// `^[a-z][a-z0-9-]{0,62}$`, written out by hand and byte by byte, as the reference.
fn matches_rule(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 63 {
        return false;
    }
    if !b[0].is_ascii_lowercase() {
        return false;
    }
    b[1..]
        .iter()
        .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

#[test]
fn a17_the_seven_seeded_ids_parse() {
    for id in SEEDED {
        let parsed = AgentFrameworkId::parse(id).unwrap();
        assert_eq!(parsed.as_str(), *id);
        assert_eq!(parsed.to_string(), *id);
        assert_eq!(id.parse::<AgentFrameworkId>().unwrap(), parsed);
        assert_eq!(serde_json::to_string(&parsed).unwrap(), format!("\"{id}\""));
        assert_eq!(
            serde_json::from_str::<AgentFrameworkId>(&format!("\"{id}\"")).unwrap(),
            parsed
        );
    }
}

#[test]
fn a17_accepted_strings() {
    let sixty_three = format!("a{}", "b".repeat(62));
    assert_eq!(sixty_three.len(), 63);
    for ok in [
        "a",
        "z",
        "a0",
        "a9z",
        "a-",
        "a--b",
        "ab-cd-ef",
        "a1-2-3",
        &sixty_three,
        &format!("a{}", "-".repeat(62)),
        &format!("a{}", "9".repeat(62)),
    ] {
        assert!(AgentFrameworkId::parse(ok).is_ok(), "{ok:?}");
        assert!(matches_rule(ok), "reference {ok:?}");
    }
}

#[test]
fn a17_rejected_strings() {
    let sixty_four = format!("a{}", "b".repeat(63));
    assert_eq!(sixty_four.len(), 64);
    let long = "a".repeat(200);
    for bad in [
        // empty
        "",
        // uppercase
        "Claude",
        "cLaude",
        "claudE",
        "CLAUDE-CODE",
        // leading digit and leading hyphen
        "1abc",
        "0",
        "-abc",
        "-",
        // whitespace, also trailing newline (the `$` trap of a regex)
        "abc ",
        " abc",
        "ab c",
        "abc\n",
        "abc\t",
        "\nabc",
        // characters outside the class
        "ab_c",
        "ab.c",
        "ab/c",
        "ab:c",
        "a\0b",
        "caf\u{e9}",
        "a\u{435}",
        "ab\u{ff0d}c",
        // a string longer than the limit
        &sixty_four,
        &long,
    ] {
        assert!(AgentFrameworkId::parse(bad).is_err(), "{bad:?}");
        assert!(bad.parse::<AgentFrameworkId>().is_err(), "{bad:?}");
        let json = serde_json::to_string(bad).unwrap();
        assert!(
            serde_json::from_str::<AgentFrameworkId>(&json).is_err(),
            "{json}"
        );
        assert!(!matches_rule(bad), "reference {bad:?}");
    }
}

#[test]
fn a17_length_boundary_is_63_accepted_and_64_rejected() {
    for len in 0..=70usize {
        for tail in ['b', '7', '-'] {
            let s = if len == 0 {
                String::new()
            } else {
                format!("a{}", tail.to_string().repeat(len - 1))
            };
            let want = (1..=63).contains(&len);
            assert_eq!(
                AgentFrameworkId::parse(&s).is_ok(),
                want,
                "len {len} {tail}"
            );
        }
    }
}

/// Every string up to three characters over an alphabet that holds each class of the rule and
/// the usual traps, against the hand-written reference.
#[test]
fn a17_parse_equals_the_rule_for_all_short_strings() {
    let alphabet = [
        "a", "z", "0", "9", "-", "_", "A", " ", "\n", "\u{e9}", "\0", ".",
    ];
    let mut inputs = vec![String::new()];
    let mut frontier = vec![String::new()];
    for _ in 0..3 {
        let mut next = Vec::new();
        for prefix in &frontier {
            for sym in alphabet {
                next.push(format!("{prefix}{sym}"));
            }
        }
        inputs.extend(next.iter().cloned());
        frontier = next;
    }
    assert_eq!(inputs.len(), 1 + 12 + 144 + 1728);
    let mut accepted = 0;
    for s in &inputs {
        let got = AgentFrameworkId::parse(s).is_ok();
        assert_eq!(got, matches_rule(s), "{s:?}");
        accepted += usize::from(got);
    }
    assert!(accepted > 0 && accepted < inputs.len());
}

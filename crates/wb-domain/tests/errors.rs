//! Q-02, A-18 (WB-001): the error catalogue of `docs/p0/09` section 1 against `ErrorCode` and
//! `retry_class`.
//!
//! The table below is transcribed from the table of 09 section 1 (one row per code; a row with
//! several codes is split), not from `error.rs`.

use std::collections::{BTreeMap, BTreeSet};

use wb_domain::error::{ErrorCode, RetryClass};

use RetryClass::{AgentReasoning, Framework, Infrastructure, NotApplicable, Policy, Validation};

/// (code, class), in the order of the 09 section 1 table.
const TABLE: &[(&str, RetryClass)] = &[
    ("platform.unavailable", Infrastructure),
    ("node.unreachable", Infrastructure),
    ("lease.expired", Infrastructure),
    ("worker.crashed", Infrastructure),
    ("worker.spawn_failed", Infrastructure),
    ("worker.orphaned", Infrastructure),
    ("sandbox.setup_failed", Infrastructure),
    ("input.invalid", Framework),
    ("protocol.error", Framework),
    ("credential.unavailable", Framework),
    ("runtime.unavailable", Framework),
    ("framework.crashed", Framework),
    ("provider.unavailable", Infrastructure),
    ("tool.timeout", Framework),
    ("limit.wall_clock", Framework),
    ("spool.full", Infrastructure),
    ("artifact.integrity", Infrastructure),
    ("artifact.lost", Infrastructure),
    ("node.shutdown", Infrastructure),
    // 09: "khong ap dung": audit and metric codes that never attach to an execution
    ("event.integrity", NotApplicable),
    ("event.quarantined", NotApplicable),
    ("policy.revoked", Policy),
    ("policy.violation", Policy),
    ("policy.unsupported", Policy),
    ("limit.memory", Policy),
    ("limit.processes", Policy),
    ("limit.output", Policy),
    ("agent.no_result", AgentReasoning),
    ("agent.output_invalid", AgentReasoning),
    ("evidence.missing", AgentReasoning),
    // 09: errors of a run (05 R4, `workflow_run.failure`), never of an execution
    ("validation.definition", Validation),
    ("validation.policy_ceiling", Validation),
    ("validation.credential_mode", Validation),
    ("validation.submitter", Validation),
];

fn all_strings() -> Vec<&'static str> {
    ErrorCode::ALL.iter().map(|c| c.as_str()).collect()
}

#[test]
fn a18_the_transcription_has_34_distinct_codes() {
    let codes: BTreeSet<&str> = TABLE.iter().map(|(c, _)| *c).collect();
    assert_eq!(TABLE.len(), 34);
    assert_eq!(codes.len(), 34, "the transcription repeats a code");
}

#[test]
fn a18_error_code_all_equals_the_09_table() {
    let have = all_strings();
    let have_set: BTreeSet<&str> = have.iter().copied().collect();
    assert_eq!(have.len(), have_set.len(), "ALL repeats a code: {have:?}");
    let want: BTreeSet<&str> = TABLE.iter().map(|(c, _)| *c).collect();
    let extra: Vec<_> = have_set.difference(&want).collect();
    let missing: Vec<_> = want.difference(&have_set).collect();
    assert!(
        extra.is_empty() && missing.is_empty(),
        "ErrorCode::ALL has {extra:?} that 09 does not, and lacks {missing:?}"
    );
    assert_eq!(ErrorCode::ALL.len(), 34);
}

#[test]
fn a18_each_code_maps_to_the_class_of_the_09_table() {
    for (code, class) in TABLE {
        let parsed: ErrorCode = code
            .parse()
            .unwrap_or_else(|_| panic!("{code} does not parse"));
        assert_eq!(parsed.as_str(), *code);
        assert_eq!(parsed.retry_class(), *class, "{code}");
        assert_eq!(parsed.to_string(), *code);
    }
}

#[test]
fn a18_each_code_has_exactly_one_class() {
    // the catalogue function is total and single-valued: group ALL by class and count
    let mut by_class: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for c in ErrorCode::ALL {
        by_class
            .entry(c.retry_class().as_str())
            .or_default()
            .push(c.as_str());
    }
    let total: usize = by_class.values().map(Vec::len).sum();
    assert_eq!(total, ErrorCode::ALL.len());
    let counts: BTreeMap<&str, usize> = by_class.iter().map(|(k, v)| (*k, v.len())).collect();
    // 12 infrastructure, 7 framework, 3 agent_reasoning, 6 policy, 2 not applicable, 4 validation;
    // testing none
    assert_eq!(counts.get("infrastructure"), Some(&12));
    assert_eq!(counts.get("framework"), Some(&7));
    assert_eq!(counts.get("agent_reasoning"), Some(&3));
    assert_eq!(counts.get("policy"), Some(&6));
    assert_eq!(counts.get("not_applicable"), Some(&2));
    assert_eq!(counts.get("validation"), Some(&4));
    assert_eq!(
        counts.get("testing"),
        None,
        "no code of class testing in P0"
    );
    assert_eq!(counts.values().sum::<usize>(), 34);
}

#[test]
fn a18_class_names_are_the_09_names() {
    assert_eq!(Infrastructure.as_str(), "infrastructure");
    assert_eq!(Framework.as_str(), "framework");
    assert_eq!(AgentReasoning.as_str(), "agent_reasoning");
    assert_eq!(RetryClass::Testing.as_str(), "testing");
    assert_eq!(Policy.as_str(), "policy");
    assert_eq!(Validation.as_str(), "validation");
    assert!(
        ErrorCode::ALL
            .iter()
            .all(|c| c.retry_class() != RetryClass::Testing),
        "testing has no code in P0"
    );
}

/// 09 section 1, last paragraph: a task override cannot open the `policy` class, whose codes are
/// `policy.*` and `limit.memory`, `limit.processes`, `limit.output`. `limit.wall_clock` is not
/// among them.
#[test]
fn a18_the_policy_class_is_policy_dot_star_and_three_limits() {
    let policy: BTreeSet<&str> = ErrorCode::ALL
        .iter()
        .filter(|c| c.retry_class() == Policy)
        .map(|c| c.as_str())
        .collect();
    let want: BTreeSet<&str> = [
        "policy.revoked",
        "policy.violation",
        "policy.unsupported",
        "limit.memory",
        "limit.processes",
        "limit.output",
    ]
    .into();
    assert_eq!(policy, want);
    assert!(
        ErrorCode::ALL
            .iter()
            .filter(|c| c.as_str().starts_with("policy."))
            .all(|c| c.retry_class() == Policy)
    );
    assert_eq!(
        "limit.wall_clock"
            .parse::<ErrorCode>()
            .unwrap()
            .retry_class(),
        Framework
    );
}

/// 09 section 1: the catalogue has exactly four `validation.*` codes (05 R4). Any other word of
/// that group is refused, like every unknown code (D11, WB-001 W2).
#[test]
fn a18_unknown_codes_are_rejected() {
    let validation: BTreeSet<&str> = all_strings()
        .into_iter()
        .filter(|c| c.starts_with("validation."))
        .collect();
    assert_eq!(
        validation,
        BTreeSet::from([
            "validation.definition",
            "validation.policy_ceiling",
            "validation.credential_mode",
            "validation.submitter"
        ])
    );
    for good in [
        "validation.definition",
        "validation.policy_ceiling",
        "validation.credential_mode",
        "validation.submitter",
    ] {
        assert!(good.parse::<ErrorCode>().is_ok(), "{good:?}");
    }
    for bad in [
        "",
        "validation.cycle",
        "validation.policy",
        "validation",
        "validation.",
        "validation.credential",
        "validation.definitions",
        "validation.definition ",
        "validation.Definition",
        "validation.policy-ceiling",
        "validation.submittal",
        "validation.submitters",
        "validation.submit",
        "validation.submitter.extra",
        "policy",
        "worker",
        "Policy.Revoked",
        "POLICY.REVOKED",
        "policy.revoked ",
        " policy.revoked",
        "policy.revoked\n",
        "policy-revoked",
        "policy_revoked",
        "policy.unknown",
        "lease.expired.extra",
    ] {
        assert!(bad.parse::<ErrorCode>().is_err(), "{bad:?}");
        let json = serde_json::to_string(bad).unwrap();
        assert!(serde_json::from_str::<ErrorCode>(&json).is_err(), "{json}");
    }
}

#[test]
fn a18_serde_uses_the_dotted_string() {
    for (code, _) in TABLE {
        let parsed: ErrorCode = code.parse().unwrap();
        assert_eq!(
            serde_json::to_string(&parsed).unwrap(),
            format!("\"{code}\"")
        );
        assert_eq!(
            serde_json::from_str::<ErrorCode>(&format!("\"{code}\"")).unwrap(),
            parsed
        );
    }
}

/// 09 section 1: "dang `nhom.ten`", lowercase.
#[test]
fn a18_every_code_is_lowercase_group_dot_name() {
    for code in all_strings() {
        let (group, name) = code.split_once('.').expect("group.name");
        for part in [group, name] {
            assert!(
                part.as_bytes()[0].is_ascii_lowercase()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                "{code}"
            );
        }
        assert!(!name.contains('.'), "{code}");
    }
}

/// D34 (WB-001 section 10), 05 section 6.2 and 09 section 1, column "Retry mac dinh": the
/// catalogue lookup yields a class and a retry flag. Transcribed from the 09 table, one row per
/// code. `true` for "co", "co (node khac)", "co, ton trong retry-after neu co" and "theo muc 05
/// 6.3, 8" (`node.unreachable`, `lease.expired`); `false` for "trong suot" (`platform.unavailable`),
/// "khong", "khong tu dong" (`artifact.*`) and "khong bao gio" (class `policy`).
const RETRY_BY_DEFAULT: &[(&str, bool)] = &[
    ("platform.unavailable", false),
    ("node.unreachable", true),
    ("lease.expired", true),
    ("worker.crashed", true),
    ("worker.spawn_failed", true),
    ("worker.orphaned", true),
    ("sandbox.setup_failed", true),
    ("input.invalid", false),
    ("protocol.error", false),
    ("credential.unavailable", false),
    ("runtime.unavailable", true),
    ("framework.crashed", true),
    ("provider.unavailable", true),
    ("tool.timeout", true),
    ("limit.wall_clock", false),
    ("spool.full", true),
    ("artifact.integrity", false),
    ("artifact.lost", false),
    ("node.shutdown", true),
    ("event.integrity", false),
    ("event.quarantined", false),
    ("policy.revoked", false),
    ("policy.violation", false),
    ("policy.unsupported", false),
    ("limit.memory", false),
    ("limit.processes", false),
    ("limit.output", false),
    ("agent.no_result", true),
    ("agent.output_invalid", true),
    ("evidence.missing", true),
    ("validation.definition", false),
    ("validation.policy_ceiling", false),
    ("validation.credential_mode", false),
    ("validation.submitter", false),
];

#[test]
fn d34_the_flag_transcription_covers_the_same_34_codes_as_the_class_table() {
    let flags: BTreeSet<&str> = RETRY_BY_DEFAULT.iter().map(|(c, _)| *c).collect();
    let classes: BTreeSet<&str> = TABLE.iter().map(|(c, _)| *c).collect();
    assert_eq!(RETRY_BY_DEFAULT.len(), 34);
    assert_eq!(flags.len(), 34, "the transcription repeats a code");
    assert_eq!(flags, classes);
}

#[test]
fn d34_each_code_has_the_retry_flag_of_the_09_column() {
    for (code, want) in RETRY_BY_DEFAULT {
        let parsed: ErrorCode = code
            .parse()
            .unwrap_or_else(|_| panic!("{code} does not parse"));
        assert_eq!(parsed.retryable_by_default(), *want, "{code}");
    }
}

#[test]
fn d34_every_code_of_all_has_a_transcribed_flag() {
    let table: BTreeMap<&str, bool> = RETRY_BY_DEFAULT.iter().copied().collect();
    for c in ErrorCode::ALL {
        assert_eq!(
            table.get(c.as_str()),
            Some(&c.retryable_by_default()),
            "{c}"
        );
    }
    // 15 codes retry by default and 19 do not
    let yes = ErrorCode::ALL
        .iter()
        .filter(|c| c.retryable_by_default())
        .count();
    assert_eq!((yes, ErrorCode::ALL.len() - yes), (15, 19));
}

/// 09 section 1: the class does not decide the flag. A framework code may or may not retry, and
/// an infrastructure code may not (`artifact.*`, `platform.unavailable`). The class alone would
/// let the caller retry a wall-clock timeout (`limit.wall_clock`) that 09 forbids.
#[test]
fn d34_the_flag_is_not_a_function_of_the_class() {
    for class in [Framework, Infrastructure] {
        let flags: BTreeSet<bool> = ErrorCode::ALL
            .iter()
            .filter(|c| c.retry_class() == class)
            .map(|c| c.retryable_by_default())
            .collect();
        assert_eq!(flags, BTreeSet::from([false, true]), "{class:?}");
    }
    for code in ["limit.wall_clock", "protocol.error", "input.invalid"] {
        let c: ErrorCode = code.parse().unwrap();
        assert_eq!(c.retry_class(), Framework, "{code}");
        assert!(!c.retryable_by_default(), "{code}");
    }
    for code in [
        "artifact.integrity",
        "artifact.lost",
        "platform.unavailable",
    ] {
        let c: ErrorCode = code.parse().unwrap();
        assert_eq!(c.retry_class(), Infrastructure, "{code}");
        assert!(!c.retryable_by_default(), "{code}");
    }
}

/// 09 section 1: class `policy` is "khong bao gio" retried; `not applicable` and `validation` codes
/// are "khong".
#[test]
fn d34_policy_not_applicable_and_validation_codes_never_retry_by_default() {
    for c in ErrorCode::ALL {
        if matches!(c.retry_class(), Policy | NotApplicable | Validation) {
            assert!(!c.retryable_by_default(), "{c}");
        }
    }
    // every agent reasoning code retries ("co")
    for c in ErrorCode::ALL {
        if c.retry_class() == AgentReasoning {
            assert!(c.retryable_by_default(), "{c}");
        }
    }
}

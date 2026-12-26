//! Error code catalogue of `docs/p0/09` section 1 and its mapping to retry classes. Frozen as part of C2.
//!
//! The control plane looks a wire `code` up here (05 section 6.2). A worker never picks the class.
//! The three `validation.*` codes (05 R4) are in 09 section 1 since entry 9 of the change procedure; they
//! stand in `workflow_run.failure`, never in an execution.

use crate::values::str_enum;

str_enum! {
    /// Retry classes of 09 section 1. `Testing` has no code in P0. `NotApplicable` is the 09 "khong ap dung"
    /// class (audit and metric codes that never attach to an execution). `Validation`: a run refused before any
    /// execution exists (05 R4); never retried.
    pub enum RetryClass {
        Infrastructure => "infrastructure",
        Framework => "framework",
        AgentReasoning => "agent_reasoning",
        Testing => "testing",
        Policy => "policy",
        NotApplicable => "not_applicable",
        Validation => "validation",
    }
}

str_enum! {
    /// Every code of the 09 section 1 table: 34 codes, each with exactly one class.
    pub enum ErrorCode {
        PlatformUnavailable => "platform.unavailable",
        NodeUnreachable => "node.unreachable",
        LeaseExpired => "lease.expired",
        WorkerCrashed => "worker.crashed",
        WorkerSpawnFailed => "worker.spawn_failed",
        WorkerOrphaned => "worker.orphaned",
        SandboxSetupFailed => "sandbox.setup_failed",
        InputInvalid => "input.invalid",
        ProtocolError => "protocol.error",
        CredentialUnavailable => "credential.unavailable",
        RuntimeUnavailable => "runtime.unavailable",
        FrameworkCrashed => "framework.crashed",
        ProviderUnavailable => "provider.unavailable",
        ToolTimeout => "tool.timeout",
        LimitWallClock => "limit.wall_clock",
        SpoolFull => "spool.full",
        ArtifactIntegrity => "artifact.integrity",
        ArtifactLost => "artifact.lost",
        NodeShutdown => "node.shutdown",
        EventIntegrity => "event.integrity",
        EventQuarantined => "event.quarantined",
        PolicyRevoked => "policy.revoked",
        PolicyViolation => "policy.violation",
        PolicyUnsupported => "policy.unsupported",
        LimitMemory => "limit.memory",
        LimitProcesses => "limit.processes",
        LimitOutput => "limit.output",
        AgentNoResult => "agent.no_result",
        AgentOutputInvalid => "agent.output_invalid",
        EvidenceMissing => "evidence.missing",
        ValidationDefinition => "validation.definition",
        ValidationPolicyCeiling => "validation.policy_ceiling",
        ValidationCredentialMode => "validation.credential_mode",
        ValidationSubmitter => "validation.submitter",
    }
}

impl ErrorCode {
    /// The one retry class of this code (09 section 1).
    pub const fn retry_class(&self) -> RetryClass {
        use ErrorCode::*;
        match self {
            PlatformUnavailable | NodeUnreachable | LeaseExpired | WorkerCrashed
            | WorkerSpawnFailed | WorkerOrphaned | SandboxSetupFailed | ProviderUnavailable
            | SpoolFull | ArtifactIntegrity | ArtifactLost | NodeShutdown => {
                RetryClass::Infrastructure
            }
            InputInvalid
            | ProtocolError
            | CredentialUnavailable
            | RuntimeUnavailable
            | FrameworkCrashed
            | ToolTimeout
            | LimitWallClock => RetryClass::Framework,
            EventIntegrity | EventQuarantined => RetryClass::NotApplicable,
            PolicyRevoked | PolicyViolation | PolicyUnsupported | LimitMemory | LimitProcesses
            | LimitOutput => RetryClass::Policy,
            AgentNoResult | AgentOutputInvalid | EvidenceMissing => RetryClass::AgentReasoning,
            ValidationDefinition
            | ValidationPolicyCeiling
            | ValidationCredentialMode
            | ValidationSubmitter => RetryClass::Validation,
        }
    }

    /// The flag of the 09 section 1 column "Retry mac dinh" (05 section 6.2, D34). The caller starts
    /// `retry_allowed` from this flag, then applies `non_retryable_errors`, then `retryable_errors`.
    /// `true` for "co", "co (node khac)", "co, ton trong retry-after" and "theo muc 05 section 6.3, 8"
    /// (`node.unreachable`, `lease.expired`: the guard facts `idempotent`, `agent_never_ran` and
    /// the budget decide the rest). `false` for "trong suot" (`platform.unavailable`), "khong",
    /// "khong tu dong" (`artifact.*`) and "khong bao gio".
    pub const fn retryable_by_default(&self) -> bool {
        use ErrorCode::*;
        match self {
            NodeUnreachable | LeaseExpired | WorkerCrashed | WorkerSpawnFailed | WorkerOrphaned
            | SandboxSetupFailed | RuntimeUnavailable | FrameworkCrashed | ProviderUnavailable
            | ToolTimeout | SpoolFull | NodeShutdown | AgentNoResult | AgentOutputInvalid
            | EvidenceMissing => true,
            PlatformUnavailable
            | InputInvalid
            | ProtocolError
            | CredentialUnavailable
            | LimitWallClock
            | ArtifactIntegrity
            | ArtifactLost
            | EventIntegrity
            | EventQuarantined
            | PolicyRevoked
            | PolicyViolation
            | PolicyUnsupported
            | LimitMemory
            | LimitProcesses
            | LimitOutput
            | ValidationDefinition
            | ValidationPolicyCeiling
            | ValidationCredentialMode
            | ValidationSubmitter => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_has_34_unique_dotted_codes() {
        assert_eq!(ErrorCode::ALL.len(), 34);
        let mut seen = std::collections::HashSet::new();
        for c in ErrorCode::ALL {
            let s = c.as_str();
            assert!(seen.insert(s), "duplicate {s}");
            assert_eq!(s.parse::<ErrorCode>().unwrap(), *c);
            let (group, name) = s.split_once('.').expect("group.name");
            assert!(!group.is_empty() && !name.is_empty());
            assert_eq!(s, s.to_ascii_lowercase());
        }
    }

    #[test]
    fn classes_follow_the_09_table() {
        use RetryClass::*;
        let class = |s: &str| s.parse::<ErrorCode>().unwrap().retry_class();
        assert_eq!(class("platform.unavailable"), Infrastructure);
        assert_eq!(class("lease.expired"), Infrastructure);
        assert_eq!(class("provider.unavailable"), Infrastructure);
        assert_eq!(class("artifact.lost"), Infrastructure);
        assert_eq!(class("protocol.error"), Framework);
        assert_eq!(class("limit.wall_clock"), Framework);
        assert_eq!(class("tool.timeout"), Framework);
        assert_eq!(class("event.integrity"), NotApplicable);
        assert_eq!(class("event.quarantined"), NotApplicable);
        assert_eq!(class("policy.revoked"), Policy);
        assert_eq!(class("limit.output"), Policy);
        assert_eq!(class("agent.no_result"), AgentReasoning);
        assert_eq!(class("evidence.missing"), AgentReasoning);
        assert_eq!(class("validation.definition"), Validation);
        assert_eq!(class("validation.policy_ceiling"), Validation);
        assert_eq!(class("validation.credential_mode"), Validation);
        // only the three names of the 09 table; any other `validation.` word is refused
        assert!("validation.cycle".parse::<ErrorCode>().is_err());
        assert!("validation.".parse::<ErrorCode>().is_err());
        assert!("Policy.Revoked".parse::<ErrorCode>().is_err());
    }

    #[test]
    fn retryable_by_default_follows_the_09_column() {
        // 09 section 1, column "Retry mac dinh": the 15 codes of "co" and "theo muc 05 6.3, 8".
        let yes = [
            "node.unreachable",
            "lease.expired",
            "worker.crashed",
            "worker.spawn_failed",
            "worker.orphaned",
            "sandbox.setup_failed",
            "runtime.unavailable",
            "framework.crashed",
            "provider.unavailable",
            "tool.timeout",
            "spool.full",
            "node.shutdown",
            "agent.no_result",
            "agent.output_invalid",
            "evidence.missing",
        ];
        for c in ErrorCode::ALL {
            assert_eq!(c.retryable_by_default(), yes.contains(&c.as_str()), "{c:?}");
        }
        // the review case: class framework, but never retried by default
        for s in ["limit.wall_clock", "protocol.error", "input.invalid"] {
            let c = s.parse::<ErrorCode>().unwrap();
            assert_eq!(c.retry_class(), RetryClass::Framework);
            assert!(!c.retryable_by_default(), "{s}");
        }
        assert!(!ErrorCode::ArtifactLost.retryable_by_default());
        assert!(!ErrorCode::PlatformUnavailable.retryable_by_default());
    }

    #[test]
    fn validation_codes_are_four_and_never_retried() {
        let v: Vec<_> = ErrorCode::ALL
            .iter()
            .filter(|c| c.retry_class() == RetryClass::Validation)
            .collect();
        assert_eq!(v.len(), 4);
        for c in v {
            assert!(c.as_str().starts_with("validation."), "{c:?}");
            assert!(!c.retryable_by_default(), "{c:?}");
        }
        // the group name and the class name are the same word, and only the codes above carry it
        assert_eq!(RetryClass::Validation.as_str(), "validation");
        assert_eq!(
            "validation".parse::<RetryClass>().unwrap(),
            RetryClass::Validation
        );
        assert!(
            ErrorCode::ALL
                .iter()
                .all(|c| c.as_str().starts_with("validation.")
                    == (c.retry_class() == RetryClass::Validation))
        );
    }

    #[test]
    fn testing_class_has_no_code_in_p0() {
        assert!(
            ErrorCode::ALL
                .iter()
                .all(|c| c.retry_class() != RetryClass::Testing)
        );
    }
}

//! One newtype over `uuid::Uuid` per entity and support table of `docs/p0/07` section 3.
//!
//! The domain never generates an ID (no clock, no randomness). Tables whose key is not a UUID have no
//! type here: `user_session` (SHA-256 of the cookie), `node_capability`, `secret_fetch` (composite keys),
//! `agent_framework` (`AgentFrameworkId`, see `values`).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

macro_rules! uuid_ids {
    ($($name:ident),+ $(,)?) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(Uuid);

        impl $name {
            pub fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            pub fn as_uuid(&self) -> Uuid {
                self.0
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::from_str(s).map(Self)
            }
        }

        /// Lowercase hyphenated.
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0.hyphenated(), f)
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let s = String::deserialize(deserializer)?;
                s.parse().map_err(serde::de::Error::custom)
            }
        }
    )+};
}

uuid_ids!(
    // 07 3.1 tenancy and users
    OrganizationId,
    WorkspaceId,
    ProjectId,
    UserId,
    MembershipId,
    // 07 3.2 node
    NodeId,
    EnrollmentTokenId,
    PkiCaId,
    NodeProjectConsentId,
    // 07 3.3 and 3.4 agent and workflow
    AgentDefinitionId,
    WorkflowDefinitionId,
    WorkflowRunId,
    WorkflowTaskId,
    WorkflowTimerId,
    ApprovalId,
    // 07 3.5 execution
    AgentExecutionId,
    ExecutionPolicySnapshotId,
    WorkerId,
    BootId,
    // 07 3.6 event and command
    StreamId,
    EventId,
    CommandId,
    // 07 3.7 evidence, secret, audit
    EvidenceArtifactId,
    SecretRefId,
    AuditRecordId,
);

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

    #[test]
    fn round_trip_display_and_serde() {
        let id: RunIdForTest = TEXT.parse().unwrap();
        assert_eq!(id.to_string(), TEXT);
        assert_eq!(serde_json::to_string(&id).unwrap(), format!("\"{TEXT}\""));
        let back: RunIdForTest = serde_json::from_str(&format!("\"{TEXT}\"")).unwrap();
        assert_eq!(back, id);
        assert_eq!(RunIdForTest::from_uuid(id.as_uuid()), id);
    }

    #[test]
    fn uppercase_input_prints_lowercase() {
        let id: RunIdForTest = TEXT.to_uppercase().parse().unwrap();
        assert_eq!(id.to_string(), TEXT);
    }

    #[test]
    fn rejects_garbage() {
        assert!("".parse::<RunIdForTest>().is_err());
        assert!("not-a-uuid".parse::<RunIdForTest>().is_err());
        assert!(serde_json::from_str::<RunIdForTest>("42").is_err());
        assert!(serde_json::from_str::<RunIdForTest>("\"x\"").is_err());
    }

    type RunIdForTest = WorkflowRunId;
}

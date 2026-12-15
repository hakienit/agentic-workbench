//! Value types of `docs/p0/02` section 5. Frozen as part of C2.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A string is not a valid value of the named type. The input is not echoed: it is untrusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseError(pub &'static str);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid {}", self.0)
    }
}

impl std::error::Error for ParseError {}

/// A closed set of strings: `as_str`, `ALL`, `FromStr`, `Display` and serde, all from one list.
/// Any string outside the list is an error.
macro_rules! str_enum {
    ($(#[$meta:meta])* $vis:vis enum $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        $vis enum $name {
            $(#[serde(rename = $text)] $variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn as_str(&self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl std::str::FromStr for $name {
            type Err = $crate::values::ParseError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $($text => Ok(Self::$variant),)+
                    _ => Err($crate::values::ParseError(stringify!($name))),
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}
pub(crate) use str_enum;

str_enum! {
    pub enum NodeKind {
        Personal => "personal",
        Shared => "shared",
    }
}

str_enum! {
    pub enum IsolationProfile {
        Process => "process",
        Container => "container",
    }
}

str_enum! {
    pub enum CredentialMode {
        CliLogin => "cli-login",
        ApiKey => "api-key",
    }
}

/// Id of an agent framework (`agent_framework.id`). Format `^[a-z][a-z0-9-]{0,62}$` (OQ-12);
/// migration 0001 uses the same expression in a `CHECK`. Not a closed enum: adding a framework
/// does not change `wb-domain`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AgentFrameworkId(String);

impl AgentFrameworkId {
    pub fn parse(s: &str) -> Result<Self, ParseError> {
        let b = s.as_bytes();
        let ok = (1..=63).contains(&b.len())
            && b[0].is_ascii_lowercase()
            && b[1..]
                .iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-');
        if ok {
            Ok(Self(s.to_owned()))
        } else {
            Err(ParseError("AgentFrameworkId"))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for AgentFrameworkId {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl fmt::Display for AgentFrameworkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for AgentFrameworkId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for AgentFrameworkId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_enums_use_the_documented_strings() {
        for (v, s) in [
            (NodeKind::Personal, "personal"),
            (NodeKind::Shared, "shared"),
        ] {
            assert_eq!(v.as_str(), s);
            assert_eq!(serde_json::to_string(&v).unwrap(), format!("\"{s}\""));
            assert_eq!(s.parse::<NodeKind>().unwrap(), v);
        }
        assert_eq!(IsolationProfile::Container.as_str(), "container");
        assert_eq!(CredentialMode::CliLogin.as_str(), "cli-login");
        assert_eq!(
            serde_json::from_str::<CredentialMode>("\"api-key\"").unwrap(),
            CredentialMode::ApiKey
        );
    }

    #[test]
    fn value_enums_reject_other_strings() {
        for bad in [
            "",
            "Personal",
            "personal ",
            "container",
            "cli_login",
            "ApiKey",
        ] {
            assert!(bad.parse::<NodeKind>().is_err(), "{bad:?}");
        }
        assert!("Process".parse::<IsolationProfile>().is_err());
        assert!("api_key".parse::<CredentialMode>().is_err());
        assert!(serde_json::from_str::<NodeKind>("\"x\"").is_err());
        assert!(serde_json::from_str::<NodeKind>("1").is_err());
    }

    #[test]
    fn framework_id_accepts_the_format() {
        for ok in [
            "claude-code",
            "codex",
            "custom",
            "native",
            "langgraph",
            "crewai",
            "openai-agents",
            "a",
            "a-",
            "a0",
        ] {
            assert_eq!(AgentFrameworkId::parse(ok).unwrap().as_str(), ok);
        }
        assert!(AgentFrameworkId::parse(&format!("a{}", "b".repeat(62))).is_ok());
    }

    #[test]
    fn framework_id_rejects_the_rest() {
        for bad in [
            "",
            "Claude",
            "cLaude",
            "1abc",
            "-abc",
            "abc ",
            " abc",
            "ab_c",
            "ab.c",
            "ab\n",
            "caf\u{e9}",
        ] {
            assert!(AgentFrameworkId::parse(bad).is_err(), "{bad:?}");
        }
        assert!(AgentFrameworkId::parse(&format!("a{}", "b".repeat(63))).is_err());
        assert!(serde_json::from_str::<AgentFrameworkId>("\"Bad\"").is_err());
        assert_eq!(
            serde_json::to_string(&AgentFrameworkId::parse("codex").unwrap()).unwrap(),
            "\"codex\""
        );
    }
}

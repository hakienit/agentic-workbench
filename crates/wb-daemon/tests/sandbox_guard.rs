//! The rule of WB-012 3.4 for the tests that change the machine, as a pure function: the same rule as the guard line of
//! `scripts/sandbox-check.sh` and `scripts/container-check.sh`. Shared by four test files by `mod sandbox_guard;`.

/// True when the hosted condition holds, or when the option is set, the system is Linux and the user is not root.
///
/// - Hosted: `WB_SERVICE_TESTS=1`, `RUNNER_ENVIRONMENT=github-hosted` and the user is `runner`.
/// - Option: `WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed` (the whole value), Linux, and a user id above 0.
pub fn guard_allows(
    lookup: impl Fn(&str) -> Option<String>,
    user: &str,
    system: &str,
    uid: u32,
) -> bool {
    // Hosted condition
    let is_hosted = lookup("WB_SERVICE_TESTS").as_deref() == Some("1")
        && lookup("RUNNER_ENVIRONMENT").as_deref() == Some("github-hosted")
        && user == "runner";

    if is_hosted {
        return true;
    }

    // Option for non-hosted machine
    let has_option =
        lookup("WB_SANDBOX_CHECK_MACHINE").as_deref() == Some("this-machine-may-be-changed");
    let is_linux = system == "Linux";
    let is_not_root = uid > 0;

    has_option && is_linux && is_not_root
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hosted_runner_allowed() {
        let lookup = |name: &str| match name {
            "WB_SERVICE_TESTS" => Some("1".to_string()),
            "RUNNER_ENVIRONMENT" => Some("github-hosted".to_string()),
            _ => None,
        };
        assert!(guard_allows(lookup, "runner", "Linux", 1234));
        assert!(guard_allows(lookup, "runner", "Darwin", 1234));
    }

    #[test]
    fn test_non_runner_hosted_refused() {
        let lookup = |name: &str| match name {
            "WB_SERVICE_TESTS" => Some("1".to_string()),
            "RUNNER_ENVIRONMENT" => Some("github-hosted".to_string()),
            _ => None,
        };
        assert!(!guard_allows(lookup, "alice", "Linux", 1234));
    }

    #[test]
    fn test_option_on_linux_as_non_root_allowed() {
        let lookup = |name: &str| {
            if name == "WB_SANDBOX_CHECK_MACHINE" {
                Some("this-machine-may-be-changed".to_string())
            } else {
                None
            }
        };
        assert!(guard_allows(lookup, "alice", "Linux", 1234));
    }

    #[test]
    fn test_option_on_linux_as_root_refused() {
        let lookup = |name: &str| {
            if name == "WB_SANDBOX_CHECK_MACHINE" {
                Some("this-machine-may-be-changed".to_string())
            } else {
                None
            }
        };
        assert!(!guard_allows(lookup, "root", "Linux", 0));
    }

    #[test]
    fn test_option_on_macos_refused() {
        let lookup = |name: &str| {
            if name == "WB_SANDBOX_CHECK_MACHINE" {
                Some("this-machine-may-be-changed".to_string())
            } else {
                None
            }
        };
        assert!(!guard_allows(lookup, "alice", "Darwin", 1234));
    }

    #[test]
    fn test_wrong_option_value_refused() {
        let lookup = |name: &str| {
            if name == "WB_SANDBOX_CHECK_MACHINE" {
                Some("wrong-value".to_string())
            } else {
                None
            }
        };
        assert!(!guard_allows(lookup, "alice", "Linux", 1234));
    }

    #[test]
    fn test_no_option_no_hosted_refused() {
        let lookup = |_name: &str| None;
        assert!(!guard_allows(lookup, "alice", "Linux", 1234));
        assert!(!guard_allows(lookup, "alice", "Darwin", 1234));
    }
}

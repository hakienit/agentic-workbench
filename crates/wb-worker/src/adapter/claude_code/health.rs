//! The adapter half of `wb-worker --capabilities` (docs/specs/WB-010-tasks.md 2.3): what
//! `<binary> --version` says. No session is started, no key is given.

use std::ffi::OsString;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use time::OffsetDateTime;
use wb_domain::adapter::{AdapterCapability, AdapterHealth, HealthStatus};
use wb_domain::entity::AdapterImpl;
use wb_domain::policy::Timestamp;
use wb_domain::values::{AgentFrameworkId, CredentialMode};

use super::args;
use crate::adapter::base_env;

/// The version the recordings are of.
const TESTED: [u64; 3] = [2, 1, 346];
const LIMIT: Duration = Duration::from_secs(5);
/// 03 section 11.6.
const REPO_CONFIG_PATHS: [&str; 5] = [
    ".claude/",
    ".mcp.json",
    "CLAUDE.md",
    "CLAUDE.local.md",
    "AGENTS.md",
];

/// The first word of the output, as three numbers. Only those numbers are reported.
pub fn judge(output: &str) -> (HealthStatus, Option<String>) {
    let word = output.split_whitespace().next().unwrap_or_default();
    let numbers: Option<Vec<u64>> = word.split('.').map(|n| n.parse().ok()).collect();
    let Some(version) = numbers.and_then(|n| <[u64; 3]>::try_from(n).ok()) else {
        return (HealthStatus::Unavailable, None);
    };
    let status = match version.cmp(&TESTED) {
        std::cmp::Ordering::Less => HealthStatus::Unavailable,
        std::cmp::Ordering::Equal => HealthStatus::Healthy,
        std::cmp::Ordering::Greater => HealthStatus::Degraded,
    };
    let [major, minor, patch] = version;
    (status, Some(format!("{major}.{minor}.{patch}")))
}

/// The sandbox gives the agent an empty, read-only file in the place of each.
const READ_ONLY_HOME_FILES: [&str; 1] = [".claude/settings.json"];

/// `None`: no answer. `home`: an empty directory that stands for `HOME` and `TMPDIR`.
async fn version(
    binary: &Path,
    home: &Path,
    worker: impl Fn(&str) -> Option<OsString>,
) -> Option<String> {
    // Never the key: `--version` needs none.
    let env = args::env(|name| {
        (name != "ANTHROPIC_API_KEY")
            .then(|| worker(name))
            .flatten()
    });
    let output = tokio::process::Command::new(binary)
        .arg("--version")
        .env_clear()
        .envs(base_env())
        .env("HOME", home)
        .env("TMPDIR", home)
        .envs(env)
        .current_dir(home)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(LIMIT, output).await.ok()?.ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `None`: there is no CLI at an absolute path.
pub async fn check(framework_id: AgentFrameworkId, binary: Option<&Path>) -> AdapterHealth {
    let home = std::env::temp_dir().join(format!("wb-worker-health-{}", uuid::Uuid::now_v7()));
    let said = match (binary, std::fs::DirBuilder::new().mode(0o700).create(&home)) {
        (Some(binary), Ok(())) => version(binary, &home, |name| std::env::var_os(name)).await,
        _ => None,
    };
    let _ = std::fs::remove_dir_all(&home);
    let (status, runtime_version) = judge(said.as_deref().unwrap_or_default());
    let detail = match status {
        HealthStatus::Healthy => None,
        HealthStatus::Degraded => Some("newer than the version the adapter was tested with"),
        HealthStatus::Unavailable if runtime_version.is_some() => {
            Some("older than the version the adapter needs")
        }
        HealthStatus::Unavailable if binary.is_none() => Some("no CLI at an absolute path"),
        HealthStatus::Unavailable => Some("the CLI gave no version"),
    };
    AdapterHealth {
        framework_id,
        implementation: AdapterImpl::ClaudeCode,
        status,
        runtime_version,
        protocol: "claude-stream-json".into(),
        credential_modes: vec![CredentialMode::ApiKey],
        capabilities: vec![
            AdapterCapability::StructuredOutput,
            AdapterCapability::TokenUsage,
        ],
        detail: detail.map(String::from),
        // Fails only for a clock outside the years 0 to 9999.
        checked_at: Timestamp::new(OffsetDateTime::now_utc()).expect("a clock in range"),
        repo_config_paths: REPO_CONFIG_PATHS.map(String::from).to_vec(),
        read_only_home_files: READ_ONLY_HOME_FILES.map(String::from).to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn versions_compare_as_numbers_and_only_numbers_are_reported() {
        use HealthStatus::*;
        for (output, status, version) in [
            ("2.1.346 (Claude Code)\n", Healthy, Some("2.1.346")),
            ("2.1.99", Unavailable, Some("2.1.99")),
            ("2.1.1000", Degraded, Some("2.1.1000")),
            ("3.0.0", Degraded, Some("3.0.0")),
            ("1.9.999", Unavailable, Some("1.9.999")),
            ("2.1", Unavailable, None),
            ("2.1.346-beta", Unavailable, None),
            ("<script>", Unavailable, None),
            ("", Unavailable, None),
        ] {
            assert_eq!(
                judge(output),
                (status, version.map(String::from)),
                "{output}"
            );
        }
    }

    #[tokio::test]
    async fn the_binary_is_asked_without_a_key_and_a_failure_is_unavailable() {
        let dir = std::env::temp_dir().join(format!("wbw-health-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&dir).unwrap();
        let script = |name: &str, body: &str| {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            path
        };
        let id = AgentFrameworkId::parse("claude-code").unwrap();
        let keyless = script(
            "keyless",
            r#"[ -z "${ANTHROPIC_API_KEY+x}" ] && [ "$1" = --version ] && echo "$ANTHROPIC_BASE_URL""#,
        );
        // The lookup holds a key; the CLI gets the other variable and never the key.
        let said = version(&keyless, &dir, |name| Some(format!("v-{name}").into())).await;
        assert_eq!(said.as_deref(), Some("v-ANTHROPIC_BASE_URL\n"));
        let good = script("good", r#"echo "2.1.346 (x)""#);
        let health = check(id.clone(), Some(&good)).await;
        assert_eq!(health.status, HealthStatus::Healthy);
        assert_eq!(health.read_only_home_files, [".claude/settings.json"]);
        // `--bare` has no delegate tool (SP-02 question 4).
        assert!(!health.capabilities.contains(&AdapterCapability::Subagents));
        assert_eq!(health.runtime_version.as_deref(), Some("2.1.346"));
        for binary in [script("fails", "echo 2.1.346; exit 1"), dir.join("absent")] {
            let health = check(id.clone(), Some(&binary)).await;
            assert_eq!(health.status, HealthStatus::Unavailable);
            assert_eq!(health.runtime_version, None);
        }
        let none = check(id, None).await;
        assert_eq!(none.status, HealthStatus::Unavailable);
        assert_eq!(none.detail.as_deref(), Some("no CLI at an absolute path"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

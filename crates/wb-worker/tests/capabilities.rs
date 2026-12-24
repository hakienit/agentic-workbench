//! `wb-worker --capabilities` (WB-010 task A-06). The table of criteria is in `support/mod.rs`.

mod support;

use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

use serde_json::Value;
use support::{API_KEY, Attempt, WORKER};
use wb_domain::adapter::{AdapterHealth, HealthStatus};

/// The acceptance tests of the daemon take the fake agent as the CLI: it must count as healthy.
#[test]
fn the_fake_agent_is_a_healthy_cli() {
    let dir = Attempt::new();
    let out = Command::new(WORKER)
        .arg("--capabilities")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("WB_ADAPTER_CLAUDE_CODE_BINARY", support::fake_agent())
        .current_dir(&dir.root)
        .output()
        .expect("wb-worker starts");
    let said: Value = serde_json::from_slice(&out.stdout).expect("JSON on stdout");
    let adapters: Vec<AdapterHealth> =
        serde_json::from_value(said["adapters"].clone()).expect("the adapters");
    assert_eq!(adapters[0].status, HealthStatus::Healthy);
}

#[test]
fn t10a10_the_health_follows_the_version_of_the_cli() {
    let dir = Attempt::new();
    for (case, script, status) in [
        (
            "below",
            "echo '2.1.99 (Claude Code)'",
            HealthStatus::Unavailable,
        ),
        ("at", "echo '2.1.346 (Claude Code)'", HealthStatus::Healthy),
        (
            "above",
            "echo '2.10.0 (Claude Code)'",
            HealthStatus::Degraded,
        ),
        ("no answer", "exit 1", HealthStatus::Unavailable),
    ] {
        let cli = dir.root.join(format!("claude {case}"));
        std::fs::write(&cli, format!("#!/bin/sh\n{script}\n")).expect("the script");
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let out = Command::new(WORKER)
            .arg("--capabilities")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("WB_ADAPTER_CLAUDE_CODE_BINARY", &cli)
            .env("ANTHROPIC_API_KEY", API_KEY)
            .output()
            .expect("wb-worker starts");
        assert_eq!(out.status.code(), Some(0), "{case}");
        let said: Value = serde_json::from_slice(&out.stdout).expect("JSON on stdout");
        let adapters: Vec<AdapterHealth> =
            serde_json::from_value(said["adapters"].clone()).expect("the adapters");
        assert_eq!(adapters.len(), 1, "{case}");
        assert_eq!(adapters[0].framework_id.as_str(), "claude-code", "{case}");
        assert_eq!(adapters[0].status, status, "{case}");
    }
}

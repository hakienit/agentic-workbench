//! `wb-worker --capabilities` (WB-010 task A-06). The table of criteria is in `support/mod.rs`.

mod support;

use std::process::Command;

use serde_json::Value;
use support::{API_KEY, Attempt, WORKER};
use wb_domain::adapter::{AdapterHealth, HealthStatus};

/// A script, written by a shell: a file that a thread of this program holds open for writing, also
/// through a child of another test, cannot be executed (ETXTBSY).
fn write_script(path: &std::path::Path, content: &str) {
    let out = Command::new("/bin/sh")
        .args([
            "-c",
            "printf '%s' \"$1\" > \"$2\" && chmod 755 \"$2\"",
            "sh",
        ])
        .arg(content)
        .arg(path)
        .status()
        .expect("sh");
    assert!(out.success(), "cannot write {}", path.display());
}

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
        write_script(&cli, &format!("#!/bin/sh\n{script}\n"));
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

/// 10.1: what the parent of the worker left open does not reach the agent. The shell opens
/// descriptor 9, which stays open across its `exec`; the CLI says whether it got it.
#[test]
fn an_inherited_descriptor_does_not_reach_the_agent() {
    let dir = Attempt::new();
    let cli = dir.root.join("cli");
    let said = dir.root.join("said");
    let script = format!(
        "#!/bin/sh\nif [ -e /dev/fd/9 ]; then echo inherited; else echo none; fi > '{}'\n\
         echo '2.1.346 (Claude Code)'\n",
        said.display()
    );
    write_script(&cli, &script);
    let out = Command::new("/bin/sh")
        .args(["-c", "exec 9</dev/null; exec \"$0\" --capabilities", WORKER])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("WB_ADAPTER_CLAUDE_CODE_BINARY", &cli)
        .current_dir(&dir.root)
        .output()
        .expect("wb-worker starts");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        std::fs::read_to_string(said).expect("the CLI ran"),
        "none\n"
    );
}

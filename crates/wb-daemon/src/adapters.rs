//! The adapter report of the worker (docs/specs/WB-010-tasks.md 10.8).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use wb_domain::adapter::{AdapterHealth, HealthStatus};
use wb_domain::values::AgentFrameworkId;
use wb_proto::{Message as _, pb};

const CHECK_LIMIT: Duration = Duration::from_secs(10);
const OUTPUT_MAX: usize = 64 * 1024;
/// What the control plane takes for one capability, and for one report less the three of the host.
const VALUE_MAX: usize = 4 * 1024;
const ADAPTERS_MAX: usize = 61;
/// All adapter entries of one report as they are encoded, with keys and framing: beside the 1,000
/// streams of a `Hello` the message stays within what the control plane takes (10.8).
const ENTRIES_MAX: usize = 16 * 1024;

/// A configured adapter that can be used.
#[derive(Clone)]
pub struct Adapter {
    /// Holds `repo_config_paths`.
    pub health: AdapterHealth,
}

/// One report of the worker, as far as it concerns configured adapters.
struct Found {
    health: AdapterHealth,
    capability: pb::Capability,
}

/// What is taken of one answer, and the configured adapters that are left out of it.
#[derive(Default)]
struct Answer {
    found: BTreeMap<AgentFrameworkId, Found>,
    left_out: Vec<AgentFrameworkId>,
}

/// The bytes that entries take in a message, with keys and framing.
fn encoded(capabilities: Vec<pb::Capability>) -> usize {
    pb::CapabilityReport { capabilities }.encoded_len()
}

pub struct Adapters {
    worker: PathBuf,
    binaries: BTreeMap<AgentFrameworkId, PathBuf>,
    /// Configured through a link to a file of another name.
    renamed: BTreeSet<AgentFrameworkId>,
    /// `None` until the check is done.
    found: Mutex<Option<BTreeMap<AgentFrameworkId, Found>>>,
}

impl Adapters {
    pub fn new(worker: PathBuf, binaries: BTreeMap<AgentFrameworkId, PathBuf>) -> Adapters {
        Adapters {
            worker,
            binaries,
            renamed: BTreeSet::new(),
            found: Mutex::default(),
        }
    }

    pub fn renamed(mut self, renamed: BTreeSet<AgentFrameworkId>) -> Adapters {
        self.renamed = renamed;
        self
    }

    fn found(&self) -> MutexGuard<'_, Option<BTreeMap<AgentFrameworkId, Found>>> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs the worker once. Blocks for at most 10 s. Without a configured adapter nothing is
    /// started.
    pub fn check(&self) {
        self.check_into(&mut |line| {
            let _ = writeln!(std::io::stderr(), "wb-daemon: warning: {line}");
        });
    }

    fn check_into(&self, warn: &mut dyn FnMut(String)) {
        let answer = if self.binaries.is_empty() {
            Answer::default()
        } else {
            self.ask(CHECK_LIMIT).unwrap_or_else(|why| {
                warn(format!("no adapter is reported: {why}"));
                Answer::default()
            })
        };
        for id in &answer.left_out {
            // An id of the fixed format, never a text of the worker.
            warn(format!("adapter {}: its report is too big", id.as_str()));
        }
        *self.found() = Some(answer.found);
        // A shim chooses by the name it is called with, and the daemon calls the resolved file.
        for id in &self.renamed {
            if self.usable(id).is_none() {
                warn(format!(
                    "adapter {}: not usable, and its binary is a link to a file of another name; \
                     `binary` must be the real program, not the shim of a version manager",
                    id.as_str()
                ));
            }
        }
    }

    /// `wb-worker --capabilities`, in an environment built from empty.
    fn ask(&self, limit: Duration) -> Result<Answer, &'static str> {
        let inherited = ["PATH", "LANG"]
            .into_iter()
            .filter_map(|name| Some((name, std::env::var_os(name)?)));
        let output = run(&self.worker, inherited, &self.variables(), limit)?;
        let report: serde_json::Value =
            serde_json::from_slice(&output).map_err(|_| "the worker did not print its adapters")?;
        let list = report["adapters"]
            .as_array()
            .ok_or("the worker did not print its adapters")?;
        let mut answer = Answer::default();
        let mut size = 0;
        for value in list {
            let health: AdapterHealth = serde_json::from_value(value.clone())
                .map_err(|_| "the worker printed an adapter that is not understood")?;
            let key = format!("adapter/{}", health.framework_id.as_str());
            let text = value.to_string();
            // An entry that the control plane would refuse takes the whole report with it.
            let fits = text.len() <= VALUE_MAX && !text.contains("\\u0000");
            if !self.binaries.contains_key(&health.framework_id) {
                continue;
            }
            let capability = pb::Capability {
                key,
                value: serde_json::from_value(value.clone()).ok(),
            };
            let entry = encoded(vec![capability.clone()]);
            if !fits || answer.found.len() == ADAPTERS_MAX || size + entry > ENTRIES_MAX {
                answer.left_out.push(health.framework_id);
                continue;
            }
            size += entry;
            let id = health.framework_id.clone();
            answer.found.insert(id, Found { health, capability });
        }
        Ok(answer)
    }

    /// The check is done, whatever it found.
    pub fn checked(&self) -> bool {
        self.found().is_some()
    }

    /// Configured, and `healthy` or `degraded`.
    pub fn usable(&self, framework: &AgentFrameworkId) -> Option<Adapter> {
        self.binaries.get(framework)?;
        let found = self.found();
        let health = &found.as_ref()?.get(framework)?.health;
        matches!(
            health.status,
            HealthStatus::Healthy | HealthStatus::Degraded
        )
        .then(|| Adapter {
            health: health.clone(),
        })
    }

    /// `WB_ADAPTER_<ID>_BINARY` for each configured binary.
    pub fn variables(&self) -> Vec<(String, PathBuf)> {
        self.binaries
            .iter()
            .map(|(id, binary)| {
                let id = id.as_str().to_ascii_uppercase().replace('-', "_");
                (format!("WB_ADAPTER_{id}_BINARY"), binary.clone())
            })
            .collect()
    }

    /// Empty until the check is done.
    pub fn capabilities(&self) -> Vec<pb::Capability> {
        self.found()
            .iter()
            .flatten()
            .map(|(_, found)| found.capability.clone())
            .collect()
    }
}

/// The stdout of one run, at most `OUTPUT_MAX` bytes and at most `limit` long. The process group is
/// killed at the end, so that a child of the worker does not stay.
fn run<'a>(
    worker: &Path,
    inherited: impl Iterator<Item = (&'a str, std::ffi::OsString)>,
    variables: &[(String, PathBuf)],
    limit: Duration,
) -> Result<Vec<u8>, &'static str> {
    let mut child = Command::new(worker)
        .arg("--capabilities")
        .env_clear()
        .envs(inherited)
        .envs(variables.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|_| "the worker cannot be started")?;
    let stdout = child.stdout.take();
    let (send, read) = mpsc::channel();
    // Left behind if a process that left the group keeps the pipe open.
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = match stdout {
            Some(out) => out.take(OUTPUT_MAX as u64 + 1).read_to_end(&mut bytes),
            None => Err(std::io::ErrorKind::BrokenPipe.into()),
        };
        let _ = send.send(read.map(|_| bytes));
    });
    let output = read.recv_timeout(limit);
    // Before `wait`: until then the number of the group is not used again.
    if let Some(group) = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
    let _ = child.wait();
    let output = answered(output)?;
    if output.len() > OUTPUT_MAX {
        return Err("the worker printed too much");
    }
    Ok(output)
}

/// What the reader of stdout handed over, or why there is nothing.
fn answered(
    read: Result<std::io::Result<Vec<u8>>, RecvTimeoutError>,
) -> Result<Vec<u8>, &'static str> {
    match read {
        Ok(Ok(bytes)) => Ok(bytes),
        Err(RecvTimeoutError::Timeout) => Err("the worker did not answer in time"),
        Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => {
            Err("the output of the worker cannot be read")
        }
    }
}

#[cfg(test)]
pub mod testing {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// A worker that is a shell script. Written by a shell, so that no thread of the tests holds it
    /// open for writing when it is started.
    pub fn script(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("worker");
        let made = Command::new("/bin/sh")
            .args([
                "-c",
                "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$2\" && chmod 700 \"$2\"",
                "sh",
            ])
            .arg(body)
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success());
        path
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use serde_json::{Value, json};

    use super::testing::script;
    use super::*;
    use crate::identity::testing::TempDir;

    fn id(name: &str) -> AgentFrameworkId {
        AgentFrameworkId::parse(name).unwrap()
    }

    fn health(framework: &str, status: &str) -> Value {
        json!({
            "frameworkId": framework,
            "implementation": "acp",
            "status": status,
            "protocol": "p",
            "credentialModes": ["api-key"],
            "capabilities": [],
            "checkedAt": "2026-12-24T10:00:00.000000Z",
            "repoConfigPaths": ["CONFIG"],
        })
    }

    fn adapters(worker: PathBuf, names: &[&str]) -> Adapters {
        let binaries = names
            .iter()
            .map(|n| (id(n), PathBuf::from(format!("/bin/{n}"))));
        Adapters::new(worker, binaries.collect())
    }

    #[test]
    fn without_a_configured_adapter_no_worker_is_started() {
        let tmp = TempDir::new();
        let mark = tmp.path().join("ran");
        let worker = script(tmp.path(), &format!("touch '{}'", mark.display()));
        let none = adapters(worker.clone(), &[]);
        assert!(!none.checked());
        none.check();
        assert!(none.checked() && none.capabilities().is_empty() && !mark.exists());
        adapters(worker, &["fake-one"]).check();
        assert!(mark.exists(), "the control");
    }

    #[test]
    fn configured_adapters_are_reported_and_only_healthy_ones_are_usable() {
        let tmp = TempDir::new();
        let mut large = health("fake-four", "healthy");
        large["detail"] = json!("x".repeat(VALUE_MAX));
        let mut nul = health("fake-five", "healthy");
        nul["detail"] = json!("a\0b");
        let report = json!({"adapters": [
            health("fake-one", "healthy"),
            health("fake-two", "degraded"),
            health("fake-three", "unavailable"),
            large,
            nul,
            health("not-configured", "healthy"),
        ]});
        // Only what the daemon gives: the arguments and the variables.
        let body = format!(
            "[ \"$*\" = --capabilities ] || exit 1\n\
             [ \"$WB_ADAPTER_FAKE_ONE_BINARY\" = /bin/fake-one ] || exit 1\n\
             [ -z \"$HOME$CARGO\" ] || exit 1\n\
             cat <<'END'\n{report}\nEND"
        );
        let names = [
            "fake-one",
            "fake-two",
            "fake-three",
            "fake-four",
            "fake-five",
        ];
        let adapters = adapters(script(tmp.path(), &body), &names);
        assert!(adapters.usable(&id("fake-one")).is_none());
        adapters.check();
        let mut keys: Vec<String> = adapters.capabilities().into_iter().map(|c| c.key).collect();
        keys.sort();
        assert_eq!(
            keys,
            ["adapter/fake-one", "adapter/fake-three", "adapter/fake-two"]
        );
        let first = &adapters.capabilities()[0];
        let value = serde_json::to_value(&first.value).unwrap();
        assert_eq!(value, health("fake-one", "healthy"));
        let one = adapters.usable(&id("fake-one")).unwrap();
        assert_eq!(one.health.repo_config_paths, ["CONFIG"]);
        assert!(adapters.usable(&id("fake-two")).is_some());
        for unusable in ["fake-three", "fake-four", "not-configured"] {
            assert!(adapters.usable(&id(unusable)).is_none(), "{unusable}");
        }
        assert_eq!(adapters.variables()[0].0, "WB_ADAPTER_FAKE_FIVE_BINARY");
    }

    #[test]
    fn a_missing_slow_loud_or_strange_worker_reports_nothing() {
        let tmp = TempDir::new();
        let good = json!({"adapters": [health("fake-one", "healthy")]}).to_string();
        let ask = |worker: PathBuf| adapters(worker, &["fake-one"]).ask(Duration::from_secs(2));
        let why = |worker| ask(worker).map(|answer| answer.found.len()).unwrap_err();
        assert_eq!(why(tmp.path().join("none")), "the worker cannot be started");
        let started = Instant::now();
        // The child of the worker keeps the pipe: the group is killed.
        let slow = script(tmp.path(), "sleep 60 & sleep 60");
        assert_eq!(why(slow), "the worker did not answer in time");
        assert!(started.elapsed() < Duration::from_secs(20));
        let loud = script(
            tmp.path(),
            &format!("head -c {OUTPUT_MAX} /dev/zero; echo '{good}'"),
        );
        assert_eq!(why(loud), "the worker printed too much");
        for bad in [
            "",
            "no",
            "{}",
            r#"{"adapters": {}}"#,
            r#"{"adapters": [{}]}"#,
        ] {
            let worker = script(tmp.path(), &format!("echo '{bad}'"));
            assert!(why(worker).starts_with("the worker "), "{bad:?}");
        }
        let fine = script(tmp.path(), &format!("echo '{good}'"));
        assert_eq!(ask(fine).map(|a| a.found.len()), Ok(1), "the control");
    }

    #[test]
    fn a_renamed_binary_that_is_not_usable_gets_one_line() {
        let tmp = TempDir::new();
        let report = json!({ "adapters": [
            health("fake-good", "healthy"),
            health("fake-shim", "unavailable"),
            health("fake-plain", "unavailable"),
        ] });
        let worker = script(tmp.path(), &format!("cat <<'END'\n{report}\nEND"));
        let renamed = BTreeSet::from([id("fake-good"), id("fake-shim")]);
        let adapters = adapters(worker, &["fake-good", "fake-shim", "fake-plain"]).renamed(renamed);
        let mut lines = Vec::new();
        adapters.check_into(&mut |line| lines.push(line));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("adapter fake-shim:"), "{lines:?}");
        assert!(lines[0].contains("must be the real program"), "{lines:?}");
    }

    #[test]
    fn a_failed_read_is_no_timeout() {
        assert_eq!(answered(Ok(Ok(vec![1]))), Ok(vec![1]));
        let late = answered(Err(RecvTimeoutError::Timeout)).unwrap_err();
        assert_eq!(late, "the worker did not answer in time");
        for failed in [
            Ok(Err(std::io::ErrorKind::Other.into())),
            Err(RecvTimeoutError::Disconnected),
        ] {
            assert_eq!(
                answered(failed),
                Err("the output of the worker cannot be read")
            );
        }
    }

    /// Each entry passes the limit for one value; four of them pass the limit for all.
    #[test]
    fn the_entries_together_stay_within_16_kib_and_what_is_left_out_is_named() {
        let tmp = TempDir::new();
        let names = ["fake-a", "fake-b", "fake-c", "fake-d", "fake-e"];
        let entries: Vec<Value> = names
            .iter()
            .chain(&["not-configured"])
            .map(|name| {
                let mut entry = health(name, "healthy");
                entry["detail"] = json!("x".repeat(3_700));
                entry
            })
            .collect();
        let report = json!({ "adapters": entries });
        let worker = script(tmp.path(), &format!("cat <<'END'\n{report}\nEND"));
        let adapters = adapters(worker, &names);
        let taken = adapters.ask(CHECK_LIMIT).unwrap();
        assert_eq!(taken.found.len(), 4);
        assert_eq!(taken.left_out, [id("fake-e")]);
        let size = encoded(taken.found.values().map(|f| f.capability.clone()).collect());
        assert!(
            size <= ENTRIES_MAX && size > ENTRIES_MAX - VALUE_MAX,
            "{size}"
        );
        // What is left out cannot be used.
        adapters.check();
        assert!(adapters.usable(&id("fake-d")).is_some());
        assert!(adapters.usable(&id("fake-e")).is_none());
    }
}

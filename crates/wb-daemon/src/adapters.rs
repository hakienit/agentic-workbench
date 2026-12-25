//! The adapter report of the worker (docs/specs/WB-010-tasks.md 10.8).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use wb_domain::adapter::{AdapterHealth, HealthStatus};
use wb_domain::values::AgentFrameworkId;
use wb_proto::{Message as _, pb};

use crate::config::{Container, ImageId};
use crate::state;

const CHECK_LIMIT: Duration = Duration::from_secs(10);
/// How long after a check that failed the next one is made, instead of after the hour.
pub const CHECK_AGAIN: Duration = Duration::from_secs(60);
/// What `--version` of the worker of this installation prints.
const WORKER_VERSION: &str = concat!("wb-worker ", env!("CARGO_PKG_VERSION"));
/// The word of `status` for a worker that does not print it.
pub const OTHER_VERSION: &str = "worker_version";
const OUTPUT_MAX: usize = 64 * 1024;
/// What the control plane takes for one capability, and for one report less the three of the host,
/// the projects and the two profiles.
const VALUE_MAX: usize = 4 * 1024;
const ADAPTERS_MAX: usize = 58;
/// All adapter entries of one report as they are encoded, with keys and framing: beside the 1,000
/// streams of a `Hello` the message stays within what the control plane takes (10.8).
const ENTRIES_MAX: usize = 11 * 1024;

/// A configured adapter that can be used.
#[derive(Clone)]
pub struct Adapter {
    /// Holds `repo_config_paths`.
    pub health: AdapterHealth,
    /// `None`: a program of this machine, which `process` runs. Else the image, which `container`
    /// runs (WB-010 part D, 1.4).
    pub image: Option<ImageId>,
}

/// The environment variable that names the program of an adapter for `wb-worker`.
pub fn variable(id: &AgentFrameworkId) -> String {
    let id = id.as_str().to_ascii_uppercase().replace('-', "_");
    format!("WB_ADAPTER_{id}_BINARY")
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
    other_version: AtomicBool,
    /// The last check learned nothing from the worker.
    failed: AtomicBool,
    /// Why, so that a fault that lasts is warned about once.
    said: Mutex<Option<&'static str>>,
    /// `[container]` and the images of `daemon.toml`. Their adapters come from the probe of the
    /// images (`profile.rs`), never from `binaries`.
    runtime: Option<Container>,
    images: BTreeMap<AgentFrameworkId, ImageId>,
}

impl Adapters {
    pub fn new(worker: PathBuf, binaries: BTreeMap<AgentFrameworkId, PathBuf>) -> Adapters {
        Adapters {
            worker,
            binaries,
            renamed: BTreeSet::new(),
            found: Mutex::default(),
            other_version: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            said: Mutex::default(),
            runtime: None,
            images: BTreeMap::new(),
        }
    }

    pub fn contained(
        mut self,
        runtime: Option<Container>,
        images: BTreeMap<AgentFrameworkId, ImageId>,
    ) -> Adapters {
        self.runtime = runtime;
        self.images = images;
        self
    }

    pub fn runtime(&self) -> Option<&Container> {
        self.runtime.as_ref()
    }

    pub fn images(&self) -> &BTreeMap<AgentFrameworkId, ImageId> {
        &self.images
    }

    pub fn renamed(mut self, renamed: BTreeSet<AgentFrameworkId>) -> Adapters {
        self.renamed = renamed;
        self
    }

    fn found(&self) -> MutexGuard<'_, Option<BTreeMap<AgentFrameworkId, Found>>> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// [`Adapters::check`], then the word for `status` about why nothing is reported.
    pub fn check_for(&self, data: &Path) {
        self.check();
        if let Err(e) = state::say_adapters(data, self.refused()) {
            // Only `status` misses it. Not `eprintln!`: it panics when the reader of stderr is gone.
            let line = "wb-daemon: cannot keep the word about the adapters";
            let _ = writeln!(std::io::stderr(), "{line}: {e}");
        }
    }

    /// Runs the worker twice: for its version, then for its adapters. Blocks for at most 20 s.
    /// Without a configured adapter nothing is started.
    pub fn check(&self) {
        self.check_into(&mut |line| {
            let _ = writeln!(std::io::stderr(), "wb-daemon: warning: {line}");
        });
    }

    /// Only a version that was read and is another one takes the adapters away. After any other
    /// failure the result of the last check stays; the first check has none to keep.
    fn check_into(&self, warn: &mut dyn FnMut(String)) {
        let first = !self.checked();
        let version = match self.binaries.is_empty() {
            true => Ok(true),
            false => self.same_version(CHECK_LIMIT),
        };
        // 01 section 10: a worker of another version gets no work, so nothing of it is reported.
        let other = match version {
            Ok(same) => !same,
            Err(_) if first => true,
            Err(why) => return self.keep(why, warn),
        };
        self.other_version.store(other, Ordering::SeqCst);
        let answer = if other {
            let why = version.err().unwrap_or("wb-worker is not of this version");
            warn(format!("no adapter is reported: {why}"));
            Ok(Answer::default())
        } else if self.binaries.is_empty() {
            Ok(Answer::default())
        } else {
            self.ask(CHECK_LIMIT)
        };
        let failed = version.err().or_else(|| answer.as_ref().err().copied());
        self.failed.store(failed.is_some(), Ordering::SeqCst);
        let answer = match answer {
            Ok(answer) => answer,
            Err(why) if first => {
                warn(format!("no adapter is reported: {why}"));
                Answer::default()
            }
            Err(why) => return self.keep(why, warn),
        };
        // `keep` has returned by now: this is the first check, or one that did not fail.
        *self.said() = failed;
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

    fn said(&self) -> MutexGuard<'_, Option<&'static str>> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keep(&self, why: &'static str, warn: &mut dyn FnMut(String)) {
        self.failed.store(true, Ordering::SeqCst);
        if self.said().replace(why) == Some(why) {
            return;
        }
        let again = CHECK_AGAIN.as_secs();
        warn(format!(
            "the adapters of the last check stay, the next one is in {again} s: {why}"
        ));
    }

    /// The last check failed: the next one is due after [`CHECK_AGAIN`].
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    /// `wb-worker --version` by its absolute path, in an empty environment. `Err`: no version was
    /// read, so nothing is known of it.
    fn same_version(&self, limit: Duration) -> Result<bool, &'static str> {
        let out = run(&self.worker, "--version", std::iter::empty(), &[], limit)?;
        let out = out.trim_ascii();
        if !out.starts_with(b"wb-worker ") {
            return Err("the worker did not print its version");
        }
        Ok(out == WORKER_VERSION.as_bytes())
    }

    /// Why the last check reports no adapter, as a word for `status`.
    pub fn refused(&self) -> Option<&'static str> {
        self.other_version
            .load(Ordering::SeqCst)
            .then_some(OTHER_VERSION)
    }

    /// `wb-worker --capabilities`, in an environment built from empty.
    fn ask(&self, limit: Duration) -> Result<Answer, &'static str> {
        let inherited = ["PATH", "LANG"]
            .into_iter()
            .filter_map(|name| Some((name, std::env::var_os(name)?)));
        let output = run(
            &self.worker,
            "--capabilities",
            inherited,
            &self.variables(),
            limit,
        )?;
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
            // An entry that the control plane would refuse takes the whole report with it.
            let (capability, fits) = report_entry(&health.framework_id, value);
            if !self.binaries.contains_key(&health.framework_id) {
                continue;
            }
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
            image: None,
        })
    }

    /// `WB_ADAPTER_<ID>_BINARY` for each configured binary.
    pub fn variables(&self) -> Vec<(String, PathBuf)> {
        self.binaries
            .iter()
            .map(|(id, binary)| (variable(id), binary.clone()))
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

/// The entry of one adapter in a report, and whether the control plane takes it: one that it
/// refuses takes the whole report with it.
fn report_entry(id: &AgentFrameworkId, value: &serde_json::Value) -> (pb::Capability, bool) {
    let text = value.to_string();
    let fits = text.len() <= VALUE_MAX && !text.contains("\\u0000");
    let capability = pb::Capability {
        key: format!("adapter/{}", id.as_str()),
        value: serde_json::from_value(value.clone()).ok(),
    };
    (capability, fits)
}

/// The entry of the adapter `id` of an image, from what the probe read in it, if it can be offered.
/// The probe has checked that it is of `id` and that its home files have plain names.
/// `Err`: the word for `status`.
pub fn offered(
    id: &AgentFrameworkId,
    health: &AdapterHealth,
) -> Result<pb::Capability, &'static str> {
    if !matches!(
        health.status,
        HealthStatus::Healthy | HealthStatus::Degraded
    ) {
        return Err("adapter_unavailable");
    }
    let value = serde_json::to_value(health).map_err(|_| "report_too_big")?;
    match report_entry(id, &value) {
        (capability, true) => Ok(capability),
        (_, false) => Err("report_too_big"),
    }
}

/// The entries of adapters that one report takes, of programs and images together (10.8).
pub fn within_report(entries: Vec<pb::Capability>) -> Vec<pb::Capability> {
    let mut size = 0;
    let mut kept = Vec::new();
    for entry in entries {
        let bytes = encoded(vec![entry.clone()]);
        if kept.len() < ADAPTERS_MAX && size + bytes <= ENTRIES_MAX {
            size += bytes;
            kept.push(entry);
        }
    }
    kept
}

/// The stdout of one run, at most `OUTPUT_MAX` bytes and at most `limit` long. The process group is
/// killed at the end, so that a child of the worker does not stay.
fn run<'a>(
    worker: &Path,
    command: &str,
    inherited: impl Iterator<Item = (&'a str, std::ffi::OsString)>,
    variables: &[(String, PathBuf)],
    limit: Duration,
) -> Result<Vec<u8>, &'static str> {
    let mut child = Command::new(worker)
        .arg(command)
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
        // It answers `--version` as the worker of this installation does.
        let version = format!(
            "[ \"$1\" = --version ] && {{ echo '{}'; exit 0; }}",
            super::WORKER_VERSION
        );
        raw_script(&path, &format!("{version}\n{body}"));
        path
    }

    /// A script that is `body` and nothing else.
    pub fn raw_script(path: &Path, body: &str) {
        program(path, &format!("#!/bin/sh\n{body}\n"));
    }

    /// A program that is `text`, for any interpreter.
    pub fn program(path: &Path, text: &str) {
        let made = Command::new("/bin/sh")
            .args([
                "-c",
                "printf '%s' \"$1\" > \"$2\" && chmod 700 \"$2\"",
                "sh",
            ])
            .arg(text)
            .arg(path)
            .status()
            .unwrap();
        assert!(made.success());
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use serde_json::{Value, json};

    use super::testing::{raw_script, script};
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
    fn a_later_check_that_fails_keeps_what_the_last_one_found() {
        let tmp = TempDir::new();
        let report = json!({"adapters": [health("fake-one", "healthy")]}).to_string();
        let good = format!("echo '{report}'");
        let worker = script(tmp.path(), &good);
        let adapters = adapters(worker.clone(), &["fake-one"]);
        adapters.check();
        assert!(!adapters.failed());
        let found = |why: &str| {
            assert_eq!(adapters.capabilities().len(), 1, "{why}");
            assert!(adapters.usable(&id("fake-one")).is_some(), "{why}");
            assert_eq!(adapters.refused(), None, "{why}");
        };

        // Each failure after a check that was fine.
        let fails = |why: &str, fail: &dyn Fn()| {
            fail();
            adapters.check();
            found(why);
            assert!(adapters.failed(), "{why}");
            script(tmp.path(), &good);
            adapters.check();
            found(why);
            assert!(!adapters.failed(), "well again after: {why}");
        };
        fails("no adapters printed", &|| {
            script(tmp.path(), "exit 1");
        });
        fails("no version printed", &|| raw_script(&worker, "exit 1"));
        fails("it cannot be started", &|| {
            std::fs::remove_file(&worker).unwrap();
        });

        raw_script(&worker, "echo 'wb-worker 0.0.0-other'");
        adapters.check();
        assert!(adapters.capabilities().is_empty());
        assert_eq!(adapters.refused(), Some(OTHER_VERSION));
        assert!(!adapters.failed());
    }

    /// There is nothing to keep, so it is taken for another version; the next check comes soon.
    #[test]
    fn a_first_check_that_reads_no_version_reports_nothing() {
        let tmp = TempDir::new();
        let adapters = adapters(tmp.path().join("no-such-worker"), &["fake-one"]);
        adapters.check();
        assert!(adapters.checked() && adapters.failed());
        assert!(adapters.capabilities().is_empty());
        assert_eq!(adapters.refused(), Some(OTHER_VERSION));
    }

    #[test]
    fn a_fault_is_warned_about_once_and_with_its_reason() {
        let tmp = TempDir::new();
        let worker = tmp.path().join("worker");
        let adapters = adapters(worker.clone(), &["fake-one"]);
        let check = || {
            let mut lines = Vec::new();
            adapters.check_into(&mut |line| lines.push(line));
            lines
        };
        let kept = |why: &str| {
            let again = CHECK_AGAIN.as_secs();
            format!("the adapters of the last check stay, the next one is in {again} s: {why}")
        };
        // The first check names why, and a worker that is missing is not one of another version.
        assert_eq!(
            check(),
            ["no adapter is reported: the worker cannot be started"]
        );
        assert!(check().is_empty(), "the same fault");
        // Another reason is said, and once.
        raw_script(&worker, "exit 0");
        assert_eq!(check(), [kept("the worker did not print its version")]);
        assert!(check().is_empty());
        // It was fine in between: the same fault is news again.
        script(tmp.path(), "echo '{\"adapters\": []}'");
        assert!(check().is_empty());
        std::fs::remove_file(&worker).unwrap();
        assert_eq!(check(), [kept("the worker cannot be started")]);
        // So for the report of the adapters, after a version that was read.
        script(tmp.path(), "exit 0");
        assert_eq!(check(), [kept("the worker did not print its adapters")]);
        assert!(check().is_empty());
        raw_script(&worker, "echo 'wb-worker 0.0.0-other'");
        assert_eq!(
            check(),
            ["no adapter is reported: wb-worker is not of this version"]
        );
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

    /// 01 section 10. The answer depends on an empty environment.
    #[test]
    fn a_worker_of_another_version_has_no_adapter() {
        let tmp = TempDir::new();
        let report = json!({ "adapters": [health("fake-good", "healthy")] });
        let longer = format!("{WORKER_VERSION} x");
        for (answer, taken) in [
            (WORKER_VERSION, true),
            ("wb-worker 0.0.0", false),
            (&longer, false),
        ] {
            let path = tmp.path().join("worker");
            let body = format!(
                "[ \"$1\" = --version ] && {{ [ -z \"$HOME\" ] && echo '{answer}'; exit 0; }}\n\
                 echo '{report}'"
            );
            raw_script(&path, &body);
            let adapters = adapters(path, &["fake-good"]);
            let mut lines = Vec::new();
            adapters.check_into(&mut |line| lines.push(line));
            assert_eq!(
                adapters.capabilities().len(),
                usize::from(taken),
                "{answer}"
            );
            assert_eq!(
                adapters.usable(&id("fake-good")).is_some(),
                taken,
                "{answer}"
            );
            assert_eq!(adapters.refused(), (!taken).then_some(OTHER_VERSION));
            assert_eq!(lines.len(), usize::from(!taken), "{lines:?}");
        }
        // The word is kept for `status`, and goes with the next good check.
        let data = tmp.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let path = tmp.path().join("worker");
        for (body, word) in [
            ("exit 1", Some(OTHER_VERSION)),
            (&format!("echo '{WORKER_VERSION}'"), None),
        ] {
            raw_script(&path, body);
            adapters(path.clone(), &["fake-good"]).check_for(&data);
            let kept = std::fs::read_to_string(data.join("adapters")).ok();
            assert_eq!(kept.as_deref(), word, "{body}");
        }
        // Without a configured adapter nothing is started.
        let none = adapters(tmp.path().join("absent"), &[]);
        none.check();
        assert_eq!(none.refused(), None);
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

    /// Each entry passes the limit for one value; three of them pass the limit for all.
    #[test]
    fn the_entries_together_stay_within_11_kib_and_what_is_left_out_is_named() {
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
        assert_eq!(taken.found.len(), 2);
        assert_eq!(taken.left_out, ["fake-c", "fake-d", "fake-e"].map(id));
        let size = encoded(taken.found.values().map(|f| f.capability.clone()).collect());
        assert!(
            size <= ENTRIES_MAX && size > ENTRIES_MAX - VALUE_MAX,
            "{size}"
        );
        // What is left out cannot be used.
        adapters.check();
        assert!(adapters.usable(&id("fake-b")).is_some());
        assert!(adapters.usable(&id("fake-c")).is_none());
    }

    fn health_of(change: serde_json::Value) -> AdapterHealth {
        let mut value = serde_json::json!({
            "frameworkId": "claude-code", "implementation": "acp", "status": "healthy",
            "protocol": "p", "credentialModes": [], "capabilities": [],
            "checkedAt": "2026-12-24T00:00:00.000000Z", "repoConfigPaths": [],
        });
        for (key, new) in change.as_object().unwrap() {
            value[key] = new.clone();
        }
        serde_json::from_value(value).unwrap()
    }

    /// WB-010 part D, 1.5: the adapter of an image is offered only as one of a program would be.
    #[test]
    fn the_adapter_of_an_image_is_offered_only_if_it_can_be_used() {
        let id = AgentFrameworkId::parse("claude-code").unwrap();
        let word = |change| {
            offered(&id, &health_of(change))
                .map(|c| c.key)
                .unwrap_or_else(str::to_owned)
        };
        let key = "adapter/claude-code";
        assert_eq!(word(serde_json::json!({})), key);
        assert_eq!(word(serde_json::json!({"status": "degraded"})), key);
        assert_eq!(
            word(serde_json::json!({"status": "unavailable"})),
            "adapter_unavailable"
        );
        let big = serde_json::json!({"protocol": "x".repeat(VALUE_MAX)});
        assert_eq!(word(big), "report_too_big");
    }

    /// The entries of programs and images together keep the budget of one report.
    #[test]
    fn a_report_takes_58_adapters_and_no_more_bytes_than_it_may() {
        let entry = |n: usize, value: &str| pb::Capability {
            key: format!("adapter/a{n}"),
            value: serde_json::from_value(value.into()).ok(),
        };
        let small: Vec<_> = (0..70).map(|n| entry(n, "")).collect();
        assert_eq!(within_report(small).len(), 58);
        let big = "x".repeat(3000);
        let kept = within_report(
            (0..10)
                .map(|n| entry(n, &big))
                .chain([entry(99, "")])
                .collect(),
        );
        assert!(encoded(kept.clone()) <= ENTRIES_MAX);
        // One that does not fit leaves room for a smaller one after it.
        assert_eq!(kept.len(), 4);
        assert_eq!(kept.last().unwrap().key, "adapter/a99");
    }
}

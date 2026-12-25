//! The probe of the `process` profile and what `status` says of it (WB-010 part C, section 1.5).
//!
//! What the rest of the daemon calls: [`proven`] at admission, [`withdraw`] after a failure that
//! takes the profile away (1.1: the launcher ends with 71, the worker with 30), and [`cgroups`]
//! for the limits of a worker.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tokio::sync::Notify;
use wb_proto::pb;

use crate::adapters::{Adapters, CHECK_AGAIN};
use crate::failpoint::{self, Env};
use crate::limits::{self, Cgroups};
use crate::sandbox::{self, Proven, Refused};
use crate::supervisor::Setup;
use crate::{config, grants, state};

/// The key of the capability.
const CAPABILITY: &str = "isolation/process";
const EVERY: Duration = Duration::from_secs(3600);
/// The one reason that `status` says in other words.
const NO_ADAPTER: &str = "no_adapter";

struct State {
    proven: Option<Proven>,
    /// The next round is due now.
    due: bool,
    /// SIGHUP asked for it: the adapters are checked too.
    hangup: bool,
    /// How often the profile was withdrawn: a probe that began before does not bring it back.
    withdrawn: u64,
    /// The reason of a withdrawal that `status` does not say yet.
    unsaid: Option<&'static str>,
}

struct Profile {
    state: Mutex<State>,
    wake: Condvar,
    /// For the session: what it reports may have changed.
    changed: Notify,
}

static NODE: Profile = Profile::new();
/// Empty without a delegated subtree.
static CGROUPS: OnceLock<Cgroups> = OnceLock::new();

/// The last probe passed and nothing has withdrawn the profile since. Never on macOS.
pub fn proven() -> Option<Proven> {
    NODE.lock().proven
}

/// Takes the profile out at once; the probe runs again right away. `reason` is a word for
/// `status`, in lower case with `_`.
pub fn withdraw(reason: &'static str) {
    NODE.withdraw(reason);
}

/// For the limits of a worker; `None`: they are watched (section 6).
pub fn cgroups() -> Option<&'static Cgroups> {
    CGROUPS.get()
}

/// SIGHUP: probe now and report now, the grants too.
pub fn probe_now() {
    NODE.probe_now();
}

/// Ends when the capabilities may have changed.
pub async fn changed() {
    NODE.changed.notified().await;
}

pub fn capability() -> Option<pb::Capability> {
    let enforced = CGROUPS.get().map(|c| (c.memory(), c.cpu()));
    proven_entry(NODE.lock().proven, enforced)
}

/// For the test of the session: a probe of this process has passed.
#[cfg(test)]
pub fn pass(landlock_abi: u32) {
    let (begun, _, _) = NODE.begin();
    NODE.finish(begun, &Ok(Proven { landlock_abi }));
}

/// For the test of the session: the round after a withdrawal has begun.
#[cfg(test)]
pub fn reason_taken() -> bool {
    NODE.lock().unsaid.is_none()
}

/// `enforced`: with a cgroup, whether memory and CPU are. Processes then are.
fn proven_entry(proven: Option<Proven>, enforced: Option<(bool, bool)>) -> Option<pb::Capability> {
    let (memory, cpu) = enforced.unwrap_or_default();
    let value = serde_json::json!({
        "landlockAbi": proven?.landlock_abi,
        "cgroup": {"memory": memory, "processes": enforced.is_some(), "cpu": cpu},
    });
    Some(pb::Capability {
        key: CAPABILITY.to_owned(),
        value: serde_json::from_value(value).ok(),
    })
}

/// At the start of `run`, with the data directory locked and before any child is started: the
/// daemon takes its cgroup.
pub fn prepare(data: &Path, log: &dyn Fn(&str)) {
    // What an earlier run said tells nothing of this one.
    let _ = state::say_profile(data, None);
    // Without an adapter no worker is started, and nothing changes (1.5).
    let adapters = config::read(data).is_ok_and(|config| !config.binaries.is_empty());
    if cfg!(target_os = "linux") && adapters {
        match Cgroups::start(Path::new(limits::CGROUP_ROOT), Path::new("/proc")) {
            Ok(cgroups) => {
                let _ = CGROUPS.set(cgroups);
            }
            Err(e) => log(&format!("no delegated cgroup, limits are watched: {e}")),
        }
    }
}

/// What the thread of the probe works with.
pub struct Probe {
    data: PathBuf,
    /// Our own program, resolved at the start: an upgrade replaces the file.
    daemon: PathBuf,
    adapters: Arc<Adapters>,
    isolation_off: bool,
}

impl Probe {
    pub fn new(setup: &Setup) -> Probe {
        let daemon = std::env::current_exe().and_then(std::fs::canonicalize);
        Probe {
            data: setup.data.clone(),
            // Empty: the probe cannot start and says so.
            daemon: daemon.unwrap_or_default(),
            adapters: Arc::clone(&setup.adapters),
            isolation_off: failpoint::skip_warning(setup.feed.as_ref()).is_some(),
        }
    }

    /// Call it when the supervisor has started: it has listed `work/` then, so its sweep does not
    /// take the folder of a probe. Nothing is probed on another system than Linux; the adapters are
    /// checked again on every system.
    pub fn start(self) {
        // Once, before any probe. The sweep may be at the same folder; then it removes it.
        if let Err(e) = sandbox::remove_probe_leftovers(&self.data) {
            log(&format!(
                "warning: cannot remove what an earlier probe left: {}",
                e.kind()
            ));
        }
        if let Err(e) = thread::Builder::new().spawn(move || self.serve()) {
            log(&format!("cannot start the probe: {e}"));
        }
    }

    /// Lives as long as the daemon: a launcher dies with the thread that started it.
    fn serve(&self) {
        let env = |name: &str| std::env::var_os(name);
        // The first adapter check runs on a thread of the caller; its version check counts here.
        while !self.adapters.checked() {
            thread::sleep(Duration::from_millis(50));
        }
        let mut last = Last::default();
        loop {
            let probe = || cfg!(target_os = "linux").then(|| self.probe(&env));
            let pause = self.round(&NODE, &mut last, Instant::now(), probe);
            NODE.wait(pause);
        }
    }

    /// One round, and how long until the next one if nothing asks for it before. The hour and
    /// SIGHUP check the adapters and probe (1.5). A withdrawal probes. After a minute only what
    /// failed is done again: the adapter check, or the probe after a reason of `passes`.
    fn round(
        &self,
        node: &Profile,
        last: &mut Last,
        now: Instant,
        probe: impl FnOnce() -> Option<Result<Proven, Refused>>,
    ) -> Duration {
        let (begun, unsaid, hangup) = node.begin();
        let first = last.hour.is_none();
        let all = hangup || last.hour.is_some_and(|hour| now >= hour);
        if let Some(reason) = unsaid {
            self.say(&Err(refused(reason)), &mut last.said);
        }
        // A withdrawal is answered right away: the adapters can wait.
        let check = all || (!first && unsaid.is_none() && self.adapters.failed());
        if check {
            self.adapters.check_for(&self.data);
        }
        let hour = match last.hour {
            Some(hour) if !all => hour,
            _ => now + EVERY,
        };
        last.hour = Some(hour);
        let recovered = check && !self.adapters.failed();
        if (first || all || unsaid.is_some() || recovered || passes(last.reason))
            && let Some(outcome) = probe()
        {
            last.reason = outcome.as_ref().err().map(|refused| refused.reason);
            if node.finish(begun, &outcome) {
                self.say(&outcome, &mut last.said);
            }
        }
        let until_hour = hour.saturating_duration_since(now);
        match self.adapters.failed() || passes(last.reason) {
            true => CHECK_AGAIN.min(until_hour),
            false => until_hour,
        }
    }

    fn probe(&self, env: Env) -> Result<Proven, Refused> {
        if let Some(reason) = self.barred(env) {
            return Err(refused(reason));
        }
        // Read for each probe: a test build takes them from a file (section 9).
        let faults = failpoint::sandbox_faults(env);
        sandbox::probe(&self.daemon, &self.data, None, faults)
    }

    /// Why nothing is tried, if so.
    fn barred(&self, env: Env) -> Option<&'static str> {
        // 10-T-3.
        if self.isolation_off {
            return Some("isolation_skipped");
        }
        if self.adapters.variables().is_empty() {
            return Some(NO_ADAPTER);
        }
        // A worker of another version.
        if let Some(word) = self.adapters.refused() {
            return Some(word);
        }
        // Every execution in `process` would be refused (`grants.rs`).
        grants::problem(&self.data, env)?;
        let home = env("HOME").is_some_and(|home| Path::new(&home).is_absolute());
        Some(if home {
            "grants_not_valid"
        } else {
            "home_not_set"
        })
    }

    /// Only what differs from `said`: a fault that lasts writes no line each minute.
    fn say(&self, outcome: &Result<Proven, Refused>, said: &mut String) {
        let line = line(outcome);
        if line == *said {
            return;
        }
        log(&format!("{CAPABILITY}: {line}"));
        match state::say_profile(&self.data, Some(&line)) {
            Ok(()) => *said = line,
            Err(e) => log(&format!("cannot keep the word about the sandbox: {e}")),
        }
    }
}

/// What the rounds keep.
#[derive(Default)]
struct Last {
    /// When the adapters are checked and probed without being asked; `None` before the first round.
    hour: Option<Instant>,
    /// Why the last probe did not pass.
    reason: Option<&'static str>,
    /// The line that was said last.
    said: String,
}

/// A reason that can go away without a change of the machine: a probe that ran out of time, a
/// repaired `grants.toml` (1.5).
fn passes(reason: Option<&str>) -> bool {
    matches!(
        reason,
        Some("probe_failed" | "probe_timeout" | "grants_not_valid")
    )
}

/// Not `eprintln!`: it panics when the reader of stderr is gone.
fn log(line: &str) {
    let _ = writeln!(std::io::stderr(), "wb-daemon: {line}");
}

fn refused(reason: &'static str) -> Refused {
    Refused {
        reason,
        item: String::new(),
    }
}

/// What `status` prints of one round: the reason word and the step, never a path.
fn line(outcome: &Result<Proven, Refused>) -> String {
    let refused = match outcome {
        Ok(_) => return "reported".to_owned(),
        Err(refused) => refused,
    };
    if refused.reason == NO_ADAPTER {
        return "not probed, no adapter".to_owned();
    }
    let mut line = format!("not reported, {}", refused.reason);
    if !refused.item.is_empty() {
        line = format!("{line} ({})", refused.item);
    }
    let hint = match refused.reason {
        "user_namespaces_refused" => {
            "; the administrator step of deploy/service/README.md installs the AppArmor profile"
        }
        "core_limit_refused" => {
            "; the service has a hard core limit of 0: remove LimitCORE=0 (deploy/service/README.md)"
        }
        "home_not_set" => "; HOME is not set to an absolute path, so no execution is admitted",
        _ => "",
    };
    line + hint
}

impl Profile {
    const fn new() -> Profile {
        Profile {
            state: Mutex::new(State {
                proven: None,
                due: false,
                hangup: false,
                withdrawn: 0,
                unsaid: None,
            }),
            wake: Condvar::new(),
            changed: Notify::const_new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn withdraw(&self, reason: &'static str) {
        let mut state = self.lock();
        state.proven = None;
        state.withdrawn += 1;
        state.unsaid = Some(reason);
        state.due = true;
        drop(state);
        self.wake_all();
    }

    fn probe_now(&self) {
        let mut state = self.lock();
        state.hangup = true;
        state.due = true;
        drop(state);
        self.wake_all();
    }

    /// The thread of the probe, and the session.
    fn wake_all(&self) {
        self.wake.notify_all();
        self.changed.notify_one();
    }

    /// The start of a round: what `finish` compares, the reason that is still to be said, and
    /// whether SIGHUP asked.
    fn begin(&self) -> (u64, Option<&'static str>, bool) {
        let mut state = self.lock();
        state.due = false;
        let hangup = std::mem::take(&mut state.hangup);
        (state.withdrawn, state.unsaid.take(), hangup)
    }

    /// False: the profile was withdrawn while the round ran, and the round counts for nothing.
    fn finish(&self, begun: u64, outcome: &Result<Proven, Refused>) -> bool {
        let mut state = self.lock();
        if state.withdrawn != begun {
            return false;
        }
        let proven = outcome.as_ref().ok().copied();
        if state.proven != proven {
            state.proven = proven;
            self.changed.notify_one();
        }
        true
    }

    /// Until `every` has passed or a round is due.
    fn wait(&self, every: Duration) {
        let _ = self
            .wake
            .wait_timeout_while(self.lock(), every, |state| !state.due);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::time::Instant;

    use wb_domain::values::AgentFrameworkId;

    use super::*;
    use crate::identity::testing::TempDir;

    const PASS: Result<Proven, Refused> = Ok(Proven { landlock_abi: 4 });

    #[test]
    fn a_probe_that_began_before_a_withdrawal_does_not_bring_the_profile_back() {
        let profile = Profile::new();
        let (begun, unsaid, _) = profile.begin();
        assert_eq!(unsaid, None);
        assert!(profile.finish(begun, &PASS));
        assert_eq!(profile.lock().proven, PASS.ok());

        let (begun, _, _) = profile.begin();
        profile.withdraw("sandbox_setup_failed");
        assert_eq!(profile.lock().proven, None);
        assert!(!profile.finish(begun, &PASS));
        assert_eq!(profile.lock().proven, None);
        assert!(profile.lock().due);

        let (begun, unsaid, hangup) = profile.begin();
        assert_eq!(unsaid, Some("sandbox_setup_failed"));
        assert!(!hangup, "a withdrawal is not SIGHUP");
        assert!(profile.finish(begun, &PASS));
        assert_eq!(profile.lock().proven, PASS.ok());

        // A probe that fails takes it away too.
        let (begun, _, _) = profile.begin();
        assert!(profile.finish(begun, &Err(refused("probe_failed"))));
        assert_eq!(profile.lock().proven, None);
    }

    #[test]
    fn a_due_round_does_not_wait() {
        let profile = Profile::new();
        let started = Instant::now();
        thread::scope(|scope| {
            scope.spawn(|| profile.probe_now());
            profile.wait(Duration::from_secs(60));
        });
        assert!(started.elapsed() < Duration::from_secs(30));
        profile.begin();
        profile.wait(Duration::from_millis(20));
        assert!(!profile.lock().due);
    }

    #[tokio::test]
    async fn each_change_wakes_the_session() {
        let profile = Profile::new();
        let woken = || async {
            tokio::time::timeout(Duration::from_millis(100), profile.changed.notified())
                .await
                .is_ok()
        };
        assert!(!woken().await);
        profile.finish(0, &PASS);
        assert!(woken().await, "a pass");
        profile.finish(0, &PASS);
        assert!(!woken().await, "no change");
        profile.withdraw("self_check_failed");
        assert!(woken().await, "a withdrawal");
    }

    #[test]
    fn the_capability_names_the_abi_and_what_is_enforced() {
        assert!(proven_entry(None, Some((true, true))).is_none());
        for (enforced, memory, processes, cpu) in [
            (None, false, false, false),
            (Some((false, true)), false, true, true),
            (Some((true, false)), true, true, false),
        ] {
            let entry = proven_entry(PASS.ok(), enforced).unwrap();
            assert_eq!(entry.key, "isolation/process");
            assert_eq!(
                serde_json::to_value(entry.value).unwrap(),
                serde_json::json!({
                    "landlockAbi": 4.0,
                    "cgroup": {"memory": memory, "processes": processes, "cpu": cpu},
                })
            );
        }
    }

    #[test]
    fn status_gets_the_reason_the_step_and_the_hint() {
        assert_eq!(line(&PASS), "reported");
        assert_eq!(line(&Err(refused(NO_ADAPTER))), "not probed, no adapter");
        let failed = Refused {
            reason: "self_check_failed",
            item: "denied_place".to_owned(),
        };
        assert_eq!(
            line(&Err(failed)),
            "not reported, self_check_failed (denied_place)"
        );
        let hint = line(&Err(refused("user_namespaces_refused")));
        assert!(hint.starts_with("not reported, user_namespaces_refused; "));
        assert!(hint.contains("administrator step"), "{hint}");
        let hint = line(&Err(refused("core_limit_refused")));
        assert!(hint.contains("LimitCORE=0"), "{hint}");
    }

    fn probe(data: &Path, worker: PathBuf, adapters: &[&str]) -> Probe {
        let binaries: BTreeMap<_, _> = adapters
            .iter()
            .map(|name| {
                let id = AgentFrameworkId::parse(name).unwrap();
                (id, PathBuf::from("/bin/agent"))
            })
            .collect();
        Probe {
            data: data.to_owned(),
            daemon: PathBuf::new(),
            adapters: Arc::new(Adapters::new(worker, binaries)),
            isolation_off: false,
        }
    }

    /// Rounds with a worker that notes each adapter check, and a probe that answers `outcome`.
    struct Rounds {
        probe: Probe,
        node: Profile,
        last: Last,
        now: Instant,
        checks: PathBuf,
        probed: u32,
    }

    impl Rounds {
        fn new(tmp: &TempDir) -> Rounds {
            let checks = tmp.path().join("checks");
            let count = format!(
                "echo >> '{}'; echo '{{\"adapters\": []}}'",
                checks.display()
            );
            let worker = crate::adapters::testing::script(tmp.path(), &count);
            let probe = probe(tmp.path(), worker, &["fake"]);
            probe.adapters.check();
            Rounds {
                probe,
                node: Profile::new(),
                last: Last::default(),
                now: Instant::now(),
                checks,
                probed: 0,
            }
        }

        fn run(&mut self, outcome: Result<Proven, &'static str>) -> Duration {
            let probed = &mut self.probed;
            let probe = || {
                *probed += 1;
                Some(outcome.map_err(refused))
            };
            self.probe
                .round(&self.node, &mut self.last, self.now, probe)
        }

        /// The adapter checks after the first one, and the probes, so far.
        fn counts(&self) -> (usize, u32) {
            let checks = std::fs::read_to_string(&self.checks)
                .unwrap()
                .lines()
                .count();
            (checks - 1, self.probed)
        }
    }

    const MINUTE: Duration = Duration::from_secs(60);
    const PASSED: Result<Proven, &'static str> = Ok(Proven { landlock_abi: 4 });

    #[test]
    fn after_three_reasons_the_probe_alone_comes_again_after_a_minute() {
        for (outcome, pause) in [
            (Err("probe_failed"), MINUTE),
            (Err("grants_not_valid"), MINUTE),
            (Err("user_namespaces_refused"), EVERY),
            (Err("probe_timeout"), MINUTE),
            (Err("landlock_too_old"), EVERY),
            (PASSED, EVERY),
        ] {
            let tmp = TempDir::new();
            let mut rounds = Rounds::new(&tmp);
            assert_eq!(rounds.run(outcome), pause, "{outcome:?}");
        }

        let tmp = TempDir::new();
        let mut rounds = Rounds::new(&tmp);
        rounds.run(Err("probe_failed"));
        rounds.now += MINUTE;
        assert_eq!(rounds.run(Err("probe_failed")), MINUTE);
        assert_eq!(rounds.counts(), (0, 2), "the probe, not the adapters");
        // The hour comes all the same, however many minutes were in it.
        rounds.now += EVERY - MINUTE - Duration::from_secs(1);
        assert_eq!(rounds.run(Err("probe_failed")), Duration::from_secs(1));
        assert_eq!(rounds.counts(), (0, 3));
        rounds.now += Duration::from_secs(1);
        rounds.run(PASSED);
        assert_eq!(rounds.counts(), (1, 4), "the hour");
        rounds.node.probe_now();
        rounds.run(PASSED);
        assert_eq!(rounds.counts(), (2, 5), "SIGHUP");
        rounds.node.withdraw("self_check_failed");
        rounds.run(PASSED);
        assert_eq!(rounds.counts(), (2, 6), "a withdrawal");
    }

    #[test]
    fn a_failed_adapter_check_comes_again_after_a_minute() {
        let tmp = TempDir::new();
        let mut rounds = Rounds::new(&tmp);
        rounds.run(Err("user_namespaces_refused"));
        let worker = tmp.path().join("worker");
        let good = std::fs::read_to_string(&worker).unwrap();
        let broken = format!("echo >> '{}'\nexit 1", rounds.checks.display());
        crate::adapters::testing::raw_script(&worker, &broken);
        rounds.node.probe_now();
        assert_eq!(rounds.run(Err("user_namespaces_refused")), MINUTE);
        assert_eq!(rounds.counts(), (1, 2));
        rounds.now += MINUTE;
        assert_eq!(rounds.run(Err("user_namespaces_refused")), MINUTE);
        assert_eq!(rounds.counts(), (2, 2), "nothing new, so no probe");
        // A withdrawal does not wait for the adapters.
        rounds.node.withdraw("self_check_failed");
        rounds.run(Err("user_namespaces_refused"));
        assert_eq!(rounds.counts(), (2, 3));
        crate::adapters::testing::program(&worker, &good);
        rounds.now += MINUTE;
        let left = rounds.run(PASSED);
        assert_eq!(rounds.counts(), (3, 4), "it answers again: probed at once");
        assert!(left > MINUTE, "{left:?}");
    }

    #[test]
    fn a_line_is_said_only_when_it_changes() {
        let tmp = TempDir::new();
        let mut rounds = Rounds::new(&tmp);
        let kept = tmp.path().join("profile");
        let mut said = |outcome| {
            let _ = std::fs::remove_file(&kept);
            rounds.run(outcome);
            std::fs::read_to_string(&kept).ok()
        };
        let failed = "not reported, probe_failed".to_owned();
        assert_eq!(said(Err("probe_failed")), Some(failed.clone()));
        assert_eq!(said(Err("probe_failed")), None);
        assert_eq!(said(PASSED), Some("reported".to_owned()));
    }

    #[test]
    fn nothing_is_probed_for_a_node_that_could_admit_nothing() {
        let tmp = TempDir::new();
        let absolute = |_: &str| Some(OsString::from("/home/someone"));
        let none = |_: &str| None;
        let relative = |_: &str| Some(OsString::from("home"));
        let worker = PathBuf::from("/no/such/worker");

        let mut ready = probe(tmp.path(), worker.clone(), &["fake"]);
        assert_eq!(ready.barred(&absolute), None);
        for env in [&none as Env, &relative] {
            assert_eq!(ready.barred(env), Some("home_not_set"));
        }
        std::fs::write(tmp.path().join("grants.toml"), "not toml [").unwrap();
        assert_eq!(ready.barred(&absolute), Some("grants_not_valid"));

        ready.adapters.check();
        assert_eq!(ready.barred(&absolute), Some("worker_version"));
        let without = probe(tmp.path(), worker, &[]);
        assert_eq!(without.barred(&absolute), Some(NO_ADAPTER));
        ready.isolation_off = true;
        assert_eq!(ready.barred(&absolute), Some("isolation_skipped"));
    }
}

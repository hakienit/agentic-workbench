//! What the supervisor does for the `container` profile beside an attempt of its own
//! (docs/specs/WB-010-tasks-d.md section 1.6): the end of a container, what that end says of the
//! execution, and the round that removes the containers of no living attempt.

use std::io;
use std::path::PathBuf;
use std::time::Instant;

use uuid::Uuid;

use super::journal::{self, Facts, Failure};
use super::{Parts, Shared, lock};
use crate::container::{Name, Socket, State};
use crate::{profile, sandbox, state};

/// The launcher mode lost the connection before it knew the end of the container (1.2).
const LOST: i32 = 72;

/// The end of a container (1.6): its state, a kill if it runs, then away with it. `Ok` only when
/// it is gone. Call it only when the launcher mode is dead: before that "gone" says nothing.
/// `seen`: the state it was in before it was removed, kept over a retry.
pub(super) fn end(
    parts: &dyn Parts,
    at: &Socket,
    node: Uuid,
    name: &Name,
    seen: &mut Option<State>,
) -> io::Result<()> {
    let mut now = parts.state(at, node, name)?;
    if now == State::Running {
        // A refusal can also mean that it ended meanwhile: the state says.
        let killed = parts.kill_container(at, node, name);
        if killed.is_ok() {
            // Kept also over a later try: this end is the daemon's doing.
            *seen = Some(State::Running);
        }
        now = parts.state(at, node, name)?;
        if now == State::Running {
            let still = || io::Error::other("the container still runs");
            return Err(killed.err().unwrap_or_else(still));
        }
    }
    // A mark for memory is then not why it ended: the worker was still alive.
    if *seen == Some(State::Running)
        && let State::Ended { out_of_memory, .. } = &mut now
    {
        *out_of_memory = false;
    }
    // Before the removal: after it only "gone" is left to be seen. An end that was seen stands, so
    // that a later try does not take the runtime's mark again.
    let ended = matches!(seen, Some(State::Ended { .. }));
    if !ended && (seen.is_none() || now != State::Gone) {
        *seen = Some(now);
    }
    if now != State::Gone {
        parts.remove_container(at, node, name)?;
    }
    Ok(())
}

/// What the end of a contained attempt is (1.2, 1.6). `facts` holds how the launcher mode ended;
/// `seen`: the state of the container after that.
pub(super) fn result(facts: &mut Facts, seen: State) -> Option<Failure> {
    // 71: nothing was built. A start call can still have started the container.
    if facts.exit_code == Some(i32::from(sandbox::SETUP_FAILED)) && !facts.end_stored {
        let ran = !matches!(seen, State::Created | State::Gone);
        return Some(Failure::new("sandbox.setup_failed", "setup", ran));
    }
    // The mark of Docker, for a worker that was killed itself: it left no end, and the daemon had
    // no reason of its own to stop it. Code 137 alone says nothing.
    let killed = matches!(
        seen,
        State::Ended { code, out_of_memory: true } if code > 128
    );
    if killed
        && !facts.end_stored
        && !facts.full
        && facts.held_back.is_none()
        && facts.stopped_for.is_none()
        && facts.shutdown.is_none()
    {
        facts.stopped_for = Some(("limit.memory", ""));
    }
    let failure = journal::result(facts);
    // The mode knows no end of its own then; the runtime does.
    if facts.exit_code == Some(LOST) {
        (facts.exit_code, facts.signal) = match seen {
            State::Ended { code, .. } if code > 128 => {
                (None, Some(super::attempt::signal_name(code - 128)))
            }
            State::Ended { code, .. } => (Some(code), None),
            _ => (None, None),
        };
    }
    failure
}

impl Shared {
    /// Notes that the runtime at `path` does not confirm the end of the open attempt `command`, or
    /// with `None` that it does now. `status` names those sockets.
    pub(super) fn unconfirmed(&self, command: Uuid, path: Option<PathBuf>) {
        let mut open = lock(&self.unconfirmed);
        let changed = match path {
            Some(path) => open.insert(command, path).is_none(),
            None => open.remove(&command).is_some(),
        };
        if !changed {
            return;
        }
        let mut sockets: Vec<String> = open
            .values()
            // One line of plain text, whatever the path holds.
            .map(|path| path.to_string_lossy().escape_default().to_string())
            .collect();
        sockets.sort();
        sockets.dedup();
        let line = (!sockets.is_empty()).then(|| {
            format!(
                "an attempt stays open, the runtime does not confirm the end of its container: {}",
                sockets.join(", ")
            )
        });
        if let Err(e) = state::say_unconfirmed(&self.data, line.as_deref()) {
            log!("cannot keep the word about a container: {e}");
        }
    }

    /// Each 60 s, the first time at once, on a thread of its own: a runtime that does not answer
    /// holds up no command and no attempt. `waiting`: the open attempts of containers that the
    /// start found; they are tried here and nowhere else, so none is confirmed twice.
    pub(super) fn clean(&self, mut waiting: Vec<Uuid>) {
        let mut say = true;
        while self.stop.get().is_none() {
            // Before the round, which waits for a running probe.
            let until = Instant::now() + self.timing.sweep_budget;
            waiting.retain(|&command| {
                // A stop leaves what still waits to the next start.
                self.stop.get().is_some()
                    || !self
                        .try_recover(command, say, until)
                        .unwrap_or_else(|e| super::fatal("cannot clean up an attempt", &e))
            });
            say = false;
            if self.stop.get().is_none() {
                self.clean_once();
            }
            // `wake` is notified at a stop, under this lock.
            let dead = lock(&self.dead);
            drop(
                self.wake
                    .wait_timeout_while(dead, self.timing.survivor, |_| self.stop.get().is_none()),
            );
        }
    }

    /// Removes the containers of this node that belong to no living attempt, also of this boot.
    pub(super) fn clean_once(&self) {
        let Some(at) = self.parts.runtime() else {
            return;
        };
        // The containers of a running probe count as living.
        let _probes = profile::no_probe();
        let list = match self.parts.containers(&at, self.node_id) {
            Ok(list) => list,
            Err(e) => return log!("cannot list the containers: {e}"),
        };
        // Read after the list, so that an attempt that has just begun is never hit.
        let living: Vec<Uuid> = lock(&self.journal)
            .open_attempts()
            .iter()
            .map(|open| open.entry.worker)
            .collect();
        for found in list {
            if found.worker.is_some_and(|w| living.contains(&w)) {
                continue;
            }
            // A label that is missing or broken: the name is all there is to say of it.
            let what = &found.name;
            match self.parts.remove_container(&at, self.node_id, what) {
                Ok(()) => log!("removed a container of no living attempt: {what:?}"),
                Err(e) => log!("cannot remove a container of no living attempt: {what:?}: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use serde_json::json;
    use wb_proto::pb;

    use super::super::Real;
    use super::*;
    use crate::adapters::Adapters;
    use crate::container::Leftover;
    use crate::identity::testing::TempDir;
    use crate::supervisor::attempt::Timing;
    use crate::supervisor::journal::{Entry, Journal, Record};
    use crate::supervisor::testing::{
        self, Events, Node, Options, Order, child, frames, image, order, socket,
    };

    const SOCKET: &str = "/run/r.sock";
    const ENDED: State = State::Ended {
        code: 0,
        out_of_memory: false,
    };
    /// Says hello and takes `Start`, as the worker in a container does.
    const STARTED: &str = "hello(1); spit(\"$dir/start\", start());";

    /// A node whose adapter has an image, and whose launcher mode is the script.
    fn node(body: &str, state: Option<State>) -> Node {
        node_of(body, state, Timing::default().hello)
    }

    fn node_of(body: &str, state: Option<State>, hello: Duration) -> Node {
        // The proxy of a launched attempt binds a socket in `run/`.
        let node = Node::with(Options {
            short: true,
            timing: Timing {
                hello,
                survivor: Duration::from_millis(100),
                kill_again: Duration::from_millis(100),
                ..Timing::default()
            },
            ..Options::default()
        });
        node.worker(body);
        *lock(&node.stand.launcher) = Some(node.tmp.path().join("worker"));
        let mut engine = lock(&node.stand.engine);
        engine.runtime = Some(socket(SOCKET));
        engine.image = Some(image());
        engine.state = state;
        drop(engine);
        node
    }

    /// Two slots, and a runtime that is asked again soon.
    fn soon() -> Options {
        Options {
            max_workers: 2,
            timing: Timing {
                survivor: Duration::from_millis(100),
                ..Timing::default()
            },
            ..Options::default()
        }
    }

    fn command() -> pb::Command {
        order(
            1,
            &Order {
                isolation: "container",
                ..Order::default()
            },
        )
    }

    fn ran(node: &Node) -> Vec<String> {
        node.dispatch(command());
        node.wait();
        node.told()
    }

    /// The calls of the runtime, without the rounds and the names.
    fn calls(node: &Node) -> Vec<String> {
        let engine = lock(&node.stand.engine);
        let calls = engine.calls.iter().filter(|c| !c.starts_with("list "));
        calls
            .map(|c| c.split_once(' ').unwrap().0.to_owned())
            .collect()
    }

    fn exit_of(node: &Node) -> (Option<i32>, Option<String>) {
        let events = node.daemon_events();
        let found = events.iter().find_map(|e| match &e.payload {
            Some(pb::platform_event::Payload::WorkerExited(p)) => {
                Some((p.exit_code, p.signal.clone()))
            }
            _ => None,
        });
        found.expect("WORKER_EXITED")
    }

    fn workspace(node: &Node) -> bool {
        fs::read_dir(node.tmp.path().join("work")).is_ok_and(|mut all| all.next().is_some())
    }

    fn status(node: &Node) -> String {
        fs::read_to_string(node.tmp.path().join("container-open")).unwrap_or_default()
    }

    /// The start: the image and the runtime go to the launcher mode, the files of the home folder
    /// stand before it, the record says who answers, and the evidence is read only after the
    /// container is gone.
    #[test]
    fn a_contained_attempt_ends_with_its_container_gone_before_its_evidence_is_read() {
        let node = node(&format!("{STARTED} events('run'); exit 0;"), Some(ENDED));
        lock(&node.stand.engine).home_files = vec![".claude/settings.json".to_owned()];
        // A node with a delegated subtree: the runtime holds the limits of a container, so the
        // attempt gets no cgroup of the daemon.
        let (unit, proc) = (
            node.tmp.path().join("cgroup/unit"),
            node.tmp.path().join("proc"),
        );
        fs::create_dir_all(&unit).unwrap();
        fs::create_dir_all(proc.join("self")).unwrap();
        fs::write(unit.join("cgroup.controllers"), "memory pids cpu").unwrap();
        fs::write(proc.join("self/cgroup"), "0::/unit\n").unwrap();
        let cgroups = crate::limits::Cgroups::start(&node.tmp.path().join("cgroup"), &proc);
        assert!(node.stand.cgroups.set(cgroups.unwrap()).is_ok());
        let mut events = Events::new();
        let success = [
            events.started(),
            events.evidence("result.json", "{}"),
            events.evidence("transcript.ndjson", "{}"),
            events.completed(json!({"ok": true})),
        ];
        node.file("run", &frames(&success));
        let records = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = std::sync::Arc::clone(&records);
        let data = node.tmp.path().to_owned();
        *lock(&node.stand.on_record) = Some(Box::new(move || {
            lock(&seen).push(fs::read_dir(data.join("workers")).map_or(0, Iterator::count));
        }));
        assert_eq!(ran(&node), ["accepted", "started", "exited"]);
        assert_eq!(exit_of(&node), (Some(0), None));
        assert!(!lock(&records).is_empty());
        let engine = lock(&node.stand.engine);
        let launch = &engine.launched[0];
        assert_eq!(launch.image, image());
        assert_eq!(launch.runtime, socket(SOCKET));
        assert_eq!(launch.node, testing::NODE);
        assert_eq!(launch.adapter.as_str(), testing::FRAMEWORK);
        let file = std::path::PathBuf::from(".claude/settings.json");
        assert_eq!(launch.home_files, std::slice::from_ref(&file));
        assert!(launch.attempt_dir.starts_with(node.tmp.path().join("work")));
        let name = format!("{:?}", Name::of(launch.worker));
        assert_eq!(
            engine.calls,
            [
                format!("state {SOCKET} {name}"),
                format!("remove {SOCKET} {name}")
            ]
        );
        drop(engine);
        let log = lock(&node.stand.log).clone();
        let at = |what: &str| {
            let found = log.iter().position(|l| l.starts_with(what));
            found.unwrap_or_else(|| panic!("no {what} in {log:?}"))
        };
        assert!(at(&format!("home {:?}", [&file])) < at("engine state"));
        assert!(at("engine remove") < at("collect result.json"), "{log:?}");
        let start = fs::read(node.tmp.path().join("start")).unwrap();
        assert!(start.windows(6).any(|w| w == b"\x05/work"));
        assert!(lock(&node.stand.withdrawn).is_empty());
    }

    /// 1.2: after code 72 the runtime says how the container ended, and it is killed if it runs.
    #[test]
    fn after_a_lost_connection_a_running_container_is_killed_and_an_ended_one_is_read() {
        let crashed = "failed worker.crashed exit true";
        let killed = State::Ended {
            code: 137,
            out_of_memory: false,
        };
        let node_running = node(&format!("{STARTED} exit 72;"), Some(State::Running));
        lock(&node_running.stand.engine).killed = Some(killed);
        assert_eq!(ran(&node_running).last().unwrap(), crashed);
        assert_eq!(calls(&node_running), ["state", "kill", "state", "remove"]);
        assert_eq!(exit_of(&node_running), (None, Some("SIGKILL".to_owned())));
        assert!(lock(&node_running.stand.withdrawn).is_empty());
        let state = State::Ended {
            code: 3,
            out_of_memory: false,
        };
        let node = node(&format!("{STARTED} exit 72;"), Some(state));
        assert_eq!(ran(&node).last().unwrap(), crashed);
        assert_eq!(calls(&node), ["state", "remove"]);
        assert_eq!(exit_of(&node), (Some(3), None));
        assert!(lock(&node.stand.withdrawn).is_empty());
    }

    /// Docker's mark on a container that the daemon had to kill: an agent may have run out of
    /// memory, the worker was alive.
    #[test]
    fn a_container_that_the_daemon_killed_did_not_end_for_its_memory() {
        let node = node(&format!("{STARTED} exit 72;"), Some(State::Running));
        lock(&node.stand.engine).killed = Some(State::Ended {
            code: 137,
            out_of_memory: true,
        });
        assert_eq!(
            ran(&node).last().unwrap(),
            "failed worker.crashed exit true"
        );
    }

    /// The word "the daemon killed it" outlives a try that could not remove it.
    #[test]
    fn a_failed_removal_does_not_bring_the_mark_for_memory_back() {
        let node = node(&format!("{STARTED} exit 72;"), Some(State::Running));
        {
            let mut engine = lock(&node.stand.engine);
            engine.killed = Some(State::Ended {
                code: 137,
                out_of_memory: true,
            });
            engine.remove_fails = 1;
        }
        assert_eq!(
            ran(&node).last().unwrap(),
            "failed worker.crashed exit true"
        );
        assert_eq!(
            calls(&node),
            ["state", "kill", "state", "remove", "state", "remove"]
        );
    }

    /// The probe's containers belong to no attempt: the round waits for it.
    #[test]
    fn the_round_waits_for_a_running_probe() {
        let node = node("exit 0;", None);
        let probing = profile::no_probe();
        let shared = std::sync::Arc::clone(&node.shared);
        let round = std::thread::spawn(move || shared.clean_once());
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(lock(&node.stand.engine).calls, Vec::<String>::new());
        drop(probing);
        round.join().unwrap();
        assert_eq!(lock(&node.stand.engine).calls, [format!("list {SOCKET} ")]);
    }

    /// The `spawned` line says which runtime was really used; `daemon.toml` may name another one
    /// by now, or none, and that one would say "gone".
    #[test]
    fn without_a_readable_record_the_runtime_of_the_spawned_line_is_asked() {
        for configured in [Some(socket("/run/other.sock")), None] {
            let node = node("exit 0;", Some(ENDED));
            left(&node, Some(socket("/run/old.sock")));
            for file in fs::read_dir(node.tmp.path().join("workers")).unwrap() {
                fs::write(file.unwrap().path(), "{").unwrap();
            }
            lock(&node.stand.engine).runtime = configured;
            let shared = node.restarted();
            shared.recover().unwrap();
            node.until("closed", || node.states().contains(&"closed".to_owned()));
            let asked = lock(&node.stand.engine).calls.clone();
            let of_the_attempt = asked.iter().filter(|c| !c.starts_with("list "));
            assert!(
                of_the_attempt.clone().count() == 2
                    && of_the_attempt.clone().all(|c| c.contains("/run/old.sock")),
                "{asked:?}"
            );
            shared
                .stop
                .set((std::time::Instant::now(), "stopped"))
                .unwrap();
        }
    }

    /// 1.2: after 71 the state says whether a worker may have run, and the profile is out. 04 10:
    /// exit 30 of the worker takes `container`, not `process`.
    #[test]
    fn a_container_that_was_not_built_withdraws_its_own_profile() {
        let built = "container sandbox_setup_failed";
        for (body, state, expected, withdrawn) in [
            ("exit 71;", None, "setup false", built),
            ("exit 71;", Some(State::Created), "setup false", built),
            ("exit 71;", Some(State::Running), "setup true", built),
            ("exit 71;", Some(ENDED), "setup true", built),
            (
                "exit 30;",
                Some(ENDED),
                "self_check false",
                "container self_check_failed",
            ),
        ] {
            let node = node(body, state);
            lock(&node.stand.engine).killed = Some(ENDED);
            let expected = format!("failed sandbox.setup_failed {expected}");
            assert_eq!(ran(&node).last().unwrap(), &expected, "{body} {state:?}");
            assert_eq!(*lock(&node.stand.withdrawn), [withdrawn]);
        }
        // A launcher mode that does not start at all.
        let node = node("exit 0;", None);
        *lock(&node.stand.launcher) = Some(node.tmp.path().join("missing"));
        assert_eq!(
            ran(&node).last().unwrap(),
            "failed sandbox.setup_failed setup false"
        );
        assert_eq!(*lock(&node.stand.withdrawn), [built]);
    }

    /// The launcher mode calls the runtime before the worker can say hello, so it has the time of
    /// those calls on top: a slow runtime is a failed setup, not a worker that broke the protocol.
    #[test]
    fn the_hello_limit_of_a_container_holds_the_calls_of_the_runtime() {
        let slow = "select(undef, undef, undef, 1.5); exit 71;";
        let node = node_of(slow, None, Duration::from_millis(500));
        assert_eq!(
            ran(&node).last().unwrap(),
            "failed sandbox.setup_failed setup false"
        );
        assert_eq!(
            *lock(&node.stand.withdrawn),
            ["container sandbox_setup_failed"]
        );
    }

    #[test]
    fn what_the_end_of_a_container_says_of_the_execution() {
        let marked = |code| State::Ended {
            code,
            out_of_memory: true,
        };
        let judged = |seen, change: fn(&mut Facts)| {
            let mut facts = Facts {
                signal: Some("SIGKILL".to_owned()),
                ..Facts::default()
            };
            change(&mut facts);
            result(&mut facts, seen).map(|f| format!("{} {}", f.code, f.reason))
        };
        let limit = Some("limit.memory ".to_owned());
        let signal = Some("worker.crashed signal".to_owned());
        assert_eq!(judged(marked(137), |_| {}), limit);
        // Code 137 alone says nothing, and podman has no mark.
        let plain = State::Ended {
            code: 137,
            out_of_memory: false,
        };
        assert_eq!(judged(plain, |_| {}), signal);
        // A worker that lived has its own end; the mark was for the agent.
        let exited = |f: &mut Facts| (f.exit_code, f.signal) = (Some(1), None);
        let crashed = Some("worker.crashed exit".to_owned());
        assert_eq!(judged(marked(1), exited), crashed);
        assert_eq!(judged(marked(137), |f| f.end_stored = true), None);
        // A reason of the daemon's own to stop it comes first.
        let wall = |f: &mut Facts| f.stopped_for = Some(("limit.wall_clock", ""));
        assert_eq!(
            judged(marked(137), wall),
            Some("limit.wall_clock ".to_owned())
        );
        let shutdown = |f: &mut Facts| f.shutdown = Some("stopped");
        assert_eq!(
            judged(marked(137), shutdown),
            Some("node.shutdown stopped".to_owned())
        );
        let full = |f: &mut Facts| f.full = true;
        assert_eq!(
            judged(marked(137), full),
            Some("spool.full stall".to_owned())
        );
    }

    /// 1.6: the death is not confirmed: no evidence is read, nothing is deleted, the slot stays.
    #[test]
    fn a_runtime_that_does_not_answer_at_the_end_holds_the_attempt_open() {
        let node = node(&format!("{STARTED} events('run'); exit 0;"), Some(ENDED));
        let mut events = Events::new();
        let success = [
            events.started(),
            events.evidence("result.json", "{}"),
            events.completed(json!({"ok": true})),
        ];
        node.file("run", &frames(&success));
        lock(&node.stand.engine).silent = true;
        node.dispatch(command());
        node.until("two tries", || calls(&node).len() >= 2);
        assert!(workspace(&node));
        assert!(!node.states().contains(&"closed".to_owned()));
        assert_eq!(lock(&node.shared.slots).threads, 1);
        let log = lock(&node.stand.log).clone();
        assert!(!log.iter().any(|l| l.starts_with("collect")), "{log:?}");
        assert!(status(&node).ends_with(SOCKET), "{}", status(&node));
        lock(&node.stand.engine).silent = false;
        node.wait();
        assert!(!workspace(&node));
        assert_eq!(status(&node), "");
    }

    /// A stop of the daemon ends the wait, and leaves the attempt as it is to the next start.
    #[test]
    fn a_stop_leaves_an_unconfirmed_attempt_open() {
        let node = node("exit 0;", Some(ENDED));
        lock(&node.stand.engine).silent = true;
        node.dispatch(command());
        node.until("a try", || !calls(&node).is_empty());
        node.shared
            .stop
            .set((std::time::Instant::now(), "stopped"))
            .unwrap();
        node.wait();
        assert!(workspace(&node));
        assert!(!node.states().contains(&"closed".to_owned()));
    }

    /// Admission asked for a runtime; without one nothing is started.
    #[test]
    fn an_image_without_a_runtime_starts_nothing() {
        let node = node("exit 0;", Some(ENDED));
        lock(&node.stand.engine).runtime = None;
        assert_eq!(
            ran(&node).last().unwrap(),
            "failed sandbox.setup_failed setup false"
        );
        assert!(lock(&node.stand.engine).launched.is_empty());
    }

    /// 1.6: a container that no kill ends is not gone either.
    #[test]
    fn a_container_that_survives_its_kill_is_not_removed() {
        let node = node("exit 0;", Some(State::Running));
        let at = socket(SOCKET);
        let name = Name::of(child(1));
        let mut seen = None;
        let ended = end(&*node.shared.parts, &at, testing::NODE, &name, &mut seen);
        assert!(ended.is_err());
        assert_eq!(calls(&node), ["state", "kill", "state"]);
        lock(&node.stand.engine).killed = Some(ENDED);
        end(&*node.shared.parts, &at, testing::NODE, &name, &mut seen).unwrap();
        assert_eq!(seen, Some(ENDED));
    }

    /// 1.6: "gone" before the launcher mode is dead says nothing, so it is not even asked.
    #[test]
    fn the_runtime_is_not_asked_while_the_launcher_mode_lives() {
        let body = format!(
            "{STARTED} spit(\"$dir/up\", 1); select(undef, undef, undef, 0.05) until -e \"$dir/go\"; exit 0;"
        );
        let node = node(&body, None);
        node.dispatch(command());
        node.until("the start", || node.tmp.path().join("up").exists());
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(calls(&node), Vec::<String>::new());
        assert!(workspace(&node));
        node.file("go", b"");
        node.wait();
        assert_eq!(calls(&node), ["state"]);
    }

    /// After `enroll --force` the node has a new id; the container still has the old one.
    #[test]
    fn after_a_restart_the_container_of_an_earlier_node_is_ended() {
        let earlier = Uuid::from_u128(77);
        for (label, gone) in [(earlier, true), (Uuid::from_u128(78), false)] {
            let node = node("exit 0;", Some(State::Running));
            let command = left_of(&node, earlier, Some(socket(SOCKET)));
            {
                let mut engine = lock(&node.stand.engine);
                engine.label = Some(label);
                engine.killed = Some(ENDED);
            }
            let shared = node.restarted();
            let done = shared
                .try_recover(command, false, std::time::Instant::now())
                .unwrap();
            assert_eq!(done, gone);
            let expected: &[&str] = match gone {
                true => &["state", "kill", "state", "remove"],
                // A node that no record names: asked, and never touched.
                false => &["state"],
            };
            assert_eq!(calls(&node), expected);
            assert_eq!(node.states().contains(&"closed".to_owned()), gone);
        }
    }

    /// What a daemon that was killed left: an open attempt that had started, and its record.
    fn left(node: &Node, runtime: Option<Socket>) -> Uuid {
        left_of(node, testing::NODE, runtime)
    }

    fn left_of(node: &Node, of: Uuid, runtime: Option<Socket>) -> Uuid {
        let entry = Entry {
            node: of,
            ..testing::entry(1)
        };
        leave(node, entry, runtime)
    }

    fn leave(node: &Node, entry: Entry, runtime: Option<Socket>) -> Uuid {
        let mut journal = Journal::open(node.tmp.path()).unwrap();
        journal.entry(&entry).unwrap();
        journal.spawned(entry.command, runtime.as_ref()).unwrap();
        drop(journal);
        let dir = node.tmp.path().join("work").join(entry.name());
        fs::create_dir_all(dir.join("run")).unwrap();
        let record = Record {
            boot_id: Uuid::nil(),
            machine_boot: String::new(),
            command: entry.command,
            attempt_dir: dir,
            process: None,
            runtime,
        };
        crate::supervisor::journal::write_record(node.tmp.path(), entry.worker, &record).unwrap();
        entry.command
    }

    /// 1.6: only the runtime of the record says "gone", also when `daemon.toml` names another by
    /// now; while it does not answer the attempt stays open and `status` names the socket.
    #[test]
    fn after_a_restart_only_the_runtime_of_the_record_answers() {
        for configured in [Some(socket("/run/other.sock")), None] {
            let node = node("exit 0;", Some(State::Running));
            let command = left(&node, Some(socket("/run/old.sock")));
            {
                let mut engine = lock(&node.stand.engine);
                engine.runtime = configured;
                engine.silent = true;
            }
            let shared = node.restarted_with(&soon());
            // Not among those that `serve` tries.
            assert!(shared.recover().unwrap().is_empty());
            node.until("asked", || status(&node).ends_with("/run/old.sock"));
            assert!(workspace(&node));
            assert!(node.told().is_empty());
            assert_eq!(lock(&shared.slots).names.keys().next(), Some(&command));
            {
                let mut engine = lock(&node.stand.engine);
                engine.silent = false;
                engine.killed = Some(ENDED);
                engine.calls.clear();
            }
            node.until("the slot", || lock(&shared.slots).names.is_empty());
            let asked = lock(&node.stand.engine).calls.clone();
            let of_the_record = asked.iter().filter(|c| !c.starts_with("list "));
            assert!(
                of_the_record.clone().count() == 4
                    && of_the_record.clone().all(|c| c.contains("/run/old.sock")),
                "{asked:?}"
            );
            assert_eq!(
                node.told().last().unwrap(),
                "failed worker.orphaned daemon_restart true"
            );
            assert_eq!(status(&node), "");
            shared
                .stop
                .set((std::time::Instant::now(), "stopped"))
                .unwrap();
        }
    }

    /// A runtime that hangs holds up neither the start nor a command; the attempt of its
    /// container stays open and keeps its slot.
    #[test]
    fn a_runtime_that_hangs_at_the_start_holds_up_no_command() {
        // The worker of the new attempt waits, so that only its acceptance is seen at first.
        let body = "select(undef, undef, undef, 0.05) until -e \"$dir/go\"; exit 0;";
        let node = node(body, Some(ENDED));
        let old = left(&node, Some(socket(SOCKET)));
        let gate = std::sync::Arc::clone(&lock(&node.stand.engine).gate);
        let held = lock(&gate);
        // The command is one of `process`, on a node that has proven it.
        lock(&node.stand.engine).image = None;
        node.stand.proven.store(true, Ordering::SeqCst);
        let shared = node.restarted_with(&soon());
        let (done, recovered) = std::sync::mpsc::channel();
        let start = std::sync::Arc::clone(&shared);
        std::thread::spawn(move || done.send(start.recover().unwrap()));
        let left = recovered.recv_timeout(Duration::from_secs(5));
        let left = left.expect("the start waits for the runtime");
        assert!(left.is_empty(), "`serve` would try it too: {left:?}");
        assert_eq!(lock(&shared.slots).names.len(), 1);
        shared.handle(testing::command(2));
        assert_eq!(node.told().first().map(String::as_str), Some("accepted"));
        assert!(lock(&shared.journal).open_attempt(old).is_some());
        node.file("go", b"");
        drop(held);
        node.until("both closed", || lock(&shared.slots).names.is_empty());
        shared
            .stop
            .set((std::time::Instant::now(), "stopped"))
            .unwrap();
    }

    /// A stop leaves the attempts that still wait to the next start: the runtime is not asked.
    #[test]
    fn a_stop_leaves_the_waiting_attempts_of_containers_unasked() {
        let node = node("exit 0;", Some(ENDED));
        let first = left(&node, Some(socket(SOCKET)));
        // Each with a record of its own.
        let other = Entry {
            worker: child(2),
            ..testing::entry(2)
        };
        let second = leave(&node, other, Some(socket(SOCKET)));
        let gate = std::sync::Arc::clone(&lock(&node.stand.engine).gate);
        let held = lock(&gate);
        let shared = node.restarted();
        let cleaning = std::sync::Arc::clone(&shared);
        let thread = std::thread::spawn(move || cleaning.clean(vec![first, second]));
        // The one that hangs in the call holds the gate too.
        node.until("the first call", || {
            std::sync::Arc::strong_count(&gate) == 3
        });
        shared
            .stop
            .set((std::time::Instant::now(), "stopped"))
            .unwrap();
        drop(held);
        thread.join().unwrap();
        let asked = lock(&node.stand.engine).calls.clone();
        assert_eq!(
            asked.len(),
            2,
            "state and removal of the first only: {asked:?}"
        );
        assert!(lock(&shared.journal).open_attempt(second).is_some());
    }

    /// The line `ended` is written only after the end of the container was confirmed, so a restart
    /// that finds it asks no runtime.
    #[test]
    fn an_ended_attempt_of_a_container_is_closed_without_the_runtime() {
        let node = node("exit 0;", Some(ENDED));
        let command = left(&node, Some(socket(SOCKET)));
        let ended = crate::supervisor::journal::restarted(true, (0, false));
        Journal::open(node.tmp.path())
            .unwrap()
            .ended(command, &ended)
            .unwrap();
        lock(&node.stand.engine).silent = true;
        let shared = node.restarted();
        assert!(shared.recover().unwrap().is_empty());
        assert!(node.states().contains(&"closed".to_owned()));
        assert_eq!(calls(&node), Vec::<String>::new());
        shared
            .stop
            .set((std::time::Instant::now(), "stopped"))
            .unwrap();
    }

    /// The socket of the configuration that runs stays blocked for a grant, also when
    /// `daemon.toml` names none by now.
    #[test]
    fn the_supervisor_blocks_the_socket_that_it_runs_with() {
        // `Real` reads the home folder of the process, so this has a process with one of its own.
        const CHILD: &str = "WB_UNIT_HOME";
        if std::env::var_os(CHILD).is_none() {
            let home = TempDir::new();
            let name = "supervisor::contained::tests::\
                        the_supervisor_blocks_the_socket_that_it_runs_with";
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name])
                .env(CHILD, "1")
                .env("HOME", home.path())
                .env_remove("XDG_RUNTIME_DIR")
                .output()
                .unwrap();
            let printed = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && printed.contains("1 passed"),
                "{printed}"
            );
            return;
        }
        let tmp = TempDir::new();
        let root = tmp.path().canonicalize().unwrap();
        let (data, folder) = (root.join("data"), root.join("run"));
        fs::create_dir(&data).unwrap();
        fs::create_dir(&folder).unwrap();
        let project = Uuid::from_u128(4);
        let grant = format!(
            "[project.{project}]\npath = \"{}\"\ngranted_at = \"2026-12-24T00:00:00.000000Z\"\n\
             user = {}\nscope = \"policy\"\n",
            folder.display(),
            rustix::process::geteuid().as_raw()
        );
        crate::identity::write_file(&data, "grants.toml", grant.as_bytes()).unwrap();
        crate::identity::write_file(&data, "daemon.toml", b"").unwrap();
        let order = Order {
            isolation: "container",
            ..Order::default()
        };
        let snapshot = testing::snapshot(Uuid::from_u128(1), &order);
        let asked = |runtime| {
            let adapters = Adapters::new("/w".into(), BTreeMap::new());
            let real = Real {
                adapters: std::sync::Arc::new(adapters.contained(runtime, BTreeMap::new())),
                #[cfg(feature = "failpoints")]
                feed: None,
                isolation_off: false,
                daemon: "/d".into(),
            };
            real.consent(&data, project, &snapshot, Some(&folder)).err()
        };
        // Control: without a runtime the folder is one like any other.
        assert_eq!(asked(None), None);
        let at = socket(folder.join("runtime.sock").to_str().unwrap());
        assert_eq!(asked(Some(at)), Some("workspace.repoPath"));
    }

    /// 1.6: a record of `process` asks no runtime.
    #[test]
    fn after_a_restart_an_attempt_of_process_asks_no_runtime() {
        let node = node("exit 0;", None);
        lock(&node.stand.engine).silent = true;
        left(&node, None);
        let shared = node.restarted();
        assert!(shared.recover().unwrap().is_empty());
        assert_eq!(calls(&node), Vec::<String>::new());
        shared
            .stop
            .set((std::time::Instant::now(), "stopped"))
            .unwrap();
    }

    /// 1.6: the round removes what belongs to no living attempt, also of the same boot, and what
    /// has a broken label. It lists first, and a container of an open attempt stays.
    #[test]
    fn the_round_removes_the_containers_of_no_living_attempt() {
        let node = node("exit 0;", None);
        let living = testing::entry(1);
        lock(&node.shared.journal).entry(&living).unwrap();
        let found = |worker: Option<Uuid>, boot| Leftover {
            name: Name::of(worker.unwrap_or(child(9))),
            worker,
            boot: Some(boot),
        };
        lock(&node.stand.engine).leftovers = vec![
            found(Some(living.worker), child(1)),
            found(Some(child(2)), node.shared.boot_id),
            found(None, child(3)),
        ];
        node.shared.clean_once();
        let removed: Vec<String> = lock(&node.stand.engine).calls.clone();
        assert_eq!(
            removed,
            [
                format!("list {SOCKET} "),
                format!("remove {SOCKET} {:?}", Name::of(child(2))),
                format!("remove {SOCKET} {:?}", Name::of(child(9))),
            ]
        );
        // Without a runtime nothing is asked.
        let mut engine = lock(&node.stand.engine);
        engine.runtime = None;
        engine.calls.clear();
        drop(engine);
        node.shared.clean_once();
        assert_eq!(calls(&node), Vec::<String>::new());
        assert_eq!(node.stand.worker_kills.load(Ordering::SeqCst), 0);
    }
}

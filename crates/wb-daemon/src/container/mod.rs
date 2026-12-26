//! The `container` profile (docs/specs/WB-010-tasks-d.md): what the supervisor calls (section 5).

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use uuid::Uuid;
use wb_domain::adapter::AdapterHealth;
use wb_domain::policy::Limits;
use wb_domain::values::AgentFrameworkId;

use crate::config::{Container, ImageId};
use engine::{Engine, TIME_LIMIT};

mod attach;
mod engine;
mod inspect;
mod launcher;
mod options;
mod probe;

/// The time limit of one call to the runtime.
pub const CALL_LIMIT: Duration = engine::TIME_LIMIT;

/// The calls of the launcher mode before its worker can say `Hello`: version, info, image, create,
/// inspect, attach, start. The supervisor's hello limit makes room for each.
pub const RUNTIME_CALLS: u32 = 7;

/// Between two questions about a container that is to end.
const ASK_AGAIN: Duration = Duration::from_millis(100);

/// `argv[1]` of the launcher mode. Started only by the daemon.
pub const MODE: &str = "container-launcher";

/// Arguments of the launcher mode. All are visible to every user of the machine: no secret.
#[derive(Debug, Clone)]
pub struct Launch {
    pub worker: Uuid,
    pub execution: Uuid,
    pub node: Uuid,
    pub boot: Uuid,
    pub parent: u32,
    pub runtime: Socket,
    pub image: ImageId,
    pub attempt_dir: PathBuf,
    pub adapter: AgentFrameworkId,
    pub limits: Limits,
    /// Relative to `/work/home`.
    pub home_files: Vec<PathBuf>,
}

/// The launcher mode: 71 for each failure before the container runs.
pub fn launch(args: &[OsString]) -> ExitCode {
    launcher::launch(args)
}

/// Also kept in the record. The owner is checked at each connect ([`crate::config::socket`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Socket {
    pub path: PathBuf,
    pub accept_rootful: bool,
}

/// `wb-<worker id>`, or the id of a container that [`leftovers`] gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name(String);

impl Name {
    pub fn of(worker: Uuid) -> Name {
        Name(format!("wb-{worker}"))
    }
}

/// `out_of_memory`: the mark of the runtime. Podman never sets it, so `false` says nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Created,
    Running,
    Ended { code: i32, out_of_memory: bool },
    Gone,
}

/// The id and the state of the container of this name. Only the runtime's own "no such
/// container" is [`State::Gone`].
fn found(engine: &impl Engine, node: Uuid, name: &str) -> io::Result<(Option<String>, State)> {
    Ok(match engine.inspect(name)? {
        None => (None, State::Gone),
        Some(doc) => {
            let (id, state) = inspect::state(node, &doc)?;
            (Some(id), state)
        }
    })
}

/// Asks until the state is one that `done` takes. An error of one question is no answer.
fn until(
    engine: &impl Engine,
    node: Uuid,
    id: &str,
    limit: Duration,
    done: fn(State) -> bool,
) -> io::Result<State> {
    let end = Instant::now() + limit;
    loop {
        let asked = found(engine, node, id);
        match asked {
            Ok((_, state)) if done(state) => return Ok(state),
            _ if Instant::now() < end => std::thread::sleep(ASK_AGAIN),
            Ok(_) => return Err(io::ErrorKind::TimedOut.into()),
            Err(e) => return Err(e),
        }
    }
}

fn kill_with(engine: &impl Engine, node: Uuid, name: &str, limit: Duration) -> io::Result<()> {
    let (Some(id), State::Running) = found(engine, node, name)? else {
        return Ok(());
    };
    // A container that ended in between refuses the kill: what counts is its state.
    let killed = engine.kill(&id);
    until(engine, node, &id, limit, |s| s != State::Running)
        .map(drop)
        .map_err(|e| killed.err().unwrap_or(e))
}

fn remove_with(engine: &impl Engine, node: Uuid, name: &str, limit: Duration) -> io::Result<()> {
    kill_with(engine, node, name, limit)?;
    let id = match found(engine, node, name)? {
        (None, _) => return Ok(()),
        // Started again since the kill: never removed by force.
        (_, State::Running) => return Err(io::ErrorKind::ResourceBusy.into()),
        (Some(id), _) => id,
    };
    let removed = engine.remove(&id);
    until(engine, node, &id, limit, |s| s == State::Gone)
        .map(drop)
        .map_err(|e| removed.err().unwrap_or(e))
}

fn leftovers_with(engine: &impl Engine, node: Uuid) -> io::Result<Vec<Leftover>> {
    let listed = engine.list(&format!("{}={node}", options::NODE))?;
    Ok(listed
        .iter()
        .filter_map(|entry| inspect::leftover(node, entry))
        .collect())
}

/// `node`: a container without this label is an error, and is never touched. `Err`: not known.
///
/// This and the three calls below block, and none of them may come from inside an async runtime.
pub fn state(at: &Socket, node: Uuid, name: &Name) -> io::Result<State> {
    Ok(found(&engine::connect(at)?, node, &name.0)?.1)
}

/// `Ok` only when the container does not run.
pub fn kill(at: &Socket, node: Uuid, name: &Name) -> io::Result<()> {
    kill_with(&engine::connect(at)?, node, &name.0, TIME_LIMIT)
}

/// `Ok` only when the container is gone.
pub fn remove(at: &Socket, node: Uuid, name: &Name) -> io::Result<()> {
    remove_with(&engine::connect(at)?, node, &name.0, TIME_LIMIT)
}

/// Every container with the label of this node. `None`: the label is missing or broken.
#[derive(Debug, Clone)]
pub struct Leftover {
    pub name: Name,
    pub worker: Option<Uuid>,
    #[allow(
        dead_code,
        reason = "section 5 has it; the round removes also of the same boot"
    )]
    pub boot: Option<Uuid>,
}

pub fn leftovers(at: &Socket, node: Uuid) -> io::Result<Vec<Leftover>> {
    leftovers_with(&engine::connect(at)?, node)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    Podman,
    Docker,
}

/// What a passed probe found.
#[derive(Debug, Clone)]
pub struct Proven {
    pub runtime: Runtime,
    pub version: String,
    pub rootless: bool,
    /// From `--capabilities` in the image: `readOnlyHomeFiles` of a run comes from here.
    pub health: AdapterHealth,
}

/// `worker` names the containers of this probe: while it runs, they are not leftovers. `Err`: the
/// word for `status`. It blocks, as the calls above do.
pub fn probe(
    config: &Container,
    image: &ImageId,
    adapter: &AgentFrameworkId,
    node: Uuid,
    boot: Uuid,
    worker: Uuid,
    data: &Path,
) -> Result<Proven, &'static str> {
    probe::probe(config, image, adapter, node, boot, worker, data)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use serde_json::{Value, json};

    use super::*;

    const NODE: Uuid = Uuid::from_u128(1);
    /// For a refusal by timeout: the case waits all of it.
    const SOON: Duration = Duration::from_millis(250);
    /// For a success: the case returns as soon as the state is reached, so this never runs out
    /// on a loaded machine, where a late wake-up would end a short budget before the last answer.
    const LONG: Duration = Duration::from_secs(30);

    /// Answers `inspect` from a list, the last one for ever. `None` is a call that fails.
    struct Fake {
        inspect: RefCell<VecDeque<Option<Option<Value>>>>,
        calls: RefCell<Vec<String>>,
        fails: bool,
    }

    impl Fake {
        fn new(inspect: impl IntoIterator<Item = Option<Option<Value>>>) -> Fake {
            Fake {
                inspect: RefCell::new(inspect.into_iter().collect()),
                calls: RefCell::new(Vec::new()),
                fails: false,
            }
        }

        fn did(&self, what: &str, id: &str) -> io::Result<()> {
            self.calls.borrow_mut().push(format!("{what} {}", &id[..1]));
            match self.fails {
                true => Err(io::Error::other("refused")),
                false => Ok(()),
            }
        }
    }

    impl Engine for Fake {
        fn version(&self) -> io::Result<Value> {
            unreachable!()
        }
        fn info(&self) -> io::Result<Value> {
            unreachable!()
        }
        fn images(&self) -> io::Result<Option<Vec<String>>> {
            unreachable!()
        }
        fn create(&self, _: &str, _: &Value) -> io::Result<Value> {
            unreachable!()
        }
        fn inspect(&self, _: &str) -> io::Result<Option<Value>> {
            let mut list = self.inspect.borrow_mut();
            let next = if list.len() > 1 {
                list.pop_front().unwrap()
            } else {
                list[0].clone()
            };
            next.ok_or_else(|| io::Error::other("no answer"))
        }
        fn start(&self, _: &str) -> io::Result<()> {
            unreachable!()
        }
        fn kill(&self, id: &str) -> io::Result<()> {
            self.did("kill", id)
        }
        fn remove(&self, id: &str) -> io::Result<()> {
            self.did("remove", id)
        }
        fn list(&self, label: &str) -> io::Result<Vec<Value>> {
            self.calls.borrow_mut().push(label.to_owned());
            Ok(vec![
                json!({"Id": "c".repeat(64), "Labels": {"wb.node_id": NODE.to_string()}}),
                json!({"Id": "d".repeat(64), "Labels": {"wb.node_id": "another"}}),
            ])
        }
    }

    #[allow(clippy::unnecessary_wraps, reason = "an entry of the fake's list")]
    fn is(status: &str) -> Option<Option<Value>> {
        Some(Some(json!({
            "Id": "c".repeat(64),
            "Config": {"Labels": {"wb.node_id": NODE.to_string()}},
            "State": {"Status": status, "ExitCode": 0, "OOMKilled": false},
        })))
    }

    const GONE: Option<Option<Value>> = Some(None);
    const SILENT: Option<Option<Value>> = None;

    fn calls(fake: &Fake) -> Vec<String> {
        fake.calls.borrow().clone()
    }

    #[test]
    fn a_call_that_fails_is_never_gone() {
        for answer in [SILENT, is("removing")] {
            let fake = Fake::new([answer]);
            assert!(found(&fake, NODE, "n").is_err());
            assert!(kill_with(&fake, NODE, "n", SOON).is_err());
            assert!(remove_with(&fake, NODE, "n", SOON).is_err());
            assert!(calls(&fake).is_empty());
        }
    }

    #[test]
    fn nothing_is_done_to_a_container_that_is_gone() {
        let fake = Fake::new([GONE]);
        assert_eq!(found(&fake, NODE, "n").unwrap().1, State::Gone);
        kill_with(&fake, NODE, "n", LONG).unwrap();
        remove_with(&fake, NODE, "n", LONG).unwrap();
        assert!(calls(&fake).is_empty());
    }

    #[test]
    fn a_foreign_container_is_never_touched() {
        let fake = Fake::new([is("running")]);
        assert!(kill_with(&fake, Uuid::from_u128(2), "n", SOON).is_err());
        assert!(remove_with(&fake, Uuid::from_u128(2), "n", SOON).is_err());
        assert!(calls(&fake).is_empty());
    }

    #[test]
    fn kill_asks_until_the_container_does_not_run() {
        let fake = Fake::new([is("running"), is("stopping"), SILENT, is("exited")]);
        kill_with(&fake, NODE, "n", LONG).unwrap();
        assert_eq!(calls(&fake), ["kill c"]);
        let fake = Fake::new([is("running")]);
        assert!(kill_with(&fake, NODE, "n", SOON).is_err());
        // It ended in between: the refusal of the kill does not count.
        let mut fake = Fake::new([is("running"), is("exited")]);
        fake.fails = true;
        kill_with(&fake, NODE, "n", LONG).unwrap();
    }

    #[test]
    fn remove_kills_first_and_returns_only_when_gone() {
        let fake = Fake::new([
            is("running"),
            is("exited"),
            is("exited"),
            is("removing"),
            GONE,
        ]);
        remove_with(&fake, NODE, "n", LONG).unwrap();
        assert_eq!(calls(&fake), ["kill c", "remove c"]);
        // Never started: removed without a kill.
        let fake = Fake::new([is("created"), is("created"), GONE]);
        remove_with(&fake, NODE, "n", LONG).unwrap();
        assert_eq!(calls(&fake), ["remove c"]);
        let fake = Fake::new([is("exited")]);
        assert!(remove_with(&fake, NODE, "n", SOON).is_err());
        // Running again after the kill: not removed.
        let fake = Fake::new([is("exited"), is("running")]);
        assert!(remove_with(&fake, NODE, "n", SOON).is_err());
        assert!(calls(&fake).is_empty());
    }

    #[test]
    fn leftovers_are_listed_by_the_label_of_the_node() {
        let fake = Fake::new([GONE]);
        let found = leftovers_with(&fake, NODE).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name.0, "c".repeat(64));
        assert_eq!(calls(&fake), [format!("wb.node_id={NODE}")]);
    }

    /// A caller takes `Err` as "alive". Without a runtime nothing may say otherwise, and no probe
    /// passes.
    #[test]
    fn without_a_runtime_nothing_is_gone_or_proven() {
        let at = Socket {
            path: PathBuf::from("/nowhere"),
            accept_rootful: true,
        };
        let name = Name::of(Uuid::nil());
        assert_eq!(name.0, "wb-00000000-0000-0000-0000-000000000000");
        assert!(state(&at, NODE, &name).is_err());
        assert!(kill(&at, NODE, &name).is_err());
        assert!(remove(&at, NODE, &name).is_err());
        assert!(leftovers(&at, NODE).is_err());
        let image = ImageId::parse(&format!("sha256:{}", "0".repeat(64))).unwrap();
        let adapter = AgentFrameworkId::parse("claude-code").unwrap();
        let data = Path::new("/nowhere");
        assert!(probe(&at, &image, &adapter, NODE, NODE, NODE, data).is_err());
    }
}

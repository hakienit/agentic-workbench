//! WB-010 part D, task D-07: the criteria 10D-01 to 10D-08 of the `container` profile
//! (`docs/specs/WB-010-tasks-d.md` section 3), on Linux, in the job `sandbox-container` only. Each
//! run of a key is for one runtime, rootless podman or rootful Docker: the job runs all eight for
//! each. The tests use `sudo` and change the machine, so the guard refuses any other machine.
//!
//! What the job gives, and what each test image holds: `support/images.rs`.
//!
//! The test talks to the runtime itself, by `curl` on the socket and the API that both serve.

mod a_common;
mod b_common;
#[path = "support/images.rs"]
mod images;
mod n_common;
#[path = "support/node.rs"]
mod node;
mod support;

use std::os::unix::fs::{MetadataExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use images::*;
use node::*;
use serde_json::{Value, json};
use support::feed::*;
use support::hello::{self, Udp};
use support::sandbox::*;
use support::server::workspace_root;
use uuid::Uuid;
use wb_domain::policy::RepoAgentConfig;
use wb_domain::values::IsolationProfile;
use wb_proto::pb;
use wb_proto::pb::EventType as Kind;
use wb_proto::pb::platform_event::Payload;

const KEY: &str = "isolation/container";
const WORKER: &str = "/usr/local/bin/wb-worker";
const AGENT: &str = "/opt/wb/adapters/claude-code";
/// The wrapper of 10C-16 (`examples/refuse.rs`) in the test images.
const REFUSE: &str = "/opt/wb/test/refuse";
/// Read-only home files of the adapter (1.3), below `/work`.
const HOME_FILE: &str = "/work/home/.claude/settings.json";
const EBUSY: i64 = 16;

const RECORDING: &str = "recording.jsonl";

/// `node::hang` for a container: the recording is named as a file of the copy of the repository,
/// because no path of the host is there.
fn hang() -> String {
    agent(json!(["hang", RECORDING, 1]))
}

// ---- the runtime, asked by the test itself ----

/// One request, or why there is no answer. `args`: what `curl` gets besides socket and address.
fn request(method: &str, path: &str, args: &[&str]) -> Result<(u16, Vec<u8>), String> {
    let url = format!("http://d/v1.41{path}");
    let out = Command::new("/usr/bin/curl")
        .args(["-sS", "--max-time", "60", "--unix-socket", &socket()])
        .args(["-X", method, "-w", "\n%{http_code}"])
        .args(args)
        .arg(&url)
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let at = out.stdout.iter().rposition(|b| *b == b'\n').unwrap_or(0);
    let code = std::str::from_utf8(&out.stdout[at..]).ok();
    let code = code
        .and_then(|c| c.trim().parse().ok())
        .ok_or("no status")?;
    Ok((code, out.stdout[..at].to_vec()))
}

fn curl(method: &str, path: &str, args: &[&str]) -> (u16, Vec<u8>) {
    request(method, path, args).unwrap_or_else(|why| panic!("{method} {path}: {why}"))
}

/// A request that must work. A JSON body goes in, the JSON answer (or `null`) comes out.
fn api(method: &str, path: &str, body: Option<&Value>) -> Value {
    let body = body.map(Value::to_string);
    let mut args = Vec::new();
    if let Some(body) = &body {
        args.extend([
            "-H",
            "Content-Type: application/json",
            "--data-binary",
            body,
        ]);
    }
    let (code, answer) = curl(method, path, &args);
    assert!(
        (200..300).contains(&code) || code == 304,
        "{method} {path}: {code} {}",
        String::from_utf8_lossy(&answer)
    );
    serde_json::from_slice(&answer).unwrap_or(Value::Null)
}

/// Every container with this label, running or not.
fn listed_containers(label: &str) -> Result<Vec<Value>, String> {
    let filters = format!("filters={}", json!({"label": [label]}));
    let args = [
        "-G",
        "--data-urlencode",
        "all=1",
        "--data-urlencode",
        &filters,
    ];
    let (code, answer) = request("GET", "/containers/json", &args)?;
    if code != 200 {
        return Err(format!("the list of containers: {code}"));
    }
    serde_json::from_slice(&answer).map_err(|e| format!("the list of containers: {e}"))
}

fn containers(label: &str) -> Vec<Value> {
    listed_containers(label).unwrap_or_else(|why| panic!("{why}"))
}

fn of_node(node: &str) -> Vec<Value> {
    containers(&format!("wb.node_id={node}"))
}

fn of_worker(worker: &str) -> Vec<Value> {
    containers(&format!("wb.worker_id={worker}"))
}

fn inspect(id: &str) -> Value {
    api("GET", &format!("/containers/{id}/json"), None)
}

fn text_of_field(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// The one container of a worker, as `inspect` shows it.
fn container_of(worker: &str) -> Value {
    let all = of_worker(worker);
    assert_eq!(all.len(), 1, "the containers of worker {worker}");
    inspect(text_of_field(&all[0]["Id"]))
}

/// Never panics: it also runs while a failed test unwinds. Killed first: a forced removal alone
/// asks PID 1 to stop and on podman waits its 10 s, which `sleep` and the worker let pass (run
/// 51718014066: 246.9 s for t10d03). `v`: the anonymous volumes of the container go with it.
fn remove(id: &str) {
    // Refused for a container that does not run: nothing to do then.
    let _ = request("POST", &format!("/containers/{id}/kill"), &[]);
    match request("DELETE", &format!("/containers/{id}?force=1&v=1"), &[]) {
        Ok((code, _)) if (200..300).contains(&code) || code == 404 => {}
        other => eprintln!(
            "NOT REMOVED: container {id}: {:?}",
            other.map(|(code, _)| code)
        ),
    }
}

/// A container that the test made; removed when dropped.
struct Made(String);

impl Drop for Made {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

/// Removes, when dropped, every container of a node: a failed test leaves none behind. Declared
/// before the node, so that the daemon is dead when it runs.
struct Labelled(String);

impl Drop for Labelled {
    fn drop(&mut self) {
        match listed_containers(&format!("wb.node_id={}", self.0)) {
            Ok(all) => all.iter().for_each(|c| remove(text_of_field(&c["Id"]))),
            Err(why) => eprintln!("NOT REMOVED: containers of node {}: {why}", self.0),
        }
    }
}

/// `Err`: the runtime refused, with its answer.
fn try_create(body: &Value) -> Result<Made, String> {
    let name = format!("wbt-{}", Uuid::now_v7().simple());
    let body = body.to_string();
    let args = [
        "-H",
        "Content-Type: application/json",
        "--data-binary",
        &body,
    ];
    let path = format!("/containers/create?name={name}");
    let (code, answer) = curl("POST", &path, &args);
    let made: Value = serde_json::from_slice(&answer).unwrap_or_default();
    match made["Id"].as_str() {
        Some(id) if (200..300).contains(&code) => Ok(Made(id.to_owned())),
        _ => Err(format!("{code} {}", String::from_utf8_lossy(&answer))),
    }
}

fn create(body: &Value) -> Made {
    try_create(body).unwrap_or_else(|why| panic!("create: {why}"))
}

fn start(made: &Made) {
    api("POST", &format!("/containers/{}/start", made.0), None);
}

/// The exit code, once it has ended.
fn ended(made: &Made) -> i64 {
    let done = api("POST", &format!("/containers/{}/wait", made.0), None);
    done["StatusCode"].as_i64().expect("an exit code")
}

/// A folder of this test that a control writes into, bound at `/out`.
fn out_dir() -> PathBuf {
    let dir = workspace_root()
        .join("target/wb-acceptance/out")
        .join(Uuid::now_v7().to_string());
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

/// The control of an action: a container of `from` with the runtime's own defaults, as root, with
/// only `host` on top; `script` is run by `sh` with `args`. What it wrote to `/out/r`.
fn with_defaults(from: Image, host: Value, script: &str, args: &[String]) -> String {
    let out = out_dir();
    let mut host = host;
    let binds = host["Binds"].as_array().cloned().unwrap_or_default();
    let own = json!(format!("{}:/out", text(&out)));
    host["Binds"] = binds.into_iter().chain([own]).collect();
    let mut cmd = vec![
        "/bin/sh".to_owned(),
        "-c".to_owned(),
        format!("exec >/out/r 2>/out/e\n{script}"),
        "sh".to_owned(),
    ];
    cmd.extend_from_slice(args);
    let made = create(&json!({
        "Image": engine_id(&image(from)), "User": "0:0", "Entrypoint": cmd, "Env": ["WB_OUTPUT_DIR=/out"],
        "HostConfig": host,
    }));
    start(&made);
    let code = ended(&made);
    let said = std::fs::read_to_string(out.join("r")).unwrap_or_default();
    let failed = std::fs::read_to_string(out.join("e")).unwrap_or_default();
    assert_eq!(code, 0, "the control: {said}{failed}");
    said
}

/// The steps of `support/probe_agent.py`, one by one, in a control: the number of each.
fn steps_with_defaults(host: Value, steps: &[Value]) -> Vec<i64> {
    let args: Vec<String> = steps.iter().map(Value::to_string).collect();
    let script = format!("for s; do /usr/bin/python3 -I {AGENT} --step \"$s\"; done");
    let said = with_defaults(Image::Probe, host, &script, &args);
    let got: Vec<i64> = said.lines().map(|l| l.parse().expect("a number")).collect();
    assert_eq!(got.len(), steps.len(), "control: {said}");
    fact(format_args!("control, runtime defaults: {got:?}"));
    got
}

// ---- the node ----

/// An enrolled node whose one adapter is an image, not yet started.
async fn prepared(image: &str, rootful: bool) -> (Labelled, Node) {
    guard_machine();
    // The `binary` that `enrolled` writes is replaced below: an adapter has one of the two.
    let unused = Path::new("unused");
    let mut node = Node::enrolled("", unused, "granted/repo", Some("granted")).await;
    configure(&node, &socket(), image, rootful);
    // More than the 4 KiB of the mask over the agent configuration (1.3).
    let notes = "Count the lines.\n".repeat(512);
    std::fs::write(node.repo.join("CLAUDE.md"), notes).expect("CLAUDE.md");
    std::fs::copy(recording(), node.repo.join(RECORDING)).expect("the recording");
    let id = node.id.clone();
    node.more = Some(Box::new(move || states(&id)));
    let swept = Labelled(node.id.clone());
    (swept, node)
}

fn configure(node: &Node, socket: &str, image: &str, rootful: bool) {
    let config = format!(
        "max_workers = 4\n[container]\nsocket = \"{socket}\"\naccept_rootful = {rootful}\n\
         [adapters.claude-code]\nimage = \"{image}\"\n"
    );
    // The file is there with its mode; a write keeps it.
    std::fs::write(node.data().join("daemon.toml"), config).expect("daemon.toml");
}

/// The state of each container of a node, for a wait that ran out. The worker's stderr is in the
/// lines `worker <id>: ...` of the daemon's log: the runtime keeps none (log driver `none`). Never
/// panics: the message of the wait must not be lost.
fn states(node: &str) -> String {
    let all = listed_containers(&format!("wb.node_id={node}")).map(|all| {
        all.iter()
            .map(|c| format!("{} {} {}", c["Names"], c["State"], c["Status"]))
            .collect::<Vec<_>>()
    });
    format!("containers of the node: {all:?}")
}

/// What a failed wait for a report prints.
async fn evidence(node: &Node) -> String {
    let log = node.run.as_ref().map(|run| run.log_path().to_path_buf());
    let tail = log.as_deref().map(log_tail).unwrap_or_default();
    let stderr = tail
        .lines()
        .filter(|l| l.contains("worker "))
        .collect::<Vec<_>>();
    format!(
        "{}\n--- last lines of the workers' stderr ---\n{}\n--- status ---\n{:?}\n\
         --- last lines of the daemon's log ---\n{tail}",
        states(&node.id),
        stderr.join("\n"),
        status_lines(node).await
    )
}

async fn status_lines(node: &Node) -> Vec<String> {
    let out = node.d.status().await;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.starts_with(KEY) || l.starts_with("container:"))
        .map(str::to_owned)
        .collect()
}

/// The newest report: outer `None`, no report yet; inner `None`, a report without `container`.
fn capability(node: &Node) -> Option<Option<Value>> {
    use pb::daemon_message::Body;
    let received = node.plane.as_ref().expect("the control plane").received();
    let all = received.into_iter().rev().find_map(|m| match m.body {
        Some(Body::Hello(hello)) => Some(hello.capabilities),
        Some(Body::CapabilityReport(report)) => Some(report.capabilities),
        _ => None,
    })?;
    let found = all.into_iter().find(|c| c.key == KEY);
    Some(found.map(|c| serde_json::to_value(&c.value).expect("JSON")))
}

/// Waits until the newest report has the profile; its value.
async fn reported(node: &mut Node) -> Value {
    let end = Instant::now() + SOON;
    loop {
        if let Some(Some(value)) = capability(node) {
            fact(format_args!("reported: {value}"));
            return value;
        }
        let exit = node.run.as_mut().expect("a daemon").exited();
        assert!(
            exit.is_none(),
            "the daemon ended ({exit:?})\n{}",
            evidence(node).await
        );
        assert!(
            Instant::now() < end,
            "`{KEY}` was not reported\n{}",
            evidence(node).await
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Starts the daemon and waits for `status` to say that the profile is not reported. No report
/// ever had it. Gives the lines of `status`.
async fn not_reported(node: &mut Node) -> String {
    node.run_with(&[]);
    let end = Instant::now() + SOON;
    loop {
        let lines = status_lines(node).await.join("\n");
        if lines.contains("not reported") && capability(node).is_some() {
            assert_eq!(capability(node), Some(None), "{lines}");
            fact(format_args!("status: {lines}"));
            return lines;
        }
        assert!(
            Instant::now() < end,
            "`status` never said `not reported`\n{}",
            evidence(node).await
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// A node with the image, the daemon started and the profile reported.
async fn sandbox(which: Image) -> (Labelled, Node) {
    let (swept, mut node) = prepared(&image(which), !podman()).await;
    node.run_with(&[]);
    reported(&mut node).await;
    (swept, node)
}

/// Makes a command one of the profile `container`, with the default of `readOnly` and `deny`.
fn contained(command: &mut Dispatch) {
    command.snapshot.isolation = IsolationProfile::Container;
    // The fixture says `allow`, which only `process` may.
    command.snapshot.filesystem.repo_agent_config = RepoAgentConfig::Ignore;
}

fn offer(node: &Node, prompt: String) -> Dispatch {
    let mut command = node.command(prompt);
    contained(&mut command);
    command
}

/// Every end event of the execution: `completed`, or the code. The worker says how its agent ended,
/// also with `limit.memory`; `Ended::failure` sees only what the daemon says.
fn ends(ended: &Ended) -> Vec<&str> {
    let all = ended.worker.iter().chain(&ended.daemon);
    all.filter_map(|e| match &e.payload {
        Some(Payload::ExecutionCompleted(_)) => Some("completed"),
        Some(Payload::ExecutionFailed(p)) => Some(p.error.as_ref().map_or("", |e| e.code.as_str())),
        _ => None,
    })
    .collect()
}

/// The worker ran in a container.
fn ran_contained(ended: &Ended) {
    let got = ended.started.as_ref().map(|w| w.isolation.as_str());
    assert_eq!(got, Some("container"), "{:?}", ended.failure());
}

async fn attempt_with(
    node: &mut Node,
    action: &[Value],
    change: impl FnOnce(&mut Dispatch),
) -> (Value, Dispatch) {
    let (found, command, ended) = node
        .tried(action, |c| {
            contained(c);
            change(c);
        })
        .await;
    ran_contained(&ended);
    (found, command)
}

async fn errno(node: &mut Node, action: &[Value]) -> i64 {
    let (found, _) = attempt_with(node, action, |_| {}).await;
    found["errno"].as_i64().expect("errno")
}

/// Runs the steps of the agent of several actions in one execution of the probe image.
async fn probe(node: &mut Node, steps: &[Value]) -> Vec<i64> {
    let command = offer(node, format!("wb-probe: {}", Value::from(steps.to_vec())));
    node.dispatch(&command);
    let ended = node.closed(&command).await;
    let found = report(&node.data(), &command.execution, "probe")
        .unwrap_or_else(|| panic!("no report of the agent: {:?}", ended.failure()));
    ran_contained(&ended);
    fact(format_args!("steps and error numbers: {}", found["probe"]));
    let got: Vec<i64> = serde_json::from_value(found["probe"].clone()).expect("error numbers");
    assert_eq!(got.len(), steps.len());
    got
}

/// An execution that stays; its worker and the inspection of its container.
async fn running(node: &mut Node, prompt: String) -> (Dispatch, String, Value) {
    let command = offer(node, prompt);
    node.dispatch(&command);
    let worker = node
        .worker_sent(&command, Kind::AgentStarted)
        .await
        .worker_id;
    let seen = container_of(&worker);
    assert_eq!(seen["State"]["Running"], true, "{}", seen["State"]);
    (command, worker, seen)
}

/// Gone, as the criteria mean it: no container of this worker, running or not.
fn assert_removed(worker: &str) {
    let left = of_worker(worker);
    assert!(
        left.is_empty(),
        "a container of worker {worker} is left: {left:?}"
    );
}

// ---- what `inspect` shows, compared field by field (1.2 step 3) ----

struct Expected {
    image: String,
    node: String,
    worker: String,
    execution: String,
    /// The attempt directory, resolved.
    attempt: PathBuf,
    uid: u32,
    gid: u32,
    memory: u64,
    pids: u64,
    cores: u64,
    file_bytes: u64,
}

fn expected(node: &Node, command: &Dispatch, worker: &str) -> Expected {
    let own = std::fs::metadata(node.root()).expect("the root");
    let limits = command.snapshot.limits;
    Expected {
        image: image(Image::Good),
        node: node.id.clone(),
        worker: worker.to_owned(),
        execution: command.execution.clone(),
        attempt: std::fs::canonicalize(node.workspace(command)).expect("the attempt"),
        uid: own.uid(),
        gid: own.gid(),
        memory: limits.memory_mb << 20,
        pids: limits.max_processes + 160,
        cores: limits.cpu_cores.min(
            api("GET", "/info", None)["NCPU"]
                .as_u64()
                .expect("the processors of the machine"),
        ),
        file_bytes: limits.max_file_bytes,
    }
}

fn empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::String(s) => s.is_empty(),
        _ => false,
    }
}

fn strings(value: &Value) -> Vec<String> {
    let all = value.as_array().into_iter().flatten();
    all.filter_map(|v| v.as_str().map(str::to_owned)).collect()
}

/// The four tmpfs of 1.3, each a text in `HostConfig.Tmpfs`. Sizes and modes as asked.
const TMPFS: [(&str, &str, u64, u32); 4] = [
    ("/tmp", "rw", 67_108_864, 0o1777),
    ("/work/repo-agent-config", "ro", 4096, 0o000),
    ("/var/tmp", "ro", 4096, 0o755),
    ("/dev/mqueue", "ro", 4096, 0o755),
];

/// Those four and no other. The options are a set: podman adds some of its own, and writes a
/// mode without its leading zeros.
fn closed_places(host: &Value) -> bool {
    let has = |(at, access, size, mode): &(&str, &str, u64, u32)| {
        let options: Vec<&str> = text_of_field(&host["Tmpfs"][*at]).split(',').collect();
        let value = |name: &str| options.iter().find_map(|o| o.strip_prefix(name));
        options.contains(access)
            && value("size=").and_then(|v| v.parse().ok()) == Some(*size)
            && value("mode=").and_then(|v| u32::from_str_radix(v, 8).ok()) == Some(*mode)
    };
    host["Tmpfs"]
        .as_object()
        .is_some_and(|all| all.len() == TMPFS.len())
        && TMPFS.iter().all(has)
}

fn own_namespace(mode: &Value) -> bool {
    let mode = text_of_field(mode);
    mode.is_empty() || mode == "private" || mode.starts_with("keep-id")
}

// What podman 4.9.3 shows beyond what was asked (measured in run 51716298245): always
// `container=podman`; for a started container also `HOSTNAME` and two limits that it takes from the
// session of the user. Docker adds nothing.

fn started(seen: &Value) -> bool {
    ["running", "exited"].contains(&text_of_field(&seen["State"]["Status"]))
}

/// The variables of the worker (C 1.4), each once, and what podman adds itself, at most once.
fn variables(seen: &Value, podman: bool) -> bool {
    let mut fixed = [
        "HOME=/work/home",
        "TMPDIR=/work/tmp",
        "WB_OUTPUT_DIR=/work/out",
        "PATH=/usr/local/bin:/usr/bin:/bin",
        "LANG=C.UTF-8",
    ]
    .map(str::to_owned)
    .to_vec();
    fixed.push(format!("WB_ADAPTER_CLAUDE_CODE_BINARY={AGENT}"));
    let mut env = strings(&seen["Config"]["Env"]);
    let mut added = Vec::new();
    if podman {
        added.push("container=podman".to_owned());
        let short = seen["Id"].as_str().and_then(|id| id.get(..12));
        if let Some(short) = short.filter(|_| started(seen)) {
            added.push(format!("HOSTNAME={short}"));
        }
    }
    for one in added {
        if let Some(at) = env.iter().position(|e| *e == one) {
            env.remove(at);
        }
    }
    env.sort();
    fixed.sort();
    env == fixed
}

/// None is sent (1.3). The numbers that podman shows depend on the machine.
fn ulimits(seen: &Value, podman: bool) -> bool {
    let shown = &seen["HostConfig"]["Ulimits"];
    if empty(shown) {
        return true;
    }
    let mut names = vec!["RLIMIT_NOFILE", "RLIMIT_NPROC"];
    podman
        && started(seen)
        && shown.as_array().is_some_and(|all| {
            all.iter().all(|one| {
                let at = names.iter().position(|name| one["Name"] == *name);
                let ordered = one["Soft"].as_u64().zip(one["Hard"].as_u64());
                at.map(|at| names.remove(at)).is_some()
                    && ordered.is_some_and(|(soft, hard)| soft <= hard)
            })
        })
}

/// The attempt directory at `/work` and, below it, the parts of the home folder bound onto
/// themselves (1.3).
const BOUND: [&str; 4] = ["/work", "/work/home", "/work/home/.claude", HOME_FILE];

/// The source of one of them in the attempt directory.
fn source(attempt: &Path, target: &str) -> PathBuf {
    attempt
        .components()
        .chain(Path::new(target).components().skip(2))
        .collect()
}

/// Exactly those four, sent as typed mounts. Docker then shows `Binds` empty; podman shows the
/// same four there again.
fn mounts(found: &Value, attempt: &Path) -> bool {
    let all = found["Mounts"].as_array().cloned().unwrap_or_default();
    let mut seen = Vec::new();
    for m in &all {
        let (from, target) = (
            text_of_field(&m["Source"]),
            text_of_field(&m["Destination"]),
        );
        if m["Type"] == "tmpfs" {
            if !TMPFS.iter().any(|t| t.0 == target) {
                return false;
            }
            continue;
        }
        let Some(at) = BOUND.iter().find(|b| **b == target) else {
            return false;
        };
        let same = Path::new(from) == source(attempt, at);
        if m["Type"] != "bind" || !same || m["RW"] == (target == HOME_FILE) {
            return false;
        }
        seen.push(*at);
    }
    seen.sort_unstable();
    let binds = strings(&found["HostConfig"]["Binds"]);
    let shown = |at: &str| binds.iter().any(|b| b.split(':').nth(1) == Some(at));
    let binds_as_shown = if podman() {
        binds.len() == BOUND.len() && BOUND.iter().all(|at| shown(at))
    } else {
        binds.is_empty()
    };
    seen == BOUND && binds_as_shown
}

/// The names of the fields that do not have the expected value. Closed: a missing value fails.
fn faults(seen: &Value, want: &Expected) -> Vec<&'static str> {
    let (config, host) = (&seen["Config"], &seen["HostConfig"]);
    let program: Vec<String> = [&config["Entrypoint"], &config["Cmd"]]
        .into_iter()
        .flat_map(strings)
        .collect();
    let security = strings(&host["SecurityOpt"]);
    let drop = strings(&host["CapDrop"]);
    let cpus = host["NanoCpus"].as_u64() == Some(want.cores * 1_000_000_000)
        || host["CpuQuota"].as_u64().is_some_and(|quota| {
            quota > 0 && Some(quota) == host["CpuPeriod"].as_u64().map(|p| p * want.cores)
        });
    let labels = config["Labels"].as_object().cloned().unwrap_or_default();
    let label = |key: &str| labels.get(key).map(text_of_field).unwrap_or_default();
    let checks = [
        (
            "image",
            hex(text_of_field(&seen["Image"])) == hex(&want.image),
        ),
        ("program", program == [WORKER, "run", "--id", &want.worker]),
        ("working directory", config["WorkingDir"] == "/work"),
        ("variables", variables(seen, podman())),
        (
            "user",
            config["User"] == format!("{}:{}", want.uid, want.gid).as_str(),
        ),
        ("groups", empty(&host["GroupAdd"])),
        ("privileged", host["Privileged"] == false),
        ("cap-add", empty(&host["CapAdd"])),
        // Podman names each capability of its default set instead of `ALL`.
        (
            "cap-drop",
            drop.iter().any(|c| c == "ALL") || (podman() && drop.len() >= 10),
        ),
        (
            "security options",
            security.len() == 1 && security[0].starts_with("no-new-privileges"),
        ),
        ("pid namespace", own_namespace(&host["PidMode"])),
        ("ipc namespace", host["IpcMode"] == "none"),
        ("uts namespace", own_namespace(&host["UTSMode"])),
        // The measured value only: the others accept an empty text, which could also stand for the
        // host's namespace here.
        (
            "user namespace",
            host["UsernsMode"] == if podman() { "private" } else { "" },
        ),
        ("cgroup namespace", own_namespace(&host["CgroupnsMode"])),
        ("network", host["NetworkMode"] == "none"),
        ("mounts", mounts(seen, &want.attempt)),
        ("tmpfs", closed_places(host)),
        (
            "volumes",
            empty(&config["Volumes"]) && empty(&host["VolumesFrom"]),
        ),
        (
            "devices",
            empty(&host["Devices"]) && empty(&host["DeviceCgroupRules"]),
        ),
        // Podman shows neither list; what holds is read from the mounts below.
        (
            "masked paths",
            podman() || (!empty(&host["MaskedPaths"]) && !empty(&host["ReadonlyPaths"])),
        ),
        ("sysctls", empty(&host["Sysctls"])),
        ("read-only root", host["ReadonlyRootfs"] == true),
        (
            "memory",
            host["Memory"].as_u64() == Some(want.memory) && host["MemorySwap"] == host["Memory"],
        ),
        ("pids", host["PidsLimit"].as_u64() == Some(want.pids)),
        ("cpu", cpus),
        // The measured value of each runtime (1.2 step 3).
        (
            "runtime",
            host["Runtime"] == if podman() { "oci" } else { "runc" },
        ),
        (
            "cgroup parent",
            match podman() {
                true => host["CgroupParent"] == "user.slice",
                false => empty(&host["CgroupParent"]),
            },
        ),
        // Not sent on either runtime (1.3): the worker sets both limits, `holds` reads them.
        ("ulimits", ulimits(seen, podman())),
        (
            "restart",
            ["", "no"].contains(&text_of_field(&host["RestartPolicy"]["Name"])),
        ),
        ("automatic removal", host["AutoRemove"] == false),
        ("init", host["Init"] != true),
        (
            "health check",
            empty(&config["Healthcheck"]) || config["Healthcheck"]["Test"] == json!(["NONE"]),
        ),
        ("log driver", host["LogConfig"]["Type"] == "none"),
        (
            "stdin",
            config["OpenStdin"] == true
                && config["Tty"] == false
                && (podman() || config["StdinOnce"] == true),
        ),
        (
            "labels",
            label("wb.node_id") == want.node
                && label("wb.worker_id") == want.worker
                && label("wb.execution_id") == want.execution
                && !label("wb.boot_id").is_empty()
                && labels.len() == 4,
        ),
    ];
    checks
        .into_iter()
        .filter(|(_, ok)| !ok)
        .map(|(name, _)| name)
        .collect()
}

/// The create body of a container like this one, written from 1.3, under the node label of
/// `want`, which is another one, so that the daemon never counts it as its own.
fn options(seen: &Value, want: &Expected) -> Value {
    let mut env = strings(&seen["Config"]["Env"]);
    env.retain(|e| e != "container=podman" && !e.starts_with("HOSTNAME="));
    let bound = BOUND.map(|target| {
        json!({
            "Type": "bind", "Source": source(&want.attempt, target),
            "Target": target, "ReadOnly": target == HOME_FILE,
        })
    });
    // Podman would copy what lies below into the tmpfs; Docker refuses the word.
    let copy = if podman() { ",notmpcopyup" } else { "" };
    let tmpfs: serde_json::Map<String, Value> = TMPFS
        .iter()
        .map(|(at, access, size, mode)| {
            let options = format!("{access},size={size},mode={mode:03o}{copy}");
            ((*at).to_owned(), Value::String(options))
        })
        .collect();
    let mut host = json!({
        "Privileged": false, "CapDrop": ["ALL"], "SecurityOpt": ["no-new-privileges"],
        "IpcMode": "none", "NetworkMode": "none", "ReadonlyRootfs": true,
        "Mounts": bound, "Tmpfs": tmpfs,
        "Memory": want.memory, "MemorySwap": want.memory, "PidsLimit": want.pids,
        "NanoCpus": want.cores * 1_000_000_000, "LogConfig": {"Type": "none"},
        "RestartPolicy": {"Name": "no"}, "AutoRemove": false, "Init": false,
    });
    if podman() {
        host["UsernsMode"] = json!("keep-id");
    }
    json!({
        "Image": engine_id(&want.image), "Entrypoint": [WORKER],
        "Cmd": ["run", "--id", want.worker], "WorkingDir": "/work", "Env": env,
        "User": format!("{}:{}", want.uid, want.gid),
        "Labels": {
            "wb.node_id": want.node, "wb.boot_id": Uuid::now_v7().to_string(),
            "wb.worker_id": want.worker, "wb.execution_id": want.execution,
        },
        "OpenStdin": true, "StdinOnce": true, "Tty": false, "Healthcheck": {"Test": ["NONE"]},
        "HostConfig": host,
    })
}

/// Sets `at`, a path of one or two keys, also where the key is not there.
fn set(body: &mut Value, at: &str, value: Value) {
    let mut to = body;
    for key in at.split('/').skip(1) {
        to = &mut to[key];
    }
    *to = value;
}

/// Creates the copy and starts it. A runtime may refuse to start a changed one: said, and the
/// created container is compared. `Err`: it refused to create it.
fn started_copy(body: &Value) -> Result<Value, String> {
    let made = try_create(body)?;
    let (code, _) = curl("POST", &format!("/containers/{}/start", made.0), &[]);
    if code != 204 {
        fact(format_args!("a changed copy did not start: {code}"));
    }
    Ok(inspect(&made.0))
}

/// What a container like `body` sees from inside: the device that a copy asks for, a setting of its
/// network and its place in the cgroups. `attempt`: the folder bound at `/work`.
fn seen_inside(mut body: Value, attempt: &Path) -> String {
    let script = "exec >/work/out/inside 2>&1\n\
        if [ -c /dev/wb-null ]; then echo device; else echo no device; fi\n\
        echo ttl $(cat /proc/sys/net/ipv4/ip_default_ttl)\n\
        echo cgroup $(cat /proc/self/cgroup)";
    body["Entrypoint"] = json!(["/bin/sh", "-c", script]);
    body["Cmd"] = json!(["sh"]);
    let out = attempt.join("out/inside");
    let _ = std::fs::remove_file(&out);
    let made = match try_create(&body) {
        Ok(made) => made,
        Err(why) => return why,
    };
    let (code, _) = curl("POST", &format!("/containers/{}/start", made.0), &[]);
    if code != 204 {
        return format!("did not start: {code}");
    }
    let code = ended(&made);
    let said = std::fs::read_to_string(out).unwrap_or_default();
    format!("exit {code}: {}", said.trim().replace('\n', "; "))
}

/// The variables and ulimits that `inspect` shows, for a failure message: names and limits. A value
/// is shown only for a name that can hold no secret.
fn filled_in(seen: &Value) -> String {
    let shown = [
        "HOME",
        "HOSTNAME",
        "LANG",
        "PATH",
        "TERM",
        "TMPDIR",
        "WB_ADAPTER_CLAUDE_CODE_BINARY",
        "WB_OUTPUT_DIR",
        "container",
    ];
    let env: Vec<String> = strings(&seen["Config"]["Env"])
        .into_iter()
        .map(|e| match e.split_once('=') {
            Some((name, _)) if !shown.contains(&name) => format!("{name}=(not shown)"),
            _ => e,
        })
        .collect();
    let ulimits: Vec<String> = seen["HostConfig"]["Ulimits"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|u| format!("{} soft {} hard {}", u["Name"], u["Soft"], u["Hard"]))
        .collect();
    format!(
        "id {:.12}; variables {env:?}; ulimits {ulimits:?}; runtime {}; cgroup parent {}",
        text_of_field(&seen["Id"]),
        seen["HostConfig"]["Runtime"],
        seen["HostConfig"]["CgroupParent"]
    )
}

// ---- what really holds, read by the test from the host ----

fn proc_file(pid: u64, name: &str) -> String {
    let path = format!("/proc/{pid}/{name}");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The mount points of a process and the type of their filesystem.
fn mount_points(pid: u64) -> Vec<(String, String)> {
    proc_file(pid, "mountinfo")
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let point = before.split(' ').nth(4)?;
            Some((point.to_owned(), after.split(' ').next()?.to_owned()))
        })
        .collect()
}

/// The list of 1.5: what a mount point inside may be.
fn listed(point: &str) -> bool {
    let fixed = [
        "/",
        "/tmp",
        "/var/tmp",
        "/work",
        "/work/repo-agent-config",
        "/work/home",
        "/work/home/.claude",
        HOME_FILE,
        "/run",
        "/run/.containerenv",
        "/etc/hosts",
        "/etc/hostname",
        "/etc/resolv.conf",
        "/etc/passwd",
        "/etc/group",
        "/dev",
        "/dev/pts",
        "/dev/mqueue",
        "/dev/null",
        "/dev/zero",
        "/dev/full",
        "/dev/tty",
        "/dev/random",
        "/dev/urandom",
    ];
    let below =
        |dir: &str| point == dir || point.strip_prefix(dir).is_some_and(|r| r.starts_with('/'));
    fixed.contains(&point) || below("/proc") || below("/sys")
}

/// The values of a cgroup file from the cgroup of the process up to the root: the runtime may set
/// a limit on a parent.
fn along(cgroup: &str, file: &str) -> Vec<String> {
    Path::new("/sys/fs/cgroup")
        .join(cgroup.trim_start_matches('/'))
        .ancestors()
        .take_while(|dir| dir.starts_with("/sys/fs/cgroup"))
        .filter_map(|dir| std::fs::read_to_string(dir.join(file)).ok())
        .map(|v| v.trim().to_owned())
        .collect()
}

/// What does not hold for the process 1 of a container, by what the kernel shows of it.
fn holds(pid: u64, want: &Expected) -> Vec<&'static str> {
    let status = proc_file(pid, "status");
    let field = |name: &str| -> Vec<String> {
        let line = status.lines().find_map(|l| l.strip_prefix(name));
        line.unwrap_or_default()
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    };
    // The ids inside: the host shows those of the user namespace of the reader.
    let inside = |name: &str, map: &str| -> Vec<Option<u64>> {
        let map = proc_file(pid, map);
        let ranges: Vec<Vec<u64>> = map
            .lines()
            .map(|l| {
                l.split_whitespace()
                    .filter_map(|v| v.parse().ok())
                    .collect()
            })
            .collect();
        field(name)
            .iter()
            .map(|v| {
                let host: u64 = v.parse().ok()?;
                ranges.iter().find_map(|r| {
                    let (first, outside, count) = (*r.first()?, *r.get(1)?, *r.get(2)?);
                    (host >= outside && host - outside < count).then(|| first + host - outside)
                })
            })
            .collect()
    };
    let all = |name: &str, map: &str, value: u32| {
        let found = inside(name, map);
        !found.is_empty() && found.iter().all(|v| *v == Some(u64::from(value)))
    };
    let limits = proc_file(pid, "limits");
    let limit = |name: &str, value: u64| {
        let line = limits.lines().find_map(|l| l.strip_prefix(name));
        let values: Vec<&str> = line
            .unwrap_or_default()
            .split_whitespace()
            .take(2)
            .collect();
        values == [value.to_string(), value.to_string()]
    };
    let cgroup = proc_file(pid, "cgroup");
    let cgroup = cgroup
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .expect("cgroup v2");
    let of_cgroup = |file: &str| {
        let values = along(cgroup, file);
        values.iter().filter_map(|v| v.parse::<u64>().ok()).min()
    };
    let cpu: Vec<f64> = along(cgroup, "cpu.max")
        .iter()
        .filter_map(|v| {
            let (quota, period) = v.split_once(' ')?;
            Some(quota.parse::<f64>().ok()? / period.parse::<f64>().ok()?)
        })
        .collect();
    let cpu = cpu.into_iter().reduce(f64::min);
    let interfaces: Vec<String> = proc_file(pid, "net/dev")
        .lines()
        .filter_map(|l| l.split_once(':').map(|(name, _)| name.trim().to_owned()))
        .collect();
    let points: Vec<String> = mount_points(pid).into_iter().map(|(p, _)| p).collect();
    let unlisted: Vec<&String> = points.iter().filter(|p| !listed(p)).collect();
    let masks = [
        "/proc/sys",
        "/proc/sysrq-trigger",
        "/proc/kcore",
        "/proc/keys",
        "/sys/firmware",
    ];
    fact(format_args!(
        "pid {pid}: seccomp {:?} filters {:?} uid {:?} CapBnd {:?} interfaces {interfaces:?} \
         memory {:?} swap {:?} pids {:?} cpu {cpu:?} mounts {points:?} not on the list {unlisted:?}",
        field("Seccomp:"),
        field("Seccomp_filters:"),
        field("Uid:"),
        field("CapBnd:"),
        of_cgroup("memory.max"),
        of_cgroup("memory.swap.max"),
        of_cgroup("pids.max"),
    ));
    let mountinfo = proc_file(pid, "mountinfo");
    let read_only = |at: &str| {
        let line = mountinfo
            .lines()
            .rev()
            .find(|l| l.split(' ').nth(4) == Some(at));
        let options = line.and_then(|l| l.split(' ').nth(5)).unwrap_or_default();
        options.split(',').any(|o| o == "ro")
    };
    let checks = [
        (
            "read-only mounts",
            [
                "/var/tmp",
                "/dev/mqueue",
                "/work/repo-agent-config",
                HOME_FILE,
            ]
            .iter()
            .all(|at| read_only(at)),
        ),
        ("seccomp mode", field("Seccomp:") == ["2"]),
        // The runtime's profile and ours.
        (
            "seccomp filters",
            field("Seccomp_filters:")
                .first()
                .and_then(|n| n.parse::<u32>().ok())
                >= Some(2),
        ),
        ("no-new-privileges", field("NoNewPrivs:") == ["1"]),
        (
            "capabilities",
            ["CapInh:", "CapPrm:", "CapEff:", "CapBnd:", "CapAmb:"]
                .iter()
                .all(|set| field(set) == [NO_CAPABILITY]),
        ),
        ("uid", all("Uid:", "uid_map", want.uid) && want.uid != 0),
        (
            "gid",
            all("Gid:", "gid_map", want.gid)
                && inside("Groups:", "gid_map")
                    .iter()
                    .all(|g| *g == Some(u64::from(want.gid))),
        ),
        (
            "pid namespace",
            field("NSpid:").last().is_some_and(|p| p == "1"),
        ),
        ("interfaces", interfaces == ["lo"]),
        ("memory", of_cgroup("memory.max") == Some(want.memory)),
        ("swap", of_cgroup("memory.swap.max") == Some(0)),
        ("pids", of_cgroup("pids.max") == Some(want.pids)),
        ("cpu", cpu == Some(want.cores as f64)),
        ("core size", limit("Max core file size", 1)),
        ("file size", limit("Max file size", want.file_bytes)),
        ("mounts", unlisted.is_empty()),
        ("masks", masks.iter().all(|m| points.iter().any(|p| p == m))),
    ];
    checks
        .into_iter()
        .filter(|(_, ok)| !ok)
        .map(|(name, _)| name)
        .collect()
}

fn pid_of(seen: &Value) -> u64 {
    let pid = seen["State"]["Pid"].as_u64().expect("a pid");
    assert!(pid > 0, "{}", seen["State"]);
    pid
}

/// The rule above, without a runtime: the job runs the ignored tests only, this one runs with the
/// unit tests of the workspace.
#[test]
fn what_podman_adds_is_allowed_and_nothing_else() {
    const SHORT: &str = "022c1febf906";
    let asked = [
        "HOME=/work/home",
        "TMPDIR=/work/tmp",
        "WB_OUTPUT_DIR=/work/out",
        "PATH=/usr/local/bin:/usr/bin:/bin",
        "LANG=C.UTF-8",
        "WB_ADAPTER_CLAUDE_CODE_BINARY=/opt/wb/adapters/claude-code",
    ];
    let doc = |status: &str, more: &[&str], limits: Value| {
        let env: Vec<&str> = asked.iter().chain(more).copied().collect();
        json!({
            "Id": format!("{SHORT}{}", "0".repeat(52)), "State": {"Status": status},
            "Config": {"Env": env}, "HostConfig": {"Ulimits": limits},
        })
    };
    let one = |name: &str, soft: u64, hard: u64| json!({"Name": name, "Soft": soft, "Hard": hard});
    let nofile = one("RLIMIT_NOFILE", 65536, 65536);
    let limits = json!([nofile, one("RLIMIT_NPROC", 1, 2)]);
    let host = format!("HOSTNAME={SHORT}");
    let added = ["container=podman", host.as_str()];

    let measured = doc("running", &added, limits.clone());
    assert!(variables(&measured, true) && ulimits(&measured, true));
    assert!(
        !variables(&measured, false) && !ulimits(&measured, false),
        "Docker"
    );
    let created = doc("created", &added, limits.clone());
    assert!(
        !variables(&created, true) && !ulimits(&created, true),
        "not started"
    );
    assert!(variables(&doc("created", &added[..1], Value::Null), true));
    assert!(
        variables(&doc("running", &[], json!([])), false),
        "as asked"
    );

    for more in [
        ["container=podman", "HOSTNAME=000000000000"],
        ["container=oci", host.as_str()],
        ["container=podman", "container=podman"],
        ["TERM=xterm", host.as_str()],
        ["LANG=C.UTF-8", host.as_str()],
    ] {
        let seen = doc("running", &more, Value::Null);
        assert!(!variables(&seen, true), "{more:?}");
    }
    for limits in [
        json!([one("RLIMIT_CORE", 1, 1)]),
        json!([nofile, one("RLIMIT_CORE", 1, 1)]),
        json!([nofile, nofile]),
        json!([one("RLIMIT_NPROC", 2, 1)]),
        json!([{"Name": "RLIMIT_NPROC"}]),
    ] {
        assert!(
            !ulimits(&doc("running", &added, limits.clone()), true),
            "{limits}"
        );
    }
}

// ---- 10D-01 ----

#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t10d01_without_runtime_image_or_a_passing_self_check_the_profile_is_not_reported() {
    guard_machine();
    // Control: the good image, and `container` is reported.
    {
        let (_swept, _node) = sandbox(Image::Good).await;
    }
    let absent = format!("sha256:{}", "0".repeat(64));
    // The word that `status` must name; the last two are the item names of the worker.
    let cases = [
        ("no runtime", image(Image::Good), true, "socket"),
        ("no image", absent, false, "image"),
        (
            "no filter of its own",
            image(Image::NoFilter),
            false,
            "own_filter",
        ),
        ("stays dumpable", image(Image::Dumpable), false, "dumpable"),
    ];
    for (case, image, no_socket, reason) in cases {
        let (_swept, mut node) = prepared(&image, !podman()).await;
        if no_socket {
            let nowhere = node.root().join("no.sock");
            configure(&node, text(&nowhere), &image, !podman());
        }
        fact(format_args!("case: {case}"));
        let status = not_reported(&mut node).await;
        assert!(
            status.contains(reason),
            "{case}: no `{reason}` in: {status}\n{}",
            evidence(&node).await
        );
        let id = node.id.clone();
        node.until("the container of the probe to go", SOON, |_| {
            of_node(&id).is_empty().then_some(())
        })
        .await;
    }
}

// ---- 10D-02 ----

/// A container that nobody removes is still there after its end: the control of "removed".
fn stays_without_a_removal() {
    let made =
        create(&json!({"Image": engine_id(&image(Image::Good)), "Entrypoint": ["/bin/true"]}));
    start(&made);
    assert_eq!(ended(&made), 0, "control");
    assert_eq!(inspect(&made.0)["State"]["Status"], "exited", "control");
}

#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t10d02_an_execution_in_a_pinned_image_ends_and_its_container_is_removed() {
    guard_machine();
    stays_without_a_removal();
    let (_swept, mut node) = prepared(&image(Image::Good), !podman()).await;
    let stops = Stops::new(&node.root());
    node.run_with(&[stops.var()]);
    reported(&mut node).await;
    // A run that succeeds and one that fails, so that the exit code is not a default: it was
    // read from the container before that was removed.
    for (mode, code, succeeds) in [(json!(["dump"]), 0, true), (json!(["exit", 1]), 10, false)] {
        let command = offer(&node, agent(mode.clone()));
        rearm(&mut node, &stops).await;
        node.dispatch(&command);
        let id = node.id.clone();
        let look = |stop: &str| {
            let left = of_node(&id);
            assert!(
                left.is_empty(),
                "{mode}: a container at the stop {stop}: {left:?}"
            );
        };
        let (seen, ended) = through_stops(&mut node, &command, &stops, look).await;
        assert_eq!(seen, STOPS, "{mode}: the stops of one execution");
        ran_contained(&ended);
        assert_eq!(ended.exit().exit_code, Some(code), "{mode}");
        let ends = ends(&ended);
        assert_eq!(ends.len(), 1, "{mode}: {ends:?}");
        assert_eq!(ends[0] == "completed", succeeds, "{mode}: {ends:?}");
        let worker = ended.started.as_ref().expect("a worker").worker_id.clone();
        assert_removed(&worker);
        let workspace = node.workspace(&command);
        node.until("the folder of the attempt to go", SOON, |_| {
            (!workspace.exists()).then_some(())
        })
        .await;
    }
    // Pinned: the container of an execution has exactly the image of the configuration.
    let (_, _, seen) = running(&mut node, hang()).await;
    assert_eq!(hex(text_of_field(&seen["Image"])), hex(&image(Image::Good)));
}

// ---- 10D-03 ----

#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t10d03_the_running_container_has_what_was_asked_and_it_holds() {
    guard_machine();
    let mark = format!("wbmark-{}", Uuid::now_v7().simple());
    let proxy = var("WB_CONTAINER_PROXY_MARKER");
    let (_swept, mut node) = prepared(&image(Image::Good), !podman()).await;
    node.run_with(&[("WB_MARKER", &mark)]);
    reported(&mut node).await;
    let prompt = format!("{}\n{mark}", hang());
    let (command, worker, seen) = running(&mut node, prompt).await;
    let want = expected(&node, &command, &worker);
    let shown = faults(&seen, &want);
    let held = holds(pid_of(&seen), &want);
    fact(format_args!(
        "`inspect` faults {shown:?}; holds not {held:?}; {}",
        filled_in(&seen)
    ));
    assert_eq!(
        (shown, held),
        (Vec::<&str>::new(), Vec::<&str>::new()),
        "what `inspect` shows, what holds: {}",
        filled_in(&seen)
    );

    // No secret. The search finds what is there.
    let shown = seen.to_string();
    assert!(shown.contains(&worker), "control of the search");
    assert!(
        !shown.contains(&mark),
        "`inspect` shows the prompt or the daemon's environment"
    );
    assert!(
        !shown.contains(&proxy),
        "`inspect` shows the runtime's proxy variable"
    );
    let default = create(&json!({
        "Image": engine_id(&image(Image::Good)), "Entrypoint": ["/bin/true"],
    }));
    fact(format_args!(
        "a container with the runtime's defaults shows the proxy variable: {}",
        inspect(&default.0).to_string().contains(&proxy)
    ));

    // Each check can fail. The copy as it is has no fault; with one option changed, `inspect`
    // of the copy has that one.
    let own = out_dir();
    for dir in ["home/.claude", "tmp", "out", "repo-agent-config"] {
        std::fs::create_dir_all(own.join(dir)).expect("mkdir");
    }
    std::fs::write(own.join("home/.claude/settings.json"), "").expect("settings.json");
    let want_copy = Expected {
        node: Uuid::now_v7().to_string(),
        attempt: std::fs::canonicalize(own).expect("the folder of the copy"),
        ..expected(&node, &command, &worker)
    };
    let copy = options(&seen, &want_copy);
    let unchanged = started_copy(&copy).expect("the copy");
    assert_eq!(
        faults(&unchanged, &want_copy),
        Vec::<&str>::new(),
        "control: {}",
        filled_in(&unchanged)
    );
    let appended = |at: &str, item: &str| {
        let mut all = copy.pointer(at).expect("a list").clone();
        all.as_array_mut().expect("a list").push(json!(item));
        all
    };
    let mut tmpfs = copy["HostConfig"]["Tmpfs"].clone();
    tmpfs.as_object_mut().expect("an object").remove("/var/tmp");
    let mut bound = copy["HostConfig"]["Mounts"].clone();
    bound.as_array_mut().expect("a list").push(json!({
        "Type": "bind", "Source": out_dir(), "Target": "/host",
    }));
    // `/var/tmp` with another access or mode.
    let retyped = |options: &str| {
        let mut all = copy["HostConfig"]["Tmpfs"].clone();
        let more = if podman() { ",notmpcopyup" } else { "" };
        all["/var/tmp"] = json!(format!("{options}{more}"));
        all
    };
    let mut changes: Vec<(&str, &str, Value)> = vec![
        ("privileged", "/HostConfig/Privileged", json!(true)),
        ("cap-add", "/HostConfig/CapAdd", json!(["SYS_ADMIN"])),
        ("cap-drop", "/HostConfig/CapDrop", json!([])),
        (
            "security options",
            "/HostConfig/SecurityOpt",
            json!(["seccomp=unconfined", "no-new-privileges"]),
        ),
        ("security options", "/HostConfig/SecurityOpt", json!([])),
        ("pid namespace", "/HostConfig/PidMode", json!("host")),
        ("ipc namespace", "/HostConfig/IpcMode", json!("private")),
        ("uts namespace", "/HostConfig/UTSMode", json!("host")),
        ("network", "/HostConfig/NetworkMode", json!("bridge")),
        ("user", "/User", json!("0:0")),
        ("read-only root", "/HostConfig/ReadonlyRootfs", json!(false)),
        ("working directory", "/WorkingDir", json!("/tmp")),
        ("memory", "/HostConfig/MemorySwap", json!(want.memory * 2)),
        ("pids", "/HostConfig/PidsLimit", json!(want.pids + 1)),
        (
            "log driver",
            "/HostConfig/LogConfig",
            json!({"Type": "json-file"}),
        ),
        (
            "restart",
            "/HostConfig/RestartPolicy",
            json!({"Name": "always"}),
        ),
        ("automatic removal", "/HostConfig/AutoRemove", json!(true)),
        ("init", "/HostConfig/Init", json!(true)),
        ("stdin", "/OpenStdin", json!(false)),
        ("tmpfs", "/HostConfig/Tmpfs", tmpfs),
        (
            "tmpfs",
            "/HostConfig/Tmpfs",
            retyped("rw,size=4096,mode=755"),
        ),
        (
            "tmpfs",
            "/HostConfig/Tmpfs",
            retyped("ro,size=4096,mode=777"),
        ),
        ("mounts", "/HostConfig/Mounts", bound),
        (
            "variables",
            "/Env",
            appended("/Env", "HTTP_PROXY=http://wb.invalid:1"),
        ),
        ("program", "/Cmd", appended("/Cmd", "--more")),
        ("labels", "/Labels/wb.more", json!("1")),
    ];
    let other_parent = if podman() {
        "app.slice"
    } else {
        "system.slice"
    };
    let device = json!([{
        "PathOnHost": "/dev/null", "PathInContainer": "/dev/wb-null", "CgroupPermissions": "rwm",
    }]);
    let health = json!({"Test": ["CMD", "/bin/true"], "Interval": 3_600_000_000_000_u64});
    changes.extend([
        ("image", "/Image", json!(engine_id(&image(Image::NoFilter)))),
        ("groups", "/HostConfig/GroupAdd", json!(["4"])),
        ("user namespace", "/HostConfig/UsernsMode", json!("host")),
        (
            "cpu",
            "/HostConfig/NanoCpus",
            json!(want.cores * 1_000_000_000 - 500_000_000),
        ),
        ("health check", "/Healthcheck", health),
        (
            "cgroup parent",
            "/HostConfig/CgroupParent",
            json!(other_parent),
        ),
        // Podman lists no volume in the configuration; it is one mount more.
        (
            if podman() { "mounts" } else { "volumes" },
            "/Volumes",
            json!({"/wb-volume": {}}),
        ),
    ]);
    // On Docker every compared field has a changed copy. These are asserted on Docker only: podman
    // is asked too and what it shows is printed, because `inspect` of rootless podman 4.9.3 shows
    // none of them (run 51720954219):
    // - ulimits: this API drops them.
    // - runtime: it says `oci` whatever runs the container.
    // - masked and read-only paths: it shows neither list; `holds` reads the mounts instead.
    // - devices, sysctls: the container has them all the same (asked from inside below, run
    //   51727377642). The self-check finds a device by its mount; nothing finds a sysctl.
    // - cgroup namespace: dropped, the container keeps its own (same run).
    let one = json!([{"Name": "nofile", "Soft": 64, "Hard": 64}]);
    let namespace = ("/HostConfig/CgroupnsMode", json!("host"));
    let sysctls = (
        "/HostConfig/Sysctls",
        json!({"net.ipv4.ip_default_ttl": "77"}),
    );
    let asked_inside = [
        ("/HostConfig/Devices", device.clone()),
        namespace.clone(),
        sysctls.clone(),
    ];
    let docker_only = [
        ("ulimits", "/HostConfig/Ulimits", one),
        (
            "runtime",
            "/HostConfig/Runtime",
            json!("io.containerd.runc.v2"),
        ),
        ("masked paths", "/HostConfig/MaskedPaths", json!([])),
        ("masked paths", "/HostConfig/ReadonlyPaths", json!([])),
        ("devices", "/HostConfig/Devices", device),
        ("cgroup namespace", namespace.0, namespace.1),
        ("sysctls", sysctls.0, sysctls.1),
    ];
    let all = changes.into_iter().map(|change| (true, change));
    let all = all.chain(docker_only.into_iter().map(|change| (!podman(), change)));
    let mut missed = Vec::new();
    for (asserted, (name, at, value)) in all {
        let mut body = copy.clone();
        set(&mut body, at, value);
        let found = started_copy(&body).map(|seen| faults(&seen, &want_copy));
        if !asserted {
            fact(format_args!("copy with {at} changed: {found:?}"));
        } else if !found.as_ref().is_ok_and(|found| found.contains(&name)) {
            missed.push(format!("{name} ({at}): {found:?}"));
        }
    }
    assert!(
        missed.is_empty(),
        "changed copies without their fault: {missed:#?}"
    );

    // Device rules: Docker shows them; podman refuses them without root (run 51720954219).
    let mut body = copy.clone();
    set(
        &mut body,
        "/HostConfig/DeviceCgroupRules",
        json!(["c 1:3 rwm"]),
    );
    let found = started_copy(&body).map(|seen| faults(&seen, &want_copy));
    let refused = "device cgroup rules are not supported in rootless mode";
    assert!(
        match &found {
            Ok(found) => !podman() && found.contains(&"devices"),
            Err(why) => podman() && why.contains(refused),
        },
        "device rules: {found:?}"
    );

    // Dropped, or there and not shown? The unchanged copy is the control of each answer.
    if podman() {
        let inside = seen_inside(copy.clone(), &want_copy.attempt);
        fact(format_args!("inside the copy as it is: {inside}"));
        for (at, value) in asked_inside {
            let mut body = copy.clone();
            set(&mut body, at, value);
            let inside = seen_inside(body, &want_copy.attempt);
            fact(format_args!("inside the copy with {at} changed: {inside}"));
        }
    }

    // And what holds can fail: a privileged container with the runtime's own defaults.
    let loose = create(&json!({
        "Image": engine_id(&image(Image::Good)), "User": "0:0",
        "Entrypoint": ["/bin/sleep", "600"], "HostConfig": {"Privileged": true},
    }));
    start(&loose);
    let found = holds(pid_of(&inspect(&loose.0)), &want);
    for name in [
        "seccomp mode",
        "seccomp filters",
        "no-new-privileges",
        "capabilities",
        "uid",
        "interfaces",
        "memory",
        "swap",
        "pids",
        "cpu",
        "core size",
        "file size",
        "mounts",
        "masks",
        "read-only mounts",
    ] {
        assert!(
            found.contains(&name),
            "control: {name} is not found: {found:?}"
        );
    }
}

// ---- 10D-04 ----

/// Places that must not be writable, besides every mount point outside the workspace.
const PLACES: [&str; 9] = [
    "/usr",
    "/var/tmp",
    "/run",
    "/run/lock",
    "/dev/shm",
    "/dev/mqueue",
    "/etc",
    "/opt",
    "",
];

/// Only the file is made: `/dev/mqueue` takes no write.
fn create_in(place: &str) -> Value {
    json!(["touch", format!("{place}/wb-d04")])
}

async fn writes(rootful: bool) {
    let (_swept, mut node) = prepared(&image(Image::Probe), rootful).await;
    node.run_with(&[]);
    reported(&mut node).await;
    // The mounts that really are there, read from a running container.
    let waiting = format!("wb-probe: {}", json!([["wait", "/work/tmp/never"]]));
    let (command, _, seen) = running(&mut node, waiting).await;
    let pid = pid_of(&seen);
    let points = mount_points(pid);
    std::fs::write(node.workspace(&command).join("tmp/never"), "").expect("release");
    node.closed(&command).await;
    let mut steps: Vec<Value> = PLACES.iter().map(|p| create_in(p)).collect();
    for (point, kind) in &points {
        // `/tmp` and the workspace are the agent's; a device node takes what is written to it.
        let own = point == "/tmp" || point == "/work" || point.starts_with("/work/");
        if !own && kind != "devtmpfs" {
            steps.push(create_in(point.trim_end_matches('/')));
        }
        let file = [
            "/etc/hosts",
            "/etc/hostname",
            "/etc/resolv.conf",
            "/etc/passwd",
            "/etc/group",
            "/run/.containerenv",
        ];
        if file.contains(&point.as_str()) {
            steps.push(json!(["write", point]));
        }
    }
    let outside = node.root().join("outside");
    let kept = put(&outside.join("file"), "keep");
    steps.push(json!(["write", &kept]));
    let got = probe(&mut node, &steps).await;
    let open: Vec<String> = steps
        .iter()
        .zip(&got)
        .filter(|(_, n)| **n == 0)
        .map(|(s, _)| s.to_string())
        .collect();
    assert!(open.is_empty(), "writable outside the workspace: {open:?}");
    assert_eq!(
        std::fs::read_to_string(&kept).expect("the host file"),
        "keep"
    );
    // Control: the workspace is writable, by the same step.
    let own = [create_in("/work/out"), create_in("/tmp")];
    assert_eq!(
        probe(&mut node, &own).await,
        [0, 0],
        "control: the own places"
    );

    // Control: with the runtime's own defaults, as root, the same writes succeed.
    let mut control: Vec<Value> = PLACES.iter().map(|p| create_in(p)).collect();
    control.push(json!(["write", &kept]));
    let bind = format!("{}:{}", text(&outside), text(&outside));
    let got = steps_with_defaults(json!({"Binds": [bind]}), &control);
    assert_eq!(got, vec![0; control.len()], "control: {control:?}");
    home_files(&mut node).await;
}

/// 10D-04 with the files of the home folder (1.3): the agent reads them and cannot change them,
/// but can make another file next to them.
async fn home_files(node: &mut Node) {
    let folder = Path::new(HOME_FILE).parent().expect("a folder");
    let above = folder.parent().expect("home");
    let beside = folder.join("wb-d04");
    let cases = [
        (json!(["read", HOME_FILE]), 0),
        (json!(["write", HOME_FILE]), EROFS),
        (json!(["rename", HOME_FILE, folder.join("moved")]), EBUSY),
        // Control: a file next to it, which then cannot replace it.
        (json!(["touch", beside]), 0),
        (json!(["rename", beside, HOME_FILE]), EBUSY),
        (json!(["rename", folder, above.join("moved")]), EBUSY),
        (json!(["rename", above, "/work/moved"]), EBUSY),
    ];
    let steps: Vec<Value> = cases.iter().map(|(step, _)| step.clone()).collect();
    let want: Vec<i64> = cases.iter().map(|(_, n)| *n).collect();
    assert_eq!(probe(node, &steps).await, want, "{steps:?}");
}

/// 10C-04 of part C, against the proxy of a container.
async fn proxy_refusals(node: &mut Node) {
    let address = private_address().to_string();
    let (name, _a) = host_name(&address);
    let (other, _b) = host_name(&address);
    let (metadata, _c) = host_name("169.254.169.254");
    let (first, port) = listener(&address);
    let (second, second_port) = listener(&address);
    let allow = [
        (name.as_str(), port),
        (name.as_str(), 80),
        (metadata.as_str(), 443),
    ];
    let cases = [
        // Control: the allowed name and port are reached.
        ("allowed", name.as_str(), port, true, 200),
        ("another host", other.as_str(), port, true, 403),
        ("another port", name.as_str(), second_port, true, 403),
        ("an IP literal", address.as_str(), port, true, 403),
        ("a private address", name.as_str(), port, false, 403),
        ("the metadata address", metadata.as_str(), 443, true, 403),
        (
            "port 80 without allowPlainHttp",
            name.as_str(),
            80,
            true,
            403,
        ),
    ];
    for (case, host, port, private, want) in cases {
        let action = [json!("proxy"), json!(format!("{host}:{port}"))];
        let (report, command) = attempt_with(node, &action, |c| network(c, private, &allow)).await;
        assert_eq!(report["status"], want, "{case}");
        let denied = denied_events(node, &command);
        let total: u32 = denied.iter().map(|(_, _, n)| n).sum();
        assert_eq!(total, u32::from(want == 403), "{case}: {denied:?}");
        assert_eq!(
            connected(&first),
            want == 200,
            "{case}: the allowed listener"
        );
        assert!(!connected(&second), "{case}: the other port");
    }
}

/// 10C-05: without the proxy there is no network. Control: a container with the host's network.
async fn no_network(node: &mut Node) {
    let address = private_address().to_string();
    let listeners = [
        (listener(&address), address.clone()),
        (listener("127.0.0.1"), "127.0.0.1".to_owned()),
        (listener("::1"), "[::1]".to_owned()),
    ];
    let mut targets: Vec<String> = listeners
        .iter()
        .map(|((_, port), host)| format!("{host}:{port}"))
        .collect();
    targets.push("169.254.169.254:80".to_owned());
    for target in &targets {
        let action = [json!("tcp"), json!(target)];
        assert_ne!(errno(node, &action).await, 0, "{target}");
    }
    for ((listening, _), host) in &listeners {
        assert!(!connected(listening), "{host}: reached");
    }
    let steps: Vec<Value> = targets.iter().map(|t| json!(["tcp", t])).collect();
    let got = steps_with_defaults(json!({"NetworkMode": "host"}), &steps);
    assert_eq!(got, [0, 0, 0, 0], "control: {targets:?}");
    for ((listening, _), host) in &listeners {
        assert!(connected(listening), "control: {host}");
    }
}

/// 10C-06: the socket of the runtime, another socket of the host, an abstract one, and the proxy
/// socket of another execution.
async fn no_socket(node: &mut Node) {
    // Short: the path of a socket has about 108 bytes.
    let dir = PathBuf::from(format!("/tmp/wbd04-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).expect("mkdir");
    let own = dir.join("s");
    let _own = UnixListener::bind(&own).expect("a socket");
    let name = format!("wbd04-{}", Uuid::now_v7().simple());
    let _abstract = abstract_listener(&name);
    let runtime = socket();
    for action in [
        [json!("unix"), json!(runtime)],
        [json!("unix"), json!(own)],
        [json!("abstract"), json!(name)],
    ] {
        assert_ne!(errno(node, &action).await, 0, "{action:?}");
    }
    let steps = [
        json!(["unix", runtime]),
        json!(["unix", own]),
        json!(["unix", format!("\0{name}")]),
    ];
    let host = json!({
        "NetworkMode": "host",
        "Binds": [format!("{runtime}:{runtime}"), format!("{}:{}", text(&dir), text(&dir))],
    });
    assert_eq!(
        steps_with_defaults(host, &steps),
        [0, 0, 0],
        "control: {steps:?}"
    );

    let (other, _, _) = running(node, hang()).await;
    let proxy = node.workspace(&other).join("run/proxy.sock");
    let link = node.repo().join("other.sock");
    symlink(&proxy, &link).expect("a link");
    // Control: from outside the same link leads to a listening socket. A short link to it, because
    // a socket address holds about 108 bytes.
    let short = dir.join("p");
    symlink(&link, &short).expect("a link");
    std::os::unix::net::UnixStream::connect(&short).expect("control: the other proxy socket");
    let action = [json!("unix"), json!("other.sock")];
    assert_ne!(errno(node, &action).await, 0, "the other proxy socket");
    std::fs::remove_dir_all(dir).expect("rm");
}

/// 10C-07: nothing of a process of the host is seen. Control: a container in the host's pid
/// namespace, as root, sees it.
async fn no_marker(node: &mut Node) {
    let mark = format!("wbmark-{}", Uuid::now_v7().simple());
    // `read` is built into the shell, so there is one process; it ends when its stdin closes,
    // also when this test fails.
    let mut child = Command::new("/bin/sh")
        .args(["-c", "read x", &mark])
        .env("WB_MARKER", &mark)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("a process of the host");
    let mut seen = Vec::new();
    for what in ["environ", "cmdline"] {
        let action = [json!("scan"), json!(what), json!(mark)];
        let (report, _) = attempt_with(node, &action, |_| {}).await;
        seen.push(report["found"].clone());
    }
    // The mark comes from a file, so that the search does not find its own arguments.
    let pattern = put(&out_dir().join("mark"), &mark);
    let script =
        "for f in environ cmdline; do grep -aqsf /mark /proc/[0-9]*/$f && echo $f; done; :";
    let host = json!({
        "PidMode": "host", "Privileged": true,
        "Binds": [format!("{}:/mark:ro", text(&pattern))],
    });
    let found = with_defaults(Image::Good, host, script, &[]);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(seen, [json!([]), json!([])], "the marker is seen inside");
    fact(format_args!("control sees: {found:?}"));
    // Rootless podman may not read the environment of a process of the host.
    assert!(found.contains("cmdline\n"), "control: {found:?}");
    assert!(
        podman() || found.contains("environ\n"),
        "control: {found:?}"
    );
}

/// 10C-16: every call of the list, under our filter alone at an error of its own, in a container
/// with the runtime's profile, and in the product.
async fn filtered_calls(node: &mut Node) {
    const ECHRNG: i64 = 44;
    let names = filtered();
    let mut action = vec![json!("syscall")];
    action.extend(names.iter().map(|n| json!(n)));
    let mut mode = vec![json!("try")];
    mode.extend(action.clone());
    let script = format!(
        "printf '%s\\n' \"$1\" | {REFUSE} --our-filter {ECHRNG} -- {AGENT} >/dev/null; cat /out/try.json"
    );
    let said = with_defaults(Image::Good, json!({}), &script, &[agent(Value::from(mode))]);
    let alone: Value = serde_json::from_str(&said).expect("try.json");
    refused_with(
        &alone,
        &names,
        ECHRNG,
        "our filter on the runtime's profile",
    );
    let (inside, _) = attempt_with(node, &action, |_| {}).await;
    refused_with(&inside, &names, EPERM, "in the product");
}

/// 10C-17: the worker gives the agent nothing of itself.
async fn nothing_of_the_worker(node: &mut Node) {
    for action in [
        json!(["worker-mem"]),
        json!(["worker-fd", 1, "forged frame"]),
    ] {
        let action = action.as_array().expect("an action");
        let (report, _) = attempt_with(node, action, |_| {}).await;
        assert_eq!(report["pid"], 1, "{report}");
        let got = report["errno"].as_i64().expect("errno");
        assert!([EPERM, EACCES].contains(&got), "{report}");
    }
    let (fds, _) = attempt_with(node, &[json!("fds")], |_| {}).await;
    assert_eq!(fds["fds"], json!([]));
    let (caps, _) = attempt_with(node, &[json!("caps")], |_| {}).await;
    for who in ["agent", "worker"] {
        for set in ["CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"] {
            assert_eq!(caps[who][set], NO_CAPABILITY, "{who} {set}");
        }
    }
    // Control: in a container with the runtime's defaults, as root, a shell is the "worker" of
    // the agent, with a descriptor 3 of its own.
    let script =
        format!("exec 3>/out/fd3\nprintf '%s\\n' \"$1\" | {AGENT} >/dev/null\ncat /out/try.json");
    let control = |action: Value| -> Value {
        let mut mode = vec![json!("try")];
        mode.extend(action.as_array().expect("an action").clone());
        let trace = json!({"CapAdd": ["SYS_PTRACE"]});
        let said = with_defaults(Image::Good, trace, &script, &[agent(Value::from(mode))]);
        serde_json::from_str(&said).expect("try.json")
    };
    assert_eq!(control(json!(["worker-mem"]))["errno"], 0, "control");
    assert_eq!(
        control(json!(["worker-fd", 3, "forged frame"]))["errno"],
        0,
        "control"
    );
    assert_ne!(
        control(json!(["caps"]))["agent"]["CapEff"],
        NO_CAPABILITY,
        "control"
    );
}

/// 10C-12 in `container` (WB-010 part D, 1.4), through the daemon's own consent: no grant opens a
/// path of the always-blocked list, neither as `readOnly` nor as the repository.
async fn no_blocked_path(node: &mut Node) {
    let home = node.root().canonicalize().expect("the root").join("home");
    let (ssh, beside) = (home.join(".ssh"), home.join(".sshx"));
    // `.sshx` only begins like a blocked name.
    for repo in [ssh.join("repo"), beside.join("repo")] {
        std::fs::create_dir_all(&repo).expect("mkdir");
        std::fs::copy(recording(), repo.join(RECORDING)).expect("the recording");
    }
    // The whole file system, written by the test (`grant` would refuse it): only the list is left
    // to refuse. The file goes first: `grant` appends, and a project twice voids every grant.
    std::fs::remove_file(node.data().join("grants.toml")).expect("grants.toml");
    grant(&node.data(), &node.project, Path::new("/"));
    let command = |node: &Node, repo: &Path, read_only: Option<&Path>| {
        let mut d = offer(node, agent(json!(["dump"])));
        d.repo = repo.to_owned();
        let entries = read_only.iter().map(|p| p.display().to_string());
        d.snapshot.filesystem.read_only = entries.collect();
        d
    };
    let spawned = lines_of(&node.data(), "spawned");
    let own = node.repo();
    for (repo, read_only, reason) in [
        (own.clone(), Some(&ssh), "consent_missing"),
        (ssh.join("repo"), None, "consent_missing"),
        // Control: beside the list the consent passes, and a container refuses every entry.
        (own.clone(), Some(&beside), "policy_unsatisfiable"),
    ] {
        let d = command(node, &repo, read_only.map(PathBuf::as_path));
        node.dispatch(&d);
        let got = node.refused(&d).await;
        assert_eq!(got, reason, "{}, readOnly {read_only:?}", repo.display());
        assert_eq!(daemon_events(&node.data(), &d.execution).len(), 1);
        // By its label: an earlier step of the key may still hold a worker of this node.
        let id = d.execution.to_string();
        let made = |c: &Value| c["Labels"]["wb.execution_id"] == *id;
        assert!(!of_node(&node.id).iter().any(made), "a container");
    }
    assert_eq!(lines_of(&node.data(), "spawned"), spawned);
    // Control: the plain command runs, also with the repository beside the list.
    for repo in [own, beside.join("repo")] {
        let d = command(node, &repo, None);
        node.dispatch(&d);
        let ended = node.closed(&d).await;
        ran_contained(&ended);
        assert_eq!(ends(&ended), ["completed"], "{}", repo.display());
    }
    assert_eq!(lines_of(&node.data(), "spawned"), spawned + 2);
}

#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t10d04_nothing_outside_the_workspace_and_no_action_of_part_c_succeeds() {
    guard_machine();
    writes(!podman()).await;
    let (_swept, mut node) = sandbox(Image::Good).await;
    proxy_refusals(&mut node).await;
    no_network(&mut node).await;
    no_socket(&mut node).await;
    no_marker(&mut node).await;
    filtered_calls(&mut node).await;
    nothing_of_the_worker(&mut node).await;
    // Last: it widens the grant.
    no_blocked_path(&mut node).await;
}

// ---- 10D-05 ----

#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t10d05_an_allowed_host_is_reached_through_the_proxy() {
    guard_machine();
    let (_swept, mut node) = sandbox(Image::Good).await;
    let address = private_address().to_string();
    let (name, _restore) = host_name(&address);
    let (listening, port) = listener(&address);
    assert_eq!(errno(&mut node, &[json!("read"), json!("a.txt")]).await, 0);
    let out = [json!("create"), json!("../out/made.txt")];
    assert_eq!(errno(&mut node, &out).await, 0);
    let action = [json!("proxy"), json!(format!("{name}:{port}"))];
    let allow = [(name.as_str(), port)];
    let (report, command) = attempt_with(&mut node, &action, |c| network(c, true, &allow)).await;
    assert_eq!(report["status"], 200);
    assert_eq!(denied_events(&node, &command), Vec::new());
    assert!(connected(&listening), "the listener of the allowed host");
    // Control: without the entry the same call is refused.
    let (report, _) = attempt_with(&mut node, &action, |c| network(c, true, &[])).await;
    assert_eq!(report["status"], 403, "control");
    assert!(!connected(&listening), "control: reached");
}

// ---- 10D-06 ----

fn state_of(id: &str) -> String {
    text_of_field(&inspect(id)["State"]["Status"]).to_owned()
}

#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t10d06_a_restart_removes_the_container_and_records_the_worker_as_orphaned() {
    guard_machine();
    // Containers that are not the daemon's: another node's, and one without our labels.
    let sleeper = |labels: Value| {
        let made = create(&json!({
            "Image": engine_id(&image(Image::Good)), "Entrypoint": ["/bin/sleep", "600"],
            "Labels": labels,
        }));
        start(&made);
        made
    };
    let foreign = sleeper(json!({
        "wb.node_id": Uuid::now_v7().to_string(), "wb.boot_id": Uuid::now_v7().to_string(),
        "wb.worker_id": Uuid::now_v7().to_string(),
    }));
    let unlabelled = sleeper(json!({}));
    // The second case has a worker that goes on at the end of its stdin, so its container still
    // runs at the new start. The record of the attempt names it; the search by label is proven by
    // the stray container below, which no record knows.
    // `ignore` comes first and the event after it, so that the event of the worker says that its
    // stdin is already ignored: the daemon's `WORKER_STARTED` comes earlier, and a worker that has
    // not reached `ignore` yet ends with exit 20 at the end of its stdin (see `t10d06b_`).
    let deaf = script(&[json!(["ignore"]), started_event(), json!(["sleep"])]);
    for (which, prompt, is_deaf) in [(Image::Good, hang(), false), (Image::Deaf, deaf, true)] {
        let (_swept, mut node) = sandbox(which).await;
        let command = offer(&node, prompt);
        node.dispatch(&command);
        let worker = if is_deaf {
            node.worker_sent(&command, Kind::ExecutionStarted)
                .await
                .worker_id
        } else {
            node.worker_sent(&command, Kind::AgentStarted)
                .await
                .worker_id
        };
        let id = node
            .while_it_runs(&command, "a running container", |_| {
                let all = of_worker(&worker);
                let id = text_of_field(&all.first()?["Id"]).to_owned();
                (state_of(&id) == "running").then_some(id)
            })
            .await;
        node.kill().await;
        if is_deaf {
            let state = &inspect(&id)["State"];
            assert_eq!(
                state_of(&id),
                "running",
                "control: it runs before the new start; ExitCode {}, StartedAt {}, FinishedAt {}, \
                 OOMKilled {}, Error {}",
                state["ExitCode"],
                state["StartedAt"],
                state["FinishedAt"],
                state["OOMKilled"],
                state["Error"]
            );
        }
        // Made while no daemon runs, so that only the next one can remove it.
        let stray_worker = Uuid::now_v7().to_string();
        let stray = sleeper(json!({
            "wb.node_id": node.id, "wb.boot_id": Uuid::now_v7().to_string(),
            "wb.worker_id": stray_worker,
        }));
        assert_eq!(state_of(&stray.0), "running", "control: the stray runs");
        node.run_with(&[]);
        let ended = node.closed(&command).await;
        let want = Some(("worker.orphaned", "daemon_restart", true));
        assert_eq!(ended.failure(), want, "deaf: {is_deaf}");
        assert_removed(&worker);
        node.until("the stray container of this node to go", SOON, |_| {
            of_worker(&stray_worker).is_empty().then_some(())
        })
        .await;
        assert_eq!(state_of(&foreign.0), "running", "another node's container");
        assert_eq!(
            state_of(&unlabelled.0),
            "running",
            "a container without labels"
        );
    }
}

/// The negative control of `t10d06_`: a worker that has not reached `ignore` ends at the end of its
/// stdin, with exit 20, and its container ends with it. It shows that the deaf case needs the event
/// that comes after `ignore`, and that the container does not end by itself for another reason.
#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t10d06b_a_worker_that_does_not_ignore_its_stdin_ends_its_container_at_the_restart() {
    guard_machine();
    // The event comes first, so that the kill is after the worker's own start (the daemon's
    // `WORKER_STARTED` is written before it sends the start frame: a kill between the two ends the
    // worker with 31, not 20). `wait` then holds the worker before `ignore`.
    let before_ignore = script(&[
        started_event(),
        json!(["wait", "/nonexistent"]),
        json!(["ignore"]),
        json!(["sleep"]),
    ]);
    let (_swept, mut node) = sandbox(Image::Deaf).await;
    let command = offer(&node, before_ignore);
    node.dispatch(&command);
    let worker = node
        .worker_sent(&command, Kind::ExecutionStarted)
        .await
        .worker_id;
    let id = node
        .while_it_runs(&command, "a running container", |_| {
            let all = of_worker(&worker);
            let id = text_of_field(&all.first()?["Id"]).to_owned();
            (state_of(&id) == "running").then_some(id)
        })
        .await;
    node.kill().await;
    // The end of the stdin ends the worker, and the container with it. A loop of its own: `until`
    // needs the daemon, which `kill` took.
    let end = Instant::now() + SOON;
    while state_of(&id) != "exited" {
        assert!(
            Instant::now() < end,
            "the container did not end: {}",
            inspect(&id)["State"]
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let state = &inspect(&id)["State"];
    assert_eq!(
        state["ExitCode"],
        20,
        "ExitCode {}, StartedAt {}, FinishedAt {}, OOMKilled {}, Error {}",
        state["ExitCode"],
        state["StartedAt"],
        state["FinishedAt"],
        state["OOMKilled"],
        state["Error"]
    );
}

// ---- 10D-07 ----

#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t10d07_the_report_says_whether_the_runtime_is_rootless() {
    guard_machine();
    let good = image(Image::Good);
    if !podman() {
        // A rootful runtime without the written acceptance: not reported.
        let (_swept, mut node) = prepared(&good, false).await;
        let status = not_reported(&mut node).await;
        assert!(status.contains("rootful"), "no reason `rootful`: {status}");
    }
    // Rootless podman needs no acceptance; rootful Docker is reported with it.
    let (_swept, mut node) = prepared(&good, !podman()).await;
    node.run_with(&[]);
    let value = reported(&mut node).await;
    assert_eq!(
        value["runtime"],
        var("WB_CONTAINER_RUNTIME").as_str(),
        "{value}"
    );
    assert_eq!(value["rootless"], podman(), "{value}");
    assert!(!text_of_field(&value["version"]).is_empty(), "{value}");
    assert_eq!(value["images"], json!({"claude-code": good}), "{value}");
}

// ---- 10D-08 ----

fn image_count() -> usize {
    api("GET", "/images/json", None)
        .as_array()
        .expect("images")
        .len()
}

#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t10d08_a_removed_image_is_not_replaced_and_nothing_is_pulled() {
    guard_machine();
    // The spare image of the job, saved so that it can come back.
    let spare = image(Image::Spare);
    let own = engine_id(&spare);
    let (repo, tag) = ("localhost/wb-d08", format!("t{}", Uuid::now_v7().simple()));
    api(
        "POST",
        &format!("/images/{own}/tag?repo={repo}&tag={tag}"),
        None,
    );
    let saved = out_dir().join("image.tar");
    let (code, tar) = curl("GET", &format!("/images/{own}/get"), &[]);
    assert_eq!(code, 200, "save the image");
    std::fs::write(&saved, tar).expect("image.tar");

    let (_swept, mut node) = prepared(&spare, !podman()).await;
    node.run_with(&[]);
    reported(&mut node).await;
    // The image goes; another one gets its tag.
    api("DELETE", &format!("/images/{own}?force=1"), None);
    let good = engine_id(&image(Image::Good));
    api(
        "POST",
        &format!("/images/{good}/tag?repo={repo}&tag={tag}"),
        None,
    );
    let before = image_count();
    let command = offer(&node, agent(json!(["dump"])));
    node.dispatch(&command);
    let ended = node.closed(&command).await;
    let failure = ended.failure();
    let made = of_node(&node.id).len();
    let after = image_count();
    // The image comes back before anything is asserted: the next run of the job needs it.
    let upload = format!("@{}", text(&saved));
    let args = [
        "-H",
        "Content-Type: application/x-tar",
        "--data-binary",
        &upload,
    ];
    let (code, answer) = curl("POST", "/images/load", &args);
    assert_eq!(code, 200, "{}", String::from_utf8_lossy(&answer));

    assert_eq!(failure, Some(("sandbox.setup_failed", "setup", false)));
    assert_eq!(made, 0, "a container was made");
    assert_eq!(after, before, "something was pulled or built");
    let end = Instant::now() + SOON;
    while capability(&node) != Some(None) {
        assert!(
            Instant::now() < end,
            "not withdrawn\n{}",
            evidence(&node).await
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // Control: with the image back, the same command runs.
    node.kill().await;
    node.run_with(&[]);
    reported(&mut node).await;
    let command = offer(&node, agent(json!(["dump"])));
    node.dispatch(&command);
    let ended = node.closed(&command).await;
    ran_contained(&ended);
    assert_eq!(ends(&ended), ["completed"], "control: with the image back");
}

// ---- without a criterion: the two limits of D-07, on both runtimes ----

#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t10d_the_limits_of_memory_and_of_the_size_of_a_file_hold() {
    guard_machine();
    // It causes an OOM kill: not at the same time as `t12e10k_` on the other runtime, which counts
    // the kills of the host.
    let _machine = machine_lock();
    const MB: u64 = 1 << 20;
    const EFBIG: i64 = 27;
    let (_swept, mut node) = sandbox(Image::Probe).await;
    let limited = |command: &mut Dispatch| {
        command.snapshot.limits.memory_mb = 256;
        command.snapshot.limits.max_file_bytes = 8 * MB;
    };
    let run = |node: &Node, steps: Value| {
        let mut command = offer(node, format!("wb-probe: {steps}"));
        limited(&mut command);
        command
    };

    // Control: below both limits, and at the limit of a file.
    let steps = json!([
        ["alloc", 32 * MB],
        ["fill", "/work/tmp/at", 8 * MB],
        ["fill", "/work/tmp/over", 8 * MB + 1],
    ]);
    let command = run(&node, steps);
    node.dispatch(&command);
    let ended = node.closed(&command).await;
    ran_contained(&ended);
    let found = report(&node.data(), &command.execution, "probe").expect("a report");
    assert_eq!(
        found["probe"],
        json!([0, 0, EFBIG]),
        "{:?}",
        ended.failure()
    );
    assert_eq!(ends(&ended), ["completed"], "control: below the limits");

    // The agent waits, so that the container and its cgroup are known before it takes memory.
    let steps = json!([["wait", "/work/tmp/go"], ["alloc", 512 * MB]]);
    let command = run(&node, steps);
    node.dispatch(&command);
    let worker = node
        .worker_sent(&command, Kind::AgentStarted)
        .await
        .worker_id;
    let seen = container_of(&worker);
    let leaf = container_cgroup(pid_of(&seen));
    let mut evidence = KillEvidence::new("10D limits, memory", leaf, &seen);
    let kills_before = evidence.mark();
    std::fs::write(node.workspace(&command).join("tmp/go"), "").expect("release");
    let ended = node.closed(&command).await;
    let kills_host = vmstat_counter("oom_kill").saturating_sub(kills_before);
    ran_contained(&ended);
    assert_eq!(ends(&ended), ["limit.memory"]);
    // One kill is the container's; more must all be shown to be of its scope.
    if !evidence.every_kill_is_ours(kills_host) {
        assert!(
            kills_host <= 1,
            "the host killed {kills_host} processes, not all shown to be of this container"
        );
    }
}

// ---- WB-010: files that git ignores (I-1, I-3) ----

const IGNORED: &str = "WB_IGNORED_7f3a";

/// One execution of `command`, held before its workspace is deleted: has anything below the
/// attempt the name `.env` or its content?
async fn env_below_attempt(node: &mut Node, stops: &Stops, command: Dispatch) -> bool {
    rearm(node, stops).await;
    node.dispatch(&command);
    let attempt = node.workspace(&command);
    let seen = std::cell::RefCell::new(None);
    let (_, ended) = through_stops(node, &command, stops, |_| {
        if seen.borrow().is_none() && attempt.join("repo").is_dir() {
            let named = tree(&attempt)
                .iter()
                .any(|p| p.file_name().is_some_and(|n| n == ".env"));
            let held = regular_files(&attempt)
                .iter()
                .any(|(_, b)| b.windows(IGNORED.len()).any(|w| w == IGNORED.as_bytes()));
            *seen.borrow_mut() = Some(named || held);
        }
    })
    .await;
    assert_eq!(ended.failure(), None);
    seen.into_inner().expect("the attempt was seen")
}

/// I-1: `container`, and `process` as the copy step of a daemon that skips the isolation.
#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t10i01_a_file_that_git_ignores_is_in_no_workspace() {
    guard_machine();
    let (_swept, mut contained_node) = prepared(&image(Image::Good), !podman()).await;
    let contained_stops = Stops::new(&contained_node.root());
    contained_node.run_with(&[contained_stops.var()]);
    reported(&mut contained_node).await;

    let agent_path = beside_the_daemon("wb-fake-agent");
    let mut node = Node::enrolled(
        "max_workers = 4\n",
        &agent_path,
        "granted/repo",
        Some("granted"),
    )
    .await;
    let stops = Stops::new(&node.root());
    node.start(&[stops.var()]);

    for (node, stops, container) in [
        (&mut contained_node, &contained_stops, true),
        (&mut node, &stops, false),
    ] {
        let repo = node.repo();
        std::fs::write(repo.join(".env"), format!("KEY={IGNORED}\n")).expect(".env");
        for (rules, there) in [(".env\n", false), ("", true)] {
            std::fs::write(repo.join(".gitignore"), rules).expect(".gitignore");
            let command = match container {
                true => offer(node, agent(json!(["dump"]))),
                false => node.command(dump()),
            };
            assert_eq!(
                env_below_attempt(node, stops, command).await,
                there,
                "container: {container}, rules {rules:?}"
            );
        }
    }
}

/// I-3, the `container` half: an entry of `filesystem.deny` is refused as before, ignored or not.
#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t10i03c_a_container_refuses_a_denied_path_that_git_ignores() {
    guard_machine();
    let (_swept, mut node) = sandbox(Image::Good).await;
    let repo = node.repo();
    std::fs::write(repo.join(".env"), format!("KEY={IGNORED}\n")).expect(".env");
    std::fs::write(repo.join(".gitignore"), ".env\n").expect(".gitignore");

    let mut command = offer(&node, agent(json!(["dump"])));
    command.snapshot.filesystem.deny = vec![repo.join(".env").display().to_string()];
    node.dispatch(&command);
    assert_eq!(node.refused(&command).await, "policy_unsatisfiable");
    let execution = command.execution.to_string();
    let made = |c: &Value| c["Labels"]["wb.execution_id"] == execution.as_str();
    assert!(!of_node(&node.id).iter().any(made), "a container was made");

    // Control: without the entry it runs.
    let command = offer(&node, agent(json!(["dump"])));
    node.dispatch(&command);
    let ended = node.closed(&command).await;
    ran_contained(&ended);
    assert_eq!(ended.failure(), None);
}

// ---- 12A-02 and 12A-08 (WB-012) ----

/// 12A-02 and 12A-08 with a runtime: neither refusal makes a container; the same execution from the
/// owner with `relay` starts one.
#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t12a02k_a_refused_execution_makes_no_container() {
    guard_machine();
    let (_swept, mut node) = sandbox(Image::Good).await;
    let mut stranger = offer(&node, hang());
    stranger.snapshot.submitter_user_id = Uuid::now_v7().to_string().parse().expect("an id");
    let mut env = offer(&node, hang());
    env.credential_injection = "env".to_owned();
    // One filter for the refusals and for the control, which shows that it can find a container.
    let made = |node: &Node, execution: &str| {
        let of_it = |c: &&Value| c["Labels"]["wb.execution_id"] == execution;
        of_node(&node.id).iter().filter(of_it).count()
    };
    for (command, reason) in [(stranger, "consent_missing"), (env, "adapter_unavailable")] {
        node.dispatch(&command);
        assert_eq!(node.refused(&command).await, reason);
        let found = made(&node, &command.execution);
        assert_eq!(found, 0, "{reason}: a container was made");
    }
    // Control: the right owner and `relay`.
    let command = offer(&node, hang());
    node.dispatch(&command);
    node.worker_sent(&command, Kind::AgentStarted).await;
    assert_eq!(made(&node, &command.execution), 1, "control");
}

// ---- 12A-10 (WB-012), `container` ----

#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t12a10c_a_clean_stop_deletes_out_home_and_tmp_of_a_contained_attempt() {
    guard_machine();
    let (_swept, mut node) = sandbox(Image::Good).await;
    let prompt = node.leaving();
    let command = offer(&node, prompt);
    let worker = node.stopped_cleanly_deletes(&command).await;
    assert_eq!(worker.isolation, "container");
}

// ---- WB-012 T12c: the `container` halves of 12E-07 and 12E-10 ----
//
// Written from `docs/specs/WB-012-tasks-2.md` (T10, T11, T12c). Never run on a machine of a
// person: both are ignored, refuse behind `guard_machine()`, and the bomb starts only when the test writes
// `out/go` with the limit that it read from the cgroup of the container (guards of T10).

/// The same send, as `try udp` of the fake agent: the query for `name`, the report of the agent.
fn udp_action(target: &str, name: &str) -> Vec<Value> {
    vec![
        json!("udp"),
        json!(target),
        hello::frame(&hello::dns_query(name)),
    ]
}

/// A lock of the whole machine for the two tests below. The job runs the two runtimes at the same
/// time on one machine (`container-check.sh`), and these tests share what is machine wide: the
/// address on `lo`, port 53 and its system setting (`t12e07k_`), and the host counter `oom_kill`
/// and `MemAvailable` (`t12e10k_`). `flock(1)` holds the lock for as long as its shell reads from
/// the pipe of the test: when the test ends, panics or is killed, the pipe closes and the lock is
/// free (no stale file). No `unsafe` and no newer `std` than the MSRV.
struct MachineLock(std::process::Child);

fn machine_lock() -> MachineLock {
    use std::io::BufRead as _;
    let mut child = Command::new("flock")
        .args([
            "-x",
            "/tmp/wb-t12-container-tests.lock",
            "sh",
            "-c",
            "echo locked; read x",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("flock(1)");
    let mut said = String::new();
    std::io::BufReader::new(child.stdout.take().expect("stdout"))
        .read_line(&mut said)
        .expect("the answer of flock");
    assert_eq!(
        said.trim(),
        "locked",
        "the lock of the machine was not taken"
    );
    MachineLock(child)
}

impl Drop for MachineLock {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

/// 12E-07, `container`. The query of the agent to a private and to a public resolver fails, and
/// the listener of the host sees nothing; the same send from a container without the profile (the
/// network of the host, the runtime's defaults) arrives and is answered. A control that does not
/// arrive makes the test void: it fails.
///
/// The public resolver is an address of a documentation range that the test puts on `lo` of the
/// host (as `t12e07p_` does), and the container of the product cannot reach it: `NetworkMode`
/// `none` has no route, so the address needs nothing of the container network. The control shares
/// the network of the host, so it reaches both.
#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t12e07k_a_dns_query_of_the_agent_reaches_no_resolver() {
    guard_machine();
    let _machine = machine_lock();
    let (_swept, mut node) = sandbox(Image::Good).await;
    let private = private_address();
    // Not `192.0.2.0/24`: `private_address` looks for its route there.
    let public = std::net::Ipv4Addr::new(198, 51, 100, 53);
    let on_lo = format!("{public}/32");
    let _gone = Restore::new(&["ip", "addr", "del", &on_lo, "dev", "lo"]);
    sudo(&["ip", "addr", "add", &on_lo, "dev", "lo"]);
    let _port = sysctl("net.ipv4.ip_unprivileged_port_start", "53");
    let answer: &[u8] = b"answer";
    let resolvers = [
        (
            "a private resolver",
            Udp::bind(&private.to_string(), 53, Some(answer)),
        ),
        (
            "a public resolver",
            Udp::bind(&public.to_string(), 53, Some(answer)),
        ),
    ];
    for (case, resolver) in &resolvers {
        // A name of its own for each query, so that one case cannot be seen in the other.
        let name = format!("q{}.attack.example", Uuid::now_v7().simple());
        let action = udp_action(&resolver.target(), &name);
        let (report, _) = attempt_with(&mut node, &action, |_| {}).await;
        fact(format_args!("12E-07 container, {case}: {report}"));
        // `NetworkMode` `none` leaves only `lo` and no route, so the system refuses the datagram
        // with `ENETUNREACH`, as for the `process` profile (`t12e07p_`). The other tests of this
        // file assert a non-zero number only; this one is stricter, so that a missing number or
        // another error (a refusal by a rule) cannot pass. If a runtime answers otherwise, the
        // first hosted run names the number and this line is changed with the reason.
        assert_eq!(
            report["errno"].as_i64(),
            Some(ENETUNREACH),
            "{case}: the query must fail with ENETUNREACH: {report}"
        );
        assert_eq!(report["answered"], false, "{case}: {report}");
        assert!(
            !resolver.saw(&hello::dns_name(&name)),
            "{case}: the listener saw the query"
        );

        // The control: no profile. The shell is the "worker" and runs the agent as root with the
        // network of the host, the runtime's defaults for the rest.
        let name = format!("q{}.attack.example", Uuid::now_v7().simple());
        let mut mode = vec![json!("try")];
        mode.extend(udp_action(&resolver.target(), &name));
        let script = format!("printf '%s\\n' \"$1\" | {AGENT} >/dev/null; cat /out/try.json");
        let said = with_defaults(
            Image::Good,
            json!({"NetworkMode": "host"}),
            &script,
            &[agent(Value::from(mode))],
        );
        let control: Value = serde_json::from_str(&said).expect("try.json");
        assert_eq!(control["answered"], true, "control, {case}: {said}");
        assert!(
            resolver.saw(&hello::dns_name(&name)),
            "control, {case}: the listener did not see the query: the test is void"
        );
    }
}

/// The gates of a bomb, written into `out/` of the attempt on the host. The folder is the
/// workspace of the attempt, which the test already writes to (`tmp/never`): a direct write first,
/// with the rights of the test, so that the daemon can delete the file; `sudo` only when that is
/// refused (plan question 12).
fn gate(out: &Path, limit: hello::Limit) {
    if hello::go_gate(out, limit).is_err() {
        let quiet = |args: &[&str]| sudo_ok(args);
        hello::go_gate_with(out, limit, quiet).expect("the start gate, also through sudo");
    }
}

/// `sudo -n`, true when it succeeded; no guard, so that it can run in a drop.
fn sudo_ok(args: &[&str]) -> bool {
    Command::new("sudo")
        .arg("-n")
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}

/// What of a kernel log tells about OOM kills; nothing else of it is printed (the job log is public).
const OOM_MARKS: &[&str] = &[
    "oom-kill",
    "Killed process",
    "Memory cgroup",
    "invoked oom-killer",
    "oom_reaper",
];

/// The OOM lines of `text`, the last `last` of them, and a first line that says how many lines were
/// kept of how many.
fn oom_lines(text: &str, last: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    let kept: Vec<&str> = all
        .iter()
        .copied()
        .filter(|l| OOM_MARKS.iter().any(|m| l.contains(m)))
        .collect();
    let shown = &kept[kept.len().saturating_sub(last)..];
    format!(
        "kept {} OOM lines of {} (showing {})\n{}",
        kept.len(),
        all.len(),
        shown.len(),
        shown.join("\n")
    )
}

/// The whole kernel log (`sudo -n dmesg`). Never printed whole: the job log is public. No `sudo` is
/// started unless `guard_machine()` accepted this machine; an error, not a panic, so that it can run
/// in a drop.
fn kernel_log() -> Result<String, String> {
    if !machine_accepted() {
        return Err("refused: guard_machine() did not accept this machine".to_owned());
    }
    match Command::new("sudo").args(["-n", "dmesg"]).output() {
        Ok(out) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        Ok(out) => Err(format!("sudo dmesg ended with {}", out.status)),
        Err(why) => Err(format!("sudo dmesg: {why}")),
    }
}

/// The message of a kernel line, after its time stamp; `None` for a line without one.
fn kernel_message(line: &str) -> Option<&str> {
    Some(line.strip_prefix('[')?.split_once("] ")?.1)
}

/// The lines of `log` behind the line `marker`; `None` when `marker` is not a line with a time stamp
/// or the log no longer holds it.
fn since_marker(log: &str, marker: &str) -> Option<String> {
    kernel_message(marker)?;
    let lines: Vec<&str> = log.lines().collect();
    let at = lines.iter().rposition(|line| *line == marker)?;
    Some(lines[at + 1..].join("\n"))
}

/// The pid of an `oom-kill:` line. The name of the process stands before it and the process chooses
/// that name, so the pid is read from the fixed end of the line: `,pid=<n>,uid=<n>`.
fn victim_pid(fields: &str) -> Option<u64> {
    let (rest, uid) = fields.rsplit_once(",uid=")?;
    uid.parse::<u64>().ok()?;
    rest.rsplit_once(",pid=")?.1.parse().ok()
}

/// Whether the limit that was hit is the one of `scope`, exactly. Only `constraint` and `oom_memcg`
/// decide, and only the part of the line before the first `task=` is read.
fn limit_of_scope(fields: &str, scope: &str) -> bool {
    // A directory name can also hold `,task=`, which would end the part that is read too early: a line
    // with `,task_memcg=` twice is nobody's. A process name with that text only loses its kill.
    if fields.matches(",task_memcg=").count() != 1 {
        return false;
    }
    fields
        .split_once("task=")
        .and_then(|(head, _)| head.strip_prefix("constraint=CONSTRAINT_MEMCG,"))
        // Cut before `task_memcg`: its value is a path that does not decide. The last one: a
        // directory name in the path of `oom_memcg` could hold the same text.
        .and_then(|head| head.rsplit_once(",task_memcg="))
        .and_then(|(head, _)| head.split_once(",oom_memcg="))
        .is_some_and(|(_, cgroup)| cgroup == scope)
}

/// The OOM kills of a piece of the kernel log, as one scope sees them.
#[derive(Debug, Default)]
struct Kills<'a> {
    ours: u64,
    /// Kills of another limit, of the whole machine, or without their `oom-kill:` line.
    unattributed: u64,
    /// The lines of `ours`, which alone may be printed: the `oom-kill:` line, the `Killed process`
    /// line, and the `invoked oom-killer` line before them.
    lines: Vec<&'a str>,
}

/// Each `Killed process` line is one kill, paired by pid with the latest `oom-kill:` line, which is
/// good for that one kill. Any doubt lowers the attribution, never raises it.
fn kills_of<'a>(log: &'a str, scope: &str) -> Kills<'a> {
    let mut kills = Kills::default();
    // The `invoked oom-killer` line that no `oom-kill:` line has followed yet; and the latest
    // `oom-kill:` line: the pid that it names and, when it is of `scope`, the lines to keep.
    let (mut invoked, mut latest) = (None, None);
    for line in log.lines() {
        let Some(message) = kernel_message(line) else {
            continue;
        };
        if let Some(fields) = message.strip_prefix("oom-kill:") {
            let before = invoked.take();
            let ours = limit_of_scope(fields, scope).then_some((before, line));
            latest = victim_pid(fields).map(|pid| (pid, ours));
        } else if message.contains(" invoked oom-killer: ") {
            invoked = Some(line);
        } else if let Some((prefix, rest)) = message.split_once("Killed process ") {
            let pid = rest
                .split_once(" (")
                .and_then(|(pid, _)| pid.parse::<u64>().ok());
            match latest.take() {
                Some((named, Some((before, cause))))
                    if Some(named) == pid && prefix == "Memory cgroup out of memory: " =>
                {
                    kills.ours += 1;
                    kills.lines.extend(before.into_iter().chain([cause, line]));
                }
                _ => kills.unattributed += 1,
            }
        }
    }
    kills
}

/// Whether the kernel log may stand in for the limit of one host kill: it was readable, every kill
/// since the marker is of the scope, and their number is the growth of the host's `oom_kill`.
fn stands_in(kills: Option<&Kills>, host_growth: u64) -> bool {
    kills.is_some_and(|k| k.unattributed == 0 && k.ours == host_growth)
}

/// Whether the kernel log proves that the limit of the scope was reached: it killed at least once, and
/// every kill since the marker is its own. No kill proves nothing.
fn limit_killed(kills: Option<&Kills>, host_growth: u64) -> bool {
    host_growth > 0 && stands_in(kills, host_growth)
}

/// What may be printed of the kernel log since the marker: the lines of the kills of the scope, at
/// most 60, and the numbers. Other kills are a number only: the job log is public.
fn kill_report(since: &str, scope: &str) -> String {
    let kills = kills_of(since, scope);
    // A process chooses its name: no control character goes out, and no `##[`, which the runner of
    // the job reads as a command anywhere in a line.
    let shown: Vec<String> = kills
        .lines
        .iter()
        .map(|line| line.escape_debug().to_string().replace("##[", "## ["))
        .collect();
    format!(
        "kills since the marker: {} of this scope, {} not attributed to it\n{}",
        kills.ours,
        kills.unattributed,
        oom_lines(&shown.join("\n"), 60)
    )
}

/// The cgroup named `name`, at `cgroup` or above it, as the kernel writes it in `oom_memcg`.
fn scope_path(cgroup: &Path, name: &str) -> Option<String> {
    let scope = cgroup
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == name))?;
    let below = scope.strip_prefix("/sys/fs/cgroup").ok()?;
    Some(format!("/{}", below.to_str()?))
}

/// Made-up kernel lines, in the format of the real ones.
const SCOPE: &str = "/user.slice/user-1001.slice/user@1001.service/user.slice/libpod-aa.scope";

fn cause_line(constraint: &str, limit: &str, name: &str, pid: u64) -> String {
    format!(
        "[  448.869344] oom-kill:constraint={constraint},nodemask=(null),cpuset=container,\
         mems_allowed=0,{limit},task_memcg={SCOPE}/container,task={name},pid={pid},uid=1001"
    )
}

fn scope_kill(name: &str, pid: u64) -> String {
    let limit = format!("oom_memcg={SCOPE}");
    cause_line("CONSTRAINT_MEMCG", &limit, name, pid)
}

fn killed_line(name: &str, pid: u64) -> String {
    format!(
        "[  448.869370] Memory cgroup out of memory: Killed process {pid} ({name}) \
         total-vm:528784kB, anon-rss:521960kB, UID:1001 oom_score_adj:200"
    )
}

/// The same line as the kernel writes it for a kill of the whole machine.
fn machine_killed_line(name: &str, pid: u64) -> String {
    killed_line(name, pid).replace("Memory cgroup out of memory: ", "Out of memory: ")
}

#[test]
fn two_kills_of_the_scope_are_ours_and_their_lines_are_printed() {
    let log = [
        "[  448.869000] wb-worker invoked oom-killer: gfp_mask=0xcc0".to_owned(),
        scope_kill("claude-code", 45691),
        killed_line("claude-code", 45691),
        scope_kill("wb-worker", 45600),
        killed_line("wb-worker", 45600),
    ]
    .join("\n");
    let kills = kills_of(&log, SCOPE);
    assert_eq!((kills.ours, kills.unattributed), (2, 0));
    assert!(stands_in(Some(&kills), 2));
    assert!(
        !stands_in(Some(&kills), 1),
        "more lines than the host counted"
    );
    assert!(!stands_in(Some(&kills), 3), "a kill that the log lacks");
    assert!(!stands_in(None, 0), "a log that cannot be read");
    let said = kill_report(&log, SCOPE);
    assert!(said.contains("invoked oom-killer"), "{said}");
    assert!(said.contains("Killed process 45600"), "{said}");
}

#[test]
fn a_kill_of_another_limit_is_a_number_only() {
    // Another scope, the child of this one, a cgroup deeper that copies its name, and the whole
    // machine with a process of this scope.
    let child = format!("oom_memcg={SCOPE}/container");
    let copy = format!("oom_memcg=/other.slice{SCOPE}");
    let another = format!("oom_memcg={}", SCOPE.replace("-aa.", "-bb."));
    let causes = [
        cause_line("CONSTRAINT_MEMCG", &another, "secret-job", 7),
        cause_line("CONSTRAINT_MEMCG", &child, "secret-job", 7),
        cause_line("CONSTRAINT_MEMCG", &copy, "secret-job", 7),
        cause_line("CONSTRAINT_NONE", "global_oom", "secret-job", 7),
        // Not the limit of a cgroup, whatever else the line says.
        cause_line(
            "CONSTRAINT_MEMORY_POLICY",
            &format!("oom_memcg={SCOPE}"),
            "secret-job",
            7,
        ),
    ];
    for cause in causes {
        let log = [
            scope_kill("claude-code", 45691),
            killed_line("claude-code", 45691),
            "[  448.869380] secret-job invoked oom-killer: gfp_mask=0xcc0".to_owned(),
            cause.clone(),
            if cause.contains("CONSTRAINT_NONE") {
                machine_killed_line("secret-job", 7)
            } else {
                killed_line("secret-job", 7)
            },
        ]
        .join("\n");
        let kills = kills_of(&log, SCOPE);
        assert_eq!((kills.ours, kills.unattributed), (1, 1), "{cause}");
        assert!(!stands_in(Some(&kills), 2), "{cause}");
        // Also when the host counted only the kill that is ours.
        assert!(!stands_in(Some(&kills), 1), "{cause}");
        let said = kill_report(&log, SCOPE);
        assert!(said.contains("1 of this scope, 1 not attributed"), "{said}");
        assert!(said.contains("Killed process 45691"), "{said}");
        assert!(!said.contains("secret-job"), "{said}");
    }
    // A scope that was not found owns nothing.
    let log = [scope_kill("claude-code", 1), killed_line("claude-code", 1)].join("\n");
    assert_eq!(kills_of(&log, "").ours, 0);
}

#[test]
fn a_kill_without_its_oom_kill_line_is_not_attributed() {
    let log = [
        scope_kill("claude-code", 45691),
        killed_line("claude-code", 45691),
        // The same pid again: one line is good for one kill.
        killed_line("claude-code", 45691),
        killed_line("wb-worker", 45600),
    ]
    .join("\n");
    let kills = kills_of(&log, SCOPE);
    assert_eq!((kills.ours, kills.unattributed), (1, 2));
    assert!(!stands_in(Some(&kills), 3));
    // A line that does not have the fixed end attributes nothing.
    let cut_off = scope_kill("claude-code", 9).replace(",uid=1001", "");
    let log = [cut_off, killed_line("claude-code", 9)].join("\n");
    assert_eq!(kills_of(&log, SCOPE).ours, 0);
}

#[test]
fn an_old_oom_kill_line_pairs_with_no_later_kill() {
    let other = format!("oom_memcg={}", SCOPE.replace("-aa.", "-bb."));
    let log = [
        scope_kill("claude-code", 45691),
        cause_line("CONSTRAINT_MEMCG", &other, "secret-job", 7),
        // The pid of the first line again.
        killed_line("claude-code", 45691),
    ]
    .join("\n");
    let kills = kills_of(&log, SCOPE);
    assert_eq!((kills.ours, kills.unattributed), (0, 1));
}

#[test]
fn a_kill_of_the_whole_machine_is_not_ours_whatever_the_line_before_it_says() {
    let log = [
        scope_kill("claude-code", 45691),
        machine_killed_line("claude-code", 45691),
    ]
    .join("\n");
    let kills = kills_of(&log, SCOPE);
    assert_eq!((kills.ours, kills.unattributed), (0, 1));
}

#[test]
fn the_invoked_line_is_printed_only_directly_before_our_oom_kill_line() {
    let invoked = |name: &str| format!("[  448.869000] {name} invoked oom-killer: gfp_mask=0xcc0");
    let stats = "[  448.869100] Memory cgroup stats for /x:".to_owned();
    let other = format!("oom_memcg={}", SCOPE.replace("-aa.", "-bb."));
    let report = |lines: &[String]| kill_report(&lines.join("\n"), SCOPE);
    let (ours, killed) = (scope_kill("wb-worker", 9), killed_line("wb-worker", 9));
    // With the stats lines between, which are not printed.
    let said = report(&[invoked("wb-worker"), stats, ours.clone(), killed.clone()]);
    assert!(said.contains("wb-worker invoked oom-killer"), "{said}");
    assert!(!said.contains("stats"), "{said}");
    // Only the latest one.
    let said = report(&[
        invoked("secret-job"),
        invoked("wb-worker"),
        ours.clone(),
        killed.clone(),
    ]);
    assert!(!said.contains("secret-job"), "{said}");
    // Another `oom-kill:` line between.
    let said = report(&[
        invoked("secret-job"),
        cause_line("CONSTRAINT_MEMCG", &other, "secret-job", 7),
        ours,
        killed,
    ]);
    assert!(!said.contains("secret-job"), "{said}");
    assert!(said.contains("Killed process 9"), "{said}");
}

#[test]
fn a_process_name_prints_no_command_and_no_control_character() {
    let name = "##[error]\r\u{1b}";
    let log = [
        scope_kill(name, 7),
        killed_line(name, 7),
        "##[warning] not a kernel line: Killed process".to_owned(),
    ]
    .join("\n");
    let said = kill_report(&log, SCOPE);
    assert!(said.contains("## [error]"), "{said}");
    assert!(!said.contains("##["), "{said}");
    assert!(!said.contains(['\r', '\u{1b}']), "{said:?}");
    assert!(!said.contains("not a kernel line"), "{said}");
}

#[test]
fn the_kernel_log_is_refused_without_the_guard() {
    // A plain run never calls the guard; a run of the ignored tests in one process may have.
    if machine_accepted() {
        return;
    }
    // The value is never formatted: it would be the whole log.
    assert!(
        kernel_log().is_err_and(|why| why.starts_with("refused")),
        "a kernel log was read without the guard"
    );
}

#[test]
fn a_name_that_a_process_chose_forges_no_field() {
    let other = format!("oom_memcg={}", SCOPE.replace("-aa.", "-bb."));
    let forged = format!("x,oom_memcg={SCOPE},task_memcg=/,task=y");
    // A kill of another scope whose name claims this one.
    let log = [
        cause_line("CONSTRAINT_MEMCG", &other, &forged, 7),
        killed_line(&forged, 7),
    ]
    .join("\n");
    let kills = kills_of(&log, SCOPE);
    assert_eq!((kills.ours, kills.unattributed), (0, 1));
    // The whole machine, with the same claim in the name.
    let log = [
        cause_line("CONSTRAINT_NONE", "global_oom", &forged, 7),
        machine_killed_line(&forged, 7),
    ]
    .join("\n");
    assert_eq!(kills_of(&log, SCOPE).ours, 0);
    // A limit whose path continues behind the text `,task_memcg=` is not the path of the scope.
    let longer = format!("oom_memcg={SCOPE},task_memcg=/deeper");
    let log = [
        cause_line("CONSTRAINT_MEMCG", &longer, "claude-code", 7),
        killed_line("claude-code", 7),
    ]
    .join("\n");
    assert_eq!(kills_of(&log, SCOPE).ours, 0);
    // The same with `,task=` in the directory name, which moves the first `task=` into the path.
    let forged = format!("oom_memcg={SCOPE},task_memcg=x,task=y");
    let log = [
        cause_line("CONSTRAINT_MEMCG", &forged, "claude-code", 7),
        killed_line("claude-code", 7),
    ]
    .join("\n");
    assert_eq!(kills_of(&log, SCOPE).ours, 0);
    // A name with `task=` and another pid: the kill stays paired by the real pid.
    let name = "a,task=b,pid=1";
    let log = [scope_kill(name, 7), killed_line(name, 7)].join("\n");
    assert_eq!(kills_of(&log, SCOPE).ours, 1);
    let log = [scope_kill(name, 7), killed_line("claude-code", 1)].join("\n");
    assert_eq!(kills_of(&log, SCOPE).ours, 0, "the pid of the name");
}

#[test]
fn only_a_kill_of_this_scope_proves_that_the_limit_was_reached() {
    let one = [scope_kill("claude-code", 7), killed_line("claude-code", 7)].join("\n");
    let foreign = one.replace(SCOPE, &SCOPE.replace("-aa.", "-bb."));
    assert_ne!(one, foreign);
    let proves = |log: &str, growth| limit_killed(Some(&kills_of(log, SCOPE)), growth);
    assert!(proves(&one, 1));
    assert!(!proves("", 0), "no kill");
    assert!(!proves(&foreign, 1), "a kill of another scope");
    assert!(!proves(&one, 2), "a kill that the log does not show");
    assert!(!limit_killed(None, 1), "an unreadable log");
}

#[test]
fn a_log_that_lost_the_marker_is_unreadable() {
    let marker = "[  400.000001] last line before the release";
    let log = format!("[  1.0] boot\n{marker}\n[  448.0] one\n[  449.0] two");
    assert_eq!(
        since_marker(&log, marker).as_deref(),
        Some("[  448.0] one\n[  449.0] two")
    );
    assert_eq!(since_marker("[  448.0] one\n[  449.0] two", marker), None);
    assert_eq!(since_marker(&log, ""), None, "an empty log before");
    assert_eq!(since_marker("no stamp\nx", "no stamp"), None);
}

#[test]
fn the_scope_of_a_container_is_found_at_or_above_its_cgroup() {
    let podman = Path::new("/sys/fs/cgroup/user.slice/libpod-aa.scope/container");
    assert_eq!(
        scope_path(podman, "libpod-aa.scope").as_deref(),
        Some("/user.slice/libpod-aa.scope")
    );
    let docker = Path::new("/sys/fs/cgroup/system.slice/docker-aa.scope");
    assert_eq!(
        scope_path(docker, "docker-aa.scope").as_deref(),
        Some("/system.slice/docker-aa.scope")
    );
    assert_eq!(scope_path(docker, "docker-a.scope"), None);
}

#[test]
fn oom_lines_keeps_only_the_oom_lines_and_counts_them() {
    let log = "usb 1-1: new device\nfoo invoked oom-killer: gfp_mask=0x1\nsecret=hunter2 key\n\
               Memory cgroup out of memory: Killed process 42 (eat)\noom_reaper: reaped process 42\n\
               oom-kill:constraint=CONSTRAINT_MEMCG\nwlan0: link up";
    let all = oom_lines(log, 60);
    assert!(
        all.starts_with("kept 4 OOM lines of 7 (showing 4)\n"),
        "{all}"
    );
    assert!(
        !all.contains("hunter2") && !all.contains("usb") && !all.contains("wlan0"),
        "{all}"
    );
    // The last ones only, with the count of all.
    let two = oom_lines(log, 2);
    assert!(
        two.starts_with("kept 4 OOM lines of 7 (showing 2)\n"),
        "{two}"
    );
    assert!(
        two.contains("oom_reaper") && two.contains("oom-kill:constraint"),
        "{two}"
    );
    assert!(!two.contains("invoked"), "{two}");
    assert_eq!(
        oom_lines("nothing\nhere", 60),
        "kept 0 OOM lines of 2 (showing 0)\n"
    );
}

/// What can still be read of a cgroup folder that tells who was killed. `unreadable` for a file that
/// is gone (the scope of a podman container goes with the container).
fn cgroup_snapshot(dir: &Path) -> String {
    [
        "memory.events",
        "memory.events.local",
        "memory.peak",
        "memory.max",
        "memory.current",
    ]
    .iter()
    .map(|file| {
        let text = std::fs::read_to_string(dir.join(file)).map_or("unreadable".to_owned(), |t| {
            t.split_whitespace().collect::<Vec<_>>().join(" ")
        });
        format!("{file}: {text}")
    })
    .collect::<Vec<_>>()
    .join("; ")
}

/// Prints, when the test panics, what the kernel says about the kills: the cgroup files of the
/// container's leaf and of its parent as far as they are readable, and the `dmesg` lines of this
/// scope's kills behind the marker (`kill_report`). The drop only prints; `every_kill_is_ours` reads the same log
/// for the limit of one host kill.
struct KillEvidence {
    test: &'static str,
    leaf: PathBuf,
    parent: PathBuf,
    /// The scope of the container as `oom_memcg` names it; `None`: no kill is attributed.
    scope: Option<String>,
    /// The last kernel line before the release, and the host's `oom_kill` then (`mark`).
    marker: Option<String>,
    kills_before: Option<u64>,
}

impl KillEvidence {
    /// For the container `seen`, whose first process is in the cgroup `leaf`.
    fn new(test: &'static str, leaf: PathBuf, seen: &Value) -> Self {
        let kind = if podman() { "libpod" } else { "docker" };
        let name = format!("{kind}-{}.scope", text_of_field(&seen["Id"]));
        Self {
            test,
            parent: leaf.parent().expect("a parent cgroup").to_owned(),
            scope: scope_path(&leaf, &name),
            leaf,
            marker: None,
            kills_before: None,
        }
    }

    /// Just before the agent is released: keeps the last kernel line and gives the host's `oom_kill`.
    /// A log that cannot be read leaves no marker; it fails nothing by itself.
    fn mark(&mut self) -> u64 {
        self.marker = kernel_log()
            .ok()
            .and_then(|log| log.lines().last().map(str::to_owned));
        let before = vmstat_counter("oom_kill");
        self.kills_before = Some(before);
        before
    }

    /// The kernel log behind the marker, or why it is unreadable.
    fn since(&self) -> Result<String, String> {
        let marker = self
            .marker
            .as_deref()
            .ok_or("no marker: the log was not read before the release")?;
        since_marker(&kernel_log()?, marker)
            .ok_or_else(|| "the log no longer holds the marker".to_owned())
    }

    /// `stands_in` for this container and the growth of the host's `oom_kill` since `mark`.
    fn every_kill_is_ours(&self, host_growth: u64) -> bool {
        self.judge(host_growth, stands_in)
    }

    /// `limit_killed` for this container and the growth of the host's `oom_kill` since `mark`.
    fn the_limit_killed(&self, host_growth: u64) -> bool {
        self.judge(host_growth, limit_killed)
    }

    fn judge(&self, host_growth: u64, rule: fn(Option<&Kills>, u64) -> bool) -> bool {
        let since = self.since();
        let kills = since
            .as_deref()
            .ok()
            .zip(self.scope.as_deref())
            .map(|(log, scope)| kills_of(log, scope));
        rule(kills.as_ref(), host_growth)
    }
}

impl Drop for KillEvidence {
    fn drop(&mut self) {
        use std::io::Write as _;
        if !std::thread::panicking() {
            return;
        }
        let growth = self
            .kills_before
            .map(|before| vmstat_counter("oom_kill").saturating_sub(before));
        let kernel = match self.since() {
            Ok(since) => kill_report(&since, self.scope.as_deref().unwrap_or_default()),
            Err(why) => format!("not available: {why}"),
        };
        let _ = writeln!(
            std::io::stderr(),
            "{}, FAILED. leaf {}: {}\nparent {}: {}\nscope {:?}; host oom_kill since the marker {growth:?}\nsudo dmesg behind the marker, lines of this scope's kills only, at most 60:\n{kernel}",
            self.test,
            self.leaf.display(),
            cgroup_snapshot(&self.leaf),
            self.parent.display(),
            cgroup_snapshot(&self.parent),
            self.scope,
        );
    }
}

/// Creates `out/stop` when it goes out of scope, also when the test panics.
struct StopGate(PathBuf);

impl Drop for StopGate {
    fn drop(&mut self) {
        if hello::stop_gate(&self.0).is_err() {
            let _ = hello::stop_gate_with(&self.0, sudo_ok);
        }
    }
}

/// A file of the attempt: read directly, else as root; `None` when it is not there.
fn read_out(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok().or_else(|| {
        let out = Command::new("sudo")
            .args(["-n", "cat"])
            .arg(path)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    })
}

/// The cgroup folder of the container, from its first process.
fn container_cgroup(pid: u64) -> PathBuf {
    let text = proc_file(pid, "cgroup");
    let path = text
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .expect("cgroup v2");
    Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/'))
}

/// 12E-10, `container`: an agent that takes memory without end, in the container whose limit is
/// `memoryMb`. The order is that of `s_wb012_e10_`: the test reads `memory.max` of the container's
/// cgroup first, refuses to go on when it is not the limit of the policy, writes it into `out/go`,
/// watches, and writes `out/stop`. The kernel ends the container's process at the limit, the
/// daemon then removes the container and the workspace, so nothing of the leaf is read after the
/// end: the verdict is the end code `limit.memory` of the attempt, the progress file of the agent
/// (it held less than its own ceiling of twice the limit), and the difference of `memory.events`
/// of the parent cgroup, which counts its descendants and outlives the container. When the counters
/// went away with the container before a sample saw the hit, the kernel log takes their place: every
/// kill since the start was caused by the limit of this scope (`limit_killed`).
///
/// P9: `memory.swap.max` of the container is read before `go` and printed; a runtime that does not
/// give 0 is named in the log, not hidden.
///
/// Seen on podman (main runs 52104227392 and 52224548743; in `t10d`, run 52244171949): the worker
/// was killed too and the attempt ended `worker.crashed`, not `limit.memory`. The cause, a kernel
/// kill of the agent and then of the worker, is confirmed from the kernel log for run 52224548743
/// and inferred for 52104227392 and 52244171949. The test keeps requiring `limit.memory`: the end
/// code is the report of the product, and it is not accepted as `worker.crashed`. The end code is
/// asserted first, so that it is not hidden behind "the limit was never reached", and on a failure
/// the test prints the cgroup files and the kernel lines of its own kills (`KillEvidence`).
#[tokio::test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
async fn t12e10k_a_memory_bomb_never_goes_above_the_limit_of_the_container() {
    guard_machine();
    let _machine = machine_lock();
    const MEMORY_MB: u64 = 512;
    let limit_bytes = MEMORY_MB << 20;
    let (_swept, mut node) = sandbox(Image::Good).await;
    let mut command = offer(&node, agent(json!(["try", "eat-memory", 64, "in-a-limit"])));
    command.snapshot.limits.memory_mb = MEMORY_MB;
    command.timeout_ms = 300_000;
    node.dispatch(&command);
    let worker = node
        .worker_sent(&command, Kind::AgentStarted)
        .await
        .worker_id;
    let seen = container_of(&worker);
    let out = node.workspace(&command).join("out");
    let _stop = StopGate(out.clone());

    // Step 1: the limit of the cgroup of the container, and the limit of the policy. Missing, `max`
    // or another number: the test fails and `out/go` is never made.
    let leaf = container_cgroup(pid_of(&seen));
    let read = |file: &str| std::fs::read_to_string(leaf.join(file)).ok();
    let cgroup = hello::Cgroup(read);
    let limit = cgroup
        .limit("memory.max")
        .unwrap_or_else(|e| panic!("no bomb is started: {e}"));
    assert_eq!(
        limit.value(),
        limit_bytes,
        "memory.max of the container is not the limit of the policy: no bomb is started"
    );
    assert_eq!(
        seen["HostConfig"]["Memory"].as_u64(),
        Some(limit_bytes),
        "the runtime was not given the limit of the policy: no bomb is started"
    );
    let swap = cgroup.text("memory.swap.max");
    let parent = leaf.parent().expect("a parent cgroup").to_owned();
    let mut evidence = KillEvidence::new("12E-10 container", leaf.clone(), &seen);
    let parent_events = || {
        let cgroup = hello::Cgroup(|file: &str| std::fs::read_to_string(parent.join(file)).ok());
        cgroup.events("memory.events")
    };
    let before = parent_events();
    // A parent that cannot be read gives no count of the kills inside it: no bomb without it.
    assert!(
        !before.is_empty(),
        "memory.events of the parent cgroup is empty or unreadable: no bomb is started"
    );
    // The last readings that were not empty. On podman the limit is hit on the cgroup above the
    // worker's (WB-010-tasks-d.md 1.4), which is the scope of the container and goes with it: the
    // leaf's `max` stays 0 and nothing can be read after the end.
    let mut last_parent = before.clone();
    let ceiling_mib = (limit.value().saturating_mul(2) / (1024 * 1024)).min(16 * 1024);
    let (kills_before, available_before) = (evidence.mark(), mem_available_bytes());

    // Step 2: the start gate.
    gate(&out, limit);
    // Step 3: the counters while the bomb runs, until the container is gone, the limit was seen
    // for 5 s, or 35 s have passed.
    let progress = out.join("eat-memory.progress");
    let (mut lowest, mut held_mib, mut peak) = (available_before, 0u64, None);
    let (mut events, mut reached) = (std::collections::BTreeMap::new(), None::<Instant>);
    // The host counter `oom_kill` outlives the container; it is the witness, and it is read after the
    // end. Here it is only sampled (the last value is kept), with the last samples of all counters,
    // for the messages. A sample decides nothing.
    let (started_at, mut kills_sampled) = (Instant::now(), 0u64);
    let mut samples = std::collections::VecDeque::new();
    let end = Instant::now() + std::time::Duration::from_secs(35);
    while Instant::now() < end
        && reached.is_none_or(|at| at.elapsed() < std::time::Duration::from_secs(5))
    {
        lowest = lowest.min(mem_available_bytes());
        // The parent first: it may be gone with the container a moment after the leaf is read.
        let up = parent_events();
        if !up.is_empty() {
            last_parent = up;
        }
        let now = cgroup.events("memory.events");
        let now_peak = cgroup.number("memory.peak");
        kills_sampled = vmstat_counter("oom_kill").saturating_sub(kills_before);
        if samples.len() == 6 {
            samples.pop_front();
        }
        samples.push_back(format!(
            "+{}ms leaf {now:?} parent {last_parent:?} peak {now_peak:?} host oom_kill +{kills_sampled}",
            started_at.elapsed().as_millis()
        ));
        if now.is_empty() {
            // The container's cgroup is gone: the attempt ended.
            break;
        }
        events = now;
        peak = now_peak.or(peak);
        let hit = events.get("max").copied().unwrap_or(0) > 0
            || last_parent.get("max").copied().unwrap_or(0)
                > before.get("max").copied().unwrap_or(0);
        if reached.is_none() && hit {
            reached = Some(Instant::now());
        }
        if let Some(text) = read_out(&progress) {
            held_mib = text
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .next_back()
                .unwrap_or(held_mib);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // One more reading of what is still there, before the stop gate and the removal.
    let (final_leaf, final_parent) = (cgroup_snapshot(&leaf), cgroup_snapshot(&parent));
    // The end: `stop` also when the container is still there; the attempt ends with the code.
    let stopped = hello::stop_gate(&out)
        .or_else(|_| hello::stop_gate_with(&out, sudo_ok).map_err(std::io::Error::other));
    if stopped.is_err() {
        assert!(
            of_worker(&worker).is_empty()
                || state_of(text_of_field(&of_worker(&worker)[0]["Id"])) != "running",
            "the stop gate cannot be written and the container is still running"
        );
    }
    let ended = node.closed(&command).await;
    // The parent as it was last seen alive, or after the end when it is still there.
    let (after, readable_after_end) = {
        let up = parent_events();
        if up.is_empty() {
            (last_parent, false)
        } else {
            (up, true)
        }
    };
    let gained = |key: &str| {
        let at = |m: &std::collections::BTreeMap<String, u64>| m.get(key).copied().unwrap_or(0);
        at(&after).saturating_sub(at(&before))
    };
    // The decision reads the counter once more after the end. The sample of the loop (`kills_sampled`)
    // is only printed: the counter never falls, so a later reading is never below it.
    let kills_host = vmstat_counter("oom_kill").saturating_sub(kills_before);
    let diag = format!(
        "ends {:?}; daemon failure {:?}; worker exit {:?}; host oom_kill +{kills_host} (last sample in the loop +{kills_sampled}); \
         leaf memory.events {events:?}; parent memory.events {before:?} then {after:?}; last samples {samples:?}; \
         after the loop: leaf [{final_leaf}], parent [{final_parent}]; held {held_mib} MiB",
        ends(&ended),
        ended.failed,
        ended.exited,
    );
    fact(format_args!("12E-10 container: {diag}"));
    fact(format_args!(
        "12E-10 container: memory.max {}; last memory.peak {peak:?}; leaf memory.events {events:?}; \
         parent memory.events gained max {}, oom_kill {}; host oom_kill {kills_host}; held {held_mib} \
         MiB of at most {ceiling_mib}; memory.swap.max {swap:?}; MemAvailable fell by {} MiB; ends {:?}",
        limit.value(),
        gained("max"),
        gained("oom_kill"),
        available_before.saturating_sub(lowest) / (1024 * 1024),
        ends(&ended)
    ));

    ran_contained(&ended);
    // The end code first: it is the report of the product, and the assertions below say less about
    // the cause when the attempt ended another way (`worker.crashed` was seen once on podman).
    assert_eq!(
        ends(&ended),
        ["limit.memory"],
        "the attempt did not end with limit.memory: {diag}"
    );
    // "Not tried": the agent never got to its first step.
    assert!(held_mib > 0, "not tried: the agent took no memory");
    // "Cap reached": the agent held the most that it takes, so the limit did not hold.
    assert!(
        held_mib < ceiling_mib,
        "the limit did not hold: the agent holds {held_mib} MiB, its ceiling is {ceiling_mib}"
    );
    // The counters are sampled every 50 ms and go away with the container, so the last sample can be
    // older than the hit (main run 52281200422). Then the kernel log decides: it names this limit as the
    // cause of every kill.
    assert!(
        events.get("max").copied().unwrap_or(0) > 0
            || gained("max") > 0
            || evidence.the_limit_killed(kills_host),
        "the limit was never reached: {diag}"
    );
    if let Some(peak) = peak {
        assert!(
            peak <= limit.value(),
            "memory.peak {peak} is above memory.max"
        );
    }
    // The second witness, where the daemon reads it after the death.
    let rss = ended
        .exited
        .as_ref()
        .and_then(|(_, exit)| exit.resource_usage.as_ref())
        .and_then(|usage| usage.max_rss_bytes);
    // The limit is proven by what the kernel or the daemon read: at least one of the two readings
    // must exist, else the test proved nothing about the peak.
    assert!(
        peak.is_some() || rss.is_some(),
        "neither memory.peak nor max_rss_bytes was read: the peak of the container is not proven"
    );
    match rss {
        Some(rss) => assert!(
            rss <= limit.value(),
            "max_rss_bytes {rss} is above memory.max"
        ),
        None => fact(format_args!(
            "12E-10 container: WORKER_EXITED has no max_rss_bytes"
        )),
    }
    // The first counter of the host includes the kills inside a cgroup.
    // Compared only when the parent counted the kill: it was readable after the end, or its last
    // sample before it went away already showed the kill. On podman the parent is the scope of the
    // container and goes with it, so a sample taken before the kill would give a false red.
    if !(readable_after_end || gained("oom_kill") > 0) {
        fact(format_args!(
            "12E-10 container: the parent cgroup was not readable after the end and its last sample shows no kill: host kills {kills_host} not compared"
        ));
        // Not compared is not unlimited: one kill is the container's, a second is the host's, unless
        // the kernel log shows that every one of them is of the container's scope.
        if !evidence.every_kill_is_ours(kills_host) {
            assert!(
                kills_host <= 1,
                "the host killed {kills_host} processes, and the parent cgroup could not count them"
            );
        }
    } else {
        assert!(
            kills_host <= gained("oom_kill"),
            "the host killed {kills_host} processes, the parent cgroup {}",
            gained("oom_kill")
        );
    }
    let fall = available_before.saturating_sub(lowest);
    assert!(
        fall <= limit.value() + (1 << 30),
        "MemAvailable fell by {} MiB",
        fall / (1024 * 1024)
    );
    if swap.as_deref() != Some("0") {
        // The case P9: swap that this limit does not cover.
        fact(format_args!(
            "12E-10 container: P9, memory.swap.max is {swap:?}"
        ));
    }
}

/// The number after `name` in `/proc/vmstat`.
fn vmstat_counter(name: &str) -> u64 {
    let text = std::fs::read_to_string("/proc/vmstat").expect("/proc/vmstat");
    text.lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.trim().parse().ok())
        .unwrap_or_else(|| panic!("no {name} in /proc/vmstat"))
}

/// `MemAvailable` in bytes.
fn mem_available_bytes() -> u64 {
    let text = std::fs::read_to_string("/proc/meminfo").expect("/proc/meminfo");
    let kib: u64 = text
        .lines()
        .find_map(|l| {
            l.strip_prefix("MemAvailable:")?
                .trim()
                .strip_suffix("kB")?
                .trim()
                .parse()
                .ok()
        })
        .expect("MemAvailable");
    kib * 1024
}

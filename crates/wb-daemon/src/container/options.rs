//! What the daemon asks of the runtime for one container (docs/specs/WB-010-tasks-d.md 1.3). Pure:
//! the create body here, and the comparison with `inspect` in `inspect.rs`, read the same values.

use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};
use uuid::Uuid;
use wb_domain::values::AgentFrameworkId;

use super::Runtime;
use crate::config::ImageId;

pub(super) const PROGRAM: &str = "/usr/local/bin/wb-worker";
pub(super) const WORK: &str = "/work";

/// The labels of every container of the daemon, in the order of [`Asked::labels`].
pub(super) const NODE: &str = "wb.node_id";
pub(super) const BOOT: &str = "wb.boot_id";
pub(super) const WORKER: &str = "wb.worker_id";
pub(super) const EXECUTION: &str = "wb.execution_id";

/// The names come from the image, so their number and length are bounded.
const HOME_FILES_MAX: usize = 16;
const HOME_FILE_BYTES_MAX: usize = 256;

#[derive(Debug, Clone)]
pub(super) struct Asked {
    pub runtime: Runtime,
    pub image: ImageId,
    /// The arguments of the program.
    pub args: Vec<String>,
    pub uid: u32,
    pub gid: u32,
    /// The attempt directory, bound at [`WORK`].
    pub workspace: PathBuf,
    /// Relative to `/work/home`.
    pub home_files: Vec<PathBuf>,
    pub adapter: AgentFrameworkId,
    pub memory: u64,
    pub pids: u64,
    pub cpus: u64,
    pub node: Uuid,
    pub boot: Uuid,
    pub worker: Uuid,
    pub execution: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Bind {
    pub source: String,
    pub target: String,
    pub read_only: bool,
}

/// `text` as a part of a bind: no `:`, which separates the parts where a runtime shows it as text.
fn bindable(path: &Path) -> Option<&str> {
    path.to_str().filter(|text| !text.contains([':', '\0']))
}

/// A name of `readOnlyHomeFiles`: relative, without an empty part, `.` or `..`.
pub(super) fn home_file(name: &Path) -> bool {
    bindable(name).is_some_and(|text| {
        text.len() <= HOME_FILE_BYTES_MAX
            && text.split('/').all(|part| !matches!(part, "" | "." | ".."))
    }) && name
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
}

impl Asked {
    pub fn labels(&self) -> [(&'static str, String); 4] {
        [
            (NODE, self.node.to_string()),
            (BOOT, self.boot.to_string()),
            (WORKER, self.worker.to_string()),
            (EXECUTION, self.execution.to_string()),
        ]
    }

    pub fn variables(&self) -> Vec<String> {
        let adapter = crate::adapters::variable(&self.adapter);
        vec![
            "HOME=/work/home".to_owned(),
            "TMPDIR=/work/tmp".to_owned(),
            "WB_OUTPUT_DIR=/work/out".to_owned(),
            "PATH=/usr/local/bin:/usr/bin:/bin".to_owned(),
            "LANG=C.UTF-8".to_owned(),
            format!("{adapter}=/opt/wb/adapters/{}", self.adapter.as_str()),
        ]
    }

    /// The workspace, the folders down to each home file (writable, so that none can be renamed),
    /// and the files themselves (read-only). A parent comes before its children.
    pub fn binds(&self) -> Result<Vec<Bind>, &'static str> {
        let workspace = bindable(&self.workspace)
            .filter(|_| self.workspace.is_absolute())
            .ok_or("workspace_path")?;
        if self.home_files.len() > HOME_FILES_MAX
            || !self.home_files.iter().all(|name| home_file(name))
        {
            return Err("home_file_name");
        }
        let bind = |below: &str, read_only| Bind {
            source: format!("{workspace}{below}"),
            target: format!("{WORK}{below}"),
            read_only,
        };
        let mut binds = vec![bind("", false)];
        for name in self.home_files.iter().filter_map(|name| name.to_str()) {
            let mut below = "/home".to_owned();
            let parts: Vec<&str> = name.split('/').collect();
            for (at, part) in parts.iter().enumerate() {
                binds.push(bind(&below, false));
                below = format!("{below}/{part}");
                if at + 1 == parts.len() {
                    binds.push(bind(&below, true));
                }
            }
        }
        binds.sort();
        binds.dedup();
        // Sorted by source, which is one prefix and the path inside: parents are first. A file
        // that is also a folder of another file would be bound twice.
        if binds
            .windows(2)
            .any(|pair| pair[0].target == pair[1].target)
        {
            return Err("home_file_name");
        }
        Ok(binds)
    }

    /// Every tmpfs, as the text of `HostConfig.Tmpfs`. The typed form loses the mode on Docker and
    /// copies the hidden files into the mask on podman (1.3).
    pub fn tmpfs(&self) -> [(&'static str, String); 4] {
        let word = match self.runtime {
            Runtime::Podman => ",notmpcopyup",
            Runtime::Docker => "",
        };
        [
            ("/tmp", "rw,size=67108864,mode=1777"),
            ("/work/repo-agent-config", "ro,size=4096,mode=000"),
            ("/var/tmp", "ro,size=4096,mode=0755"),
            ("/dev/mqueue", "ro,size=4096,mode=0755"),
        ]
        .map(|(at, options)| (at, format!("{options}{word}")))
    }

    /// The image as this runtime takes it.
    pub fn image_name(&self) -> &str {
        let id = self.image.as_str();
        match self.runtime {
            Runtime::Podman => id.strip_prefix("sha256:").unwrap_or(id),
            Runtime::Docker => id,
        }
    }

    pub fn nano_cpus(&self) -> u64 {
        self.cpus.saturating_mul(1_000_000_000)
    }

    /// The body of the create call. It names every option itself and takes none from the image.
    pub fn body(&self) -> Result<Value, &'static str> {
        if self.uid == 0 || self.gid == 0 {
            return Err("root_user");
        }
        // A runtime reads a limit of 0 as "no limit".
        if self.memory == 0 || self.pids == 0 || self.cpus == 0 {
            return Err("limit_zero");
        }
        let mounts: Vec<Value> = self
            .binds()?
            .into_iter()
            .map(|bind| {
                json!({"Type": "bind", "Source": bind.source, "Target": bind.target,
                       "ReadOnly": bind.read_only})
            })
            .collect();
        let tmpfs: serde_json::Map<String, Value> = self
            .tmpfs()
            .into_iter()
            .map(|(at, options)| (at.to_owned(), options.into()))
            .collect();
        let labels: serde_json::Map<String, Value> = self
            .labels()
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value.into()))
            .collect();
        let mut host = json!({
            "ReadonlyRootfs": true,
            "CapDrop": ["ALL"],
            "SecurityOpt": ["no-new-privileges"],
            "Privileged": false,
            "NetworkMode": "none",
            "IpcMode": "none",
            "Memory": self.memory,
            "MemorySwap": self.memory,
            "PidsLimit": self.pids,
            "NanoCpus": self.nano_cpus(),
            "LogConfig": {"Type": "none"},
            "Init": false,
            "AutoRemove": false,
            "RestartPolicy": {"Name": "no"},
            "Mounts": mounts,
            "Tmpfs": tmpfs,
        });
        match self.runtime {
            // Without it the agent cannot write the workspace of the daemon's user.
            Runtime::Podman => host["UsernsMode"] = "keep-id".into(),
            // A daemon set to `default-cgroupns-mode=host` would show the worker the host's
            // cgroups, where the self-check reads its own limits.
            Runtime::Docker => host["CgroupnsMode"] = "private".into(),
        }
        Ok(json!({
            "Image": self.image_name(),
            "Entrypoint": [PROGRAM],
            "Cmd": self.args,
            "Env": self.variables(),
            "User": format!("{}:{}", self.uid, self.gid),
            "WorkingDir": WORK,
            "Labels": labels,
            "OpenStdin": true,
            "StdinOnce": true,
            "Tty": false,
            "AttachStdin": true,
            "AttachStdout": true,
            "AttachStderr": true,
            // An image may carry a health check: a program in the container beside the worker.
            "Healthcheck": {"Test": ["NONE"]},
            "HostConfig": host,
        }))
    }
}

// Spelled `pub mod`: ci02 takes only that and `mod` for a test module.
#[cfg(test)]
pub mod tests {
    use super::*;

    pub(in super::super) fn asked(runtime: Runtime) -> Asked {
        Asked {
            runtime,
            image: ImageId::parse(&format!("sha256:{}", "a".repeat(64))).unwrap(),
            args: ["run", "--id", "w"].map(str::to_owned).to_vec(),
            uid: 1001,
            gid: 1002,
            workspace: PathBuf::from("/data/work/x"),
            home_files: vec![PathBuf::from(".claude/settings.json")],
            adapter: AgentFrameworkId::parse("claude-code").unwrap(),
            memory: 268_435_456,
            pids: 416,
            cpus: 2,
            node: Uuid::from_u128(1),
            boot: Uuid::from_u128(2),
            worker: Uuid::from_u128(3),
            execution: Uuid::from_u128(4),
        }
    }

    /// One row of 1.3 each.
    #[test]
    fn the_create_body_has_every_option() {
        for runtime in [Runtime::Podman, Runtime::Docker] {
            let body = asked(runtime).body().unwrap();
            let docker = runtime == Runtime::Docker;
            let hex = "a".repeat(64);
            let rows = [
                (
                    "/Image",
                    json!(if docker { format!("sha256:{hex}") } else { hex }),
                ),
                ("/Entrypoint", json!(["/usr/local/bin/wb-worker"])),
                ("/Cmd", json!(["run", "--id", "w"])),
                (
                    "/Env",
                    json!([
                        "HOME=/work/home",
                        "TMPDIR=/work/tmp",
                        "WB_OUTPUT_DIR=/work/out",
                        "PATH=/usr/local/bin:/usr/bin:/bin",
                        "LANG=C.UTF-8",
                        "WB_ADAPTER_CLAUDE_CODE_BINARY=/opt/wb/adapters/claude-code"
                    ]),
                ),
                ("/User", json!("1001:1002")),
                ("/WorkingDir", json!("/work")),
                ("/Healthcheck", json!({"Test": ["NONE"]})),
                ("/OpenStdin", json!(true)),
                ("/StdinOnce", json!(true)),
                ("/Tty", json!(false)),
                (
                    "/Labels",
                    json!({
                        "wb.node_id": "00000000-0000-0000-0000-000000000001",
                        "wb.boot_id": "00000000-0000-0000-0000-000000000002",
                        "wb.worker_id": "00000000-0000-0000-0000-000000000003",
                        "wb.execution_id": "00000000-0000-0000-0000-000000000004"
                    }),
                ),
                ("/HostConfig/ReadonlyRootfs", json!(true)),
                ("/HostConfig/CapDrop", json!(["ALL"])),
                ("/HostConfig/SecurityOpt", json!(["no-new-privileges"])),
                ("/HostConfig/Privileged", json!(false)),
                ("/HostConfig/NetworkMode", json!("none")),
                ("/HostConfig/IpcMode", json!("none")),
                ("/HostConfig/Memory", json!(268_435_456)),
                ("/HostConfig/MemorySwap", json!(268_435_456)),
                ("/HostConfig/PidsLimit", json!(416)),
                ("/HostConfig/NanoCpus", json!(2_000_000_000_u64)),
                ("/HostConfig/LogConfig", json!({"Type": "none"})),
                ("/HostConfig/Init", json!(false)),
                ("/HostConfig/AutoRemove", json!(false)),
                ("/HostConfig/RestartPolicy", json!({"Name": "no"})),
                (
                    "/HostConfig/Mounts",
                    json!([
                        {"Type": "bind", "Source": "/data/work/x", "Target": "/work",
                         "ReadOnly": false},
                        {"Type": "bind", "Source": "/data/work/x/home", "Target": "/work/home",
                         "ReadOnly": false},
                        {"Type": "bind", "Source": "/data/work/x/home/.claude",
                         "Target": "/work/home/.claude", "ReadOnly": false},
                        {"Type": "bind", "Source": "/data/work/x/home/.claude/settings.json",
                         "Target": "/work/home/.claude/settings.json", "ReadOnly": true}
                    ]),
                ),
            ];
            for (at, expected) in rows {
                assert_eq!(body.pointer(at), Some(&expected), "{runtime:?} {at}");
            }
            let word = if docker { "" } else { ",notmpcopyup" };
            assert_eq!(
                body["HostConfig"]["Tmpfs"],
                json!({
                    "/tmp": format!("rw,size=67108864,mode=1777{word}"),
                    "/work/repo-agent-config": format!("ro,size=4096,mode=000{word}"),
                    "/var/tmp": format!("ro,size=4096,mode=0755{word}"),
                    "/dev/mqueue": format!("ro,size=4096,mode=0755{word}")
                })
            );
            let (own, other) = match runtime {
                Runtime::Podman => (("UsernsMode", "keep-id"), "CgroupnsMode"),
                Runtime::Docker => (("CgroupnsMode", "private"), "UsernsMode"),
            };
            assert_eq!(body["HostConfig"][own.0], own.1);
            assert_eq!(body["HostConfig"].get(other), None);
            // Nothing else: no `Binds`, no `Ulimits`, no device, no added capability.
            assert_eq!(body.as_object().unwrap().len(), 15);
            assert_eq!(body["HostConfig"].as_object().unwrap().len(), 17);
        }
    }

    #[test]
    fn root_and_no_limit_are_refused() {
        let zero: [fn(&mut Asked); 5] = [
            |a| a.uid = 0,
            |a| a.gid = 0,
            |a| a.memory = 0,
            |a| a.pids = 0,
            |a| a.cpus = 0,
        ];
        for (at, change) in zero.into_iter().enumerate() {
            let mut asked = asked(Runtime::Docker);
            change(&mut asked);
            assert!(asked.body().is_err(), "{at}");
        }
    }

    #[test]
    fn a_path_that_is_no_plain_path_is_refused() {
        for name in [
            "",
            "/etc/passwd",
            "../x",
            "a/../x",
            "./x",
            "a//x",
            "a/",
            "a:b",
            "a\0",
        ] {
            let mut asked = asked(Runtime::Docker);
            asked.home_files = vec![PathBuf::from(name)];
            assert_eq!(asked.body(), Err("home_file_name"), "{name:?}");
        }
        for files in [
            vec![PathBuf::from("a"); HOME_FILES_MAX + 1],
            vec![PathBuf::from("a".repeat(HOME_FILE_BYTES_MAX + 1))],
            vec![PathBuf::from("a"), PathBuf::from("a/b")],
        ] {
            let mut asked = asked(Runtime::Docker);
            asked.home_files = files;
            assert_eq!(asked.body(), Err("home_file_name"));
        }
        for workspace in ["relative", "/a:b"] {
            let mut asked = asked(Runtime::Docker);
            asked.workspace = PathBuf::from(workspace);
            assert_eq!(asked.body(), Err("workspace_path"), "{workspace}");
        }
    }

    #[test]
    fn two_files_of_one_folder_bind_it_once() {
        let mut asked = asked(Runtime::Docker);
        asked.home_files = vec![PathBuf::from("d/a"), PathBuf::from("d/b")];
        let targets: Vec<String> = asked
            .binds()
            .unwrap()
            .into_iter()
            .map(|b| b.target)
            .collect();
        assert_eq!(
            targets,
            [
                "/work",
                "/work/home",
                "/work/home/d",
                "/work/home/d/a",
                "/work/home/d/b"
            ]
        );
    }
}

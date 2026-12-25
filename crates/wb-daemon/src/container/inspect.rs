//! What the runtime answers about a container, read closed (docs/specs/WB-010-tasks-d.md 1.2 step 3
//! and 1.6): a value that is not the expected one, and a value that is not known, is a refusal.
//!
//! The documents are those of `bollard`, turned into JSON again. It leaves out what is `null`, so
//! for a field that must be empty an absent one is empty; a field with a value must be there.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use uuid::Uuid;

use super::options::{Asked, BOOT, Bind, NODE, PROGRAM, WORK, WORKER};
use super::{Leftover, Name, Runtime, State};

/// What podman adds to the options of every tmpfs, and so must show. Docker adds nothing (both
/// measured).
const PODMAN_TMPFS_WORDS: [&str; 3] = ["rprivate", "nosuid", "nodev"];
/// Sent to podman and not shown by it (measured). Without it podman shows `tmpcopyup`.
const PODMAN_HIDDEN_WORD: &str = "notmpcopyup";

/// Paths that the runtime hides or makes read-only and that must be among Docker's. Podman shows
/// none (measured); the self-check looks from inside for both.
const DOCKER_MASKED: [&str; 3] = ["/proc/kcore", "/proc/keys", "/sys/firmware"];
const DOCKER_READ_ONLY: [&str; 2] = ["/proc/sys", "/proc/sysrq-trigger"];

fn empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::Object(o)) => o.is_empty(),
        Some(Value::String(s)) => s.is_empty(),
        Some(_) => false,
    }
}

/// The texts of a list, sorted. `None`: it is no list of texts.
fn texts(value: Option<&Value>) -> Option<Vec<&str>> {
    let mut texts = value?
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<Vec<_>>>()?;
    texts.sort_unstable();
    Some(texts)
}

/// The options of a tmpfs as a set, with a size in bytes and a mode as a number: a runtime may
/// write `64m` for the size and `755` for `0755`.
fn tmpfs_options(text: &str) -> BTreeSet<String> {
    text.split(',')
        .map(|word| {
            let number = match word.split_once('=') {
                Some(("size", size)) => {
                    let unit = match size.bytes().last() {
                        Some(b'k' | b'K') => 1 << 10,
                        Some(b'm' | b'M') => 1 << 20,
                        Some(b'g' | b'G') => 1 << 30,
                        _ => 1,
                    };
                    size.trim_end_matches(['k', 'K', 'm', 'M', 'g', 'G'])
                        .parse::<u64>()
                        .ok()
                        .and_then(|n| n.checked_mul(unit))
                        .map(|n| format!("size={n}"))
                }
                Some(("mode", mode)) => u32::from_str_radix(mode, 8)
                    .ok()
                    .map(|n| format!("mode={n:o}")),
                _ => None,
            };
            number.unwrap_or_else(|| word.to_owned())
        })
        .collect()
}

fn tmpfs_matches(asked: &Asked, found: Option<&Value>) -> bool {
    let expected = asked.tmpfs();
    let Some(found) = found.and_then(Value::as_object) else {
        return false;
    };
    found.len() == expected.len()
        && expected.iter().all(|(at, options)| {
            let Some(shown) = found.get(*at).and_then(Value::as_str) else {
                return false;
            };
            let (mut wanted, mut shown) = (tmpfs_options(options), tmpfs_options(shown));
            if asked.runtime == Runtime::Podman {
                wanted.remove(PODMAN_HIDDEN_WORD);
                shown.remove(PODMAN_HIDDEN_WORD);
                wanted.extend(PODMAN_TMPFS_WORDS.map(str::to_owned));
            }
            wanted == shown
        })
}

/// The binds as `Mounts` at the top level shows them.
fn mounted(value: Option<&Value>) -> Option<Vec<Bind>> {
    let mut found = value?
        .as_array()?
        .iter()
        .map(|mount| {
            let private = matches!(
                mount.get("Propagation").and_then(Value::as_str),
                None | Some("" | "rprivate")
            );
            (mount.get("Type")?.as_str()? == "bind" && private).then_some(())?;
            Some(Bind {
                source: mount.get("Source")?.as_str()?.to_owned(),
                target: mount.get("Destination")?.as_str()?.to_owned(),
                read_only: !mount.get("RW")?.as_bool()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    found.sort();
    Some(found)
}

/// `HostConfig.Mounts`: what was sent, where the runtime shows it.
fn typed_mounts(value: Option<&Value>, binds: &[Bind]) -> bool {
    if empty(value) {
        return true;
    }
    let Some(list) = value.and_then(Value::as_array) else {
        return false;
    };
    let found = list
        .iter()
        .map(|mount| {
            let known = mount.as_object()?.iter().all(|(key, value)| {
                matches!(key.as_str(), "Type" | "Source" | "Target" | "ReadOnly")
                    || empty(Some(value))
            });
            (known && mount.get("Type")?.as_str()? == "bind").then_some(())?;
            Some(Bind {
                source: mount.get("Source")?.as_str()?.to_owned(),
                target: mount.get("Target")?.as_str()?.to_owned(),
                read_only: match mount.get("ReadOnly") {
                    None => false,
                    Some(value) => value.as_bool()?,
                },
            })
        })
        .collect::<Option<Vec<_>>>();
    found.is_some_and(|mut found| {
        found.sort();
        found == binds
    })
}

/// `HostConfig.Binds`: empty on Docker, and on podman the typed mounts once more (measured).
fn text_binds(runtime: Runtime, value: Option<&Value>, binds: &[Bind]) -> bool {
    if runtime == Runtime::Docker {
        return empty(value);
    }
    let found = texts(value).and_then(|list| {
        list.into_iter()
            .map(|text| {
                let mut parts = text.split(':');
                let (source, target, options) = (parts.next()?, parts.next()?, parts.next()?);
                let mut read_only = None;
                for option in options.split(',') {
                    match option {
                        "ro" if read_only.is_none() => read_only = Some(true),
                        "rw" if read_only.is_none() => read_only = Some(false),
                        "rprivate" | "rbind" => {}
                        _ => return None,
                    }
                }
                parts.next().is_none().then_some(())?;
                Some(Bind {
                    source: source.to_owned(),
                    target: target.to_owned(),
                    read_only: read_only?,
                })
            })
            .collect::<Option<Vec<_>>>()
    });
    found.is_some_and(|mut found| {
        found.sort();
        found == binds
    })
}

/// Docker's hidden or read-only paths: all below `/proc` or `/sys`, and `needed` among them.
fn kernel_paths(value: Option<&Value>, needed: &[&str]) -> bool {
    texts(value).is_some_and(|paths| {
        needed.iter().all(|path| paths.contains(path))
            && paths
                .iter()
                .all(|path| path.starts_with("/proc/") || path.starts_with("/sys/"))
    })
}

/// The created container against what was asked. `Err`: `differs_` and the first such field.
pub(super) fn compare(asked: &Asked, doc: &Value) -> Result<(), &'static str> {
    let docker = asked.runtime == Runtime::Docker;
    let binds = asked.binds()?;
    let at = |pointer: &str| doc.pointer(pointer);
    let is = |pointer: &str, expected: Value| at(pointer) == Some(&expected);
    let none = |pointer: &str| empty(at(pointer));
    // 0 and absent both say that nothing is set.
    let unset = |pointer: &str| at(pointer).is_none_or(|v| v.is_null() || v.as_i64() == Some(0));
    let off = |pointer: &str| at(pointer).is_none_or(|v| v.is_null() || *v == json!(false));
    let private = if docker { "" } else { "private" };

    let mut variables = asked.variables();
    if !docker {
        variables.push("container=podman".to_owned());
    }
    variables.sort();
    let labels: serde_json::Map<String, Value> = asked
        .labels()
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.into()))
        .collect();
    let image = asked.image.as_str();
    let shown_image = at("/Image").and_then(Value::as_str);
    let quota = asked.cpus.saturating_mul(100_000);

    let checks: &[(&'static str, bool)] = &[
        ("differs_state", is("/State/Status", json!("created"))),
        (
            "differs_image",
            shown_image.is_some_and(|id| id == image || Some(id) == image.strip_prefix("sha256:")),
        ),
        ("differs_program", is("/Path", json!(PROGRAM))),
        (
            "differs_entrypoint",
            is("/Config/Entrypoint", json!([PROGRAM])),
        ),
        (
            "differs_arguments",
            is("/Args", json!(asked.args)) && is("/Config/Cmd", json!(asked.args)),
        ),
        ("differs_working_dir", is("/Config/WorkingDir", json!(WORK))),
        (
            "differs_variables",
            texts(at("/Config/Env")).is_some_and(|found| found == variables),
        ),
        (
            "differs_user",
            is(
                "/Config/User",
                json!(format!("{}:{}", asked.uid, asked.gid)),
            ),
        ),
        ("differs_groups", none("/HostConfig/GroupAdd")),
        (
            "differs_privileged",
            is("/HostConfig/Privileged", json!(false)),
        ),
        ("differs_cap_add", none("/HostConfig/CapAdd")),
        (
            "differs_cap_drop",
            match docker {
                true => is("/HostConfig/CapDrop", json!(["ALL"])),
                // Names, not `ALL`; the worker looks that none is left.
                false => texts(at("/HostConfig/CapDrop")).is_some_and(|c| !c.is_empty()),
            },
        ),
        // The one measured value of each: another one is a runtime or a place in the cgroups that
        // nobody has looked at. As far as known, podman says "oci" for whatever OCI runtime is
        // configured: the field names the runtime on Docker only, and only there the comparison
        // has that value.
        (
            "differs_runtime",
            is(
                "/HostConfig/Runtime",
                json!(if docker { "runc" } else { "oci" }),
            ),
        ),
        (
            "differs_cgroup_parent",
            match docker {
                true => none("/HostConfig/CgroupParent"),
                false => is("/HostConfig/CgroupParent", json!("user.slice")),
            },
        ),
        (
            "differs_security_options",
            is("/HostConfig/SecurityOpt", json!(["no-new-privileges"])),
        ),
        (
            "differs_pid_namespace",
            is("/HostConfig/PidMode", json!(private)),
        ),
        (
            "differs_uts_namespace",
            is("/HostConfig/UTSMode", json!(private)),
        ),
        (
            "differs_user_namespace",
            is("/HostConfig/UsernsMode", json!(private)),
        ),
        (
            "differs_ipc_namespace",
            is("/HostConfig/IpcMode", json!("none")),
        ),
        (
            "differs_cgroup_namespace",
            is("/HostConfig/CgroupnsMode", json!("private"))
                || !docker && none("/HostConfig/CgroupnsMode"),
        ),
        ("differs_cgroup", none("/HostConfig/Cgroup")),
        (
            "differs_network",
            is("/HostConfig/NetworkMode", json!("none"))
                && at("/NetworkSettings/Networks")
                    .and_then(Value::as_object)
                    .is_none_or(|n| n.keys().all(|name| name == "none")),
        ),
        (
            "differs_ports",
            none("/HostConfig/PortBindings") && off("/HostConfig/PublishAllPorts"),
        ),
        (
            "differs_names",
            none("/HostConfig/ExtraHosts")
                && none("/HostConfig/Dns")
                && none("/HostConfig/DnsSearch")
                && none("/HostConfig/DnsOptions")
                && none("/HostConfig/Links"),
        ),
        (
            "differs_mounts",
            mounted(at("/Mounts")).is_some_and(|found| found == binds),
        ),
        (
            "differs_typed_mounts",
            typed_mounts(at("/HostConfig/Mounts"), &binds),
        ),
        (
            "differs_binds",
            text_binds(asked.runtime, at("/HostConfig/Binds"), &binds),
        ),
        (
            "differs_tmpfs",
            tmpfs_matches(asked, at("/HostConfig/Tmpfs")),
        ),
        (
            "differs_volumes",
            none("/Config/Volumes")
                && none("/HostConfig/VolumesFrom")
                && none("/HostConfig/VolumeDriver"),
        ),
        (
            "differs_devices",
            none("/HostConfig/Devices")
                && none("/HostConfig/DeviceCgroupRules")
                && none("/HostConfig/DeviceRequests"),
        ),
        (
            "differs_masked_paths",
            match docker {
                true => kernel_paths(at("/HostConfig/MaskedPaths"), &DOCKER_MASKED),
                false => none("/HostConfig/MaskedPaths"),
            },
        ),
        (
            "differs_read_only_paths",
            match docker {
                true => kernel_paths(at("/HostConfig/ReadonlyPaths"), &DOCKER_READ_ONLY),
                false => none("/HostConfig/ReadonlyPaths"),
            },
        ),
        ("differs_sysctls", none("/HostConfig/Sysctls")),
        (
            "differs_read_only_root",
            is("/HostConfig/ReadonlyRootfs", json!(true)),
        ),
        (
            "differs_memory",
            is("/HostConfig/Memory", json!(asked.memory)),
        ),
        (
            "differs_swap",
            is("/HostConfig/MemorySwap", json!(asked.memory)),
        ),
        (
            "differs_memory_reservation",
            unset("/HostConfig/MemoryReservation"),
        ),
        (
            "differs_pids",
            is("/HostConfig/PidsLimit", json!(asked.pids)),
        ),
        (
            "differs_cpus",
            is("/HostConfig/NanoCpus", json!(asked.nano_cpus())),
        ),
        (
            "differs_cpu_quota",
            match docker {
                true => unset("/HostConfig/CpuQuota") && unset("/HostConfig/CpuPeriod"),
                false => {
                    is("/HostConfig/CpuQuota", json!(quota))
                        && is("/HostConfig/CpuPeriod", json!(100_000))
                }
            },
        ),
        (
            "differs_cpu_other",
            unset("/HostConfig/CpuShares")
                && none("/HostConfig/CpusetCpus")
                && none("/HostConfig/CpusetMems"),
        ),
        (
            "differs_oom",
            off("/HostConfig/OomKillDisable") && unset("/HostConfig/OomScoreAdj"),
        ),
        ("differs_ulimits", none("/HostConfig/Ulimits")),
        (
            "differs_restart",
            is("/HostConfig/RestartPolicy/Name", json!("no"))
                && unset("/HostConfig/RestartPolicy/MaximumRetryCount"),
        ),
        (
            "differs_auto_remove",
            is("/HostConfig/AutoRemove", json!(false)),
        ),
        ("differs_init", off("/HostConfig/Init")),
        (
            "differs_health_check",
            none("/Config/Healthcheck") || is("/Config/Healthcheck/Test", json!(["NONE"])),
        ),
        (
            "differs_log_driver",
            is("/HostConfig/LogConfig/Type", json!("none")) && none("/HostConfig/LogConfig/Config"),
        ),
        (
            "differs_stdin",
            is("/Config/OpenStdin", json!(true))
                && is("/Config/Tty", json!(false))
                // Podman shows `false` although it was asked for (measured).
                && (is("/Config/StdinOnce", json!(true))
                    || !docker && is("/Config/StdinOnce", json!(false))),
        ),
        (
            "differs_labels",
            is("/Config/Labels", Value::Object(labels)),
        ),
    ];
    match checks.iter().find(|(_, holds)| !holds) {
        Some((field, _)) => Err(field),
        None => Ok(()),
    }
}

fn unknown(what: &'static str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, what)
}

fn label<'a>(labels: Option<&'a Value>, name: &str) -> Option<&'a str> {
    labels?.get(name)?.as_str()
}

fn id_label(labels: Option<&Value>, name: &str) -> Option<Uuid> {
    let text = label(labels, name)?;
    let id = Uuid::parse_str(text).ok()?;
    (id.to_string() == text).then_some(id)
}

/// The id of a container: what `inspect` and `list` give, and the only other thing a call takes.
pub(super) fn container_id(value: Option<&Value>) -> Option<&str> {
    value?
        .as_str()
        .filter(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The id and the state of a container of this node, from its `inspect` document (1.6). `Err`:
/// not known, also for a container without our label, which is never touched.
pub(super) fn state(node: Uuid, doc: &Value) -> std::io::Result<(String, State)> {
    let labels = doc.pointer("/Config/Labels");
    if label(labels, NODE) != Some(node.to_string().as_str()) {
        return Err(unknown("a container without the label of this node"));
    }
    let id = container_id(doc.get("Id")).ok_or_else(|| unknown("a container without an id"))?;
    let status = doc.pointer("/State/Status").and_then(Value::as_str);
    let state = match status {
        Some("created") => State::Created,
        Some("running" | "paused" | "restarting" | "stopping") => State::Running,
        Some("exited") => State::Ended {
            code: doc
                .pointer("/State/ExitCode")
                .and_then(Value::as_i64)
                .and_then(|code| i32::try_from(code).ok())
                .ok_or_else(|| unknown("an ended container without an exit code"))?,
            out_of_memory: doc.pointer("/State/OOMKilled") == Some(&Value::Bool(true)),
        },
        _ => return Err(unknown("a state of a container that is not known")),
    };
    Ok((id.to_owned(), state))
}

/// One entry of the list. `None`: not of this node, so not to be touched.
pub(super) fn leftover(node: Uuid, entry: &Value) -> Option<Leftover> {
    let labels = entry.get("Labels");
    (label(labels, NODE)? == node.to_string()).then_some(())?;
    Some(Leftover {
        name: Name(container_id(entry.get("Id"))?.to_owned()),
        worker: id_label(labels, WORKER),
        boot: id_label(labels, BOOT),
    })
}

#[cfg(test)]
pub(super) mod tests {
    use std::path::PathBuf;

    use super::super::options::tests::asked;
    use super::*;

    const PODMAN: &str = include_str!("testdata/inspect-podman.json");
    const DOCKER: &str = include_str!("testdata/inspect-docker.json");

    /// The measured document of the runtime (run of 2.2), with what our own body changes in it.
    /// The other fields stay as the runtime wrote them.
    pub(in super::super) fn from_body(runtime: Runtime, body: &Value) -> Value {
        let docker = runtime == Runtime::Docker;
        let mut doc: Value = serde_json::from_str(if docker { DOCKER } else { PODMAN }).unwrap();
        let image = body["Image"]
            .as_str()
            .unwrap()
            .trim_start_matches("sha256:");
        doc["Image"] = format!("sha256:{image}").into();
        doc["Path"] = body["Entrypoint"][0].clone();
        doc["Args"] = body["Cmd"].clone();
        for key in ["Entrypoint", "Cmd", "Labels", "User", "WorkingDir"] {
            doc["Config"][key] = body[key].clone();
        }
        let mut variables = body["Env"].as_array().unwrap().clone();
        if !docker {
            variables.push("container=podman".into());
        }
        doc["Config"]["Env"] = variables.into();
        let binds = body["HostConfig"]["Mounts"].as_array().unwrap();
        doc["Mounts"] = binds
            .iter()
            .map(|b| {
                json!({"Type": "bind", "Source": b["Source"], "Destination": b["Target"],
                       "Mode": "", "Propagation": "rprivate", "RW": b["ReadOnly"] == false})
            })
            .collect();
        let host = &mut doc["HostConfig"];
        for key in ["Memory", "MemorySwap", "PidsLimit", "NanoCpus"] {
            host[key] = body["HostConfig"][key].clone();
        }
        host["Ulimits"] = Value::Null;
        if docker {
            host["Mounts"] = body["HostConfig"]["Mounts"].clone();
            host["Tmpfs"] = body["HostConfig"]["Tmpfs"].clone();
        } else {
            host["CpuQuota"] = (body["HostConfig"]["NanoCpus"].as_u64().unwrap() / 10_000).into();
            host["Binds"] = binds
                .iter()
                .map(|b| {
                    let mode = if b["ReadOnly"] == false { "rw" } else { "ro" };
                    let (source, target) = (&b["Source"], &b["Target"]);
                    let (source, target) = (source.as_str().unwrap(), target.as_str().unwrap());
                    format!("{source}:{target}:{mode},rprivate,rbind")
                })
                .collect();
            host["Mounts"] = Value::Null;
            // As the third measurement shows them: not as sent.
            host["Tmpfs"] = json!({
                "/dev/mqueue": "ro,size=4k,mode=0755,rprivate,nosuid,nodev",
                "/tmp": "rw,size=64m,mode=1777,rprivate,nosuid,nodev",
                "/var/tmp": "ro,size=4k,mode=0755,rprivate,nosuid,nodev",
                "/work/repo-agent-config": "ro,size=4k,mode=000,rprivate,nosuid,nodev",
            });
        }
        doc
    }

    pub(in super::super) fn shown(asked: &Asked) -> Value {
        from_body(asked.runtime, &asked.body().unwrap())
    }

    fn both() -> [Asked; 2] {
        [asked(Runtime::Podman), asked(Runtime::Docker)]
    }

    #[test]
    fn what_was_asked_passes() {
        for asked in both() {
            assert_eq!(
                compare(&asked, &shown(&asked)),
                Ok(()),
                "{:?}",
                asked.runtime
            );
        }
    }

    /// One change for each field, on both runtimes: each is refused under its own name.
    #[test]
    fn a_changed_field_is_refused() {
        let changes: &[(&str, &str, Value)] = &[
            ("state", "/State/Status", json!("running")),
            ("image", "/Image", json!("sha256:00")),
            ("program", "/Path", json!("/bin/sh")),
            ("entrypoint", "/Config/Entrypoint", json!([])),
            ("arguments", "/Args", json!(["run"])),
            ("arguments", "/Config/Cmd", json!(["run"])),
            ("working_dir", "/Config/WorkingDir", json!("/")),
            ("variables", "/Config/Env", json!(["HTTP_PROXY=http://p"])),
            ("user", "/Config/User", json!("65534:65534")),
            ("groups", "/HostConfig/GroupAdd", json!(["0"])),
            ("privileged", "/HostConfig/Privileged", json!(true)),
            ("cap_add", "/HostConfig/CapAdd", json!(["SYS_ADMIN"])),
            ("cap_drop", "/HostConfig/CapDrop", json!([])),
            ("security_options", "/HostConfig/SecurityOpt", json!([])),
            (
                "security_options",
                "/HostConfig/SecurityOpt",
                json!(["no-new-privileges", "seccomp=unconfined"]),
            ),
            ("pid_namespace", "/HostConfig/PidMode", json!("host")),
            ("uts_namespace", "/HostConfig/UTSMode", json!("host")),
            ("user_namespace", "/HostConfig/UsernsMode", json!("host")),
            ("ipc_namespace", "/HostConfig/IpcMode", json!("host")),
            (
                "cgroup_namespace",
                "/HostConfig/CgroupnsMode",
                json!("host"),
            ),
            ("cgroup", "/HostConfig/Cgroup", json!("container:x")),
            ("runtime", "/HostConfig/Runtime", json!("runsc")),
            ("runtime", "/HostConfig/Runtime", json!("")),
            (
                "cgroup_parent",
                "/HostConfig/CgroupParent",
                json!("machine.slice"),
            ),
            ("network", "/HostConfig/NetworkMode", json!("bridge")),
            (
                "network",
                "/NetworkSettings/Networks",
                json!({"bridge": {}}),
            ),
            ("ports", "/HostConfig/PublishAllPorts", json!(true)),
            ("names", "/HostConfig/ExtraHosts", json!(["a:1.2.3.4"])),
            ("mounts", "/Mounts", json!([])),
            ("mounts", "/Mounts/0/Source", json!("/var/run/docker.sock")),
            ("mounts", "/Mounts/0/RW", json!(false)),
            ("mounts", "/Mounts/0/Type", json!("volume")),
            ("mounts", "/Mounts/0/Propagation", json!("rshared")),
            (
                "typed_mounts",
                "/HostConfig/Mounts",
                json!([{"Type": "bind", "Source": "/", "Target": "/work"}]),
            ),
            ("binds", "/HostConfig/Binds", json!(["/:/host:rw"])),
            ("tmpfs", "/HostConfig/Tmpfs", json!({})),
            ("tmpfs", "/HostConfig/Tmpfs/~1tmp", json!("rw")),
            ("volumes", "/Config/Volumes", json!({"/v": {}})),
            ("volumes", "/HostConfig/VolumesFrom", json!(["x"])),
            (
                "devices",
                "/HostConfig/Devices",
                json!([{"PathOnHost": "/dev/kmsg"}]),
            ),
            (
                "devices",
                "/HostConfig/DeviceCgroupRules",
                json!(["a *:* rwm"]),
            ),
            ("masked_paths", "/HostConfig/MaskedPaths", json!(["/etc"])),
            (
                "read_only_paths",
                "/HostConfig/ReadonlyPaths",
                json!(["/etc"]),
            ),
            ("sysctls", "/HostConfig/Sysctls", json!({"a": "1"})),
            ("read_only_root", "/HostConfig/ReadonlyRootfs", json!(false)),
            ("memory", "/HostConfig/Memory", json!(0)),
            ("swap", "/HostConfig/MemorySwap", json!(-1)),
            (
                "memory_reservation",
                "/HostConfig/MemoryReservation",
                json!(1),
            ),
            ("pids", "/HostConfig/PidsLimit", json!(0)),
            ("cpus", "/HostConfig/NanoCpus", json!(0)),
            ("cpu_quota", "/HostConfig/CpuQuota", json!(1)),
            ("cpu_other", "/HostConfig/CpusetCpus", json!("0")),
            ("oom", "/HostConfig/OomKillDisable", json!(true)),
            (
                "ulimits",
                "/HostConfig/Ulimits",
                json!([{"Name": "nofile", "Soft": 1, "Hard": 1}]),
            ),
            ("restart", "/HostConfig/RestartPolicy/Name", json!("always")),
            ("auto_remove", "/HostConfig/AutoRemove", json!(true)),
            ("init", "/HostConfig/Init", json!(true)),
            (
                "health_check",
                "/Config/Healthcheck",
                json!({"Test": ["CMD", "x"]}),
            ),
            (
                "log_driver",
                "/HostConfig/LogConfig/Type",
                json!("json-file"),
            ),
            ("stdin", "/Config/OpenStdin", json!(false)),
            ("stdin", "/Config/Tty", json!(true)),
            (
                "ports",
                "/HostConfig/PortBindings",
                json!({"80/tcp": [{"HostPort": "80"}]}),
            ),
            ("names", "/HostConfig/Dns", json!(["192.0.2.1"])),
            ("names", "/HostConfig/Links", json!(["a:b"])),
            ("volumes", "/HostConfig/VolumeDriver", json!("local")),
            (
                "devices",
                "/HostConfig/DeviceRequests",
                json!([{"Driver": "x"}]),
            ),
            ("cpu_other", "/HostConfig/CpuShares", json!(2)),
            ("oom", "/HostConfig/OomScoreAdj", json!(-1)),
            (
                "restart",
                "/HostConfig/RestartPolicy/MaximumRetryCount",
                json!(1),
            ),
            (
                "log_driver",
                "/HostConfig/LogConfig/Config",
                json!({"a": "b"}),
            ),
            ("names", "/HostConfig/DnsSearch", json!(["example"])),
            ("names", "/HostConfig/DnsOptions", json!(["ndots:2"])),
            ("cpu_quota", "/HostConfig/CpuPeriod", json!(1)),
            ("cpu_other", "/HostConfig/CpusetMems", json!("0")),
            ("stdin", "/Config/StdinOnce", json!("yes")),
            ("labels", "/Config/Labels/more", json!("x")),
        ];
        for asked in both() {
            for (field, pointer, value) in changes {
                let mut doc = shown(&asked);
                let (parent, key) = pointer.rsplit_once('/').unwrap();
                let parent = doc.pointer_mut(parent).unwrap();
                let key = key.replace("~1", "/");
                match parent {
                    Value::Array(list) => list[key.parse::<usize>().unwrap()] = value.clone(),
                    parent => parent[key.as_str()] = value.clone(),
                }
                assert_eq!(
                    compare(&asked, &doc).map_err(|f| f.trim_start_matches("differs_")),
                    Err(*field),
                    "{:?} {pointer} {value}",
                    asked.runtime
                );
            }
        }
    }

    /// A field that must have a value, and is not there.
    #[test]
    fn a_missing_field_is_refused() {
        for asked in both() {
            for (field, parent, key) in [
                ("state", "/State", "Status"),
                ("image", "", "Image"),
                ("program", "", "Path"),
                ("variables", "/Config", "Env"),
                ("user", "/Config", "User"),
                ("privileged", "/HostConfig", "Privileged"),
                ("runtime", "/HostConfig", "Runtime"),
                ("security_options", "/HostConfig", "SecurityOpt"),
                ("pid_namespace", "/HostConfig", "PidMode"),
                ("network", "/HostConfig", "NetworkMode"),
                ("mounts", "", "Mounts"),
                ("tmpfs", "/HostConfig", "Tmpfs"),
                ("read_only_root", "/HostConfig", "ReadonlyRootfs"),
                ("memory", "/HostConfig", "Memory"),
                ("pids", "/HostConfig", "PidsLimit"),
                ("auto_remove", "/HostConfig", "AutoRemove"),
                ("log_driver", "/HostConfig", "LogConfig"),
                ("stdin", "/Config", "StdinOnce"),
                ("labels", "/Config", "Labels"),
            ] {
                let mut doc = shown(&asked);
                let parent = doc.pointer_mut(parent).unwrap().as_object_mut().unwrap();
                parent.remove(key);
                assert_eq!(
                    compare(&asked, &doc).map_err(|f| f.trim_start_matches("differs_")),
                    Err(field),
                    "{:?} {key}",
                    asked.runtime
                );
            }
        }
    }

    /// The table of one runtime does not take the document of the other.
    #[test]
    fn the_tables_are_two() {
        let [podman, docker] = both();
        assert!(compare(&podman, &shown(&docker)).is_err());
        assert!(compare(&docker, &shown(&podman)).is_err());
    }

    #[test]
    fn tmpfs_options_are_a_set_with_numbers() {
        assert_eq!(
            tmpfs_options("ro,size=4k,mode=0755"),
            tmpfs_options("mode=755,size=4096,ro")
        );
        assert_ne!(tmpfs_options("mode=000"), tmpfs_options("mode=755"));
        let mut asked = asked(Runtime::Podman);
        asked.home_files = vec![PathBuf::from("a")];
        let mut doc = shown(&asked);
        // The hidden files were copied into the mask, or an option is not ours.
        for options in [
            "ro,size=4k,mode=000,rprivate,nosuid,nodev,tmpcopyup",
            "rw,size=4k,mode=000,rprivate,nosuid,nodev",
            "ro,size=8k,mode=000",
            "ro,size=4k,mode=700",
            "ro,size=4k,mode=000,exec",
            "ro,size=4k,mode=000,nosuid,nodev",
            "ro,size=4k,mode=000,rprivate,nodev",
            "ro,size=4k,mode=000,rprivate,nosuid",
        ] {
            doc["HostConfig"]["Tmpfs"]["/work/repo-agent-config"] = json!(options);
            assert_eq!(compare(&asked, &doc), Err("differs_tmpfs"), "{options}");
        }
    }

    #[test]
    fn the_states_of_the_runtime() {
        let node = Uuid::from_u128(1);
        let id = "c".repeat(64);
        let doc = |status: &str| {
            json!({"Id": id, "Config": {"Labels": {"wb.node_id": node.to_string()}},
                   "State": {"Status": status, "ExitCode": 137, "OOMKilled": true}})
        };
        let ended = State::Ended {
            code: 137,
            out_of_memory: true,
        };
        for (status, expected) in [
            ("created", State::Created),
            ("running", State::Running),
            ("paused", State::Running),
            ("restarting", State::Running),
            ("stopping", State::Running),
            ("exited", ended),
        ] {
            assert_eq!(state(node, &doc(status)).unwrap(), (id.clone(), expected));
        }
        for status in ["removing", "dead", "stopped", "configured", ""] {
            assert!(state(node, &doc(status)).is_err(), "{status}");
        }
        assert!(state(Uuid::from_u128(2), &doc("exited")).is_err());
        let mut broken = doc("exited");
        broken["State"].as_object_mut().unwrap().remove("ExitCode");
        assert!(state(node, &broken).is_err());
        let mut broken = doc("created");
        broken["Id"] = json!("../x");
        assert!(state(node, &broken).is_err());
    }

    #[test]
    fn only_containers_of_this_node_are_leftovers() {
        let node = Uuid::from_u128(1);
        let id = "c".repeat(64);
        let entry = json!({"Id": id, "Labels": {"wb.node_id": node.to_string(),
            "wb.worker_id": "broken", "wb.boot_id": Uuid::from_u128(2).to_string()}});
        let found = leftover(node, &entry).unwrap();
        assert_eq!(found.name, Name(id));
        assert_eq!(found.worker, None);
        assert_eq!(found.boot, Some(Uuid::from_u128(2)));
        assert!(leftover(Uuid::from_u128(9), &entry).is_none());
        assert!(leftover(node, &json!({"Id": "c".repeat(64), "Labels": {}})).is_none());
        assert!(leftover(node, &json!({"Id": "c".repeat(64)})).is_none());
    }
}

//! The probe of the `container` profile passes with the daemon as it ships: the last step of
//! `scripts/container-check.sh` starts the normal build at `WB_DAEMON_BIN` with the fake image of
//! the job, once for each runtime (WB-010 part D, section 3). No control plane is there: the probe
//! runs before the first connection, and `status` says its outcome.
#![cfg(unix)]

use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{fs, io::Write as _};

mod sandbox_guard;

const NODE: &str = "00000000-0000-7000-8000-0000000000d8";

/// Refuses on anything but a hosted runner or a Linux machine with the option set, before anything is made.
fn guard() {
    let user = Command::new("id").arg("-un").output().expect("id");
    let uid = Command::new("id").arg("-u").output().expect("id");
    let uid_str = String::from_utf8_lossy(&uid.stdout)
        .trim()
        .parse::<u32>()
        .unwrap_or(0);
    let system = Command::new("uname").arg("-s").output().expect("uname");
    let system_str = String::from_utf8_lossy(&system.stdout).trim().to_string();

    let allowed = sandbox_guard::guard_allows(
        |name| std::env::var(name).ok(),
        String::from_utf8_lossy(&user.stdout).trim(),
        &system_str,
        uid_str,
    );
    assert!(
        allowed,
        "refused: this test runs only on a hosted runner or a Linux machine with WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed"
    );
}

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("NOT RUN: {name} is not set"))
}

fn private(path: &Path, content: &str) {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    let mut file = options.open(path).expect("create");
    file.write_all(content.as_bytes()).expect("write");
}

/// An enrolled data directory whose control plane is a closed port, and the image as the one
/// adapter.
fn prepare(data: &Path, config: &str) {
    let mut folder = fs::DirBuilder::new();
    folder.mode(0o700);
    folder.create(data).expect("the data directory");
    let identity = data.join("identity");
    folder.create(&identity).expect("identity");
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a key");
    let params = rcgen::CertificateParams::new(Vec::new()).expect("parameters");
    let cert = params.self_signed(&key).expect("a certificate").pem();
    private(&identity.join("key.pem"), &key.serialize_pem());
    private(&identity.join("cert.pem"), &cert);
    private(&identity.join("ca.pem"), &cert);
    let node = format!("node_id = \"{NODE}\"\ncontrol_plane_url = \"https://127.0.0.1:1\"\n");
    private(&identity.join("node.toml"), &node);
    private(&data.join("daemon.toml"), config);
}

/// The daemon; dead when dropped, and then no container of this node is left.
struct Running {
    child: Child,
    socket: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let filters = format!("filters={{\"label\":[\"wb.node_id={NODE}\"]}}");
        let curl = |args: &[&str]| {
            let out = Command::new("/usr/bin/curl")
                .args(["-sS", "--max-time", "30", "--unix-socket", &self.socket])
                .args(args)
                .output();
            out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default()
        };
        let url = "http://d/v1.41/containers/json";
        let list = curl(&[
            "-G",
            "--data-urlencode",
            "all=1",
            "--data-urlencode",
            &filters,
            url,
        ]);
        // Each `"Id":"<id>"` of the list.
        for id in list.split("\"Id\":\"").skip(1) {
            let id = id.split('"').next().unwrap_or_default();
            curl(&[
                "-X",
                "DELETE",
                &format!("http://d/v1.41/containers/{id}?force=1"),
            ]);
        }
    }
}

fn status(daemon: &Path, data: &Path) -> String {
    let out = Command::new(daemon)
        .args(["status", "--data-dir"])
        .arg(data)
        .output()
        .expect("status");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
#[ignore = "job sandbox-container (scripts/container-check.sh)"]
fn container_probe_passes() {
    guard();
    let daemon = PathBuf::from(var("WB_DAEMON_BIN"));
    let socket = var("WB_CONTAINER_SOCKET");
    let rootful = match var("WB_CONTAINER_RUNTIME").as_str() {
        "podman" => false,
        "docker" => true,
        other => panic!("NOT RUN: unknown runtime {other}"),
    };
    let image = var("WB_CONTAINER_IMAGE");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("container-probe-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    let data = dir.join("data");
    let config = format!(
        "[container]\nsocket = \"{socket}\"\naccept_rootful = {rootful}\n\
         [adapters.claude-code]\nimage = \"{image}\"\n"
    );
    prepare(&data, &config);
    let log = dir.join("daemon.log");
    let out = fs::File::create(&log).expect("the log");
    let child = Command::new(&daemon)
        .args(["run", "--data-dir"])
        .arg(&data)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(out.try_clone().expect("the log"))
        .stderr(out)
        .spawn()
        .expect("the daemon");
    let mut running = Running { child, socket };

    // The version, the capabilities and the self-check of one image; slow runners are inside.
    let end = Instant::now() + Duration::from_secs(180);
    loop {
        let said = status(&daemon, &data);
        let reported = ["isolation/container: reported", "container: reported"];
        if said.lines().any(|l| reported.contains(&l)) {
            break;
        }
        let exit = running.child.try_wait().expect("the state of the daemon");
        assert!(
            exit.is_none() && Instant::now() < end,
            "`container` was not reported (daemon ended: {exit:?})\n--- status ---\n{said}\n\
             --- the daemon's log ---\n{}",
            fs::read_to_string(&log).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(running);
    fs::remove_dir_all(&dir).expect("rm");
}

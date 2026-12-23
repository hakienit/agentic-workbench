//! A pipe that goes away, stderr or stdout, neither ends `run` nor changes an exit code (2.11).

use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use rcgen::{CertificateParams, KeyPair, PKCS_ECDSA_P256_SHA256};

fn data_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wb-daemon-{name}-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    dir
}

/// `run` with a stderr that nobody reads any more: every write to it fails.
fn run_with_closed_stderr(data: &Path) -> Child {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    Command::new(env!("CARGO_BIN_EXE_wb-daemon"))
        .args(["run", "--data-dir"])
        .arg(data)
        .env_clear()
        .stderr(writer)
        .spawn()
        .unwrap()
}

#[test]
fn an_exit_code_survives_a_closed_stderr() {
    let data = data_dir("exit");
    let status = run_with_closed_stderr(&data).wait().unwrap();
    fs::remove_dir_all(&data).unwrap();
    assert_eq!(status.code(), Some(1), "not enrolled");
}

#[test]
fn a_command_that_succeeded_exits_0_with_a_closed_stdout() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let status = Command::new(env!("CARGO_BIN_EXE_wb-daemon"))
        .arg("--version")
        .env_clear()
        .stdout(writer)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(0));
}

#[test]
fn run_goes_on_when_its_log_lines_cannot_be_written() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let data = data_dir("log");
    let identity = data.join("identity");
    fs::DirBuilder::new().mode(0o700).create(&identity).unwrap();
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let cert = CertificateParams::new(Vec::new())
        .unwrap()
        .self_signed(&key)
        .unwrap()
        .pem();
    fs::write(identity.join("key.pem"), key.serialize_pem()).unwrap();
    fs::write(identity.join("cert.pem"), &cert).unwrap();
    fs::write(identity.join("ca.pem"), &cert).unwrap();
    let node = format!(
        "node_id = \"00000000-0000-0000-0000-000000000001\"\n\
         control_plane_url = \"https://127.0.0.1:{port}\"\n"
    );
    fs::write(identity.join("node.toml"), node).unwrap();

    let mut daemon = run_with_closed_stderr(&data);
    // Each attempt is closed at once and logged: a second one means the first line did no harm.
    let start = Instant::now();
    let mut attempts = 0;
    while attempts < 2 && start.elapsed() < Duration::from_secs(20) {
        match listener.accept() {
            Ok(connection) => {
                drop(connection);
                attempts += 1;
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if daemon.try_wait().unwrap().is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("{e}"),
        }
    }
    let ended = daemon.try_wait().unwrap();
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    fs::remove_dir_all(&data).unwrap();
    assert_eq!((attempts, ended.and_then(|s| s.code())), (2, None));
}

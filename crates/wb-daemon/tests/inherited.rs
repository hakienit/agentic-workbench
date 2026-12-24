//! WB-010 10.1: what the parent of the daemon left open does not reach a child of the daemon.

use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn write(path: &Path, mode: u32, text: &str) {
    let mut options = fs::OpenOptions::new();
    let mut file = options
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .expect("a new file");
    std::io::Write::write_all(&mut file, text.as_bytes()).expect("written");
}

/// The shell opens descriptor 9, which stays open across its `exec`. The first child of a daemon
/// with an adapter is `wb-worker --capabilities`: a script beside a copy of the binary stands in,
/// and says whether it got the descriptor.
#[test]
fn an_inherited_descriptor_does_not_reach_a_child() {
    // Not below a folder that everyone can write: the daemon refuses a binary there.
    let root =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("inherited-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (bin, data) = (root.join("bin"), root.join("data"));
    for dir in [&root, &bin, &data, &data.join("identity")] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .expect("a folder");
    }
    let daemon = bin.join("wb-daemon");
    fs::copy(env!("CARGO_BIN_EXE_wb-daemon"), &daemon).expect("a copy");
    let said = root.join("said");
    let script = format!(
        "#!/bin/sh\nif [ -e /dev/fd/9 ]; then echo inherited; else echo none; fi > '{said}.new'\n\
         mv '{said}.new' '{said}'\necho '{{\"adapters\":[]}}'\n",
        said = said.display()
    );
    write(&bin.join("wb-worker"), 0o700, &script);

    let key = rcgen::KeyPair::generate().expect("a key");
    let cert = rcgen::CertificateParams::new(Vec::new())
        .and_then(|params| params.self_signed(&key))
        .expect("a certificate");
    let identity = data.join("identity");
    write(&identity.join("key.pem"), 0o600, &key.serialize_pem());
    write(&identity.join("cert.pem"), 0o600, &cert.pem());
    write(&identity.join("ca.pem"), 0o600, &cert.pem());
    // Nothing listens there: the daemon goes on trying.
    let node = "node_id = \"00000000-0000-0000-0000-000000000001\"\n\
                control_plane_url = \"https://127.0.0.1:1\"\n";
    write(&identity.join("node.toml"), 0o600, node);
    let config = "[adapters.claude-code]\nbinary = \"/bin/sh\"\n";
    write(&data.join("daemon.toml"), 0o600, config);

    let mut running = Command::new("/bin/sh")
        .args(["-c", "exec 9</dev/null; exec \"$0\" run --data-dir \"$1\""])
        .args([&daemon, &data])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .expect("wb-daemon starts");
    let limit = Instant::now() + Duration::from_secs(60);
    while !said.exists() && Instant::now() < limit {
        if running.try_wait().expect("a status").is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = running.kill();
    let status = running.wait().expect("a status");
    let said = fs::read_to_string(&said);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(said.ok().as_deref(), Some("none\n"), "the daemon: {status}");
}

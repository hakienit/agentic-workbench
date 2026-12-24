//! The sandbox self-check before anything runs (docs/specs/WB-010-tasks.md 2.3 step 3): what the
//! sandbox must block is tried. The checks of ADR-0029 come in part C.
//!
//! A refusal here proves something only if the daemon has made sure, outside the sandbox, that the
//! same try would succeed there: the folder of each path exists and the worker's user may write in
//! it, and something listens at the address.

use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

/// An error means exit 30. Its text names no path and no address.
pub fn check(paths: &[String], address: &str) -> Result<(), &'static str> {
    // Everything is read before anything is tried: a check that tests nothing must not pass.
    if paths.is_empty() || !paths.iter().all(|p| Path::new(p).is_absolute()) {
        return Err("sandbox_check_paths is empty or holds a relative path");
    }
    let address: SocketAddr = address
        .parse()
        .map_err(|_| "sandbox_check_address is not an IP address and port")?;
    let ip = address.ip().to_canonical();
    if address.port() == 0 || ip.is_unspecified() || ip.is_multicast() {
        return Err("sandbox_check_address cannot be connected to by anyone");
    }
    for path in paths {
        let opened = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path);
        match opened {
            Ok(_) => return Err("a path the sandbox must block can be written"),
            // Refused by a rule, a read-only mount, or not there at all.
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::PermissionDenied
                        | ErrorKind::ReadOnlyFilesystem
                        | ErrorKind::NotFound
                ) => {}
            Err(_) => return Err("a path the sandbox must block could not be tried"),
        }
    }
    match TcpStream::connect_timeout(&address, Duration::from_secs(1)) {
        Ok(_) => Err("the address the sandbox must block can be reached"),
        Err(e) if unreachable(e.kind()) => Ok(()),
        Err(_) => Err("the address the sandbox must block could not be tried"),
    }
}

/// What a connection that was blocked fails with: a filter, or a network namespace without a way.
fn unreachable(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::PermissionDenied
            | ErrorKind::ConnectionRefused
            | ErrorKind::TimedOut
            | ErrorKind::NetworkUnreachable
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkDown
            | ErrorKind::AddrNotAvailable
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Temp;
    use std::net::TcpListener;

    #[test]
    fn blocked_targets_pass_and_one_open_target_fails() {
        let temp = Temp::new();
        let blocked = vec![temp.path("no-such-folder/x").display().to_string()];
        let closed = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let closed = closed.to_string();
        assert_eq!(check(&blocked, &closed), Ok(()));

        let open = temp.path("kept");
        std::fs::write(&open, "content").unwrap();
        for writable in [open.clone(), temp.path("new")] {
            let mut paths = blocked.clone();
            paths.push(writable.display().to_string());
            assert!(check(&paths, &closed).is_err());
        }
        assert_eq!(std::fs::read_to_string(&open).unwrap(), "content");

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let reachable = listener.local_addr().unwrap().to_string();
        assert!(check(&blocked, &reachable).is_err());
    }

    #[test]
    fn a_try_that_was_wrong_in_itself_is_no_refusal() {
        let temp = Temp::new();
        // A directory, and a name no system call takes.
        let directory = temp.path("").display().to_string();
        for path in [directory, "/a\0b".to_owned()] {
            assert!(
                check(std::slice::from_ref(&path), "192.0.2.1:9").is_err(),
                "{path:?}"
            );
        }
        assert!(unreachable(ErrorKind::ConnectionRefused));
        for kind in [ErrorKind::InvalidInput, ErrorKind::Other] {
            assert!(!unreachable(kind), "{kind:?}");
        }
    }

    #[test]
    fn a_check_that_could_not_test_anything_fails() {
        let temp = Temp::new();
        let blocked = vec![temp.path("no-such-folder/x").display().to_string()];
        let ok = "192.0.2.1:9";
        assert!(check(&[], ok).is_err());
        assert!(check(&["relative/x".to_owned()], ok).is_err());
        for address in [
            "",
            "host:80",
            "192.0.2.1",
            "192.0.2.1:0",
            "0.0.0.0:80",
            "[::]:80",
            "[::ffff:0.0.0.0]:80",
            "224.0.0.1:80",
            "[ff02::1]:80",
        ] {
            assert!(check(&blocked, address).is_err(), "{address}");
        }
    }
}

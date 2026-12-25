//! What the job `sandbox-container` (task D-08) gives to `tests/d_container.rs`. This is the one
//! place that says it; the job builds exactly this.
//!
//! **Images**, each given by its id, `sha256:<64 hex digits>`, in the variable named. All are
//! built from the worker and the adapter programs of the tree under test. The first two come from
//! `deploy/worker-image/build.sh` (targets `test-fake` and `test-probe`); the others are layers on
//! top of them. A layer keeps what the recipe fixes: entrypoint, user 65534, no `CMD`, `ENV`,
//! `LABEL`, `VOLUME` or `HEALTHCHECK` (podman: `--identity-label=false`), no setuid file and
//! nothing that everyone can write. A variant replaces the file `/usr/local/bin/wb-worker`, never
//! the entrypoint.
//!
//! | Variable | Name | Contents |
//! |---|---|---|
//! | `WB_CONTAINER_IMAGE` | `wb-worker-test-refuse` | `test-fake`, plus `examples/refuse` at `/opt/wb/test/refuse` (0755) |
//! | `WB_CONTAINER_PROBE_IMAGE` | `wb-worker-test-probe` | `test-probe` as `build.sh` makes it |
//! | `WB_CONTAINER_NO_FILTER_IMAGE` | `wb-worker-test-no-filter` | on `WB_CONTAINER_IMAGE`: the `failpoints` worker at `wb-worker.real`, and `wb-worker` is the script below with `--failpoint-no-filter` |
//! | `WB_CONTAINER_DUMPABLE_IMAGE` | `wb-worker-test-dumpable` | the same with `--failpoint-keep-dumpable` |
//! | `WB_CONTAINER_DEAF_IMAGE` | `wb-worker-test-deaf` | on `WB_CONTAINER_IMAGE`: the normal worker at `wb-worker.real`, `examples/fake_worker` at `wb-fake-worker`, and `wb-worker` is the second script below |
//! | `WB_CONTAINER_SPARE_IMAGE` | `wb-worker-test-spare` | on `WB_CONTAINER_IMAGE`: one more file, `/opt/wb/test/spare`, so that its id is its own; a test removes and restores it |
//!
//! All the paths without a folder are in `/usr/local/bin`. The script of a switch (only `run` and
//! `--self-check` take one):
//!
//! ```sh
//! #!/bin/sh
//! case "$1" in run|--self-check) exec /usr/local/bin/wb-worker.real "$@" --failpoint-no-filter ;; esac
//! exec /usr/local/bin/wb-worker.real "$@"
//! ```
//!
//! The script of the deaf worker (the probe is the real worker's; only a run is deaf):
//!
//! ```sh
//! #!/bin/sh
//! case "$1" in run) exec /usr/local/bin/wb-fake-worker "$@" ;; esac
//! exec /usr/local/bin/wb-worker.real "$@"
//! ```
//!
//! **Other variables.** `WB_CONTAINER_RUNTIME`: `podman` or `docker`. `WB_CONTAINER_SOCKET`: its
//! socket. `WB_CONTAINER_PROXY_MARKER`: a word; the runtime's service runs with
//! `HTTP_PROXY=http://<word>.invalid:3128`. `WB_DAEMON_BIN`: a `failpoints` build of the daemon.
//! The variables of part C's guard too (`support/sandbox.rs`). The job runs every test of
//! `d_container` for each runtime, also the one without a criterion id.

pub fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("NOT RUN: {name} is not set"))
}

pub fn podman() -> bool {
    match var("WB_CONTAINER_RUNTIME").as_str() {
        "podman" => true,
        "docker" => false,
        other => panic!("NOT RUN: unknown runtime {other}"),
    }
}

pub fn socket() -> String {
    var("WB_CONTAINER_SOCKET")
}

#[derive(Clone, Copy)]
pub enum Image {
    Good,
    Probe,
    NoFilter,
    Dumpable,
    Deaf,
    Spare,
}

/// The id as `daemon.toml` and the report have it, with `sha256:`.
pub fn image(which: Image) -> String {
    let id = var(match which {
        Image::Good => "WB_CONTAINER_IMAGE",
        Image::Probe => "WB_CONTAINER_PROBE_IMAGE",
        Image::NoFilter => "WB_CONTAINER_NO_FILTER_IMAGE",
        Image::Dumpable => "WB_CONTAINER_DUMPABLE_IMAGE",
        Image::Deaf => "WB_CONTAINER_DEAF_IMAGE",
        Image::Spare => "WB_CONTAINER_SPARE_IMAGE",
    });
    format!("sha256:{}", hex(&id))
}

pub fn hex(id: &str) -> &str {
    id.trim_start_matches("sha256:")
}

/// The id as the runtime takes it in a call: podman without the prefix (measured, D-01).
pub fn engine_id(id: &str) -> String {
    if podman() {
        hex(id).to_owned()
    } else {
        format!("sha256:{}", hex(id))
    }
}

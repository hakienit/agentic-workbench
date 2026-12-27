//! Acceptance harness (WB-003 contract 2.17, task Q-02). A test file includes it with `mod support;`.
//!
//! - `db`: the per-test database of `crates/wb-store/tests/common/mod.rs` (`TestDb`), reused as is.
//!   Missing `WB_TEST_*` variables fail the test, never skip it.
//! - `server`: `Server::start` (migrate, serve, wait for `/healthz`), `restart`, `stop`, `finish`,
//!   `admin_create`, `serve_once`. `serve` gets the node channel configuration of WB-008 2.1 and
//!   2.15 (`node_port`, a master key file per database, heartbeat 1000, lease 3, backoff 4000).
//! - `client`: the HTTP client (`Host` and `Origin` as a browser sets them, the last `wb_session`).
//! - `scan`: the JSON-line check (3A-32) and the seed scan (3C-06).
//! - `daemon` (WB-008 2.15): the real `wb-daemon` binary on a data directory of the test.
//! - `node_client` (WB-008 2.15): a gRPC client with a chosen identity, certificates from any CA
//!   (the CA of the server included: the test holds its master key), raw TLS probes and the two
//!   sides of a `Connect` stream.
//! - `relay` (WB-008 2.15): a TCP relay that cuts, stalls or half closes connections.
//! - `feed` (WB-010 10.1): the test feed, the files of a worker's run and processes.
//! - `sandbox` (WB-010 part C): the guard of tests that use `sudo`, the open names of the design,
//!   changes of the machine that are undone, and the process table.
//! - `hello` (WB-012 T11): ClientHellos, the fake origin that counts, the UDP listener and the
//!   cgroup reader and gates of the attack tests.
//!
//! Every test calls `server.finish().await` at its end. Test names start with the criterion id.
#![allow(
    dead_code,
    unused_imports,
    reason = "every test file includes this module and uses a subset; a per-item expect would fail in the first file that uses the item"
)]

#[path = "../../../wb-store/tests/common/mod.rs"]
pub mod db;

pub mod client;
pub mod daemon;
pub mod feed;
pub mod hello;
pub mod node_client;
pub mod relay;
pub mod sandbox;
pub mod scan;
pub mod server;

/// The action labels of `wb_authz_denied_total`, in label order: the one place to change when a
/// write action is added. Written out here, never read from the product.
pub const DENIED_ACTIONS: [&str; 16] = [
    "agent_definition.created",
    "membership.removed",
    "membership.set",
    "node.activated",
    "node.disabled",
    "node.enabled",
    "node.rootful_runtime_accepted",
    "node.token_created",
    "organization.created",
    "project.created",
    "run.submitted",
    "user.created",
    "user.disabled",
    "user.password_reset",
    "workflow_definition.created",
    "workspace.created",
];

pub use client::{Client, Req, Response};
pub use scan::Seeds;
pub use server::{
    Server, ServerOpts, admin_create, finish_commands, master_key_file, master_key_hex, serve_once,
};

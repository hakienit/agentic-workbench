//! Acceptance harness (WB-003 contract 2.17, task Q-02). A test file includes it with `mod support;`.
//!
//! - `db`: the per-test database of `crates/wb-store/tests/common/mod.rs` (`TestDb`), reused as is.
//!   Missing `WB_TEST_*` variables fail the test, never skip it.
//! - `server`: `Server::start` (migrate, serve, wait for `/healthz`), `restart`, `stop`, `finish`,
//!   `admin_create`, `serve_once`.
//! - `client`: the HTTP client (`Host` and `Origin` as a browser sets them, the last `wb_session`).
//! - `scan`: the JSON-line check (3A-32) and the seed scan (3C-06).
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
pub mod scan;
pub mod server;

pub use client::{Client, Req, Response};
pub use scan::Seeds;
pub use server::{Server, ServerOpts, admin_create, finish_commands, serve_once};

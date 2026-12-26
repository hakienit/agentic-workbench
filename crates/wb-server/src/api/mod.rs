//! HTTP API surface. At M0 nothing is served: the route table and the OpenAPI document (C5) only.

pub mod agents;
pub mod audit;
pub mod auth;
pub mod dto;
pub mod error;
pub mod extract;
pub mod guard;
pub mod members;
pub mod middleware;
pub mod mounts;
pub mod nodes;
pub mod openapi;
pub mod ops;
pub mod router;
pub mod routes;
pub mod runs;
#[cfg(test)]
mod runs_tests;
pub mod serve;
pub mod state;
pub mod tenancy;
pub mod validate;
pub mod web;
pub mod workflows;

//! Imperative I/O and coordination not owned by another workspace crate.

pub mod access;
pub mod actions;
pub mod api;
pub mod bash_command;
pub mod benchmark_runs;
pub mod benchmarks;
pub mod clones;
pub mod config;
pub mod environment;
pub mod event_stream;
pub mod export;
pub mod factory;
pub mod listening;
pub mod logs;
pub mod run;
pub mod runs;
pub mod serving;
pub mod session;
pub mod store;
pub mod task;
#[cfg(feature = "test-utils")]
pub mod testing;
pub mod tree;
pub mod trial;
pub mod webhook;

use axum::http::{HeaderMap, header};
use linewright_core::host::HostName;

/// The name in `headers`' `Host`, `None` when it is missing or unreadable.
pub fn host_name_of(headers: &HeaderMap) -> Option<HostName> {
    headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
        .and_then(HostName::parse)
}

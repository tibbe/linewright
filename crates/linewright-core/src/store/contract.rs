//! Reusable contract test suite for any [`super::Store`] implementation.
//!
//! Each workspace crate that implements `Store` (`linewright-shell` for
//! `LocalStore`, `linewright-github` for `GitHub`) implements [`Backend`] and
//! runs [`areas`] against it.

mod attachments;
mod branches;
mod changes;
mod check;
mod files;
mod issues;
mod labels;
mod lookups;
mod merges;
mod pulls;
mod recording;
mod repository;
pub mod sandbox;

pub use sandbox::{Backend, Contract, Made, NewCommit, Opened, Pushed, Sandbox};

/// Each area of the `Store` trait, with its contract tests.
pub fn areas() -> Vec<(&'static str, Vec<(&'static str, Contract)>)> {
    vec![
        ("repository", repository::contracts()),
        ("labels", labels::contracts()),
        ("issues", issues::contracts()),
        ("branches", branches::contracts()),
        ("changes", changes::contracts()),
        ("files", files::contracts()),
        ("pulls", pulls::contracts()),
        ("merges", merges::contracts()),
        ("lookups", lookups::contracts()),
        ("attachments", attachments::contracts()),
        ("recording", recording::contracts()),
    ]
}

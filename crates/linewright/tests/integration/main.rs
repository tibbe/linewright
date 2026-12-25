#![allow(
    clippy::items_after_statements,
    reason = "`test_log::test` puts its setup before each test's body, so a `use` at the top of a test comes after a statement the test never wrote"
)]

mod antigravity;
mod benchmark_run_runs;
mod benchmark_runs;
mod benchmarks;
mod capture;
mod codex;
mod codex_continuation;
mod config;
mod contain;
mod continuation;
mod environment_shown;
mod export;
mod fake_serve;
mod harness;
mod local_api;
mod logs;
mod mcp;
mod programs;
mod runs;
mod serve_fake;
mod startup;
mod validate;

/// The wrapper the tests' setup and maintenance commands run in: `lw`'s own.
const WRAPPER: linewright_shell::testing::Wrapper =
    linewright_shell::testing::Wrapper(env!("CARGO_BIN_EXE_lw"));

#![allow(
    clippy::items_after_statements,
    reason = "`test_log::test` puts its setup before each test's body, so a `use` at the top of a test comes after a statement the test never wrote"
)]

mod api;
mod api_events;
mod bash_command;
mod benchmark_run_plan;
mod benchmark_run_runs;
mod board;
mod capture;
mod checks_completed;
mod daily_cost;
mod drain;
mod ending;
mod environment;
mod environment_shown;
mod events;
mod export;
mod front_door;
mod journal;
mod local_store;
mod logs;
mod loops_and_schedules;
mod maintenance;
mod operations;
mod outputs;
mod pipeline_runs;
mod polling;
mod pull_outputs;
mod repository_files;
mod runs;
mod scorer;
mod session_continuation;
mod starter_pipeline;
mod startup;
mod status;
mod steps;
mod task_seeding;
mod transcript;
mod trial;
mod trial_checks;
mod trial_environments;
mod trial_of_a_group;
mod trial_state;
mod winding_up;

/// The wrapper the tests' setup and maintenance commands run in.
const WRAPPER: linewright_shell::testing::Wrapper =
    linewright_shell::testing::Wrapper(env!("CARGO_BIN_EXE_contain-for-tests"));

/// The helper the tests' commands leave a process in a session of its own
/// with.
const IN_OWN_SESSION: linewright_shell::testing::InOwnSession =
    linewright_shell::testing::InOwnSession(env!("CARGO_BIN_EXE_in-own-session-for-tests"));

#![allow(
    clippy::items_after_statements,
    reason = "`test_log::test` puts its setup before each test's body, so a `use` at the top of a test comes after a statement the test never wrote"
)]

mod api;
mod attachments;
mod benchmark_run_plan;
mod benchmark_run_runs;
mod board;
mod capture;
mod comment_check;
mod config;
mod domain;
mod drain;
mod ending;
mod environment;
mod environment_lifecycle;
mod environment_shown;
mod events;
mod explain;
mod export;
mod front_door;
mod git;
mod harness;
mod host;
mod input;
mod journal;
mod local_store;
mod logs;
mod maintenance;
mod operations;
mod outputs;
mod phrase;
mod pipeline_runs;
mod pipeline_waits;
mod polling;
mod pull_outputs;
mod redaction;
mod repository_files;
mod runs;
mod scorer;
mod secrets;
mod session_clone;
mod spec_check;
mod startup;
mod status;
mod store;
mod task_seeding;
mod test_attribute_check;
mod transcript;
mod trial;
mod trial_environments;
mod trial_of_a_group;
mod trial_state;
mod usage_limit_waits;
mod webhook;
mod winding_up;

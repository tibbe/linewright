#![allow(
    clippy::items_after_statements,
    reason = "`test_log::test` puts its setup before each test's body, so a `use` at the top of a test comes after a statement the test never wrote"
)]

mod attachments;
mod comment_check;
mod domain;
mod environment_lifecycle;
mod explain;
mod git;
mod harness;
mod host;
mod input;
mod json_rpc;
mod phrase;
mod program_lookup;
mod redaction;
mod secrets;
mod session_env;
mod spec_check;
mod store;
mod test_attribute_check;
mod usage_limit_waits;

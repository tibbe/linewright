use std::time::Duration;

use super::*;
use crate::harness::{HarnessKind, NotInstalled};
use crate::outputs::{OutputError, OutputName};
use crate::pipeline::WorkerName;
use crate::runs::UnexpectedEnd;
use crate::store::json::NonEmpty;
use crate::work_settings::TimeoutSetting;

#[track_caller]
fn reads(reason: &FailReason, words: &str) {
    assert_eq!(reason.to_string(), words);
}

#[test_log::test]
fn a_sessions_unexpected_end_is_worded_as_its_row() {
    reads(
        &FailReason::Session(UnexpectedEnd::TimedOut {
            after: Duration::from_mins(30),
            setting: TimeoutSetting::Pipeline,
        }),
        "it timed out after 30m",
    );
    reads(
        &FailReason::Session(UnexpectedEnd::NotAccepted {
            why: "it is not a JSON object alone".into(),
        }),
        "its result was not accepted: it is not a JSON object alone",
    );
    reads(
        &FailReason::Session(UnexpectedEnd::Infrastructure {
            error: "API Error: 500".into(),
        }),
        "it failed on its infrastructure: API Error: 500",
    );
    reads(
        &FailReason::Session(UnexpectedEnd::HarnessError {
            kind: "error_max_turns".into(),
        }),
        "the harness ended it with `error_max_turns`",
    );
    reads(
        &FailReason::Session(UnexpectedEnd::NoResult),
        "the harness stopped without a result",
    );
    reads(
        &FailReason::Session(UnexpectedEnd::NotInstalled(NotInstalled {
            harness: HarnessKind::Antigravity,
            program: "agy".into(),
        })),
        "the harness antigravity is not installed: agy is not on `PATH`",
    );
}

#[test_log::test]
fn a_loop_out_of_rounds_names_the_loop_and_its_rounds() {
    reads(
        &FailReason::OutOfRounds {
            name: stage("fix-checks"),
            rounds: round(2),
        },
        "the loop `fix-checks` did not end in 2 rounds",
    );
}

#[test_log::test]
fn a_run_without_the_pull_request_it_needs_names_the_output() {
    reads(
        &FailReason::NoPull {
            name: "push_to_pull_request_branch".into(),
        },
        "`push_to_pull_request_branch` needs a pull request, and the run has none",
    );
}

#[test_log::test]
fn failed_outputs_are_each_named_with_the_stores_error_or_the_output_they_depend_on() {
    reads(
        &FailReason::OutputsFailed(NonEmpty::new(
            OutputFailed {
                output: OutputName::AddComment,
                error: OutputError::Store {
                    error: "HTTP 502 Bad Gateway".into(),
                },
            },
            vec![OutputFailed {
                output: OutputName::AddLabels,
                error: OutputError::DidNotSucceed {
                    id: "comment".into(),
                },
            }],
        )),
        "outputs failed: `add_comment`: HTTP 502 Bad Gateway; `add_labels`: `comment` did not \
         succeed",
    );
}

#[test_log::test]
fn a_push_refused_over_a_secret_outside_a_result_is_worded_as_its_row() {
    reads(
        &FailReason::SecretPushedOutsideAResult,
        "a push was refused over a secret where no stage's result is applied",
    );
}

#[test_log::test]
fn a_failed_request_to_github_is_worded_with_what_github_gave() {
    reads(
        &FailReason::GitHub {
            error: "502 Bad Gateway".into(),
        },
        "the request to GitHub failed: 502 Bad Gateway",
    );
}

#[test_log::test]
fn a_recorded_session_that_cannot_be_continued_is_worded_with_its_worker_and_the_error() {
    reads(
        &FailReason::RecordedSession {
            worker: WorkerName::new("builder").unwrap(),
            error: "No conversation found".into(),
        },
        "the recorded session of `builder` could not be continued: No conversation found",
    );
}

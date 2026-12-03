use std::time::Duration;

use super::*;
use crate::domain::Requirement;
use crate::outputs::{OutputError, OutputName};
use crate::pipeline::Problem;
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
}

#[test_log::test]
fn a_wait_for_checks_past_its_deadline_names_the_checks_still_running() {
    reads(
        &FailReason::ChecksDeadline {
            deadline: Duration::from_hours(6),
            lack: ChecksLack::Running(NonEmpty::new("build".into(), vec!["test".into()])),
        },
        "the checks did not finish within 6h: `build`, `test`",
    );
    reads(
        &FailReason::ChecksDeadline {
            deadline: Duration::from_hours(6),
            lack: ChecksLack::NoneAppeared,
        },
        "the checks did not finish within 6h: no check has appeared",
    );
}

#[test_log::test]
fn a_wait_for_checks_past_its_deadline_says_what_kept_them_from_settling() {
    reads(
        &FailReason::ChecksDeadline {
            deadline: Duration::from_hours(6),
            lack: ChecksLack::RequiredUnreadable("Resource not accessible by integration".into()),
        },
        "the checks did not finish within 6h: the checks that the base branch requires could \
         not be read: Resource not accessible by integration",
    );
    reads(
        &FailReason::ChecksDeadline {
            deadline: Duration::from_hours(6),
            lack: ChecksLack::RequiredMissing(NonEmpty::new("ci".into(), vec!["lint".into()])),
        },
        "the checks did not finish within 6h: `ci`, `lint`, which the base branch requires, \
         have not reported",
    );
    reads(
        &FailReason::ChecksDeadline {
            deadline: Duration::from_hours(6),
            lack: ChecksLack::Unfinished(NonEmpty::new("CI".into(), vec!["Lint".into()])),
        },
        "the checks did not finish within 6h: `CI`, `Lint` have not finished",
    );
}

#[test_log::test]
fn a_wait_past_its_deadline_whose_pull_requests_head_moved_names_its_commit_first() {
    reads(
        &FailReason::ChecksDeadline {
            deadline: Duration::from_hours(6),
            lack: ChecksLack::HeadMoved(commit()),
        },
        "the checks did not finish within 6h: the head of the pull request is not `31859654f564891332c6299a483b8e11c0be1484`",
    );
    reads(
        &FailReason::MergeDeadline {
            deadline: Duration::from_hours(24),
            lack: MergeLack::HeadMoved(commit()),
        },
        "the merge was not allowed within 1d: the head of the pull request is not `31859654f564891332c6299a483b8e11c0be1484`",
    );
}

#[test_log::test]
fn a_wait_for_merge_allowed_past_its_deadline_says_what_the_store_requires() {
    let deadline = Duration::from_hours(24);
    reads(
        &FailReason::MergeDeadline {
            deadline,
            lack: MergeLack::Conflicts,
        },
        "the merge was not allowed within 1d: the pull request conflicts with the default branch",
    );
    reads(
        &FailReason::MergeDeadline {
            deadline,
            lack: MergeLack::Requires(NonEmpty::new(
                Requirement::Approval,
                vec![Requirement::Check {
                    name: "build".into(),
                }],
            )),
        },
        "the merge was not allowed within 1d: GitHub requires an approving review and the \
         required check `build` passing",
    );
    reads(
        &FailReason::MergeDeadline {
            deadline,
            lack: MergeLack::NotSaid,
        },
        "the merge was not allowed within 1d: GitHub has not said whether the pull request can \
         merge",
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
fn a_run_without_the_pull_request_it_needs_names_the_output_or_the_wait() {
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
fn a_resumed_run_with_files_that_cannot_be_used_again_names_each_problem() {
    reads(
        &FailReason::FilesUnusable {
            problems: vec![
                Problem {
                    file: "pipeline.yaml".into(),
                    text: "`stagez` is not a key of a pipeline: its keys are `workers`, `on` \
                           and `stages`"
                        .into(),
                },
                Problem {
                    file: "prompts/design.md".into(),
                    text: "uses the placeholder `{{issue}}`: a prompt's placeholders are \
                           `{{facts}}`, `{{item}}` and `{{event}}`"
                        .into(),
                },
            ],
        },
        "Linewright cannot use the run's files again: .linewright/pipeline.yaml: `stagez` is not \
         a key of a pipeline: its keys are `workers`, `on` and `stages`; \
         .linewright/prompts/design.md: uses the placeholder `{{issue}}`: a prompt's \
         placeholders are `{{facts}}`, `{{item}}` and `{{event}}`",
    );
}

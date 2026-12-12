use std::collections::BTreeSet;
use std::num::NonZeroU64;
use std::time::Duration;

use super::*;
use crate::checks::{Check, CheckRun, CommitChecks, JobId, NonBlank, Reporter, WorkflowId};
use crate::domain::CheckState::{Failed, Passed, Running};
use crate::domain::{CheckState, ChecksRead, Mergeability, Required, Requirement};
use crate::store::RequestFailed;
use crate::store::json::NonEmpty;
use crate::testing::statuses_on;

/// A run on the pull request #8, at the wait `stage`, about the commit
/// [`commit`], whose deadline is 18:00.
fn waiting_at(stage: &str) -> RunState {
    RunState {
        id: id(1),
        entry: entry(1),
        item: Some(Number(8)),
        pull: Some(Number(8)),
        root: Root::Pipeline,
        at: At::Waiting {
            position: position(stage, 1),
            deadline: at(18, 0),
            commit: commit(),
        },
        failed: false,
    }
}

/// The checks on the wait's commit, the head: `checks`, by name, with
/// nothing required and every workflow run finished.
fn on_the_head(checks: &[(&str, CheckState)]) -> ChecksRead {
    ChecksRead {
        checks: statuses_on(commit().as_str(), checks),
        required: Required::Read(BTreeSet::new()),
        unfinished: vec![],
    }
}

fn required(names: &[&str]) -> Required {
    Required::Read(names.iter().map(ToString::to_string).collect())
}

fn names(names: &[&str]) -> NonEmpty<String> {
    NonEmpty::from_vec(names.iter().map(ToString::to_string).collect()).unwrap()
}

/// Where the wait for checks stands by `read` before its deadline.
fn before_the_deadline(read: ChecksRead) -> Waited {
    waited(
        &waiting_at("ci"),
        &pipeline(),
        Ok(&WaitRead::Checks(read)),
        at(17, 59),
    )
    .unwrap()
}

/// What the wait for checks lacks by `read` at its deadline, where it
/// fails.
fn lacks_at_the_deadline(read: ChecksRead) -> ChecksLack {
    let stands = waited(
        &waiting_at("ci"),
        &pipeline(),
        Ok(&WaitRead::Checks(read)),
        at(18, 0),
    )
    .unwrap();
    match stands {
        Waited::Failed(FailReason::ChecksDeadline { deadline, lack }) => {
            assert_eq!(deadline, Duration::from_hours(6));
            lack
        }
        other @ (Waited::Ended(_) | Waited::Waits | Waited::Failed(_)) => {
            panic!("the wait for checks did not fail at its deadline: {other:?}")
        }
    }
}

fn merge(mergeability: Mergeability) -> Waited {
    let read = WaitRead::Merge {
        head: commit(),
        mergeability,
    };
    waited(&waiting_at("ready"), &pipeline(), Ok(&read), at(12, 0)).unwrap()
}

#[test_log::test]
fn a_wait_for_checks_ends_once_every_check_has_finished() {
    assert_eq!(
        before_the_deadline(on_the_head(&[("build", Passed), ("test", Passed)])),
        Waited::Ended(outcome("passed"))
    );
    assert_eq!(
        before_the_deadline(on_the_head(&[("build", Passed), ("test", Failed)])),
        Waited::Ended(outcome("failed"))
    );
    assert_eq!(
        before_the_deadline(on_the_head(&[("build", Passed), ("test", Running)])),
        Waited::Waits
    );
}

/// A run of `test`, job `job` of `workflow`'s run on `pull_request`.
fn job_run(job: u64, workflow: u64, state: CheckState) -> CheckRun {
    CheckRun {
        id: job,
        check: Check {
            name: NonBlank::new("test").unwrap(),
            reporter: Reporter::Job {
                job: JobId(NonZeroU64::new(job).unwrap()),
                workflow: WorkflowId(NonZeroU64::new(workflow).unwrap()),
                event: NonBlank::new("pull_request").unwrap(),
            },
            state,
            description: None,
            url: None,
        },
    }
}

#[test_log::test]
fn a_failed_job_of_one_workflow_fails_the_wait_though_another_workflows_same_named_job_passed() {
    let read = ChecksRead {
        checks: CommitChecks::from_runs(commit(), [job_run(11, 1, Failed), job_run(22, 2, Passed)]),
        ..on_the_head(&[])
    };

    assert_eq!(read.checks.iter().count(), 2);
    assert_eq!(before_the_deadline(read), Waited::Ended(outcome("failed")));
}

#[test_log::test]
fn a_failed_check_with_another_still_running_does_not_end_the_wait() {
    let read = || on_the_head(&[("build", Failed), ("test", Running)]);

    assert_eq!(before_the_deadline(read()), Waited::Waits);
    assert_eq!(
        lacks_at_the_deadline(read()),
        ChecksLack::Running(names(&["test"]))
    );
}

#[test_log::test]
fn a_required_check_that_has_not_reported_keeps_the_wait() {
    let lacking = || ChecksRead {
        required: required(&["build", "ci", "lint"]),
        ..on_the_head(&[("build", Passed)])
    };
    assert_eq!(before_the_deadline(lacking()), Waited::Waits);
    assert_eq!(
        lacks_at_the_deadline(lacking()),
        ChecksLack::RequiredMissing(names(&["ci", "lint"]))
    );

    let reported = ChecksRead {
        required: required(&["ci"]),
        ..on_the_head(&[("build", Passed), ("ci", Passed)])
    };
    assert_eq!(
        before_the_deadline(reported),
        Waited::Ended(outcome("passed"))
    );
}

#[test_log::test]
fn required_checks_that_cannot_be_read_keep_the_wait() {
    let unreadable = || ChecksRead {
        required: Required::Unreadable("Resource not accessible by integration".into()),
        ..on_the_head(&[("build", Passed)])
    };

    assert_eq!(before_the_deadline(unreadable()), Waited::Waits);
    assert_eq!(
        lacks_at_the_deadline(unreadable()),
        ChecksLack::RequiredUnreadable("Resource not accessible by integration".into())
    );
}

#[test_log::test]
fn a_workflow_run_unfinished_or_awaiting_approval_keeps_the_wait() {
    let unfinished = || ChecksRead {
        unfinished: vec!["CI".into(), "Lint".into()],
        ..on_the_head(&[("build", Passed)])
    };

    assert_eq!(before_the_deadline(unfinished()), Waited::Waits);
    assert_eq!(
        lacks_at_the_deadline(unfinished()),
        ChecksLack::Unfinished(names(&["CI", "Lint"]))
    );
}

#[test_log::test]
fn what_a_wait_for_checks_lacks_is_the_first_that_fits_in_the_order_of_the_reasons() {
    let everything = || ChecksRead {
        checks: statuses_on(commit().as_str(), &[("build", Running)]),
        required: required(&["ci"]),
        unfinished: vec!["CI".into()],
    };
    assert_eq!(
        lacks_at_the_deadline(ChecksRead {
            checks: statuses_on(pushed_later().as_str(), &[("build", Running)]),
            required: Required::Unreadable("refused".into()),
            ..everything()
        }),
        ChecksLack::HeadMoved(commit()),
        "the head first"
    );
    assert_eq!(
        lacks_at_the_deadline(ChecksRead {
            required: Required::Unreadable("refused".into()),
            checks: statuses_on(commit().as_str(), &[]),
            ..everything()
        }),
        ChecksLack::RequiredUnreadable("refused".into()),
        "the required checks unreadable before no check"
    );
    assert_eq!(
        lacks_at_the_deadline(ChecksRead {
            checks: statuses_on(commit().as_str(), &[]),
            ..everything()
        }),
        ChecksLack::NoneAppeared,
        "no check before the required and the workflows"
    );
    assert_eq!(
        lacks_at_the_deadline(everything()),
        ChecksLack::Running(names(&["build"])),
        "running before the required and the workflows"
    );
    assert_eq!(
        lacks_at_the_deadline(ChecksRead {
            checks: statuses_on(commit().as_str(), &[("build", Passed)]),
            ..everything()
        }),
        ChecksLack::RequiredMissing(names(&["ci"])),
        "the required before the workflows"
    );
}

#[test_log::test]
fn a_wait_for_merge_allowed_ends_when_the_merge_is_allowed_or_only_behind() {
    assert_eq!(
        merge(Mergeability::Clean),
        Waited::Ended(outcome("allowed"))
    );
    assert_eq!(
        merge(Mergeability::Behind),
        Waited::Ended(outcome("behind"))
    );
    assert_eq!(merge(Mergeability::Conflicting), Waited::Waits);
    assert_eq!(
        merge(Mergeability::Blocked {
            requires: vec![Requirement::Approval]
        }),
        Waited::Waits
    );
    assert_eq!(merge(Mergeability::Unknown), Waited::Waits);
}

#[test_log::test]
fn a_wait_whose_read_failed_waits_before_its_deadline_and_fails_past_it() {
    let failed = RequestFailed::github("502 Bad Gateway");
    let stands = |now| waited(&waiting_at("ci"), &pipeline(), Err(&failed), now).unwrap();

    assert_eq!(stands(at(17, 59)), Waited::Waits);
    assert_eq!(
        stands(at(18, 0)),
        Waited::Failed(FailReason::GitHub {
            error: "502 Bad Gateway".into()
        })
    );
}

use std::collections::BTreeSet;

use super::*;
use crate::checks::CheckState::{Failed, Passed, Running};
use crate::testing::{status_check, statuses_on};

const COMMIT: &str = "c0ffee";

/// The checks on [`COMMIT`]: `checks`, by name, with nothing required and
/// every workflow run finished.
fn read(checks: &[(&str, CheckState)]) -> ChecksRead {
    ChecksRead {
        checks: statuses_on(COMMIT, checks),
        required: Required::Read(BTreeSet::new()),
        unfinished: vec![],
    }
}

fn names(names: &[&str]) -> NonEmpty<String> {
    NonEmpty::from_vec(names.iter().map(ToString::to_string).collect()).unwrap()
}

fn required(names: &[&str]) -> Required {
    Required::Read(names.iter().map(ToString::to_string).collect())
}

fn unsettled(lack: ChecksLack) -> Settlement {
    Settlement::Unsettled(lack)
}

#[test_log::test]
fn a_commit_with_no_check_has_not_settled() {
    assert_eq!(settle(&read(&[])), unsettled(ChecksLack::NoneAppeared));
}

#[test_log::test]
fn checks_have_not_settled_while_one_is_running() {
    assert_eq!(
        settle(&read(&[
            ("test", Running),
            ("build", Passed),
            ("lint", Failed),
            ("audit", Running),
        ])),
        unsettled(ChecksLack::Running(names(&["audit", "test"])))
    );
}

#[test_log::test]
fn checks_have_not_settled_while_a_required_check_has_not_reported() {
    assert_eq!(
        settle(&ChecksRead {
            required: required(&["lint", "build", "ci"]),
            ..read(&[("build", Passed)])
        }),
        unsettled(ChecksLack::RequiredMissing(names(&["ci", "lint"])))
    );
}

#[test_log::test]
fn checks_do_not_settle_where_the_required_checks_cannot_be_read() {
    assert_eq!(
        settle(&ChecksRead {
            required: Required::Unreadable("Resource not accessible by integration".into()),
            ..read(&[("build", Passed)])
        }),
        unsettled(ChecksLack::RequiredUnreadable(
            "Resource not accessible by integration".into()
        ))
    );
}

#[test_log::test]
fn checks_have_not_settled_while_a_workflow_run_is_unfinished_or_waits_for_approval() {
    assert_eq!(
        settle(&ChecksRead {
            unfinished: vec!["CI".into(), "Lint".into()],
            ..read(&[("build", Passed)])
        }),
        unsettled(ChecksLack::Unfinished(names(&["CI", "Lint"])))
    );
}

#[test_log::test]
fn what_unsettled_checks_lack_is_the_first_that_fits_in_the_order_of_the_reasons() {
    let everything = || ChecksRead {
        checks: statuses_on(COMMIT, &[("build", Running)]),
        required: required(&["ci"]),
        unfinished: vec!["CI".into()],
    };
    assert_eq!(
        settle(&ChecksRead {
            required: Required::Unreadable("refused".into()),
            checks: statuses_on(COMMIT, &[]),
            ..everything()
        }),
        unsettled(ChecksLack::RequiredUnreadable("refused".into())),
        "the required checks unreadable before no check"
    );
    assert_eq!(
        settle(&ChecksRead {
            checks: statuses_on(COMMIT, &[]),
            ..everything()
        }),
        unsettled(ChecksLack::NoneAppeared),
        "no check before the running, the required and the workflows"
    );
    assert_eq!(
        settle(&everything()),
        unsettled(ChecksLack::Running(names(&["build"]))),
        "running before the required and the workflows"
    );
    assert_eq!(
        settle(&ChecksRead {
            checks: statuses_on(COMMIT, &[("build", Passed)]),
            ..everything()
        }),
        unsettled(ChecksLack::RequiredMissing(names(&["ci"]))),
        "the required before the workflows"
    );
}

#[test_log::test]
fn settled_checks_succeed_where_none_failed() {
    assert_eq!(
        settle(&ChecksRead {
            required: required(&["build"]),
            ..read(&[("build", Passed), ("test", Passed)])
        }),
        Settlement::Settled(Settled::Success {
            commit: CommitId::from(COMMIT),
        })
    );
}

#[test_log::test]
fn settled_checks_fail_with_each_failed_check_in_name_order() {
    assert_eq!(
        settle(&read(&[
            ("test", Failed),
            ("build", Passed),
            ("audit", Failed),
        ])),
        Settlement::Settled(Settled::Failure {
            commit: CommitId::from(COMMIT),
            failed: NonEmpty::new(
                status_check("audit", Failed),
                vec![status_check("test", Failed)]
            ),
        })
    );
}

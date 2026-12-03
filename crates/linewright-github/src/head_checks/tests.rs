use std::sync::Mutex;

use linewright_core::domain::{Check, CheckState};
use serde_json::json;

use super::*;

fn answer(text: &str) -> GqlResponse<Value> {
    serde_json::from_str(text).unwrap()
}

fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(ToString::to_string).collect()
}

/// What [`read`] makes of `first`, with GitHub answering each read of the
/// commit's further pages with the next of `pages`, and each read asked
/// for, by the head and what it read.
async fn read_with(
    first: &str,
    pages: &[&'static str],
) -> (Result<ChecksRead>, Vec<(git::CommitId, More)>) {
    let asked = Mutex::new(vec![]);
    let mut pages = pages.iter();
    let read = read(answer(first), |head, more| {
        asked.lock().unwrap().push((head, more));
        let page = pages.next().map(|text| answer(text));
        async move { page.context("GitHub was asked for a page more than it has") }
    })
    .await;
    (read, asked.into_inner().unwrap())
}

/// `fixtures/head-checks-deno-37277.json` and its page 2 are what GitHub
/// answered [`HEAD_CHECKS`] and [`COMMIT_CHECKS`] with for
/// <https://github.com/denoland/deno/pull/37277>: 135 checks, of which the
/// one its branch protection requires, `ci status`, is on the second page.
#[test_log::test(tokio::test)]
async fn the_checks_past_the_first_hundred_are_read_from_the_next_page() {
    let (read, asked) = read_with(
        include_str!("../fixtures/head-checks-deno-37277.json"),
        &[include_str!(
            "../fixtures/head-checks-deno-37277-page-2.json"
        )],
    )
    .await;
    let read = read.unwrap();

    let head = git::CommitId::from("e718dcb3bd07eb9b88a48bd79f7d3541694b7c1f");
    assert_eq!(
        asked,
        vec![(
            head.clone(),
            More {
                contexts: Some(Cursor::After("MTAw".into())),
                suites: None,
            }
        )],
        "the contexts after the first hundred, and no suites again"
    );
    assert_eq!(read.head, head);
    assert_eq!(read.checks.len(), 135);
    assert!(read.checks.contains(&Check {
        name: "ci status".into(),
        state: CheckState::Passed,
    }));
    assert_eq!(read.required, Required::Read(names(&["ci status"])));
    assert_eq!(
        read.unfinished,
        Vec::<String>::new(),
        "the apps' queued suites with no workflow run are not counted"
    );
}

/// `fixtures/head-checks-1959.json` is what GitHub answered [`HEAD_CHECKS`]
/// with for <https://github.com/tibbe/linewright/pull/1959> while its CI
/// ran: the check `ci`, which a ruleset requires and nothing else does, had
/// not reported, so it is not among the checks; `claude`'s suite, queued
/// with no workflow run, is not counted.
#[test_log::test(tokio::test)]
async fn a_check_that_a_ruleset_alone_requires_is_required_before_it_reports() {
    let (read, asked) = read_with(include_str!("../fixtures/head-checks-1959.json"), &[]).await;
    let read = read.unwrap();

    assert!(asked.is_empty(), "one page: {asked:?}");
    assert_eq!(
        read.head,
        git::CommitId::from("855568f6ddc95dc7abbd26cdf0d357ed142d9b82")
    );
    assert_eq!(read.required, Required::Read(names(&["ci"])));
    assert!(!read.checks.iter().any(|check| check.name == "ci"));
    assert!(read.checks.contains(&Check {
        name: "fmt".into(),
        state: CheckState::Pending,
    }));
    assert_eq!(read.unfinished, vec!["CI".to_string()]);
}

/// `fixtures/head-checks-from-fork.json` and its `-commit` are what GitHub
/// answered [`HEAD_CHECKS`] and [`COMMIT_CHECKS`] with for
/// <https://github.com/cli/cli/pull/15192>, from a fork, whose first-time
/// contributor's workflow runs await approval: no check at all, so a null
/// rollup, and branch protection alone requiring three builds. The fork's
/// branch holds the fork's suites, so the head is read in the repository.
#[test_log::test(tokio::test)]
async fn a_forks_head_is_read_by_its_commit_and_runs_awaiting_approval_are_unfinished() {
    let (read, asked) = read_with(
        include_str!("../fixtures/head-checks-from-fork.json"),
        &[include_str!(
            "../fixtures/head-checks-from-fork-commit.json"
        )],
    )
    .await;
    let read = read.unwrap();

    let head = git::CommitId::from("600ba600feae4dc2664bdd40dd688a896647e585");
    assert_eq!(asked, vec![(head.clone(), More::all())]);
    assert_eq!(read.head, head);
    assert_eq!(read.checks, vec![], "a null rollup is no check");
    assert_eq!(
        read.required,
        Required::Read(names(&[
            "build (macos-latest)",
            "build (ubuntu-latest)",
            "build (windows-latest)",
        ]))
    );
    assert_eq!(
        read.unfinished,
        vec![
            "Code Scanning".to_string(),
            "Lint".into(),
            "Unit and Integration Tests".into()
        ]
    );
}

/// `fixtures/head-checks-1959.json`, with GitHub's error on the base
/// branch's `field` instead of its value, as GraphQL documents a field's
/// error (<https://spec.graphql.org/October2021/#sec-Errors>): GitHub could
/// not be made to give one.
fn with_an_error_on(field: &str, message: &str) -> String {
    let mut first: Value =
        serde_json::from_str(include_str!("../fixtures/head-checks-1959.json")).unwrap();
    first["data"]["repository"]["pullRequest"]["baseRef"][field] = Value::Null;
    first["errors"] = json!([{
        "type": "FORBIDDEN",
        "path": ["repository", "pullRequest", "baseRef", field],
        "message": message,
    }]);
    first.to_string()
}

#[test_log::test(tokio::test)]
async fn an_error_reading_the_base_branchs_rules_makes_the_required_checks_unreadable() {
    let first = with_an_error_on("refUpdateRule", "Resource not accessible by integration");

    let (read, _) = read_with(&first, &[]).await;

    assert_eq!(
        read.unwrap().required,
        Required::Unreadable("Resource not accessible by integration".into())
    );
}

#[test_log::test(tokio::test)]
async fn rulesets_refused_for_the_repositorys_plan_mean_that_none_applies() {
    let first = with_an_error_on(
        "rules",
        "Upgrade to GitHub Pro or make this repository public to enable this feature.",
    );

    let (read, _) = read_with(&first, &[]).await;

    assert_eq!(read.unwrap().required, Required::Read(BTreeSet::new()));
}

/// `fixtures/head-checks-not-found.json` is what GitHub answered
/// [`HEAD_CHECKS`] with for a pull request that tibbe/linewright does not
/// have.
#[test_log::test(tokio::test)]
async fn an_error_on_anything_but_the_base_branch_or_the_branch_fails_the_read() {
    let (read, _) = read_with(include_str!("../fixtures/head-checks-not-found.json"), &[]).await;

    assert!(read.unwrap_err().to_string().contains("Could not resolve"));
}

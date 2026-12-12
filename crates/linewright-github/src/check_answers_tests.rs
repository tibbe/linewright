//! [`Store::commit_check_answers`] against a fake GitHub serving recorded
//! answers.

use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::sync::{Arc, Mutex};

use axum::http::{HeaderMap, StatusCode as Status, Uri};
use linewright_core::checks::{JobId, NonBlank, Reporter, WorkflowId};
use linewright_core::git::CommitId;
use linewright_core::store::Store;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::*;

const REPO: &str = "astral-sh/ruff";

/// The commit whose check runs `fixtures/check-runs-ruff-page-1.json` and
/// its page 2 are, as GitHub listed them 100 a page: 123 runs.
const COMMIT: &str = "aca9b69fba13bb814acaff278d57adbf851e5fb1";

fn recorded(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

/// The answers the fake GitHub gives for [`COMMIT`]: its check runs, both
/// pages of them, the combined status that
/// `fixtures/status-kubernetes.json` records, of 13 statuses, and its 4
/// workflow runs, as GitHub listed them: CI and Release, each on
/// `pull_request`, then triggered again on the same head.
fn answers() -> (Value, Value, Value) {
    let mut runs = recorded(include_str!("fixtures/check-runs-ruff-page-1.json"));
    let page_2 = recorded(include_str!("fixtures/check-runs-ruff-page-2.json"));
    runs["check_runs"]
        .as_array_mut()
        .unwrap()
        .extend(page_2["check_runs"].as_array().unwrap().iter().cloned());
    (
        runs,
        recorded(include_str!("fixtures/status-kubernetes.json")),
        recorded(include_str!("fixtures/workflow-runs-ruff.json")),
    )
}

/// Each request the fake GitHub answered: its path and query, and the
/// status it answered with.
type Answered = Arc<Mutex<Vec<(String, u16)>>>;

/// `answer`, with only the items of its list `list` on the page that
/// `query`'s `page` and `per_page` ask for, and the link to the next page,
/// if any, under `url`.
fn paged(answer: &Value, list: &str, query: &str, url: &str) -> (Value, Option<String>) {
    let params: BTreeMap<String, String> = form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let per_page: usize = params.get("per_page").map_or(30, |n| n.parse().unwrap());
    let page: usize = params.get("page").map_or(1, |n| n.parse().unwrap());
    let items = answer[list].as_array().unwrap();
    let start = ((page - 1) * per_page).min(items.len());
    let end = (page * per_page).min(items.len());
    let mut body = answer.clone();
    body[list] = Value::Array(items[start..end].to_vec());
    let next = (end < items.len()).then(|| {
        let mut params = params.clone();
        params.insert("page".into(), (page + 1).to_string());
        let next: String = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(&params)
            .finish();
        format!("{url}?{next}")
    });
    (body, next)
}

/// A GitHub store on [`REPO`], served by a fake GitHub that answers for
/// [`COMMIT`] with [`answers`], a page at a time, with pages of `per_page`
/// workflow runs where 100 are asked for, giving each page an `ETag` and
/// answering 304 to a request sending it in `If-None-Match`, as GitHub
/// does
/// (<https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api#use-conditional-requests-if-appropriate>);
/// with what it answered.
async fn serving(per_page: usize) -> (GitHub, Answered) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let answered = Answered::default();
    let (runs, status, workflow_runs) = answers();
    let commit = format!("/repos/{REPO}/commits/{COMMIT}");
    let actions_runs = format!("/repos/{REPO}/actions/runs");
    let app = axum::Router::new().fallback({
        let (base, answered) = (base.clone(), answered.clone());
        move |uri: Uri, headers: HeaderMap| {
            let (base, answered) = (base.clone(), answered.clone());
            let (runs, status, workflow_runs) =
                (runs.clone(), status.clone(), workflow_runs.clone());
            let (commit, actions_runs) = (commit.clone(), actions_runs.clone());
            async move {
                let (path, query) = (uri.path(), uri.query().unwrap_or_default());
                let at = format!("{base}{path}");
                let (body, next) = if path == format!("{commit}/check-runs") {
                    paged(&runs, "check_runs", query, &at)
                } else if path == format!("{commit}/status") {
                    paged(&status, "statuses", query, &at)
                } else if path == actions_runs && query.contains(&format!("head_sha={COMMIT}")) {
                    let query = query.replace("per_page=100", &format!("per_page={per_page}"));
                    paged(&workflow_runs, "workflow_runs", &query, &at)
                } else {
                    answered.lock().unwrap().push((uri.to_string(), 404));
                    return axum::http::Response::builder()
                        .status(Status::NOT_FOUND)
                        .body(axum::body::Body::from("{}"))
                        .unwrap();
                };
                let body = body.to_string();
                let etag = format!("W/\"{}\"", hex::encode(Sha256::digest(&body)));
                let unchanged = headers
                    .get("If-None-Match")
                    .is_some_and(|sent| sent == &*etag);
                let answered_with = if unchanged {
                    Status::NOT_MODIFIED
                } else {
                    Status::OK
                };
                answered
                    .lock()
                    .unwrap()
                    .push((uri.to_string(), answered_with.as_u16()));
                let mut answer = axum::http::Response::builder()
                    .status(answered_with)
                    .header("ETag", etag);
                if let Some(next) = next.filter(|_| !unchanged) {
                    answer = answer.header("Link", format!("<{next}>; rel=\"next\""));
                }
                let body = if unchanged { String::new() } else { body };
                answer.body(axum::body::Body::from(body)).unwrap()
            }
        }
    });
    tokio::spawn(async move { axum::serve(listener, app).await });
    let (owner, name) = REPO.split_once('/').unwrap();
    let github = GitHub {
        api: base,
        owner: owner.into(),
        name: name.into(),
        ..tests::github("token")
    };
    (github, answered)
}

fn taken(answered: &Answered) -> Vec<(String, u16)> {
    std::mem::take(&mut *answered.lock().unwrap())
}

fn asked(rest: &str) -> String {
    format!("/repos/{REPO}/commits/{COMMIT}/{rest}")
}

fn asked_runs(page: Option<usize>, per_page: usize) -> String {
    let page = page.map(|page| format!("page={page}&")).unwrap_or_default();
    format!("/repos/{REPO}/actions/runs?head_sha={COMMIT}&{page}per_page={per_page}")
}

#[test_log::test(tokio::test)]
async fn every_page_of_the_check_runs_and_the_statuses_is_read() {
    let (github, answered) = serving(100).await;

    let read = github
        .commit_check_answers(&CommitId::from(COMMIT))
        .await
        .unwrap();

    let (runs, status, workflow_runs) = answers();
    assert_eq!(read.check_runs.len(), 123);
    assert_eq!(&read.check_runs, runs["check_runs"].as_array().unwrap());
    assert_eq!(&read.statuses, status["statuses"].as_array().unwrap());
    assert_eq!(
        &read.workflow_runs,
        workflow_runs["workflow_runs"].as_array().unwrap()
    );
    let mut answered = taken(&answered);
    answered.sort();
    assert_eq!(
        answered,
        [
            (asked_runs(None, 100), 200),
            (asked("check-runs?page=2&per_page=100"), 200),
            (asked("check-runs?per_page=100"), 200),
            (asked("status?per_page=100"), 200),
        ]
    );
}

#[test_log::test(tokio::test)]
async fn a_page_github_answers_unchanged_is_the_page_kept() {
    let (github, answered) = serving(100).await;
    let commit = CommitId::from(COMMIT);
    let first = github.commit_check_answers(&commit).await.unwrap();
    taken(&answered);

    let again = github.commit_check_answers(&commit).await.unwrap();

    assert_eq!(again, first);
    let mut answered = taken(&answered);
    answered.sort();
    assert_eq!(
        answered,
        [
            (asked_runs(None, 100), 304),
            (asked("check-runs?page=2&per_page=100"), 304),
            (asked("check-runs?per_page=100"), 304),
            (asked("status?per_page=100"), 304),
        ],
        "each page asked for again, by the link kept with the page before it"
    );
}

/// Of the 123 runs, 60 are earlier runs of checks run again in a later
/// suite, such as `Determine changes`.
#[test_log::test(tokio::test)]
async fn the_checks_on_a_commit_are_the_latest_runs_on_every_page_and_its_statuses() {
    let (github, _) = serving(100).await;

    let checks = github.commit_checks(&CommitId::from(COMMIT)).await.unwrap();

    assert_eq!(checks.commit().as_str(), COMMIT);
    assert_eq!(checks.iter().count(), 63 + 13);
    let determined: Vec<Option<u64>> = checks
        .iter()
        .filter(|check| check.name == "Determine changes")
        .map(|check| check.job().map(|job| job.0.get()))
        .collect();
    assert_eq!(determined, [Some(150_313_284_901)]);
}

#[test_log::test(tokio::test)]
async fn every_page_of_the_workflow_runs_is_read_and_one_github_answers_unchanged_is_the_page_kept()
{
    let (github, answered) = serving(3).await;
    let commit = CommitId::from(COMMIT);

    let first = github.commit_check_answers(&commit).await.unwrap();
    let again = github.commit_check_answers(&commit).await.unwrap();

    let (_, _, workflow_runs) = answers();
    assert_eq!(
        &first.workflow_runs,
        workflow_runs["workflow_runs"].as_array().unwrap()
    );
    assert_eq!(again, first);
    let runs_asked: Vec<(String, u16)> = taken(&answered)
        .into_iter()
        .filter(|(asked, _)| asked.contains("/actions/runs"))
        .collect();
    assert_eq!(
        runs_asked,
        [
            (asked_runs(None, 100), 200),
            (asked_runs(Some(2), 3), 200),
            (asked_runs(None, 100), 304),
            (asked_runs(Some(2), 3), 304),
        ]
    );
}

/// The CI workflow ran twice on the head, in check suites 132137577225 and
/// then 132138323601.
#[test_log::test(tokio::test)]
async fn a_check_of_a_workflow_run_has_its_job_and_its_workflow_and_event() {
    let (github, _) = serving(100).await;

    let checks = github.commit_checks(&CommitId::from(COMMIT)).await.unwrap();

    let determined: Vec<&Reporter> = checks
        .iter()
        .filter(|check| check.name == "Determine changes")
        .map(|check| &check.reporter)
        .collect();
    assert_eq!(
        determined,
        [&Reporter::Job {
            job: JobId(NonZeroU64::new(150_313_284_901).unwrap()),
            workflow: WorkflowId(NonZeroU64::new(32_130_301).unwrap()),
            event: NonBlank::new("pull_request").unwrap(),
        }]
    );
}

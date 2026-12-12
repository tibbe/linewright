//! The checks on a commit, from GitHub's answers about its check runs
//! (<https://docs.github.com/en/rest/checks/runs#list-check-runs-for-a-git-reference>)
//! and its combined status
//! (<https://docs.github.com/en/rest/commits/statuses#get-the-combined-status-for-a-specific-reference>).

use std::collections::BTreeMap;
use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::git::CommitId;

/// GitHub's answers about the checks on a commit, unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckAnswers {
    /// The `check_runs` of every page of the commit's check runs, in order.
    pub check_runs: Vec<Value>,
    /// The `statuses` of every page of the commit's combined status, in
    /// order.
    pub statuses: Vec<Value>,
}

/// One of GitHub's answers about the checks on a commit, as a task keeps
/// it: under its REST path, with the items of its list on every page
/// joined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckResource {
    /// <https://docs.github.com/en/rest/checks/runs#list-check-runs-for-a-git-reference>
    CheckRuns,
    /// <https://docs.github.com/en/rest/commits/statuses#get-the-combined-status-for-a-specific-reference>
    Status,
}

impl CheckResource {
    /// Its REST path under the repository for `commit`, such as
    /// `commits/{commit}/check-runs`.
    pub fn path(self, commit: &CommitId) -> String {
        match self {
            CheckResource::CheckRuns => format!("commits/{commit}/check-runs"),
            CheckResource::Status => format!("commits/{commit}/status"),
        }
    }

    /// The field of the answer that lists its items, a page at a time.
    pub fn list(self) -> &'static str {
        match self {
            CheckResource::CheckRuns => "check_runs",
            CheckResource::Status => "statuses",
        }
    }
}

impl CheckAnswers {
    /// The answers in GitHub's answers `check_runs` and `status`, about one
    /// commit, each with the items of its list on every page joined.
    ///
    /// # Errors
    ///
    /// Where either lacks its list.
    pub fn of(check_runs: &Value, status: &Value) -> Result<CheckAnswers, String> {
        let listed = |answer: &Value, resource: CheckResource| match answer.get(resource.list()) {
            Some(Value::Array(listed)) => Ok(listed.clone()),
            _ => Err(format!(
                "GitHub's answer about {} gives no list of them",
                resource.list()
            )),
        };
        Ok(CheckAnswers {
            check_runs: listed(check_runs, CheckResource::CheckRuns)?,
            statuses: listed(status, CheckResource::Status)?,
        })
    }
}

/// Whether a check is still running, has passed or has failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckState {
    /// Reads `pending` too.
    #[serde(alias = "pending")]
    Running,
    Passed,
    Failed,
}

/// The ID of a GitHub Actions job.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JobId(pub NonZeroU64);

/// The ID of a GitHub App.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AppId(pub u64);

/// GitHub Actions' app (<https://github.com/apps/github-actions>), whose
/// check run has the ID of the job that reported it, as `check_run_url`
/// shows (<https://docs.github.com/en/rest/actions/workflow-jobs#get-a-job-for-a-workflow-run>).
pub const ACTIONS_APP: (AppId, &str) = (AppId(15368), "github-actions");

/// Text that is not blank.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct NonBlank(String);

impl NonBlank {
    /// `text`, unless it is blank.
    pub fn new(text: impl Into<String>) -> Option<NonBlank> {
        let text = text.into();
        (!text.trim().is_empty()).then_some(NonBlank(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::ops::Deref for NonBlank {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for NonBlank {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl PartialEq<str> for NonBlank {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for NonBlank {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<String> for NonBlank {
    fn eq(&self, other: &String) -> bool {
        &self.0 == other
    }
}

impl<'de> Deserialize<'de> for NonBlank {
    /// Fails on blank text.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        NonBlank::new(text).ok_or_else(|| serde::de::Error::custom("blank text"))
    }
}

/// What reported a check.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reporter {
    /// A GitHub Actions job, through a check run.
    Actions { job: JobId },
    /// Another GitHub App, through a check run: `None` where GitHub names
    /// no app.
    App { app: Option<AppId> },
    /// A commit status: every commit status has this one reporter. A check
    /// that names no reporter reads as one.
    #[default]
    Status,
}

/// What tells two checks of one name apart, in the order they are listed:
/// check runs by app ID, then the commit status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ReporterKey {
    CheckRun(Option<AppId>),
    Status,
}

impl Reporter {
    fn key(self) -> ReporterKey {
        match self {
            Reporter::Actions { .. } => ReporterKey::CheckRun(Some(ACTIONS_APP.0)),
            Reporter::App { app } => ReporterKey::CheckRun(app),
            Reporter::Status => ReporterKey::Status,
        }
    }

    /// The GitHub Actions job that reported it, if one did.
    pub fn job(self) -> Option<JobId> {
        match self {
            Reporter::Actions { job } => Some(job),
            Reporter::App { .. } | Reporter::Status => None,
        }
    }
}

/// A check on a commit, as its latest run reported it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub name: NonBlank,
    #[serde(default)]
    pub reporter: Reporter,
    pub state: CheckState,
    /// Its own short description of its result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<NonBlank>,
    /// The link to its details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<Url>,
}

/// A run of a check: the check as the run reports it, with the run's ID,
/// which is higher for a later run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckRun {
    pub id: u64,
    pub check: Check,
}

/// The checks on one commit: each check once, by its reporter and name, as
/// its latest run reported it, sorted by name and then by reporter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitChecks {
    commit: CommitId,
    checks: Vec<Check>,
}

/// A check run as GitHub gives it
/// (<https://docs.github.com/en/rest/checks/runs#get-a-check-run>).
#[derive(Deserialize)]
struct RestCheckRun {
    id: u64,
    name: String,
    status: String,
    conclusion: Option<String>,
    details_url: Option<String>,
    html_url: Option<String>,
    output: Option<RestOutput>,
    app: Option<RestApp>,
}

#[derive(Deserialize)]
struct RestOutput {
    title: Option<String>,
}

#[derive(Deserialize)]
struct RestApp {
    id: u64,
    slug: Option<String>,
}

/// A commit status as GitHub gives it in a combined status.
#[derive(Deserialize)]
struct RestStatus {
    id: u64,
    context: String,
    state: String,
    description: Option<String>,
    target_url: Option<String>,
}

impl RestCheckRun {
    /// A conclusion decides the state, whatever the status says: GitHub
    /// sometimes still reports a run that has concluded as `in_progress`, as
    /// for `css` on <https://github.com/tibbe/linewright/pull/543>.
    fn state(&self) -> CheckState {
        match (self.status.as_str(), self.conclusion.as_deref()) {
            (_, Some("success" | "neutral" | "skipped")) => CheckState::Passed,
            (_, Some(_)) | ("completed", None) => CheckState::Failed,
            (_, None) => CheckState::Running,
        }
    }

    fn reporter(&self) -> Reporter {
        let app = self.app.as_ref();
        let by_actions = app.and_then(|app| app.slug.as_deref()) == Some(ACTIONS_APP.1);
        match NonZeroU64::new(self.id) {
            Some(job) if by_actions => Reporter::Actions { job: JobId(job) },
            Some(_) | None => Reporter::App {
                app: app.map(|app| AppId(app.id)),
            },
        }
    }

    fn run(self) -> Option<CheckRun> {
        let check = Check {
            reporter: self.reporter(),
            state: self.state(),
            description: self
                .output
                .and_then(|output| output.title)
                .and_then(NonBlank::new),
            url: link(self.details_url).or_else(|| link(self.html_url)),
            name: NonBlank::new(self.name)?,
        };
        Some(CheckRun { id: self.id, check })
    }
}

impl RestStatus {
    fn run(self) -> Option<CheckRun> {
        let state = match self.state.as_str() {
            "success" => CheckState::Passed,
            "failure" | "error" => CheckState::Failed,
            _ => CheckState::Running,
        };
        Some(CheckRun {
            id: self.id,
            check: Check {
                name: NonBlank::new(self.context)?,
                reporter: Reporter::Status,
                state,
                description: self.description.and_then(NonBlank::new),
                url: link(self.target_url),
            },
        })
    }
}

/// `text` as a link: none where it is no URL.
fn link(text: Option<String>) -> Option<Url> {
    Url::parse(text?.trim()).ok()
}

impl CommitChecks {
    /// The checks on `commit` that GitHub's `answers` about it give.
    ///
    /// # Errors
    ///
    /// Where a check run or a status in `answers` is not one GitHub gives, or
    /// has a blank name.
    pub fn read(commit: CommitId, answers: &CheckAnswers) -> Result<CommitChecks, String> {
        let blank =
            |what: &str, answer: &Value| format!("a {what} on {commit} has a blank name: {answer}");
        let check_runs = answers.check_runs.iter().map(|answer| {
            RestCheckRun::deserialize(answer)
                .map_err(|e| format!("reading a check run on {commit}: {e}"))?
                .run()
                .ok_or_else(|| blank("check run", answer))
        });
        let statuses = answers.statuses.iter().map(|answer| {
            RestStatus::deserialize(answer)
                .map_err(|e| format!("reading a commit status on {commit}: {e}"))?
                .run()
                .ok_or_else(|| blank("commit status", answer))
        });
        let runs = check_runs
            .chain(statuses)
            .collect::<Result<Vec<CheckRun>, String>>()?;
        Ok(CommitChecks::from_runs(commit, runs))
    }

    /// The checks on `commit` that `runs` give: of the runs of a check with
    /// one reporter and name, the one with the highest ID.
    pub(crate) fn from_runs(
        commit: CommitId,
        runs: impl IntoIterator<Item = CheckRun>,
    ) -> CommitChecks {
        let mut latest: BTreeMap<(NonBlank, ReporterKey), CheckRun> = BTreeMap::new();
        for run in runs {
            let key = (run.check.name.clone(), run.check.reporter.key());
            if latest.get(&key).is_none_or(|kept| kept.id < run.id) {
                latest.insert(key, run);
            }
        }
        CommitChecks {
            commit,
            checks: latest.into_values().map(|run| run.check).collect(),
        }
    }

    /// The commit the checks are on.
    pub fn commit(&self) -> &CommitId {
        &self.commit
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Check> {
        self.checks.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.checks.is_empty()
    }

    pub fn into_checks(self) -> Vec<Check> {
        self.checks
    }
}

impl<'a> IntoIterator for &'a CommitChecks {
    type Item = &'a Check;
    type IntoIter = std::slice::Iter<'a, Check>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests;

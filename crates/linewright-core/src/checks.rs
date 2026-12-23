//! The checks on a commit, from GitHub's answers about its check runs
//! (<https://docs.github.com/en/rest/checks/runs#list-check-runs-for-a-git-reference>)
//! its combined status
//! (<https://docs.github.com/en/rest/commits/statuses#get-the-combined-status-for-a-specific-reference>)
//! and its workflow runs
//! (<https://docs.github.com/en/rest/actions/workflow-runs#list-workflow-runs-for-a-repository>).

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::git::CommitId;

mod excerpt;
mod settle;

pub use excerpt::job_log_excerpt;
pub use settle::{ChecksLack, Settled, Settlement, settle};

/// GitHub's answers about the checks on a commit, unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckAnswers {
    /// The `check_runs` of every page of the commit's check runs, in order.
    pub check_runs: Vec<Value>,
    /// The `statuses` of every page of the commit's combined status, in
    /// order.
    pub statuses: Vec<Value>,
    /// The `workflow_runs` of every page of the workflow runs whose head is
    /// the commit, in order. Reads as none where the answers hold none.
    #[serde(default)]
    pub workflow_runs: Vec<Value>,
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
    /// <https://docs.github.com/en/rest/actions/workflow-runs#list-workflow-runs-for-a-repository>,
    /// filtered to the commit as head.
    WorkflowRuns,
}

impl CheckResource {
    /// Its REST path under the repository for `commit`, such as
    /// `commits/{commit}/check-runs`, with the query that filters it to
    /// `commit` where it has one, such as `actions/runs?head_sha={commit}`.
    pub fn path(self, commit: &CommitId) -> String {
        match self {
            CheckResource::CheckRuns => format!("commits/{commit}/check-runs"),
            CheckResource::Status => format!("commits/{commit}/status"),
            CheckResource::WorkflowRuns => format!("actions/runs?head_sha={commit}"),
        }
    }

    /// The field of the answer that lists its items, a page at a time.
    pub fn list(self) -> &'static str {
        match self {
            CheckResource::CheckRuns => "check_runs",
            CheckResource::Status => "statuses",
            CheckResource::WorkflowRuns => "workflow_runs",
        }
    }
}

impl CheckAnswers {
    /// The answers in GitHub's answers `check_runs`, `status` and
    /// `workflow_runs` about one commit, each with the items of its list on
    /// every page joined: no workflow runs where `workflow_runs` is `None`.
    ///
    /// # Errors
    ///
    /// Where one lacks its list.
    pub fn of(
        check_runs: &Value,
        status: &Value,
        workflow_runs: Option<&Value>,
    ) -> Result<CheckAnswers, String> {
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
            workflow_runs: match workflow_runs {
                Some(answer) => listed(answer, CheckResource::WorkflowRuns)?,
                None => vec![],
            },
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

/// The ID of a GitHub Actions workflow: the same for every run of its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorkflowId(pub NonZeroU64);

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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", from = "KeptReporter")]
pub enum Reporter {
    /// A GitHub Actions job, through a check run of a workflow run that
    /// `event` triggered.
    Job {
        job: JobId,
        workflow: WorkflowId,
        event: NonBlank,
    },
    /// A GitHub App, through a check run that is no listed workflow run's.
    App(AppId),
    /// A check run that GitHub names no app for.
    NoApp,
    /// A commit status: every commit status has this one reporter. A check
    /// that names no reporter reads as one.
    #[default]
    Status,
}

/// A [`Reporter`] as it is kept: in its own form, or with a job as
/// `actions` and an app as `app: {app}`, where `actions` reads as a check
/// run of GitHub Actions' app, with no job.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum KeptReporter {
    Job {
        job: JobId,
        workflow: WorkflowId,
        event: NonBlank,
    },
    App(KeptApp),
    NoApp,
    Status,
    Actions {
        #[serde(rename = "job")]
        _job: JobId,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum KeptApp {
    Now(AppId),
    Before { app: Option<AppId> },
}

impl From<KeptReporter> for Reporter {
    fn from(kept: KeptReporter) -> Reporter {
        match kept {
            KeptReporter::Job {
                job,
                workflow,
                event,
            } => Reporter::Job {
                job,
                workflow,
                event,
            },
            KeptReporter::App(KeptApp::Now(app) | KeptApp::Before { app: Some(app) }) => {
                Reporter::App(app)
            }
            KeptReporter::App(KeptApp::Before { app: None }) | KeptReporter::NoApp => {
                Reporter::NoApp
            }
            KeptReporter::Status => Reporter::Status,
            KeptReporter::Actions { .. } => Reporter::App(ACTIONS_APP.0),
        }
    }
}

/// What tells two checks of one name apart: a check's reporter, but for
/// its job. Sources are ordered as listed here.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// The workflow runs of one workflow that one event triggered.
    Workflow {
        workflow: WorkflowId,
        event: NonBlank,
    },
    /// The check runs of one GitHub App that are no listed workflow run's.
    App(AppId),
    /// The check runs that GitHub names no app for.
    NoApp,
    /// Every commit status.
    Statuses,
}

impl Reporter {
    /// The GitHub Actions job that reported it, if one did.
    pub fn job(&self) -> Option<JobId> {
        match self {
            Reporter::Job { job, .. } => Some(*job),
            Reporter::App(_) | Reporter::NoApp | Reporter::Status => None,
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

impl Check {
    /// What tells it apart from another check of its name.
    pub fn source(&self) -> Source {
        match &self.reporter {
            Reporter::Job {
                workflow, event, ..
            } => Source::Workflow {
                workflow: *workflow,
                event: event.clone(),
            },
            Reporter::App(app) => Source::App(*app),
            Reporter::NoApp => Source::NoApp,
            Reporter::Status => Source::Statuses,
        }
    }

    /// The GitHub Actions job that reported it, if one did.
    pub fn job(&self) -> Option<JobId> {
        self.reporter.job()
    }
}

/// A run of a check: the check as the run reports it, with the run's ID,
/// which is higher for a later run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckRun {
    pub id: u64,
    pub check: Check,
}

/// The checks on one commit: each check once, by its source and name, as
/// its latest run reported it, sorted by name and then by source.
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
    check_suite: Option<RestSuite>,
}

#[derive(Deserialize)]
struct RestSuite {
    id: u64,
}

/// A workflow run as GitHub gives it
/// (<https://docs.github.com/en/rest/actions/workflow-runs#get-a-workflow-run>).
#[derive(Deserialize)]
struct RestWorkflowRun {
    check_suite_id: Option<u64>,
    workflow_id: NonZeroU64,
    event: NonBlank,
}

/// The workflow, and the event that triggered it, of the workflow run of
/// each check suite.
type SuiteWorkflows = HashMap<u64, (WorkflowId, NonBlank)>;

#[derive(Deserialize)]
struct RestOutput {
    title: Option<String>,
}

#[derive(Deserialize)]
struct RestApp {
    id: u64,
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

    /// A check run of a workflow run's check suite is that workflow run's
    /// job, of the same ID
    /// (<https://docs.github.com/en/rest/actions/workflow-runs#get-a-workflow-run>
    /// gives a workflow run's `check_suite_id`).
    fn reporter(&self, workflows: &SuiteWorkflows) -> Reporter {
        let workflow = self
            .check_suite
            .as_ref()
            .and_then(|suite| workflows.get(&suite.id));
        match (workflow, NonZeroU64::new(self.id), &self.app) {
            (Some((workflow, event)), Some(job), _) => Reporter::Job {
                job: JobId(job),
                workflow: *workflow,
                event: event.clone(),
            },
            (_, _, Some(app)) => Reporter::App(AppId(app.id)),
            (_, _, None) => Reporter::NoApp,
        }
    }

    fn run(self, workflows: &SuiteWorkflows) -> Option<CheckRun> {
        let check = Check {
            reporter: self.reporter(workflows),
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
    /// Where a check run, a status or a workflow run in `answers` is not one
    /// GitHub gives, or a check run or a status has a blank name.
    pub fn read(commit: CommitId, answers: &CheckAnswers) -> Result<CommitChecks, String> {
        let blank =
            |what: &str, answer: &Value| format!("a {what} on {commit} has a blank name: {answer}");
        let mut workflows = SuiteWorkflows::new();
        for answer in &answers.workflow_runs {
            let run = RestWorkflowRun::deserialize(answer)
                .map_err(|e| format!("reading a workflow run on {commit}: {e}"))?;
            if let Some(suite) = run.check_suite_id {
                workflows.insert(suite, (WorkflowId(run.workflow_id), run.event));
            }
        }
        let check_runs = answers.check_runs.iter().map(|answer| {
            RestCheckRun::deserialize(answer)
                .map_err(|e| format!("reading a check run on {commit}: {e}"))?
                .run(&workflows)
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
    /// one source and name, the one with the highest ID.
    pub(crate) fn from_runs(
        commit: CommitId,
        runs: impl IntoIterator<Item = CheckRun>,
    ) -> CommitChecks {
        let mut latest: BTreeMap<(NonBlank, Source), CheckRun> = BTreeMap::new();
        for run in runs {
            let key = (run.check.name.clone(), run.check.source());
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

    /// Whether the check name `name` has passed on the commit: at least one
    /// check has the name, and every check with the name has passed. Each
    /// source's check is its latest run, so a run superseded by its source's
    /// later run doesn't count.
    pub fn passed(&self, name: &str) -> bool {
        let mut named = self
            .checks
            .iter()
            .filter(|check| check.name.as_str() == name)
            .peekable();
        named.peek().is_some() && named.all(|check| check.state == CheckState::Passed)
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

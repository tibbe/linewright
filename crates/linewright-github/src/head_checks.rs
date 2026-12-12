//! What GitHub shows of a pull request's head that a wait for `checks`
//! reads, besides the checks on it, to tell whether they have settled.

use std::collections::BTreeSet;
use std::future::Future;

use anyhow::{Context, Result, bail};
use linewright_core::domain::Required;
use linewright_core::git;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{GqlContext, GqlResponse, Page, gql_data, refused_for_the_plan};

/// The fields of a commit that a read of its checks takes, from the page
/// after `$contexts` and `$suites`, each list read only where
/// `$readContexts` and `$readSuites` say
/// (<https://docs.github.com/en/graphql/reference/objects#commit>).
macro_rules! commit_checks_fields {
    () => {
        "statusCheckRollup @include(if: $readContexts) {
          contexts(first: 100, after: $contexts) {
            pageInfo { hasNextPage endCursor }
            nodes {
              __typename
              ... on CheckRun { name isRequired(pullRequestNumber: $number) }
              ... on StatusContext { context isRequired(pullRequestNumber: $number) }
            }
          }
        }
        checkSuites(first: 100, after: $suites) @include(if: $readSuites) {
          pageInfo { hasNextPage endCursor }
          nodes { status conclusion workflowRun { workflow { name } } }
        }"
    };
}

/// The pull request's head and base, with the first page of the checks on
/// its branch's commit
/// (<https://docs.github.com/en/graphql/reference/objects#pullrequest>,
/// <https://docs.github.com/en/graphql/reference/objects#ref>).
pub(super) const HEAD_CHECKS: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!, $contexts: String, $suites: String, $readContexts: Boolean = true, $readSuites: Boolean = true) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      headRefOid isCrossRepository
      headRef { target { oid ... on Commit { ",
    commit_checks_fields!(),
    " } } }
      baseRef {
        refUpdateRule { requiredStatusCheckContexts }
        rules(first: 100) {
          nodes {
            type
            parameters { ... on RequiredStatusChecksParameters { requiredStatusChecks { context } } }
          }
        }
      }
    }
  }
}"
);

/// A page of the checks on the commit `$head`.
pub(super) const COMMIT_CHECKS: &str = concat!(
    "query($owner: String!, $name: String!, $head: GitObjectID!, $number: Int!, $contexts: String, $suites: String, $readContexts: Boolean!, $readSuites: Boolean!) {
  repository(owner: $owner, name: $name) {
    object(oid: $head) { ... on Commit { ",
    commit_checks_fields!(),
    " } }
  }
}"
);

/// Where to read one of a commit's lists from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Cursor {
    Start,
    /// After this cursor of GitHub's.
    After(String),
}

/// What is left to read of a commit's lists: `None` for a list read to its
/// end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct More {
    pub contexts: Option<Cursor>,
    pub suites: Option<Cursor>,
}

impl More {
    /// Both lists, from their start.
    fn all() -> More {
        More {
            contexts: Some(Cursor::Start),
            suites: Some(Cursor::Start),
        }
    }

    fn any(&self) -> bool {
        self.contexts.is_some() || self.suites.is_some()
    }

    /// The variables of [`COMMIT_CHECKS`] that read what is left.
    pub(super) fn variables(&self) -> Value {
        let after = |cursor: &Option<Cursor>| match cursor {
            Some(Cursor::After(after)) => Some(after.clone()),
            Some(Cursor::Start) | None => None,
        };
        json!({
            "readContexts": self.contexts.is_some(), "contexts": after(&self.contexts),
            "readSuites": self.suites.is_some(), "suites": after(&self.suites),
        })
    }
}

/// The pull request as [`HEAD_CHECKS`] reads it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlHeadChecks {
    head_ref_oid: git::CommitId,
    is_cross_repository: bool,
    head_ref: Option<GqlHeadRef>,
    base_ref: Option<GqlBaseRef>,
}

#[derive(Deserialize)]
struct GqlHeadRef {
    target: GqlHeadCommit,
}

#[derive(Deserialize)]
struct GqlHeadCommit {
    oid: git::CommitId,
    #[serde(flatten)]
    checks: GqlCommitChecks,
}

/// A page of the checks on a commit: each list absent where it was not
/// read, and the rollup null where the commit has no check
/// (<https://docs.github.com/en/graphql/reference/objects#commit>).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GqlCommitChecks {
    #[serde(default)]
    status_check_rollup: Option<GqlRollupPage>,
    #[serde(default)]
    check_suites: Option<Page<GqlSuite>>,
}

#[derive(Deserialize)]
struct GqlRollupPage {
    contexts: Page<GqlContext>,
}

/// <https://docs.github.com/en/graphql/reference/objects#checksuite>
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlSuite {
    status: String,
    conclusion: Option<String>,
    workflow_run: Option<GqlWorkflowRun>,
}

#[derive(Deserialize)]
struct GqlWorkflowRun {
    workflow: GqlWorkflow,
}

#[derive(Deserialize)]
struct GqlWorkflow {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlBaseRef {
    ref_update_rule: Option<GqlRefUpdateRule>,
    rules: Option<GqlRules>,
}

/// <https://docs.github.com/en/graphql/reference/objects#refupdaterule>
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlRefUpdateRule {
    required_status_check_contexts: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct GqlRules {
    nodes: Vec<GqlRule>,
}

/// <https://docs.github.com/en/graphql/reference/objects#repositoryrule>
#[derive(Deserialize)]
struct GqlRule {
    #[serde(rename = "type")]
    kind: String,
    parameters: Option<GqlRuleParameters>,
}

/// A rule's parameters: those of a rule of another kind than
/// `REQUIRED_STATUS_CHECKS` are none of its fields
/// (<https://docs.github.com/en/graphql/reference/objects#requiredstatuscheckparameters>).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlRuleParameters {
    required_status_checks: Option<Vec<GqlStatusCheck>>,
}

#[derive(Deserialize)]
struct GqlStatusCheck {
    context: String,
}

/// An error that GraphQL gives with its answer, at the field of `path`
/// (<https://spec.graphql.org/October2021/#sec-Errors>).
#[derive(Deserialize)]
struct GqlError {
    message: String,
    #[serde(default)]
    path: Vec<Value>,
}

impl GqlError {
    /// Whether it is at `field` of the pull request, or within it.
    fn at(&self, field: &str) -> bool {
        self.path.get(2).and_then(Value::as_str) == Some(field)
    }

    /// Whether it is GitHub's refusal of rulesets for the repository's
    /// plan, which means that no ruleset applies.
    fn refuses_rulesets(&self) -> bool {
        self.path.iter().any(|step| step == "rules") && refused_for_the_plan(&self.message)
    }
}

impl GqlSuite {
    /// The name of its workflow where a workflow run made it and the run
    /// has not finished, or has concluded as awaiting approval
    /// (<https://docs.github.com/en/graphql/reference/enums#checkconclusionstate>).
    /// An app's suite that no workflow run made can stay queued with no
    /// run at all, as `claude`'s in `fixtures/head-checks-1959.json`.
    fn unfinished(&self) -> Option<&str> {
        let run = self.workflow_run.as_ref()?;
        let waits =
            self.status != "COMPLETED" || self.conclusion.as_deref() == Some("ACTION_REQUIRED");
        waits.then_some(run.workflow.name.as_str())
    }
}

impl GqlCommitChecks {
    /// What is left to read after this page.
    fn more(&self) -> More {
        let next = |page_info: &super::PageInfo| match &page_info.end_cursor {
            Some(cursor) if page_info.has_next_page => Some(Cursor::After(cursor.clone())),
            Some(_) | None => None,
        };
        More {
            contexts: self
                .status_check_rollup
                .as_ref()
                .and_then(|rollup| next(&rollup.contexts.page_info)),
            suites: self
                .check_suites
                .as_ref()
                .and_then(|suites| next(&suites.page_info)),
        }
    }
}

/// The checks on a commit, read page by page.
#[derive(Default)]
struct Gathered {
    contexts: Vec<GqlContext>,
    suites: Vec<GqlSuite>,
}

impl Gathered {
    fn take(&mut self, page: GqlCommitChecks) {
        if let Some(rollup) = page.status_check_rollup {
            self.contexts.extend(rollup.contexts.nodes);
        }
        if let Some(suites) = page.check_suites {
            self.suites.extend(suites.nodes);
        }
    }
}

/// The head of a pull request, with the checks that its base branch
/// requires and the workflows whose runs on the head are unfinished.
#[derive(Debug)]
pub(super) struct HeadRead {
    pub head: git::CommitId,
    pub required: Required,
    /// By name.
    pub unfinished: Vec<String>,
}

/// The head of a pull request, with what its base branch requires and its
/// unfinished workflows, from `first`, GitHub's answer to
/// [`HEAD_CHECKS`], and the pages of the head's checks that `page` reads,
/// given the head and what is left to read of it, as GitHub answers
/// [`COMMIT_CHECKS`].
///
/// The head is the commit of the pull request's branch where the branch
/// is the repository's and still there, as a push leaves it; else
/// `headRefOid`. A fork's branch holds the fork's check suites, as
/// `fixtures/head-checks-from-fork.json` records, so the head of a pull
/// request from a fork is read by its commit in the repository.
///
/// The checks that the base branch requires are those marked required, and
/// those of its rulesets and its branch protection: a required check that
/// has not reported is not in the rollup, as
/// `fixtures/head-checks-1959.json` records, and `refUpdateRule` gives the
/// branch protection's checks to an account that is not an admin, but not
/// the rulesets' (<https://docs.github.com/en/graphql/reference/objects#ref>).
///
/// # Errors
///
/// Where GitHub gives an error, but on the base branch, which makes the
/// required checks unreadable, and on the branch, whose head is then read
/// by `headRefOid`; or no commit of the head on a later page.
pub(super) async fn read<F, Fut>(first: GqlResponse<Value>, mut page: F) -> Result<HeadRead>
where
    F: FnMut(git::CommitId, More) -> Fut,
    Fut: Future<Output = Result<GqlResponse<Value>>>,
{
    let (pull, base_errors) = pull_of(first)?;
    let mut gathered = Gathered::default();
    let (head, mut more) = match pull.head_ref {
        Some(head_ref) if !pull.is_cross_repository => {
            let more = head_ref.target.checks.more();
            gathered.take(head_ref.target.checks);
            (head_ref.target.oid, more)
        }
        Some(_) | None => (pull.head_ref_oid, More::all()),
    };
    while more.any() {
        let data = gql_data(page(head.clone(), more.clone()).await?)?;
        let checks: Option<GqlCommitChecks> = Option::deserialize(&data["repository"]["object"])?;
        let checks = checks.with_context(|| format!("GitHub gives no commit {head}"))?;
        let next = checks.more();
        gathered.take(checks);
        more = More {
            contexts: more.contexts.and(next.contexts),
            suites: more.suites.and(next.suites),
        };
    }
    let required = required(&gathered.contexts, pull.base_ref.as_ref(), &base_errors);
    let unfinished: BTreeSet<&str> = gathered
        .suites
        .iter()
        .filter_map(GqlSuite::unfinished)
        .collect();
    Ok(HeadRead {
        head,
        required,
        unfinished: unfinished.into_iter().map(String::from).collect(),
    })
}

/// The pull request that `first` gives, with the messages of GitHub's
/// errors on its base branch but its refusal of rulesets for the plan.
/// GitHub's errors on its branch leave the branch unread.
fn pull_of(first: GqlResponse<Value>) -> Result<(GqlHeadChecks, Vec<String>)> {
    let errors = first
        .errors
        .iter()
        .map(|error| GqlError::deserialize(error).context("reading GraphQL's error"))
        .collect::<Result<Vec<_>>>()?;
    if errors
        .iter()
        .any(|error| !error.at("baseRef") && !error.at("headRef"))
    {
        bail!("GraphQL errors: {}", Value::Array(first.errors));
    }
    let mut data = first.data.context("GraphQL returned no data")?;
    let pull = &mut data["repository"]["pullRequest"];
    if errors.iter().any(|error| error.at("headRef")) {
        pull["headRef"] = Value::Null;
    }
    let pull: Option<GqlHeadChecks> = Option::deserialize(&*pull)?;
    let pull = pull.context("GitHub gives no such pull request")?;
    let base_errors = errors
        .into_iter()
        .filter(|error| error.at("baseRef") && !error.refuses_rulesets())
        .map(|error| error.message)
        .collect();
    Ok((pull, base_errors))
}

/// The checks that the base branch requires: the union of those marked
/// required among `contexts`, those of `base`'s rulesets and those of its
/// branch protection. Unreadable where GitHub gave `base_errors`, or no
/// base branch.
fn required(
    contexts: &[GqlContext],
    base: Option<&GqlBaseRef>,
    base_errors: &[String],
) -> Required {
    if !base_errors.is_empty() {
        return Required::Unreadable(base_errors.join("; "));
    }
    let Some(base) = base else {
        return Required::Unreadable("GitHub gives no base branch of the pull request".into());
    };
    let marked = contexts
        .iter()
        .filter(|context| context.is_required())
        .map(|context| context.name().to_string());
    let ruled = base
        .rules
        .iter()
        .flat_map(|rules| &rules.nodes)
        .filter(|rule| rule.kind == "REQUIRED_STATUS_CHECKS")
        .filter_map(|rule| rule.parameters.as_ref()?.required_status_checks.as_ref())
        .flatten()
        .map(|check| check.context.clone());
    let protected = base
        .ref_update_rule
        .iter()
        .filter_map(|rule| rule.required_status_check_contexts.as_ref())
        .flatten()
        .cloned();
    Required::Read(marked.chain(ruled).chain(protected).collect())
}

#[cfg(test)]
mod tests;

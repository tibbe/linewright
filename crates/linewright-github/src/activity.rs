//! What [`Store::changes`] reads beside the items: the pushes to the
//! repository's branches and the teams that reviews are asked of; and the
//! commits' CI, which [`Store::commits_ci`] reads.
//!
//! [`Store::changes`]: linewright_core::store::Store::changes
//! [`Store::commits_ci`]: linewright_core::store::Store::commits_ci

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use futures_util::future::try_join_all;
use linewright_core::domain::{Login, Number, Timestamp};
use linewright_core::store::changes::{
    CommitCi, Compared, Cursor, Happened, PushId, PushRead, Reviewer, StatusRead, SuiteRead,
};
use linewright_core::store::json::StatusState;
use linewright_core::workflow_run::{AttemptConclusion, Conclusion};
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::json;

use super::{Actor, ErrorResponse, GitHub, Nodes, RepoData, RestUser, login, percent_encode};

/// How many pushes a page of the repository's activity holds
/// (<https://docs.github.com/en/rest/repos/repos#list-repository-activities>).
const ACTIVITY_PAGE: usize = 100;

/// How many commits a query reads the check suites and statuses of, by
/// aliases.
const COMMITS_A_QUERY: usize = 20;

/// An entry of a repository's activity
/// (<https://docs.github.com/en/rest/repos/repos#list-repository-activities>).
#[derive(Deserialize)]
pub(super) struct Activity {
    id: u64,
    before: String,
    after: String,
    #[serde(rename = "ref")]
    reference: String,
    timestamp: Timestamp,
    #[serde(rename = "activity_type")]
    kind: ActivityKind,
    /// `None` where GitHub names no one.
    actor: Option<RestUser>,
}

/// What an entry of the activity did to its ref.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ActivityKind {
    BranchDeletion,
    /// A push, a force push, a branch's creation, or a merge of a pull
    /// request or of the merge queue, each of which pushes commits.
    #[serde(other)]
    Pushed,
}

/// What a comparison takes for the default branch's head
/// (<https://docs.github.com/en/rest/commits/commits#compare-two-commits>).
const DEFAULT_BRANCH: &str = "HEAD";

/// `read`, but `None` where GitHub refused it with one of `statuses`.
fn refused_as_none<T>(read: Result<T>, statuses: &[StatusCode]) -> Result<Option<T>> {
    match read {
        Ok(read) => Ok(Some(read)),
        Err(error) => match error.downcast_ref::<ErrorResponse>() {
            Some(refusal) if statuses.contains(&refusal.status) => Ok(None),
            _ => Err(error),
        },
    }
}

/// The commit GitHub gives as the head before a branch was created.
const NO_COMMIT: &str = "0000000000000000000000000000000000000000";

/// A push that the activity shows: every kind but a branch's deletion,
/// which pushes no commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Pushed {
    pub(super) id: u64,
    pub(super) branch: String,
    /// `None` for a new branch.
    pub(super) before: Option<String>,
    pub(super) after: String,
    pub(super) by: Option<Login>,
    pub(super) at: Timestamp,
}

impl Activity {
    fn pushed(self) -> Option<Pushed> {
        let branch = self.reference.strip_prefix("refs/heads/")?.to_string();
        if let ActivityKind::BranchDeletion = self.kind {
            return None;
        }
        Some(Pushed {
            id: self.id,
            branch,
            before: (self.before != NO_COMMIT).then_some(self.before),
            after: self.after,
            by: self.actor.map(|actor| Login::new(actor.login)),
            at: self.timestamp,
        })
    }
}

/// The pushes of `activity`, oldest first.
pub(super) fn pushes_of(activity: Vec<Activity>) -> Vec<Pushed> {
    let mut pushes: Vec<Pushed> = activity.into_iter().filter_map(Activity::pushed).collect();
    pushes.sort_by_key(|push| (push.at, push.id));
    pushes
}

/// Where a pull request's head branch is, and since when its pushes count.
pub(super) struct Head {
    pub(super) repository: HeadRepository,
    pub(super) branch: String,
    pub(super) created_at: Timestamp,
}

/// The repository of a pull request's head branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum HeadRepository {
    /// The pull request's own.
    Same,
    /// A fork, as OWNER/NAME.
    Fork(String),
    /// A fork that is gone.
    Gone,
}

/// Adds to a pull request's `timeline` the pushes of `pushes` to `head`'s
/// branch after the pull request was opened.
pub(super) fn add_head_pushes(timeline: &mut Vec<Happened>, head: &Head, pushes: &[Pushed]) {
    timeline.extend(
        pushes
            .iter()
            .filter(|push| push.branch == head.branch && push.at > head.created_at)
            .map(|push| Happened::HeadPushed {
                commit: push.after.clone(),
                by: push.by.clone(),
                at: push.at,
            }),
    );
    timeline.sort_by_key(Happened::at);
}

/// A commit with its check suites and statuses, as [`COMMIT_CHECKS`] reads
/// it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GqlCommitChecks {
    oid: String,
    associated_pull_requests: Nodes<GqlHeadPull>,
    check_suites: Nodes<GqlSuite>,
    status: Option<GqlStatus>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlHeadPull {
    number: u64,
    head_ref_oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlSuite {
    database_id: u64,
    check_runs: GqlCount,
    status: GqlSuiteStatus,
    /// `None` until it completes.
    conclusion: Option<String>,
    updated_at: Timestamp,
    branch: Option<super::Name>,
    creator: Option<super::LoginNode>,
}

/// <https://docs.github.com/en/graphql/reference/enums#checkstatusstate>
#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GqlSuiteStatus {
    Completed,
    /// Queued, in progress, waiting, pending or requested.
    #[serde(other)]
    Unfinished,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlCount {
    total_count: u64,
}

#[derive(Deserialize)]
struct GqlStatus {
    contexts: Vec<GqlContext>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlContext {
    context: String,
    state: String,
    created_at: Timestamp,
    creator: Option<Actor>,
}

const COMMIT_CHECKS: &str = "fragment CommitChecks on Commit {
  oid
  associatedPullRequests(first: 5) { nodes { number headRefOid } }
  checkSuites(last: 50) {
    nodes {
      databaseId status conclusion updatedAt
      checkRuns { totalCount }
      branch { name }
      creator { login }
    }
  }
  status { contexts { context state createdAt creator { __typename login } } }
}";

impl GqlCommitChecks {
    /// Its completed check suites, each linked to the pull requests of the
    /// repository whose head it is, and its statuses other than pending.
    /// Its CI is running while a status is pending, or while a suite that
    /// has a check run has not completed: GitHub creates a suite for every
    /// app that can write checks on each push, and leaves it queued where
    /// the app creates no check run
    /// (<https://docs.github.com/en/rest/guides/using-the-rest-api-to-interact-with-checks#about-check-suites>).
    pub(super) fn read(self) -> CommitCi {
        let pulls: Vec<Number> = self
            .associated_pull_requests
            .nodes
            .iter()
            .filter(|pull| pull.head_ref_oid == self.oid)
            .map(|pull| Number(pull.number))
            .collect();
        let contexts = self
            .status
            .map(|status| status.contexts)
            .unwrap_or_default();
        let running = contexts
            .iter()
            .any(|context| context.state.eq_ignore_ascii_case("pending"))
            || self.check_suites.nodes.iter().any(|suite| {
                matches!(suite.status, GqlSuiteStatus::Unfinished)
                    && suite.check_runs.total_count > 0
            });
        let suites = self
            .check_suites
            .nodes
            .into_iter()
            .filter(|suite| matches!(suite.status, GqlSuiteStatus::Completed))
            .filter_map(|suite| {
                let wire = suite.conclusion?.to_lowercase();
                Some(SuiteRead {
                    id: suite.database_id,
                    commit: self.oid.clone(),
                    branch: suite.branch.map(|branch| branch.name),
                    conclusion: match Conclusion::from_wire(&wire) {
                        Some(known) => AttemptConclusion::Known(known),
                        None => AttemptConclusion::Other(wire),
                    },
                    completed_at: suite.updated_at,
                    by: suite.creator.map(|creator| Login::new(creator.login)),
                    pulls: pulls.clone(),
                })
            })
            .collect();
        let statuses = contexts
            .into_iter()
            .filter_map(|context| {
                Some(StatusRead {
                    commit: self.oid.clone(),
                    state: StatusState::from_name(&context.state)?,
                    context: context.context,
                    at: context.created_at,
                    by: context.creator.map(|creator| login(Some(creator))),
                })
            })
            .collect();
        CommitCi {
            commit: self.oid,
            suites,
            statuses,
            running,
        }
    }
}

/// An entry of an issue's timeline as REST gives it, of those that ask a
/// review of a team
/// (<https://docs.github.com/en/rest/issues/timeline>).
#[derive(Deserialize)]
pub(super) struct TimelineEntry {
    event: TimelineEvent,
    created_at: Option<Timestamp>,
    actor: Option<RestUser>,
    requested_team: Option<RestTeam>,
}

/// The kind of an entry of an issue's timeline, of those that this reads.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum TimelineEvent {
    ReviewRequested,
    #[serde(other)]
    Other,
}

/// A team, as REST gives it.
#[derive(Deserialize)]
pub(super) struct RestTeam {
    slug: String,
}

/// The teams that `timeline` asks a review of, with who asked and when.
pub(super) fn team_requests(timeline: Vec<TimelineEntry>) -> Vec<Happened> {
    timeline
        .into_iter()
        .filter(|entry| matches!(entry.event, TimelineEvent::ReviewRequested))
        .filter_map(|entry| {
            Some(Happened::ReviewRequested {
                reviewer: Reviewer::Team(entry.requested_team?.slug),
                by: entry.actor.map(|actor| Login::new(actor.login)),
                at: entry.created_at?,
            })
        })
        .collect()
}

/// The reviews that a pull request asks for, of accounts and of teams
/// (<https://docs.github.com/en/rest/pulls/review-requests#get-all-requested-reviewers-for-a-pull-request>).
#[derive(Deserialize)]
pub(super) struct RequestedReviewers {
    teams: Vec<RestTeam>,
}

impl RequestedReviewers {
    pub(super) fn teams(self) -> Vec<Reviewer> {
        self.teams
            .into_iter()
            .map(|team| Reviewer::Team(team.slug))
            .collect()
    }
}

/// The files that a comparison of two commits changes, the first 300 at
/// most, and the commits that the later has and the earlier lacks, the
/// first 250 at most
/// (<https://docs.github.com/en/rest/commits/commits#compare-two-commits>).
#[derive(Deserialize)]
pub(super) struct Comparison {
    #[serde(default)]
    files: Vec<ComparedFile>,
    #[serde(default)]
    commits: Vec<ComparedCommit>,
}

#[derive(Deserialize)]
struct ComparedFile {
    filename: String,
}

#[derive(Deserialize)]
struct ComparedCommit {
    sha: String,
}

impl Comparison {
    pub(super) fn read(self) -> Compared {
        Compared::New {
            paths: self.files.into_iter().map(|file| file.filename).collect(),
            commits: self.commits.into_iter().map(|commit| commit.sha).collect(),
        }
    }
}

impl GitHub {
    /// The pushes to the repository's branches at or after `since`, oldest
    /// first, from its activity, newest first a page at a time.
    pub(super) async fn pushes_since(&self, since: Cursor) -> Result<Vec<Pushed>> {
        let mut read: Vec<Activity> = vec![];
        let mut path = self.repo_path(&format!("/activity?per_page={ACTIVITY_PAGE}"));
        loop {
            let (page, next) = self.rest_page::<Activity>(&path).await?;
            let older = page.iter().any(|activity| activity.timestamp < since.0);
            read.extend(page.into_iter().filter(|a| a.timestamp >= since.0));
            match next {
                Some(next) if !older => path = next,
                _ => break,
            }
        }
        let mut pushes = pushes_of(read);
        pushes.dedup_by_key(|push| push.id);
        Ok(pushes)
    }

    /// The latest pushes to `branch` of the repository `repository`, as
    /// OWNER/NAME, oldest first: none where GitHub has no such repository
    /// that Linewright can read, as for a fork made private or deleted.
    pub(super) async fn branch_pushes(
        &self,
        repository: &str,
        branch: &str,
    ) -> Result<Vec<Pushed>> {
        let path = format!(
            "/repos/{repository}/activity?ref=refs/heads/{}&per_page=30",
            percent_encode(branch)
        );
        let activity: Option<Vec<Activity>> = refused_as_none(
            self.rest(Method::GET, &path, None).await,
            &[StatusCode::NOT_FOUND],
        )?;
        Ok(pushes_of(activity.unwrap_or_default()))
    }

    /// `pushed` with what it changes, as [`GitHub::compare_heads`] gives
    /// it: a push of `known`, those read before, is not compared again.
    pub(super) async fn push_read(
        &self,
        pushed: Pushed,
        known: &BTreeSet<PushId>,
    ) -> Result<PushRead> {
        let id = PushId {
            branch: pushed.branch,
            before: pushed.before,
            after: pushed.after,
        };
        let compared = if known.contains(&id) {
            Compared::Known
        } else {
            self.compare_heads(id.before.as_deref(), &id.after).await?
        };
        Ok(PushRead {
            id,
            by: pushed.by,
            at: pushed.at,
            compared,
        })
    }

    /// The paths of the files that a push from `before` to `after` changes
    /// and the commits it pushes: for a new branch, with no `before`, those
    /// that it changes from the default branch. Where GitHub cannot compare
    /// the two, as for a branch of a history of its own, it has neither.
    pub(super) async fn compare_heads(
        &self,
        before: Option<&str>,
        after: &str,
    ) -> Result<Compared> {
        let base = before.unwrap_or(DEFAULT_BRANCH);
        let path = self.repo_path(&format!("/compare/{base}...{after}"));
        let comparison: Option<Comparison> = refused_as_none(
            self.rest(Method::GET, &path, None).await,
            &[StatusCode::NOT_FOUND, StatusCode::UNPROCESSABLE_ENTITY],
        )?;
        Ok(comparison.map_or_else(Compared::uncomparable, Comparison::read))
    }

    /// The CI of `commits`, [`COMMITS_A_QUERY`] to a query, leaving out a
    /// commit that the repository lacks.
    pub(super) async fn read_commits_ci(
        &self,
        commits: &BTreeSet<String>,
    ) -> Result<Vec<CommitCi>> {
        let commits: Vec<&String> = commits.iter().collect();
        let read = try_join_all(commits.chunks(COMMITS_A_QUERY).map(|batch| async move {
            let objects: String = batch
                .iter()
                .enumerate()
                .map(|(i, oid)| format!("c{i}: object(oid: \"{oid}\") {{ ...CommitChecks }} "))
                .collect();
            let query = format!(
                "query($owner: String!, $name: String!) {{
                  repository(owner: $owner, name: $name) {{ {objects}}}
                }}
                {COMMIT_CHECKS}"
            );
            let data: RepoData<BTreeMap<String, Option<GqlCommitChecks>>> = self
                .graphql(&query, json!({"owner": self.owner, "name": self.name}))
                .await?;
            anyhow::Ok(data.repository.into_values().flatten().collect::<Vec<_>>())
        }))
        .await?;
        Ok(read
            .into_iter()
            .flatten()
            .map(GqlCommitChecks::read)
            .collect())
    }

    /// Pull request #`number`'s review requests of teams, with the teams it
    /// still asks.
    pub(super) async fn team_reviews(
        &self,
        number: Number,
    ) -> Result<(Vec<Happened>, Vec<Reviewer>)> {
        let timeline = super::every_page(100, |page| {
            let path = self.repo_path(&format!(
                "/issues/{}/timeline?per_page=100&page={page}",
                number.0
            ));
            async move {
                self.rest::<Vec<TimelineEntry>>(Method::GET, &path, None)
                    .await
            }
        });
        let requested_path = self.repo_path(&format!("/pulls/{}/requested_reviewers", number.0));
        let requested = self.rest::<RequestedReviewers>(Method::GET, &requested_path, None);
        let (timeline, requested) = tokio::try_join!(timeline, requested)?;
        Ok((team_requests(timeline), requested.teams()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GqlResponse;

    fn at(time: &str) -> Timestamp {
        time.parse().unwrap()
    }

    #[test_log::test]
    fn the_activity_gives_each_push_with_its_pusher_and_no_deletion() {
        let activity: Vec<Activity> =
            serde_json::from_str(include_str!("fixtures/activity.json")).unwrap();

        let pushes = pushes_of(activity);

        assert!(pushes.windows(2).all(|two| two[0].at <= two[1].at));
        let merge = pushes
            .iter()
            .find(|push| push.id == 52_700_438_830)
            .unwrap();
        assert_eq!(
            merge,
            &Pushed {
                id: 52_700_438_830,
                branch: "trunk".into(),
                before: Some("9b4afd01ddcec8780174c33c2d0875860fe081ef".into()),
                after: "88e8d7abc3e5b1429f05d6902e7da61b91f23f1b".into(),
                by: Some(Login::new("BagToad")),
                at: at("2026-12-01T19:36:50Z"),
            }
        );
        let created = pushes
            .iter()
            .find(|push| push.id == 52_799_903_524)
            .unwrap();
        assert_eq!(created.branch, "babakks/refresh-reject-warning");
        assert_eq!(created.before, None, "a new branch");
        assert!(
            !pushes.iter().any(|push| push.id == 52_700_442_395),
            "a branch's deletion pushes nothing"
        );
        assert!(
            pushes
                .iter()
                .any(|push| push.by == Some(Login::new("dependabot[bot]")))
        );
    }

    #[test_log::test]
    fn a_pull_request_shows_the_pushes_to_its_branch_after_it_was_opened() {
        let activity: Vec<Activity> =
            serde_json::from_str(include_str!("fixtures/activity-fork-branch.json")).unwrap();
        let pushes = pushes_of(activity);
        let mut timeline = vec![];

        add_head_pushes(
            &mut timeline,
            &Head {
                repository: HeadRepository::Fork("SebTardif/cli".into()),
                branch: "fix/pr-files-commits-pagination".into(),
                created_at: at("2026-05-04T05:10:01Z"),
            },
            &pushes,
        );

        let seb = Some(Login::new("SebTardif"));
        let pushed: Vec<(&str, &Option<Login>, Timestamp)> = timeline
            .iter()
            .map(|happened| {
                let Happened::HeadPushed { commit, by, at } = happened else {
                    panic!("{happened:?}");
                };
                (&commit[..7], by, *at)
            })
            .collect();
        assert_eq!(
            pushed,
            [
                ("bab3fa6", &seb, at("2026-05-04T05:29:35Z")),
                ("0292162", &seb, at("2026-05-15T04:49:01Z")),
                ("57c0c3d", &seb, at("2026-09-07T14:54:00Z")),
            ],
            "the branch's creation came before the pull request"
        );
    }

    fn commits_read(fixture: &str) -> BTreeMap<String, Option<GqlCommitChecks>> {
        let response: GqlResponse<RepoData<BTreeMap<String, Option<GqlCommitChecks>>>> =
            serde_json::from_str(fixture).unwrap();
        response.data.unwrap().repository
    }

    #[test_log::test]
    fn a_commits_completed_check_suites_are_read_with_the_pull_request_whose_head_it_is() {
        let mut commits = commits_read(include_str!("fixtures/commit-checks-suites.json"));

        let head = commits.remove("c0").flatten().unwrap().read();
        let merged = commits.remove("c1").flatten().unwrap().read();

        assert_eq!(
            head.suites,
            [SuiteRead {
                id: 127_240_869_262,
                commit: "75ffe36e6b27e2e059a365e95adcd219160091a3".into(),
                branch: None,
                conclusion: AttemptConclusion::Known(Conclusion::Success),
                completed_at: at("2026-12-03T06:11:39Z"),
                by: Some(Login::new("tibbe-bot")),
                pulls: vec![Number(1897)],
            }],
            "the queued suite has not completed, and the branch is gone"
        );
        assert!(
            !head.running,
            "a queued suite with no check run, which never runs, is not running"
        );
        let ids: Vec<(u64, Option<&str>, &[Number])> = merged
            .suites
            .iter()
            .map(|suite| (suite.id, suite.branch.as_deref(), suite.pulls.as_slice()))
            .collect();
        assert_eq!(
            ids,
            [
                (127_244_669_569, Some("main"), &[][..]),
                (127_244_669_699, Some("main"), &[][..]),
            ],
            "the pull request merged by the commit has another head"
        );
        assert_eq!(merged.statuses, []);
        assert!(!merged.running);
    }

    #[test_log::test]
    fn a_commit_with_a_suite_whose_check_runs_have_not_completed_is_running() {
        let mut commits = commits_read(include_str!("fixtures/commit-checks-running.json"));

        let read = commits.remove("c0").flatten().unwrap().read();

        let suites: Vec<u64> = read.suites.iter().map(|suite| suite.id).collect();
        assert_eq!(
            suites,
            [131_994_193_175],
            "the suite in progress has not completed"
        );
        assert!(read.running, "a suite of 12 check runs is in progress");
    }

    #[test_log::test]
    fn a_commits_statuses_are_read_but_those_pending_with_who_gave_them() {
        let mut commits = commits_read(include_str!("fixtures/commit-checks-statuses.json"));

        let CommitCi {
            suites,
            statuses,
            running,
            ..
        } = commits.remove("c0").flatten().unwrap().read();

        assert_eq!(suites, []);
        assert!(running, "tide's status is pending");
        assert_eq!(statuses.len(), 12, "every one but tide, which is pending");
        assert_eq!(
            statuses[0],
            StatusRead {
                commit: "b9ab97e88b80601d0df7fe51a00da549ed84a9d2".into(),
                context: "EasyCLA".into(),
                state: StatusState::Success,
                at: at("2026-12-02T23:28:33Z"),
                by: Some(Login::new("linux-foundation-easycla[bot]")),
            }
        );
    }

    #[test_log::test]
    fn the_teams_a_review_is_asked_of_are_read_from_the_timeline_by_their_slugs() {
        let timeline: Vec<TimelineEntry> =
            serde_json::from_str(include_str!("fixtures/timeline-team-review-requested.json"))
                .unwrap();
        let requested: RequestedReviewers =
            serde_json::from_str(include_str!("fixtures/requested-reviewers.json")).unwrap();

        let requests = team_requests(timeline);

        let bagtoad = Some(Login::new("BagToad"));
        assert_eq!(
            requests,
            [
                Happened::ReviewRequested {
                    reviewer: Reviewer::Team("skills".into()),
                    by: bagtoad.clone(),
                    at: at("2026-11-26T18:13:50Z"),
                },
                Happened::ReviewRequested {
                    reviewer: Reviewer::Team("code-reviewers".into()),
                    by: bagtoad,
                    at: at("2026-11-26T18:13:50Z"),
                },
            ]
        );
        assert_eq!(requested.teams(), [Reviewer::Team("skills".into())]);
    }

    #[test_log::test]
    fn a_comparison_gives_the_paths_that_a_push_changes_and_the_commits_it_pushes() {
        let comparison: Comparison =
            serde_json::from_str(include_str!("fixtures/compare-pushed-commits.json")).unwrap();

        let Compared::New { paths, commits } = comparison.read() else {
            panic!("a comparison is of a new push");
        };
        assert_eq!(paths.len(), 14);
        assert_eq!(paths[0], ".github/workflows/dependabot-triage.lock.yml");
        assert_eq!(
            commits,
            [
                "151cd6f54c6a4f81944b4dc71f6379ebea554c8e",
                "daf60673e5d8a362d8057f1a1bb1188861f6fcd3",
                "eeff197f045c916055ac21c16bca39d85d71a4fa",
                "73e7b01ed3b25f7d21842031e42cee8583410bf3",
            ],
            "oldest first, the head last"
        );
    }

    #[test_log::test]
    fn a_fork_pull_requests_head_is_read_through_the_base_repository() {
        let mut commits = commits_read(include_str!("fixtures/commit-checks-fork-heads.json"));

        let read = commits.remove("c0").flatten().unwrap().read();

        let read: Vec<(u64, &str, Option<&str>)> = read
            .suites
            .iter()
            .map(|suite| (suite.id, &suite.commit[..7], suite.branch.as_deref()))
            .collect();
        assert_eq!(
            read,
            [
                (128_407_306_278, "170ccbf", None),
                (128_407_310_875, "170ccbf", None),
                (128_407_311_146, "170ccbf", None),
                (128_409_169_680, "170ccbf", None),
            ],
            "cli/cli #15251's head, from a fork, has no head branch in cli/cli"
        );
        assert!(
            commits.remove("c1").flatten().is_some(),
            "cli/cli #15111's head, from a fork, is in cli/cli"
        );
    }
}

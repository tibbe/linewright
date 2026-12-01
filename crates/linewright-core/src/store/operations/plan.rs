use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{FileIssue, OpenPull, ParentOf, Reason, RepoFacts, RunFacts, Unplanned, Write};
use crate::domain::{Item, Login, Number};
use crate::pipeline::{Action, ResultKey, WorksOn};
use crate::store::Categories;

/// The writes that `action` makes from `result`, the result of the stage
/// whose outcome names it, in order: one for each entry of a list that it
/// reads, and none where the result leaves its key out. Before any write,
/// it checks what can be checked of them, and refuses with every reason it
/// finds.
pub fn plan(
    action: &Action,
    result: &Value,
    run: &RunFacts,
    repo: &RepoFacts,
) -> Result<Vec<Write>, Unplanned> {
    let Some(read) = Read::of(action.reads(), result)? else {
        return Ok(vec![]);
    };
    let item = || run.item.ok_or(Unplanned::Lacks(WorksOn::Item));
    let pull = || run.pull.ok_or(Unplanned::Lacks(WorksOn::Pull));
    let branch = || run.branch.clone().ok_or(Unplanned::Lacks(WorksOn::Branch));
    let writes = match (action, read) {
        (Action::Comment, Read::Comment(body)) => vec![Write::Comment {
            on: item()?.number(),
            body,
        }],
        (Action::WorkitemCreate, Read::Issues(issues)) => file(&issues, run, repo)?,
        (Action::WorkitemClose, Read::Nothing) => vec![match item()? {
            Item::Issue(issue) => Write::CloseIssue { issue },
            Item::Pull(number) => Write::ClosePull { pull: number },
        }],
        (Action::LabelAdd(labels), Read::Nothing) => {
            let on = item()?.number();
            labels
                .iter()
                .map(|name| Write::AddLabel {
                    on,
                    label: repo.label(name),
                })
                .collect()
        }
        (Action::LabelRemove(labels), Read::Nothing) => {
            let on = item()?.number();
            labels
                .iter()
                .map(|label| Write::RemoveLabel {
                    on,
                    label: label.clone(),
                })
                .collect()
        }
        (Action::WorkitemType, Read::Type(issue_type)) => {
            let Some(Item::Issue(issue)) = run.item else {
                return Err(Unplanned::Lacks(WorksOn::Issue));
            };
            let issue_type = type_of(&repo.categories, issue_type)
                .map_err(|reason| Unplanned::SendBack(vec![reason]))?;
            vec![Write::SetType { issue, issue_type }]
        }
        (Action::WorkitemAssign, Read::Assignees(people)) => {
            let on = item()?.number();
            people
                .iter()
                .map(|person| Write::Assign {
                    on,
                    person: Login::new(person.strip_prefix('@').unwrap_or(person)),
                })
                .collect()
        }
        (Action::BranchPush, Read::Nothing) => vec![Write::Push { branch: branch()? }],
        (Action::PrCreate { draft }, Read::PullRequest(opened)) => {
            let labels = repo.required_label.iter().map(|l| repo.label(l)).collect();
            vec![Write::OpenPull(OpenPull {
                branch: branch()?,
                title: opened.title,
                body: opened.body,
                draft: *draft,
                labels,
            })]
        }
        (Action::PrEditBody, Read::PullRequestBody(body)) => {
            vec![Write::EditBody {
                pull: pull()?,
                body,
            }]
        }
        (Action::PrUpdateBranch, Read::Nothing) => vec![Write::UpdateBranch {
            pull: pull()?,
            method: repo.merge_method.update_method(),
        }],
        (Action::PrReady, Read::Nothing) => vec![Write::Ready { pull: pull()? }],
        (Action::PrMerge, Read::Nothing) => vec![Write::Merge {
            pull: pull()?,
            method: repo.merge_method,
        }],
        (Action::PrClose, Read::Nothing) => vec![Write::ClosePull { pull: pull()? }],
        (Action::PrThreadReply, Read::Replies(replies)) => reply(&replies, pull()?, run)?,
        (Action::PrRequestReview, Read::Nothing) => {
            let pull = pull()?;
            if run.feedback_from.is_empty() {
                vec![]
            } else {
                vec![Write::RequestReview {
                    pull,
                    reviewers: run.feedback_from.clone(),
                }]
            }
        }
        (action, _) => unreachable!("{action:?} reads what `Read::of` reads for it"),
    };
    Ok(writes)
}

/// What an action reads from a result.
enum Read {
    /// The action reads no key.
    Nothing,
    Comment(String),
    Issues(Vec<IssueEntry>),
    Type(String),
    Assignees(Vec<String>),
    PullRequest(PullRequestEntry),
    PullRequestBody(String),
    Replies(Vec<ReplyEntry>),
}

impl Read {
    /// What `result` holds under `key`: `None` where it leaves the key out.
    fn of(key: Option<ResultKey>, result: &Value) -> Result<Option<Read>, Unplanned> {
        let Some(key) = key else {
            return Ok(Some(Read::Nothing));
        };
        let Some(value) = result.get(key.name()) else {
            return Ok(None);
        };
        let read = match key {
            ResultKey::Comment => Read::Comment(value_of(key, value)?),
            ResultKey::Issues => Read::Issues(value_of(key, value)?),
            ResultKey::Type => Read::Type(value_of(key, value)?),
            ResultKey::Assignees => Read::Assignees(value_of(key, value)?),
            ResultKey::PullRequest => Read::PullRequest(value_of(key, value)?),
            ResultKey::PullRequestBody => Read::PullRequestBody(value_of(key, value)?),
            ResultKey::Replies => Read::Replies(value_of(key, value)?),
        };
        Ok(Some(read))
    }
}

fn value_of<T: DeserializeOwned>(key: ResultKey, value: &Value) -> Result<T, Unplanned> {
    T::deserialize(value).map_err(|error| Unplanned::Unreadable {
        key: key.name(),
        error: error.to_string(),
    })
}

/// An entry of `issues`, as `linewright:operations` defines it.
#[derive(Deserialize)]
struct IssueEntry {
    id: String,
    title: String,
    body: String,
    #[serde(default)]
    labels: Vec<String>,
    parent: Option<String>,
    #[serde(default)]
    blocked_by: Vec<String>,
}

/// `pull_request`, as `linewright:operations` defines it.
#[derive(Deserialize)]
struct PullRequestEntry {
    title: String,
    body: String,
}

/// An entry of `replies`, as `linewright:operations` defines it.
#[derive(Deserialize)]
struct ReplyEntry {
    thread: String,
    body: String,
    #[serde(default)]
    resolve: bool,
}

/// What `parent` stands for.
const ITEM: &str = "item";

/// An issue to file for each of `issues`, refused where their ids, parents
/// or blockers do not hold.
fn file(issues: &[IssueEntry], run: &RunFacts, repo: &RepoFacts) -> Result<Vec<Write>, Unplanned> {
    let mut reasons = vec![];
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for issue in issues {
        if !seen.insert(issue.id.as_str()) && duplicates.insert(issue.id.as_str()) {
            reasons.push(Reason::DuplicateId {
                id: issue.id.clone(),
            });
        }
    }
    let position: BTreeMap<&str, usize> = issues
        .iter()
        .enumerate()
        .rev()
        .map(|(at, issue)| (issue.id.as_str(), at))
        .collect();
    let mut writes = vec![];
    for (at, issue) in issues.iter().enumerate() {
        let parent = match issue.parent.as_deref() {
            None => None,
            Some(ITEM) => match run.item {
                Some(Item::Issue(number)) => Some(ParentOf::Item(number)),
                Some(Item::Pull(_)) | None => {
                    reasons.push(Reason::ParentNotAnIssue {
                        id: issue.id.clone(),
                    });
                    None
                }
            },
            Some(id) if position.get(id).is_some_and(|&earlier| earlier < at) => {
                Some(ParentOf::Filed(id.to_string()))
            }
            Some(id) => {
                reasons.push(Reason::UnknownParent { id: id.to_string() });
                None
            }
        };
        let mut blocked_by = vec![];
        for blocker in &issue.blocked_by {
            match position.get(blocker.as_str()) {
                Some(&other) if blocker != &issue.id && other < at => {
                    blocked_by.push(blocker.clone());
                }
                Some(_) if blocker != &issue.id => {}
                _ => reasons.push(Reason::UnknownBlocker {
                    id: blocker.clone(),
                }),
            }
        }
        let blocks = issues[..at]
            .iter()
            .filter(|earlier| earlier.id != issue.id && earlier.blocked_by.contains(&issue.id))
            .map(|earlier| earlier.id.clone())
            .collect();
        let mut labels: Vec<_> = issue.labels.iter().map(|name| repo.label(name)).collect();
        if let Some(required) = &repo.required_label
            && !issue.labels.contains(required)
        {
            labels.push(repo.label(required));
        }
        writes.push(Write::FileIssue(FileIssue {
            id: issue.id.clone(),
            title: issue.title.clone(),
            body: issue.body.clone(),
            labels,
            parent,
            blocked_by,
            blocks,
        }));
    }
    if let Some(ids) = cycle(issues) {
        reasons.push(Reason::BlockingCycle { ids });
    }
    if reasons.is_empty() {
        Ok(writes)
    } else {
        Err(Unplanned::SendBack(reasons))
    }
}

/// The ids of a cycle that the issues' `blocked_by` make, in its order,
/// starting from the earliest issue on one: `None` where they make none.
/// A blocker that is no other issue of the list makes no edge.
fn cycle(issues: &[IssueEntry]) -> Option<Vec<String>> {
    let blockers: BTreeMap<&str, Vec<&str>> = issues
        .iter()
        .map(|issue| {
            let others = issue
                .blocked_by
                .iter()
                .map(String::as_str)
                .filter(|&b| b != issue.id && issues.iter().any(|i| i.id == b))
                .collect();
            (issue.id.as_str(), others)
        })
        .collect();
    let mut done = BTreeSet::new();
    for issue in issues {
        let mut path = vec![];
        if let Some(found) = walk(issue.id.as_str(), &blockers, &mut path, &mut done) {
            return Some(found);
        }
    }
    None
}

/// Walks the blockers from `id`, depth first, along `path`, giving the
/// first cycle it closes.
fn walk<'a>(
    id: &'a str,
    blockers: &BTreeMap<&'a str, Vec<&'a str>>,
    path: &mut Vec<&'a str>,
    done: &mut BTreeSet<&'a str>,
) -> Option<Vec<String>> {
    if let Some(start) = path.iter().position(|&on| on == id) {
        return Some(path[start..].iter().map(ToString::to_string).collect());
    }
    if done.contains(id) {
        return None;
    }
    path.push(id);
    for &next in blockers.get(id).into_iter().flatten() {
        if let Some(found) = walk(next, blockers, path, done) {
            return Some(found);
        }
    }
    path.pop();
    done.insert(id);
    None
}

/// `issue_type`, where the repository has it among its issue types.
fn type_of(categories: &Categories, issue_type: String) -> Result<String, Reason> {
    match categories {
        Categories::IssueTypes(types) if types.contains(&issue_type) => Ok(issue_type),
        Categories::IssueTypes(types) => Err(Reason::UnknownType {
            issue_type,
            types: types.clone(),
        }),
        Categories::Labels => Err(Reason::NoTypes { issue_type }),
    }
}

/// A reply for each of `replies`, refused where a thread is none of the
/// pull request's.
fn reply(replies: &[ReplyEntry], pull: Number, run: &RunFacts) -> Result<Vec<Write>, Unplanned> {
    let reasons: Vec<Reason> = replies
        .iter()
        .filter(|reply| !run.threads.contains(&reply.thread))
        .map(|reply| Reason::UnknownThread {
            thread: reply.thread.clone(),
        })
        .collect();
    if !reasons.is_empty() {
        return Err(Unplanned::SendBack(reasons));
    }
    Ok(replies
        .iter()
        .map(|reply| Write::Reply {
            pull,
            thread: reply.thread.clone(),
            body: reply.body.clone(),
            resolve: reply.resolve,
        })
        .collect())
}

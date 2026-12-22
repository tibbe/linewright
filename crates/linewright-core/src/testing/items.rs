use super::clock::at;
use crate::board::{IssueSeen, Work};
use crate::domain::{
    Assignment, ClosedItem, ClosingPull, Issue, IssueCloseReason, IssueClosing, IssueEvent, Login,
    Mergeability, MergedPull, Number, Pull, PullState, Rebaseability, Snapshot, SubIssue,
    SubIssueState, UndoneCloses, label,
};
use crate::harness::HarnessKind;
use crate::holds::{Drain, Memory};
use crate::status::{Polls, View};
use crate::store::AnyItem;
use crate::usage_limit::UsageLimitHeld;

pub fn linewright() -> Login {
    Login::new(super::LINEWRIGHT)
}

pub fn logins(logins: &[&str]) -> Vec<Login> {
    logins.iter().copied().map(Login::new).collect()
}

pub fn sub_issue(number: u64, open: bool, author: &str) -> SubIssue {
    SubIssue {
        number: Number(number),
        author: Login::new(author),
        added_by: None,
        state: SubIssueState::open(open),
    }
}

pub fn ticket(number: u64, title: &str) -> Issue {
    Issue {
        number: Number(number),
        title: title.into(),
        body: String::new(),
        author: Login::new("maintainer"),
        open: true,
        created_at: at("2026-09-30T09:00:00Z"),
        updated_at: at("2026-09-30T09:00:00Z"),
        labels: vec!["ready-for-agent".into(), label::DESIGNED.into()],
        assignees: vec![],
        comments: vec![],
        blocked_by: vec![],
        sub_issues: vec![],
        parent: None,
        events: vec![],
        filed: None,
        closed_by: vec![],
    }
}

/// `issue`, with each of its labels applied by Linewright when it was
/// opened, so that Linewright has worked it.
pub fn labeled_by_linewright(issue: Issue) -> Issue {
    let labelings = issue.labels.iter().map(|label| IssueEvent::Labeled {
        label: label.clone(),
        by: Some(Login::new("factory")),
        at: issue.created_at,
    });
    Issue {
        events: labelings.chain(issue.events.iter().cloned()).collect(),
        ..issue
    }
}

/// `issue` labeled `older`, then `newer`, by Linewright, its labels listed
/// newest first: only its events tell which was applied last.
pub fn relabeled(issue: Issue, older: &str, newer: &str) -> Issue {
    Issue {
        labels: vec![newer.into(), older.into()],
        events: [
            (older, "2026-10-01T09:00:00Z"),
            (newer, "2026-10-01T10:00:00Z"),
        ]
        .map(|(label, time)| IssueEvent::Labeled {
            label: label.into(),
            by: Some(Login::new("factory")),
            at: at(time),
        })
        .to_vec(),
        ..issue
    }
}

pub fn closed_by(issue: Issue, pr: u64, author: &str) -> Issue {
    Issue {
        closed_by: vec![ClosingPull {
            number: Number(pr),
            base_ref: "main".into(),
            author: Login::new(author),
            state: PullState::Open { draft: false },
            updated_at: at("2026-09-30T09:00:00Z"),
        }],
        ..issue
    }
}

/// Linewright assigned to an item by itself at `when`, as a claim does.
pub fn assigning_linewright(when: &str) -> IssueEvent {
    IssueEvent::Assignment(Assignment::Assigned {
        assignee: Login::new("factory"),
        actor: Login::new("factory"),
        at: at(when),
    })
}

/// Linewright applying `label` to an item at `when`, as a run on it ends.
pub fn linewright_labeling(label: &str, when: &str) -> IssueEvent {
    IssueEvent::Labeled {
        label: label.into(),
        by: Some(Login::new("factory")),
        at: at(when),
    }
}

/// Linewright unassigning itself from an item at `when`, as a hand-back
/// does.
pub fn linewright_letting_go(when: &str) -> IssueEvent {
    IssueEvent::Assignment(Assignment::Unassigned {
        assignee: Login::new("factory"),
        actor: Login::new("factory"),
        at: at(when),
    })
}

/// Linewright unassigned from an item by the maintainer at `when`.
pub fn unassigning_linewright(when: &str) -> IssueEvent {
    IssueEvent::Assignment(Assignment::Unassigned {
        assignee: Login::new("factory"),
        actor: Login::new("maintainer"),
        at: at(when),
    })
}

pub fn limited_until(resets_at: &str) -> Memory {
    Memory {
        usage_limits: [(
            HarnessKind::Claude,
            UsageLimitHeld {
                resets_at: Some(at(resets_at)),
            },
        )]
        .into(),
        ..Memory::default()
    }
}

pub fn draining_since(since: &str) -> Memory {
    Memory {
        drain: Some(Drain { since: at(since) }),
        ..Memory::default()
    }
}

/// A snapshot of `main` holding `issues` and nothing else.
pub fn snapshot_of(issues: Vec<Issue>) -> Snapshot {
    Snapshot {
        default_branch: "main".into(),
        issues,
        ..Snapshot::default()
    }
}

/// Open issue #`n`, "Issue N", opened by alice at 09:00 on 2026-10-01, as
/// Linewright last read it: with no label, assignee, blocker, parent,
/// sub-issue or pull request that closes it.
pub fn issue_seen(n: u64) -> IssueSeen {
    IssueSeen {
        number: Number(n),
        title: format!("Issue {n}"),
        author: Login::new("alice"),
        created_at: at("2026-10-01T09:00:00Z"),
        updated_at: at("2026-10-01T09:00:00Z"),
        labels: vec![],
        assignees: vec![],
        ready_for_human_since: None,
        open_blockers: vec![],
        parent: None,
        sub_issues: vec![],
        closed_by: vec![],
        closed: None,
    }
}

/// The view `serve` holds after a poll at noon on 2026-10-01, of a
/// repository whose files Linewright can use, with no hold in force.
pub fn view() -> View {
    View {
        polls: Polls {
            last: at("2026-10-01T12:00:00Z"),
            next: at("2026-10-01T12:01:00Z"),
        },
        memory: Memory::default(),
        unusable: vec![],
        work: work(),
    }
}

/// Linewright's work in a repository whose default branch is `main`, with
/// nothing read, no event waiting, no hold in force, no resumed run held
/// back, no required label and a Done window of 7 days.
pub fn work() -> Work {
    Work {
        items: std::collections::BTreeMap::new(),
        waiting: vec![],
        holds: vec![],
        held_back: std::collections::BTreeMap::new(),
        linewright: linewright(),
        default_branch: "main".into(),
        require_label: None,
        done_window: chrono::TimeDelta::days(7),
    }
}

/// Closed `issue`'s closing: closed as completed by a person at
/// `closed_at`.
fn closed_as_completed(closed_at: &str) -> IssueClosing {
    IssueClosing {
        at: at(closed_at),
        merged_by: None,
        reason: Some(IssueCloseReason::Completed),
    }
}

/// `issue`, closed as completed by a person at `closed_at`, as a store
/// reads it.
pub fn read_closed(issue: Issue, closed_at: &str) -> AnyItem {
    AnyItem::ClosedIssue {
        issue: Box::new(Issue {
            open: false,
            ..issue
        }),
        closing: closed_as_completed(closed_at),
    }
}

/// `issue`, closed as completed by a person at `closed_at`, as a snapshot
/// holds it.
pub fn closed_item(issue: &Issue, closed_at: &str) -> ClosedItem {
    ClosedItem::of_issue(issue, closed_as_completed(closed_at))
}

/// Open pull request #`number` by `author`, closing `closes`, assigned to
/// `assignees`.
pub fn open_pull(number: u64, author: &str, closes: &[u64], assignees: &[&str]) -> Pull {
    Pull {
        number: Number(number),
        title: format!("Pull {number}"),
        body: String::new(),
        author: Login::new(author),
        created_at: at("2026-10-01T09:00:00Z"),
        updated_at: at("2026-10-01T09:00:00Z"),
        base_ref: "main".into(),
        head_ref: format!("{number}-pull"),
        head_sha: "abc123".into(),
        state: PullState::Open { draft: false },
        undone_closes: UndoneCloses::default(),
        closes: closes.iter().copied().map(Number).collect(),
        pushes: vec![],
        mergeability: Mergeability::Unknown,
        rebaseability: Rebaseability::Unknown,
        checks: vec![],
        comments: vec![],
        reviews: vec![],
        threads: vec![],
        labels: vec![],
        labelings: vec![],
        assignees: assignees.iter().map(|a| Login::new(*a)).collect(),
        assignments: vec![],
        review_decision: None,
        review_requests: vec![],
    }
}

/// Pull request #`number` by `author`, merged into `main` at 10:00 on
/// 2026-10-01, closing `closes`.
pub fn merged_pull(number: u64, author: &str, closes: &[u64]) -> MergedPull {
    MergedPull {
        number: Number(number),
        title: format!("Merged {number}"),
        body: String::new(),
        author: Login::new(author),
        merged_at: at("2026-10-01T10:00:00Z"),
        undone_closes: UndoneCloses::default(),
        updated_at: at("2026-10-01T10:00:00Z"),
        base_ref: "main".into(),
        labels: vec![],
        closes: closes.iter().copied().map(Number).collect(),
        files: vec!["src/lib.rs".into()],
        assignees: vec![],
        events: vec![],
        review_requests: vec![],
        reviewers: vec![],
    }
}

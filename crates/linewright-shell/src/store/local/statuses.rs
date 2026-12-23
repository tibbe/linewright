//! GitHub's issue statuses, as the local store models them: the catalog as
//! `GET /repos/{owner}/{repo}/planning-statuses` lists it on 2026-12-15, in
//! which each reason an issue is closed for has exactly one status
//! (<https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/about-issue-statuses>).
//! The statuses are in public preview, and GitHub may add more.

use serde::Serialize;

use linewright_core::domain::IssueCloseReason;
use linewright_core::store::{IssueStatus, StatusCategory};

/// One of the statuses an open issue can have, and nothing else. A new
/// or reopened issue has the default, Backlog, as GitHub gives it
/// (<https://docs.github.com/en/rest/issues/issues#create-an-issue>).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub(super) enum OpenStatus {
    Draft,
    #[default]
    Backlog,
    Todo,
    InProgress,
    InReview,
}

/// A status, by what it says of its issue: open with that status, or
/// closed for that reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Named {
    Open(OpenStatus),
    Closed(IssueCloseReason),
}

/// Every status, in GitHub's order.
const CATALOG: [Named; 8] = [
    Named::Open(OpenStatus::Draft),
    Named::Open(OpenStatus::Backlog),
    Named::Open(OpenStatus::Todo),
    Named::Open(OpenStatus::InProgress),
    Named::Open(OpenStatus::InReview),
    Named::Closed(IssueCloseReason::Completed),
    Named::Closed(IssueCloseReason::NotPlanned),
    Named::Closed(IssueCloseReason::Duplicate),
];

impl Named {
    /// The status, with GitHub's ID, name and category.
    fn status(self) -> IssueStatus {
        let (id, name, category) = match self {
            Named::Open(OpenStatus::Draft) => (0, "Draft", StatusCategory::Backlog),
            Named::Open(OpenStatus::Backlog) => (2, "Backlog", StatusCategory::Backlog),
            Named::Open(OpenStatus::Todo) => (3, "Todo", StatusCategory::Planned),
            Named::Open(OpenStatus::InProgress) => (4, "In progress", StatusCategory::Started),
            Named::Open(OpenStatus::InReview) => (8, "In review", StatusCategory::Started),
            Named::Closed(IssueCloseReason::Completed) => (5, "Done", StatusCategory::Completed),
            Named::Closed(IssueCloseReason::NotPlanned) => {
                (6, "Not planned", StatusCategory::NotPlanned)
            }
            Named::Closed(IssueCloseReason::Duplicate) => {
                (7, "Duplicate", StatusCategory::Duplicate)
            }
        };
        IssueStatus {
            id,
            name: name.to_string(),
            category,
        }
    }
}

/// The catalog, in GitHub's order.
pub(super) fn listed() -> Vec<IssueStatus> {
    CATALOG.into_iter().map(Named::status).collect()
}

/// The status `name`, where the catalog has it.
pub(super) fn named(name: &str) -> Option<Named> {
    CATALOG
        .into_iter()
        .find(|known| known.status().name == name)
}

impl OpenStatus {
    pub(super) fn status(self) -> IssueStatus {
        Named::Open(self).status()
    }
}

/// The status of an issue closed for `reason`.
pub(super) fn closed(reason: IssueCloseReason) -> IssueStatus {
    Named::Closed(reason).status()
}

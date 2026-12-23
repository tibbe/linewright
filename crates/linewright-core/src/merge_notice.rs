//! Whether a skipped merge hands its pull request to a person, and in what
//! words.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::checks::{Settlement, settle};
use crate::domain::{ChecksRead, CommentId};
use crate::git::CommitId;
use crate::outputs::{NotPermitted, Unmergeable};

/// An unmet condition of a merge, as a notice gives it, ordered as notices
/// give them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeReason {
    Draft,
    Conflicting,
    ChangesRequested,
    UnresolvedThreads,
    NotPermitted,
}

impl fmt::Display for NoticeReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            NoticeReason::Draft => "it is a draft",
            NoticeReason::Conflicting => "it conflicts with its base branch",
            NoticeReason::ChangesRequested => "a review requests changes",
            NoticeReason::UnresolvedThreads => "it has unresolved review threads",
            NoticeReason::NotPermitted => "GitHub does not permit merging it",
        })
    }
}

/// The reasons a notice gives: at least one, each once, in order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<NoticeReason>", into = "Vec<NoticeReason>")]
pub struct NoticeReasons(BTreeSet<NoticeReason>);

impl NoticeReasons {
    /// The reasons of `reasons`: `None` where it has none.
    pub fn new(reasons: impl IntoIterator<Item = NoticeReason>) -> Option<NoticeReasons> {
        let reasons: BTreeSet<NoticeReason> = reasons.into_iter().collect();
        (!reasons.is_empty()).then_some(NoticeReasons(reasons))
    }

    /// The notice's comment.
    pub fn text(&self) -> String {
        let reasons: Vec<String> = self.0.iter().map(ToString::to_string).collect();
        format!(
            "Linewright did not merge this pull request: {}.",
            reasons.join("; ")
        )
    }
}

impl TryFrom<Vec<NoticeReason>> for NoticeReasons {
    type Error = &'static str;

    fn try_from(reasons: Vec<NoticeReason>) -> Result<NoticeReasons, Self::Error> {
        NoticeReasons::new(reasons).ok_or("a notice gives at least one reason")
    }
}

impl From<NoticeReasons> for Vec<NoticeReason> {
    fn from(reasons: NoticeReasons) -> Vec<NoticeReason> {
        reasons.0.into_iter().collect()
    }
}

/// The notice that a skipped merge of the head `head` gives, unless
/// Linewright's latest comment is already that notice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub head: CommitId,
    pub reasons: NoticeReasons,
}

/// A notice that a skipped merge may give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Candidate {
    /// It gives the notice whatever the checks on the head.
    Now(Notice),
    /// It gives the notice only once the checks on the head have settled.
    OnceSettled(Notice),
}

impl Candidate {
    /// Whether it needs the checks on the head to tell whether it gives
    /// its notice.
    pub fn waits_for_checks(&self) -> bool {
        matches!(self, Candidate::OnceSettled(_))
    }

    /// The notice it gives where the store shows `checks` of the pull
    /// request's head, or could not read them: a notice once settled only
    /// where they are of its head and have settled.
    pub fn given(self, checks: Option<&ChecksRead>) -> Option<Notice> {
        match self {
            Candidate::Now(notice) => Some(notice),
            Candidate::OnceSettled(notice) => checks
                .is_some_and(|read| {
                    *read.head() == notice.head && matches!(settle(read), Settlement::Settled(_))
                })
                .then_some(notice),
        }
    }
}

/// The notice that a merge skipped for `unmergeable` may give: `None` where
/// the pull request does not fit the output's settings.
pub fn candidate(unmergeable: &Unmergeable) -> Option<Candidate> {
    if unmergeable.setting().is_some() {
        return None;
    }
    let permission = unmergeable.permission().map(|permission| match permission {
        NotPermitted::Draft => NoticeReason::Draft,
        NotPermitted::Behind
        | NotPermitted::Blocked { .. }
        | NotPermitted::Undetermined
        | NotPermitted::HeadMoved => NoticeReason::NotPermitted,
    });
    let conditions = [
        unmergeable.draft().then_some(NoticeReason::Draft),
        unmergeable
            .conflicting()
            .then_some(NoticeReason::Conflicting),
        unmergeable
            .changes_requested_by()
            .map(|_| NoticeReason::ChangesRequested),
        unmergeable
            .unresolved_thread()
            .then_some(NoticeReason::UnresolvedThreads),
        permission,
    ];
    let reasons = NoticeReasons::new(conditions.into_iter().flatten())?;
    let permission_alone = reasons.0.len() == 1 && permission == Some(NoticeReason::NotPermitted);
    let notice = Notice {
        head: CommitId::from(unmergeable.head()),
        reasons,
    };
    Some(if permission_alone {
        Candidate::OnceSettled(notice)
    } else {
        Candidate::Now(notice)
    })
}

/// The notice a skipped merge last posted on a pull request, as the
/// comment `comment`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeNotice {
    pub notice: Notice,
    pub comment: CommentId,
}

/// Whether `notice` is to be posted, where `last` is the notice last posted
/// on the pull request and `latest` is Linewright's latest comment on it as
/// the store shows it: unless `last` is `notice` and is `latest`.
pub fn to_post(notice: &Notice, last: Option<&MergeNotice>, latest: Option<&CommentId>) -> bool {
    !last.is_some_and(|last| last.notice == *notice && Some(&last.comment) == latest)
}

#[cfg(test)]
mod tests;

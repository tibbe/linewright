//! Why a pull request may not be merged: every merge condition it does not
//! meet.

use super::{MergeShown, PullShown, globs_fit};
use crate::domain::{Login, Mergeability, Number, Requirement};
use crate::outputs::names::SettingName;
use crate::outputs::settings::Settings;
use crate::store::json::ReviewState;

/// Every condition of a merge that a pull request does not meet, of its
/// head: at least one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unmergeable {
    number: Number,
    head: String,
    draft: bool,
    /// Whether the pull request itself shows a conflict.
    pull_conflicts: bool,
    changes_requested_by: Option<Login>,
    unresolved_thread: bool,
    setting: Option<UnmetSetting>,
    refused: Option<Refused>,
}

/// Why the store's merge of the head refuses it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Refused {
    Conflicting,
    NotPermitted(NotPermitted),
}

/// The first setting of a merge that a pull request does not meet, in the
/// order `allowed-base-branches`, `allowed-branches`, `required-checks`,
/// `required-approvers`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnmetSetting {
    /// It does not allow the pull request's base branch `base`.
    AllowedBaseBranches { base: String },
    /// It does not allow the pull request's branch `branch`.
    AllowedBranches { branch: String },
    /// The check `check` has not succeeded on the head.
    RequiredChecks { check: String },
    /// None of `approvers` has approved the head.
    RequiredApprovers { approvers: Vec<Login> },
}

/// Why the store does not permit a merge, other than a conflict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotPermitted {
    /// The head is behind its base branch, which requires it up to date.
    Behind,
    /// The base branch's rules require `requires` first, or something they
    /// do not name where it is empty.
    Blocked { requires: Vec<Requirement> },
    /// The store has not determined whether the head can merge.
    Undetermined,
    /// The store determines nothing of a draft's merge.
    Draft,
    /// The store showed the merge of another commit than the head.
    HeadMoved,
}

impl Unmergeable {
    /// The pull request that may not be merged.
    pub fn number(&self) -> Number {
        self.number
    }

    /// The commit at the head of the pull request, which every condition is
    /// of.
    pub fn head(&self) -> &str {
        &self.head
    }

    /// Whether the pull request is a draft.
    pub fn draft(&self) -> bool {
        self.draft
    }

    /// Whether it conflicts with its base branch, as the pull request or the
    /// store's merge of its head shows.
    pub fn conflicting(&self) -> bool {
        self.pull_conflicts || self.refused == Some(Refused::Conflicting)
    }

    /// The author of a review whose latest asks for changes, the first such.
    pub fn changes_requested_by(&self) -> Option<&Login> {
        self.changes_requested_by.as_ref()
    }

    /// Whether a review thread is not resolved.
    pub fn unresolved_thread(&self) -> bool {
        self.unresolved_thread
    }

    /// The first setting of the output that is not met.
    pub fn setting(&self) -> Option<&UnmetSetting> {
        self.setting.as_ref()
    }

    /// Why the store does not permit the merge, where it does not other than
    /// by a conflict.
    pub fn permission(&self) -> Option<&NotPermitted> {
        match &self.refused {
            Some(Refused::NotPermitted(not_permitted)) => Some(not_permitted),
            Some(Refused::Conflicting) | None => None,
        }
    }

    /// The first unmet condition, in words, in the order: draft, a conflict
    /// the pull request shows, a review asking for changes, an unresolved
    /// thread, a setting, then the store's merge.
    pub fn why(&self) -> String {
        let number = self.number;
        if self.draft {
            return format!("{number} is a draft");
        }
        if self.pull_conflicts {
            return format!("{number} conflicts with its base branch");
        }
        if let Some(by) = &self.changes_requested_by {
            return format!("a review of `{by}` asks for changes to {number}");
        }
        if self.unresolved_thread {
            return format!("{number} has a review thread that is not resolved");
        }
        if let Some(setting) = &self.setting {
            return match setting {
                UnmetSetting::AllowedBaseBranches { base } => format!(
                    "`allowed-base-branches` does not allow the base branch `{base}` of {number}"
                ),
                UnmetSetting::AllowedBranches { branch } => {
                    format!("`allowed-branches` does not allow the branch `{branch}` of {number}")
                }
                UnmetSetting::RequiredChecks { check } => {
                    format!("the check `{check}` has not succeeded on the head of {number}")
                }
                UnmetSetting::RequiredApprovers { approvers } => {
                    let named: Vec<String> =
                        approvers.iter().map(|login| format!("`{login}`")).collect();
                    format!(
                        "none of {} has approved the head of {number}",
                        named.join(", ")
                    )
                }
            };
        }
        let Some(refused) = &self.refused else {
            unreachable!("an Unmergeable holds at least one unmet condition");
        };
        let not_permitted = match refused {
            Refused::Conflicting => return format!("{number} conflicts with its base branch"),
            Refused::NotPermitted(not_permitted) => not_permitted,
        };
        match not_permitted {
            NotPermitted::HeadMoved => format!(
                "GitHub has not said whether the head `{}` of {number} can merge",
                self.head
            ),
            NotPermitted::Behind => {
                format!("{number} is behind its base branch, which requires it up to date")
            }
            NotPermitted::Blocked { requires } if requires.is_empty() => {
                format!("GitHub does not permit merging {number} under its base branch's rules")
            }
            NotPermitted::Blocked { requires } => {
                let names: Vec<String> = requires.iter().map(ToString::to_string).collect();
                format!("GitHub requires {} to merge {number}", names.join(" and "))
            }
            NotPermitted::Undetermined | NotPermitted::Draft => {
                format!("GitHub has not said whether {number} can merge")
            }
        }
    }
}

impl PullShown {
    /// Every condition it does not meet for a merge by an output of
    /// `settings`, where the store shows `merge` of it: `None` where it meets
    /// them all.
    pub(super) fn unmergeable(
        &self,
        number: Number,
        settings: &Settings,
        merge: &MergeShown,
    ) -> Option<Unmergeable> {
        let refused = if merge.head == self.head_commit {
            match &merge.mergeability {
                Mergeability::Clean => None,
                Mergeability::Conflicting => Some(Refused::Conflicting),
                Mergeability::Behind => Some(Refused::NotPermitted(NotPermitted::Behind)),
                Mergeability::Blocked { requires } => {
                    Some(Refused::NotPermitted(NotPermitted::Blocked {
                        requires: requires.clone(),
                    }))
                }
                Mergeability::Unknown => Some(Refused::NotPermitted(NotPermitted::Undetermined)),
                Mergeability::Draft => Some(Refused::NotPermitted(NotPermitted::Draft)),
            }
        } else {
            Some(Refused::NotPermitted(NotPermitted::HeadMoved))
        };
        let unmergeable = Unmergeable {
            number,
            head: self.head_commit.clone(),
            draft: self.draft,
            pull_conflicts: self.conflicting == Some(true),
            changes_requested_by: self.changes_requested_by().cloned(),
            unresolved_thread: self.threads.iter().any(|thread| !thread.resolved),
            setting: self.unmet_setting(settings),
            refused,
        };
        let unmet = unmergeable.draft
            || unmergeable.pull_conflicts
            || unmergeable.changes_requested_by.is_some()
            || unmergeable.unresolved_thread
            || unmergeable.setting.is_some()
            || unmergeable.refused.is_some();
        unmet.then_some(unmergeable)
    }

    /// The author of the first review whose author's latest review, other
    /// than a comment, asks for changes.
    fn changes_requested_by(&self) -> Option<&Login> {
        let mut latest: Vec<(&Login, ReviewState)> = Vec::new();
        for (by, state) in &self.reviews {
            if *state == ReviewState::Commented {
                continue;
            }
            match latest
                .iter_mut()
                .find(|(known, _)| known.as_str().eq_ignore_ascii_case(by.as_str()))
            {
                Some(known) => known.1 = *state,
                None => latest.push((by, *state)),
            }
        }
        latest
            .into_iter()
            .find(|(_, state)| *state == ReviewState::ChangesRequested)
            .map(|(by, _)| by)
    }

    /// The first setting of `settings` that it does not meet.
    fn unmet_setting(&self, settings: &Settings) -> Option<UnmetSetting> {
        if !globs_fit(
            settings.branch_globs(SettingName::AllowedBaseBranches),
            &self.base,
        ) {
            return Some(UnmetSetting::AllowedBaseBranches {
                base: self.base.clone(),
            });
        }
        if settings.has(SettingName::AllowedBranches)
            && !globs_fit(
                settings.branch_globs(SettingName::AllowedBranches),
                &self.head,
            )
        {
            return Some(UnmetSetting::AllowedBranches {
                branch: self.head.clone(),
            });
        }
        if let Some(check) = settings
            .texts(SettingName::RequiredChecks)
            .iter()
            .find(|name| !self.checks.passed(name))
        {
            return Some(UnmetSetting::RequiredChecks {
                check: check.clone(),
            });
        }
        let approvers = settings.texts(SettingName::RequiredApprovers);
        if !approvers.is_empty()
            && !self.approvals.iter().any(|approval| {
                approval.commit == self.head_commit
                    && approvers
                        .iter()
                        .any(|login| login.eq_ignore_ascii_case(approval.by.as_str()))
            })
        {
            return Some(UnmetSetting::RequiredApprovers {
                approvers: approvers.iter().map(Login::new).collect(),
            });
        }
        None
    }
}

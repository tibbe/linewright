//! The operations that a pipeline's actions name, with what each reads from
//! a result and what it works on.

use crate::store::json::NonEmpty;

/// An operation of the store, by its name in a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Operation {
    Comment,
    WorkitemCreate,
    WorkitemClose,
    WorkitemLabelAdd,
    WorkitemLabelRemove,
    WorkitemType,
    WorkitemAssign,
    BranchPush,
    PrCreate,
    PrEditBody,
    PrUpdateBranch,
    PrReady,
    PrMerge,
    PrClose,
    PrThreadReply,
    PrRequestReview,
}

impl Operation {
    pub const ALL: [Operation; 16] = [
        Operation::Comment,
        Operation::WorkitemCreate,
        Operation::WorkitemClose,
        Operation::WorkitemLabelAdd,
        Operation::WorkitemLabelRemove,
        Operation::WorkitemType,
        Operation::WorkitemAssign,
        Operation::BranchPush,
        Operation::PrCreate,
        Operation::PrEditBody,
        Operation::PrUpdateBranch,
        Operation::PrReady,
        Operation::PrMerge,
        Operation::PrClose,
        Operation::PrThreadReply,
        Operation::PrRequestReview,
    ];

    /// Its name, such as `pr.create`.
    pub fn name(self) -> &'static str {
        match self {
            Operation::Comment => "comment",
            Operation::WorkitemCreate => "workitem.create",
            Operation::WorkitemClose => "workitem.close",
            Operation::WorkitemLabelAdd => "workitem.label.add",
            Operation::WorkitemLabelRemove => "workitem.label.remove",
            Operation::WorkitemType => "workitem.type",
            Operation::WorkitemAssign => "workitem.assign",
            Operation::BranchPush => "branch.push",
            Operation::PrCreate => "pr.create",
            Operation::PrEditBody => "pr.edit-body",
            Operation::PrUpdateBranch => "pr.update-branch",
            Operation::PrReady => "pr.ready",
            Operation::PrMerge => "pr.merge",
            Operation::PrClose => "pr.close",
            Operation::PrThreadReply => "pr.thread.reply",
            Operation::PrRequestReview => "pr.request-review",
        }
    }

    /// The operation named `name`, or `None` where none is.
    pub fn from_name(name: &str) -> Option<Operation> {
        Operation::ALL.into_iter().find(|op| op.name() == name)
    }

    /// The key of a result that it reads, `None` for one that reads
    /// nothing.
    pub fn reads(self) -> Option<ResultKey> {
        match self {
            Operation::Comment => Some(ResultKey::Comment),
            Operation::WorkitemCreate => Some(ResultKey::Issues),
            Operation::WorkitemType => Some(ResultKey::Type),
            Operation::WorkitemAssign => Some(ResultKey::Assignees),
            Operation::PrCreate => Some(ResultKey::PullRequest),
            Operation::PrEditBody => Some(ResultKey::PullRequestBody),
            Operation::PrThreadReply => Some(ResultKey::Replies),
            Operation::WorkitemClose
            | Operation::WorkitemLabelAdd
            | Operation::WorkitemLabelRemove
            | Operation::BranchPush
            | Operation::PrUpdateBranch
            | Operation::PrReady
            | Operation::PrMerge
            | Operation::PrClose
            | Operation::PrRequestReview => None,
        }
    }

    /// What of its run it works on, `None` for one that needs none of
    /// them, such as filing issues.
    pub fn works_on(self) -> Option<WorksOn> {
        match self {
            Operation::Comment
            | Operation::WorkitemClose
            | Operation::WorkitemLabelAdd
            | Operation::WorkitemLabelRemove
            | Operation::WorkitemAssign => Some(WorksOn::Item),
            Operation::WorkitemType => Some(WorksOn::Issue),
            Operation::BranchPush | Operation::PrCreate => Some(WorksOn::Branch),
            Operation::PrEditBody
            | Operation::PrUpdateBranch
            | Operation::PrReady
            | Operation::PrMerge
            | Operation::PrClose
            | Operation::PrThreadReply
            | Operation::PrRequestReview => Some(WorksOn::Pull),
            Operation::WorkitemCreate => None,
        }
    }
}

impl std::fmt::Display for Operation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// A key of a result that an operation reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ResultKey {
    Comment,
    Issues,
    Type,
    Assignees,
    PullRequest,
    PullRequestBody,
    Replies,
}

impl ResultKey {
    /// Its name in a result, such as `pull_request`.
    pub fn name(self) -> &'static str {
        match self {
            ResultKey::Comment => "comment",
            ResultKey::Issues => "issues",
            ResultKey::Type => "type",
            ResultKey::Assignees => "assignees",
            ResultKey::PullRequest => "pull_request",
            ResultKey::PullRequestBody => "pull_request_body",
            ResultKey::Replies => "replies",
        }
    }
}

/// What of a run an operation works on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorksOn {
    /// The run's item, an issue or a pull request.
    Item,
    /// The run's item, which must be an issue.
    Issue,
    /// The run's branch.
    Branch,
    /// The run's pull request.
    Pull,
}

/// The labels that an action adds or removes, at least one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Labels(NonEmpty<String>);

impl Labels {
    pub fn iter(&self) -> impl Iterator<Item = &String> {
        self.0.iter()
    }
}

/// An operation, with its settings, that a pipeline has Linewright do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Comment,
    WorkitemCreate,
    WorkitemClose,
    LabelAdd(Labels),
    LabelRemove(Labels),
    WorkitemType,
    WorkitemAssign,
    BranchPush,
    PrCreate { draft: bool },
    PrEditBody,
    PrUpdateBranch,
    PrReady,
    PrMerge,
    PrClose,
    PrThreadReply,
    PrRequestReview,
}

impl Action {
    pub fn operation(&self) -> Operation {
        match self {
            Action::Comment => Operation::Comment,
            Action::WorkitemCreate => Operation::WorkitemCreate,
            Action::WorkitemClose => Operation::WorkitemClose,
            Action::LabelAdd(_) => Operation::WorkitemLabelAdd,
            Action::LabelRemove(_) => Operation::WorkitemLabelRemove,
            Action::WorkitemType => Operation::WorkitemType,
            Action::WorkitemAssign => Operation::WorkitemAssign,
            Action::BranchPush => Operation::BranchPush,
            Action::PrCreate { .. } => Operation::PrCreate,
            Action::PrEditBody => Operation::PrEditBody,
            Action::PrUpdateBranch => Operation::PrUpdateBranch,
            Action::PrReady => Operation::PrReady,
            Action::PrMerge => Operation::PrMerge,
            Action::PrClose => Operation::PrClose,
            Action::PrThreadReply => Operation::PrThreadReply,
            Action::PrRequestReview => Operation::PrRequestReview,
        }
    }

    pub fn reads(&self) -> Option<ResultKey> {
        self.operation().reads()
    }

    pub fn works_on(&self) -> Option<WorksOn> {
        self.operation().works_on()
    }
}

/// The settings that an action gives its operation.
pub(super) enum Settings {
    /// The action is the operation's name alone.
    None,
    /// Labels, as a list.
    Labels(Vec<String>),
    /// `pr.create`'s `draft`, given as `true` or `false`.
    Draft(bool),
    /// Settings of another shape.
    Other,
}

/// Why an action cannot be made of an operation and its settings.
pub(super) enum ActionFault {
    TakesNone,
    WithoutLabels,
    PrCreateSettings,
}

impl Operation {
    /// The action of this operation with `settings`.
    pub(super) fn action(self, settings: &Settings) -> Result<Action, ActionFault> {
        let plain = |action| match settings {
            Settings::None => Ok(action),
            Settings::Labels(_) | Settings::Draft(_) | Settings::Other => {
                Err(ActionFault::TakesNone)
            }
        };
        match self {
            Operation::WorkitemLabelAdd => labels(settings).map(Action::LabelAdd),
            Operation::WorkitemLabelRemove => labels(settings).map(Action::LabelRemove),
            Operation::PrCreate => match settings {
                Settings::None => Ok(Action::PrCreate { draft: false }),
                Settings::Draft(draft) => Ok(Action::PrCreate { draft: *draft }),
                Settings::Labels(_) | Settings::Other => Err(ActionFault::PrCreateSettings),
            },
            Operation::Comment => plain(Action::Comment),
            Operation::WorkitemCreate => plain(Action::WorkitemCreate),
            Operation::WorkitemClose => plain(Action::WorkitemClose),
            Operation::WorkitemType => plain(Action::WorkitemType),
            Operation::WorkitemAssign => plain(Action::WorkitemAssign),
            Operation::BranchPush => plain(Action::BranchPush),
            Operation::PrEditBody => plain(Action::PrEditBody),
            Operation::PrUpdateBranch => plain(Action::PrUpdateBranch),
            Operation::PrReady => plain(Action::PrReady),
            Operation::PrMerge => plain(Action::PrMerge),
            Operation::PrClose => plain(Action::PrClose),
            Operation::PrThreadReply => plain(Action::PrThreadReply),
            Operation::PrRequestReview => plain(Action::PrRequestReview),
        }
    }
}

fn labels(settings: &Settings) -> Result<Labels, ActionFault> {
    let Settings::Labels(labels) = settings else {
        return Err(ActionFault::WithoutLabels);
    };
    NonEmpty::from_vec(labels.clone())
        .map(Labels)
        .ok_or(ActionFault::WithoutLabels)
}

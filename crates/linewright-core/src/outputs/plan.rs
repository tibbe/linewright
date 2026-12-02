//! What each output writes: the items that it must fit, and the writes
//! that make it, planned just before it is made.

use std::collections::BTreeMap;
use std::fmt;

use super::asked::{ItemNumber, ItemRef, Output, Requested, TemporaryId, with_numbers};
use super::names::{Needs, OutputName, SettingName};
use super::settings::{Settings, Target};
use crate::domain::{Item, Login, Number};
use crate::store::operations::{FileIssue, OpenPull, RepoFacts, RunFacts, Write};

/// What the outputs of a result made so far that later ones use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Made {
    /// The issues filed, by their `temporary_id`.
    pub filed: BTreeMap<TemporaryId, Number>,
    /// Each issue filed blocked by the `temporary_id` of an issue not yet
    /// filed then, which it is linked to once that one is.
    pub blocked: Vec<(Number, TemporaryId)>,
}

impl Made {
    /// Takes in that `requested` filed the issue `number`.
    pub fn record_filed(&mut self, requested: &Requested, number: Number) {
        let Output::CreateIssue(issue) = &requested.output else {
            return;
        };
        for blocker in &issue.blocked_by {
            if let ItemRef::Temporary(id) = blocker
                && !self.filed.contains_key(id)
            {
                self.blocked.push((number, id.clone()));
            }
        }
        if let Some(id) = &issue.temporary_id {
            self.filed.insert(id.clone(), number);
        }
    }
}

/// What becomes of an output whose push found nothing to push, by its
/// `if-no-changes`: done, with a warning unless `ignore`.
///
/// # Errors
///
/// [`OutputError::NothingToPush`] where it is `error`.
pub fn nothing_to_push(settings: &Settings) -> Result<Option<String>, OutputError> {
    match settings.text(SettingName::IfNoChanges) {
        Some("error") => Err(OutputError::NothingToPush),
        Some("ignore") => Ok(None),
        _ => Ok(Some("there was nothing to push".to_string())),
    }
}

/// Why an output was not made.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "why", rename_all = "kebab-case")]
pub enum OutputError {
    /// The store's error, as it gives it.
    Store { error: String },
    /// The output depends on the output `id`, which did not succeed.
    DidNotSucceed { id: String },
    /// The output names the issue of the `temporary_id` `id`, which was not
    /// filed.
    NotFiled { id: TemporaryId },
    /// The run lacks what the output writes to.
    Lacks { needs: Needs },
    /// There was nothing to push, and `if-no-changes` is `error`.
    NothingToPush,
}

impl fmt::Display for OutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OutputError::Store { error } => f.write_str(error),
            OutputError::DidNotSucceed { id } => write!(f, "`{id}` did not succeed"),
            OutputError::NotFiled { id } => write!(f, "the issue `{id}` was not filed"),
            OutputError::Lacks { needs } => f.write_str(match needs {
                Needs::Item => "the run has no item",
                Needs::Issue => "the run's item is not an issue",
                Needs::Branch => "the run has no branch",
                Needs::Pull => "the run has no pull request",
            }),
            OutputError::NothingToPush => f.write_str("there is nothing to push"),
        }
    }
}

/// What an item must be for an output to be made, from its settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Required {
    pub item: Number,
    /// Labels that it must all have.
    pub labels: Vec<String>,
    /// How its title must start.
    pub title_prefix: Option<String>,
    /// The login of the account that must have opened it.
    pub author: Option<String>,
}

/// An item as [`Required::fits`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemShown {
    pub labels: Vec<String>,
    pub title: String,
    pub author: Login,
}

impl Required {
    /// Why `shown`, its item as the store shows it, does not fit it: `None`
    /// where it fits.
    pub fn fits(&self, shown: &ItemShown) -> Option<String> {
        let item = self.item;
        if let Some(missing) = self.labels.iter().find(|label| {
            !shown
                .labels
                .iter()
                .any(|has| has.eq_ignore_ascii_case(label))
        }) {
            return Some(format!("{item} does not have the label `{missing}`"));
        }
        if let Some(prefix) = &self.title_prefix
            && !shown.title.starts_with(prefix.as_str())
        {
            return Some(format!(
                "the title of {item} does not start with `{prefix}`"
            ));
        }
        if let Some(author) = &self.author
            && !shown.author.as_str().eq_ignore_ascii_case(author)
        {
            return Some(format!("{item} was not opened by `{author}`"));
        }
        None
    }
}

/// What the items that `requested` writes to must be, by `settings`.
///
/// # Errors
///
/// Where the item that it writes to cannot be told.
pub fn requirements(
    requested: &Requested,
    settings: &Settings,
    run: &RunFacts,
    made: &Made,
) -> Result<Vec<Required>, OutputError> {
    let required = |item: Number, labels: SettingName, prefix: SettingName| Required {
        item,
        labels: settings.texts(labels).to_vec(),
        title_prefix: settings.text(prefix).map(str::to_string),
        author: settings
            .text(SettingName::RequiredAuthor)
            .map(str::to_string),
    };
    let all = match &requested.output {
        Output::CreateIssue(_) | Output::CreatePullRequest(_) => vec![],
        Output::LinkSubIssue(link) => {
            let (parent, sub) = link_of(link, settings, run, made)?;
            vec![
                required(
                    parent,
                    SettingName::ParentRequiredLabels,
                    SettingName::ParentTitlePrefix,
                ),
                required(
                    sub,
                    SettingName::SubRequiredLabels,
                    SettingName::SubTitlePrefix,
                ),
            ]
        }
        other @ (Output::AddComment(_)
        | Output::AddLabels(_)
        | Output::RemoveLabels(_)
        | Output::PushToPullRequestBranch(_)
        | Output::MarkPullRequestAsReadyForReview(_)) => {
            let item = item_of(other, settings, run, made)?;
            vec![required(
                item,
                SettingName::RequiredLabels,
                SettingName::RequiredTitlePrefix,
            )]
        }
    };
    Ok(all
        .into_iter()
        .filter(|one| !one.labels.is_empty() || one.title_prefix.is_some() || one.author.is_some())
        .collect())
}

/// The writes that make `requested`, in order, with `settings`.
///
/// # Errors
///
/// Where the item that it writes to cannot be told, or the run lacks it.
pub fn plan(
    requested: &Requested,
    settings: &Settings,
    run: &RunFacts,
    repo: &RepoFacts,
    made: &Made,
) -> Result<Vec<Write>, OutputError> {
    let text = |text: &str| with_numbers(text, &made.filed);
    let writes = match &requested.output {
        Output::CreateIssue(issue) => {
            let mut names: Vec<String> = issue.labels.clone();
            names.extend(settings.texts(SettingName::Labels).iter().cloned());
            let mut labels: Vec<_> = Vec::new();
            for name in &names {
                if !labels
                    .iter()
                    .any(|label: &crate::store::operations::Label| &label.name == name)
                {
                    labels.push(repo.label(name, false));
                }
            }
            if let Some(required) = &repo.required_label
                && !names.contains(required)
            {
                labels.push(repo.label(required, true));
            }
            let mut blocked_by = Vec::new();
            for blocker in &issue.blocked_by {
                match blocker {
                    ItemRef::Number(number) => blocked_by.push(*number),
                    ItemRef::Temporary(id) => blocked_by.extend(made.filed.get(id)),
                }
            }
            vec![Write::FileIssue(FileIssue {
                temporary_id: issue.temporary_id.clone(),
                title: format!(
                    "{}{}",
                    settings.text(SettingName::TitlePrefix).unwrap_or_default(),
                    issue.title
                ),
                body: text(&issue.body),
                labels,
                assignees: settings
                    .texts(SettingName::Assignees)
                    .iter()
                    .map(|login| Login::new(login.strip_prefix('@').unwrap_or(login)))
                    .collect(),
                fields: issue.fields.clone(),
                blocked_by,
                blocks: match &issue.temporary_id {
                    Some(id) => made
                        .blocked
                        .iter()
                        .filter(|(_, blocker)| blocker == id)
                        .map(|(blocked, _)| *blocked)
                        .collect(),
                    None => vec![],
                },
            })]
        }
        Output::LinkSubIssue(link) => {
            let (parent, sub) = link_of(link, settings, run, made)?;
            vec![Write::LinkSubIssue { parent, sub }]
        }
        Output::AddComment(comment) => match &comment.comment_id {
            Some(id)
                if settings.target() == Target::Any
                    && settings
                        .texts(SettingName::AllowsCommentIds)
                        .contains(&id.0) =>
            {
                vec![Write::EditComment {
                    comment: id.0.clone(),
                    body: text(&comment.body),
                }]
            }
            _ => vec![Write::Comment {
                on: item_of(&requested.output, settings, run, made)?,
                body: text(&comment.body),
            }],
        },
        Output::AddLabels(given) => {
            let on = item_of(&requested.output, settings, run, made)?;
            let create = settings.flag(SettingName::CreateIfMissing);
            given
                .labels
                .iter()
                .map(|name| Write::AddLabel {
                    on,
                    label: repo.label(name, create),
                })
                .collect()
        }
        Output::RemoveLabels(given) => {
            let on = item_of(&requested.output, settings, run, made)?;
            given
                .labels
                .iter()
                .map(|label| Write::RemoveLabel {
                    on,
                    label: label.clone(),
                })
                .collect()
        }
        Output::CreatePullRequest(pull) => {
            let branch = run.branch.clone().ok_or(OutputError::Lacks {
                needs: Needs::Branch,
            })?;
            let mut names: Vec<String> = pull.labels.clone();
            for name in settings.texts(SettingName::Labels) {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
            let mut labels: Vec<_> = names.iter().map(|name| repo.label(name, false)).collect();
            if let Some(required) = &repo.required_label
                && !names.contains(required)
            {
                labels.push(repo.label(required, true));
            }
            let mut body = text(&pull.body);
            if settings.flag(SettingName::AutoCloseIssue)
                && let Some(Item::Issue(issue)) = run.item
            {
                body = format!("{}\n\nFixes {issue}", body.trim_end());
            }
            vec![
                Write::Push {
                    branch: branch.clone(),
                    base: Some(repo.default_branch.clone()),
                },
                Write::OpenPull(OpenPull {
                    branch,
                    title: format!(
                        "{}{}",
                        settings.text(SettingName::TitlePrefix).unwrap_or_default(),
                        pull.title
                    ),
                    body,
                    draft: settings.flag(SettingName::Draft),
                    labels,
                    reviewers: settings
                        .texts(SettingName::Reviewers)
                        .iter()
                        .map(|login| Login::new(login.strip_prefix('@').unwrap_or(login)))
                        .collect(),
                }),
            ]
        }
        Output::PushToPullRequestBranch(_) => {
            let pull = item_of(&requested.output, settings, run, made)?;
            match (run.pull, &run.branch) {
                (Some(own), Some(branch)) if own == pull => vec![Write::Push {
                    branch: branch.clone(),
                    base: None,
                }],
                _ => vec![Write::PushToPull { pull }],
            }
        }
        Output::MarkPullRequestAsReadyForReview(ready) => {
            let pull = item_of(&requested.output, settings, run, made)?;
            vec![
                Write::Ready { pull },
                Write::Comment {
                    on: pull,
                    body: text(&ready.reason),
                },
            ]
        }
    };
    Ok(writes)
}

/// The item that `output` writes to, by its `target`.
fn item_of(
    output: &Output,
    settings: &Settings,
    run: &RunFacts,
    made: &Made,
) -> Result<Number, OutputError> {
    let given: Option<ItemRef> = match output {
        Output::AddComment(comment) => comment.item_number.map(|ItemNumber(n)| ItemRef::Number(n)),
        Output::AddLabels(labels) | Output::RemoveLabels(labels) => labels.item_number.clone(),
        Output::PushToPullRequestBranch(push) => push
            .pull_request_number
            .map(|ItemNumber(n)| ItemRef::Number(n)),
        Output::MarkPullRequestAsReadyForReview(ready) => ready
            .pull_request_number
            .map(|ItemNumber(n)| ItemRef::Number(n)),
        Output::CreateIssue(_) | Output::LinkSubIssue(_) | Output::CreatePullRequest(_) => None,
    };
    let needs = output.name().writes_to().unwrap_or(Needs::Item);
    target(settings.target(), given.as_ref(), needs, run, made)
}

/// The parent and the sub-issue of `link`.
fn link_of(
    link: &super::asked::LinkSubIssue,
    settings: &Settings,
    run: &RunFacts,
    made: &Made,
) -> Result<(Number, Number), OutputError> {
    let parent = target(
        settings.target(),
        Some(&link.parent_issue_number),
        Needs::Issue,
        run,
        made,
    )?;
    let sub = resolved(&link.sub_issue_number, made)?;
    Ok((parent, sub))
}

/// The item that `target` names, where the agent gives `given` and the
/// output writes to `needs` of its run.
fn target(
    target: Target,
    given: Option<&ItemRef>,
    needs: Needs,
    run: &RunFacts,
    made: &Made,
) -> Result<Number, OutputError> {
    match target {
        Target::Number(number) => Ok(number),
        Target::Any => match given {
            Some(item) => resolved(item, made),
            None => triggering(needs, run),
        },
        Target::Triggering => triggering(needs, run),
    }
}

fn triggering(needs: Needs, run: &RunFacts) -> Result<Number, OutputError> {
    let lacks = || OutputError::Lacks { needs };
    match needs {
        Needs::Item => run.item.map(Item::number).ok_or_else(lacks),
        Needs::Issue => match run.item {
            Some(Item::Issue(number)) => Ok(number),
            Some(Item::Pull(_)) | None => Err(lacks()),
        },
        Needs::Pull | Needs::Branch => run.pull.ok_or_else(lacks),
    }
}

fn resolved(item: &ItemRef, made: &Made) -> Result<Number, OutputError> {
    match item {
        ItemRef::Number(number) => Ok(*number),
        ItemRef::Temporary(id) => made
            .filed
            .get(id)
            .copied()
            .ok_or_else(|| OutputError::NotFiled { id: id.clone() }),
    }
}

impl OutputName {
    /// What of its run an output with `settings` writes to, `None` where
    /// its run need have none of them.
    pub fn needs(self, settings: &Settings) -> Option<Needs> {
        match (self, settings.target()) {
            (OutputName::CreatePullRequest, _) => Some(Needs::Branch),
            (_, Target::Triggering) => self.writes_to(),
            (_, Target::Any | Target::Number(_)) => None,
        }
    }
}

//! The store's values as JSON, as the store's schemas define them, with
//! their keys in the order in which their schemas list them.

use std::num::NonZeroU32;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use url::Url;

use crate::checks::{Check, CheckState, CommitChecks, JobId, NonBlank};
use crate::domain::{Login, Number, Timestamp};
use crate::git::CommitId;
use crate::workflow_run::AttemptConclusion;

/// A value of the store that [`render`] writes.
pub trait StoreJson: Serialize {}

impl StoreJson for ItemJson {}
impl StoreJson for IssueJson {}
impl StoreJson for PullJson {}
impl StoreJson for EventJson {}

/// `value` as JSON with an indent of two spaces, its keys in the order in
/// which its schema lists them, and nothing around it.
pub fn render(value: &impl StoreJson) -> String {
    serde_json::to_string_pretty(value).expect("the store's values have only string keys")
}

/// At least one `T`, as a JSON array.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NonEmpty<T> {
    first: T,
    rest: Vec<T>,
}

impl<T> NonEmpty<T> {
    pub fn new(first: T, rest: Vec<T>) -> NonEmpty<T> {
        NonEmpty { first, rest }
    }

    /// The values of `values`, or `None` where it has none.
    pub fn from_vec(values: Vec<T>) -> Option<NonEmpty<T>> {
        let mut values = values.into_iter();
        let first = values.next()?;
        Some(NonEmpty::new(first, values.collect()))
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        std::iter::once(&self.first).chain(&self.rest)
    }

    /// Its values, in order.
    pub fn into_vec(self) -> Vec<T> {
        let mut values = vec![self.first];
        values.extend(self.rest);
        values
    }

    /// What `f` makes of each value, in the same order.
    pub fn map<U>(&self, f: impl Fn(&T) -> U) -> NonEmpty<U> {
        NonEmpty::new(f(&self.first), self.rest.iter().map(f).collect())
    }
}

impl<T: Serialize> Serialize for NonEmpty<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for NonEmpty<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<NonEmpty<T>, D::Error> {
        NonEmpty::from_vec(Vec::deserialize(deserializer)?)
            .ok_or_else(|| serde::de::Error::invalid_length(0, &"at least one"))
    }
}

/// What a run holds: its issue, its pull request, both or neither.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ItemJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<IssueJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<PullJson>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IssueState {
    Open,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IssueJson {
    pub number: Number,
    pub url: String,
    pub state: IssueState,
    pub title: String,
    pub body: String,
    pub author: Login,
    pub labels: Vec<String>,
    /// The number of the issue that it is a sub-issue of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<Number>,
    /// Oldest first.
    pub comments: Vec<CommentJson>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentJson {
    pub id: String,
    pub url: String,
    pub author: Login,
    pub body: String,
    pub created_at: Timestamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PullState {
    Open,
    Merged,
    /// Closed without a merge.
    Closed,
}

/// A pull request's fields other than its head commit and its checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullFieldsJson {
    pub number: Number,
    pub url: String,
    pub state: PullState,
    pub is_draft: bool,
    pub title: String,
    pub body: String,
    pub author: Login,
    /// The branch that it is opened from.
    pub head: String,
    /// The branch that it is to merge into.
    pub base: String,
    /// Oldest first.
    pub comments: Vec<CommentJson>,
    /// Oldest first.
    pub reviews: Vec<ReviewJson>,
    /// Those that are not resolved.
    pub threads: Vec<ThreadJson>,
}

/// A pull request, with the checks on the commit its fields' head branch was
/// at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullJson {
    fields: PullFieldsJson,
    head_commit: CommitId,
    checks: Vec<CheckJson>,
}

impl PullJson {
    /// The pull request of `fields`, whose head commit is the one `checks`
    /// are on.
    pub fn new(fields: PullFieldsJson, checks: &CommitChecks) -> PullJson {
        PullJson {
            fields,
            head_commit: checks.commit().clone(),
            checks: checks.iter().map(CheckJson::from).collect(),
        }
    }
}

impl Serialize for PullJson {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct as _;

        let PullFieldsJson {
            number,
            url,
            state,
            is_draft,
            title,
            body,
            author,
            head,
            base,
            comments,
            reviews,
            threads,
        } = &self.fields;
        let mut pull = serializer.serialize_struct("PullJson", 14)?;
        pull.serialize_field("number", number)?;
        pull.serialize_field("url", url)?;
        pull.serialize_field("state", state)?;
        pull.serialize_field("is_draft", is_draft)?;
        pull.serialize_field("title", title)?;
        pull.serialize_field("body", body)?;
        pull.serialize_field("author", author)?;
        pull.serialize_field("head", head)?;
        pull.serialize_field("base", base)?;
        pull.serialize_field("head_commit", &self.head_commit)?;
        pull.serialize_field("comments", comments)?;
        pull.serialize_field("reviews", reviews)?;
        pull.serialize_field("threads", threads)?;
        pull.serialize_field("checks", &self.checks)?;
        pull.end()
    }
}

/// A check on a pull request's head commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CheckJson {
    name: NonBlank,
    state: CheckState,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<NonBlank>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<Url>,
    /// The GitHub Actions job that reported it.
    #[serde(skip_serializing_if = "Option::is_none")]
    job: Option<JobId>,
}

impl From<&Check> for CheckJson {
    fn from(check: &Check) -> CheckJson {
        CheckJson {
            name: check.name.clone(),
            state: check.state,
            description: check.description.clone(),
            url: check.url.clone(),
            job: check.reporter.job(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    Approved,
    ChangesRequested,
    Commented,
}

impl ReviewState {
    /// The state named `name`, as a filter gives it, such as
    /// `changes_requested`.
    pub fn from_name(name: &str) -> Option<ReviewState> {
        match name {
            "approved" => Some(ReviewState::Approved),
            "changes_requested" => Some(ReviewState::ChangesRequested),
            "commented" => Some(ReviewState::Commented),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewJson {
    pub id: String,
    pub author: Login,
    pub state: ReviewState,
    /// Empty where the review has no text of its own.
    pub body: String,
    pub created_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadJson {
    pub id: String,
    pub path: String,
    /// `None` for a thread on the whole file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<NonZeroU32>,
    pub outdated: bool,
    /// Oldest first.
    pub comments: NonEmpty<CommentJson>,
}

/// What started a run, as `{{event}}` gives it: the event's name, who
/// caused it, and what identifies the event's commit, workflow run or
/// schedule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum EventJson {
    IssueCreated {
        actor: Login,
    },
    IssueLabeled {
        /// The label that the event adds.
        label: String,
        actor: Login,
    },
    IssueAssigned {
        actor: Login,
    },
    IssueCommented {
        actor: Login,
    },
    IssueMentioned {
        actor: Login,
    },
    IssueClosed {
        actor: Login,
    },
    PullRequestOpened {
        actor: Login,
    },
    PullRequestReady {
        actor: Login,
    },
    PullRequestReopened {
        actor: Login,
    },
    PullRequestSynchronized {
        actor: Login,
    },
    PullRequestLabeled {
        /// The label that the event adds.
        label: String,
        actor: Login,
    },
    PullRequestClosed {
        actor: Login,
    },
    PullRequestMerged {
        actor: Login,
    },
    PullRequestEnqueued {
        actor: Login,
    },
    PullRequestDequeued {
        actor: Login,
    },
    PullRequestAssigned {
        actor: Login,
    },
    PullRequestCommented {
        actor: Login,
    },
    PullRequestMentioned {
        actor: Login,
    },
    PullRequestReviewRequested {
        actor: Login,
    },
    PullRequestReviewSubmitted {
        actor: Login,
    },
    PullRequestConflicted,
    PullRequestChecksCompleted(ChecksCompletedJson),
    Push(PushJson),
    CheckSuiteCompleted(CheckSuiteJson),
    WorkflowRunCompleted(WorkflowRunJson),
    CommitStatus(CommitStatusJson),
    CronFired {
        /// The entry's cron expression.
        schedule: String,
        /// The time that the schedule gave.
        time: Timestamp,
    },
}

impl EventJson {
    /// Who caused it: `None` for a conflict, settled checks and a time of a
    /// schedule.
    pub fn actor(&self) -> Option<&Login> {
        match self {
            EventJson::IssueCreated { actor }
            | EventJson::IssueLabeled { actor, .. }
            | EventJson::IssueAssigned { actor }
            | EventJson::IssueCommented { actor }
            | EventJson::IssueMentioned { actor }
            | EventJson::IssueClosed { actor }
            | EventJson::PullRequestOpened { actor }
            | EventJson::PullRequestReady { actor }
            | EventJson::PullRequestReopened { actor }
            | EventJson::PullRequestSynchronized { actor }
            | EventJson::PullRequestLabeled { actor, .. }
            | EventJson::PullRequestClosed { actor }
            | EventJson::PullRequestMerged { actor }
            | EventJson::PullRequestEnqueued { actor }
            | EventJson::PullRequestDequeued { actor }
            | EventJson::PullRequestAssigned { actor }
            | EventJson::PullRequestCommented { actor }
            | EventJson::PullRequestMentioned { actor }
            | EventJson::PullRequestReviewRequested { actor }
            | EventJson::PullRequestReviewSubmitted { actor }
            | EventJson::Push(PushJson { actor, .. })
            | EventJson::CheckSuiteCompleted(CheckSuiteJson { actor, .. })
            | EventJson::WorkflowRunCompleted(WorkflowRunJson { actor, .. })
            | EventJson::CommitStatus(CommitStatusJson { actor, .. }) => Some(actor),
            EventJson::PullRequestConflicted
            | EventJson::PullRequestChecksCompleted(_)
            | EventJson::CronFired { .. } => None,
        }
    }

    /// The label that a label event adds.
    pub fn added_label(&self) -> Option<&str> {
        if let EventJson::IssueLabeled { label, .. } | EventJson::PullRequestLabeled { label, .. } =
            self
        {
            Some(label)
        } else {
            None
        }
    }
}

/// The checks on a pull request's head commit, settled: the commit, how
/// they concluded and the checks that failed, sorted by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksCompletedJson {
    commit: CommitId,
    conclusion: ChecksConclusion,
    failed_checks: Vec<FailedCheckJson>,
}

impl ChecksCompletedJson {
    /// The checks on `commit`, none of which failed.
    pub fn success(commit: CommitId) -> ChecksCompletedJson {
        ChecksCompletedJson {
            commit,
            conclusion: ChecksConclusion::Success,
            failed_checks: vec![],
        }
    }

    /// The checks on `commit`, of which `failed` failed, in that order.
    pub fn failure(commit: CommitId, failed: NonEmpty<FailedCheckJson>) -> ChecksCompletedJson {
        ChecksCompletedJson {
            commit,
            conclusion: ChecksConclusion::Failure,
            failed_checks: failed.into_vec(),
        }
    }

    pub fn commit(&self) -> &CommitId {
        &self.commit
    }

    pub fn conclusion(&self) -> ChecksConclusion {
        self.conclusion
    }
}

/// How the settled checks on a commit concluded: `failure` where one
/// failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChecksConclusion {
    Success,
    Failure,
}

impl ChecksConclusion {
    pub const ALL: [ChecksConclusion; 2] = [ChecksConclusion::Success, ChecksConclusion::Failure];

    /// The conclusion named `name`, such as `failure`.
    pub fn from_name(name: &str) -> Option<ChecksConclusion> {
        ChecksConclusion::ALL
            .into_iter()
            .find(|conclusion| conclusion.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            ChecksConclusion::Success => "success",
            ChecksConclusion::Failure => "failure",
        }
    }
}

/// A failed check on a pull request's head commit, with the excerpt of its
/// job's log where there is one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedCheckJson {
    name: NonBlank,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<NonBlank>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<Url>,
    /// The GitHub Actions job that reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    job: Option<JobId>,
    /// The excerpt of its job's log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    log: Option<String>,
}

impl FailedCheckJson {
    /// `check`, which failed, with `log`, the excerpt of its job's log.
    pub fn new(check: &Check, log: Option<String>) -> FailedCheckJson {
        FailedCheckJson {
            name: check.name.clone(),
            description: check.description.clone(),
            url: check.url.clone(),
            job: check.job(),
            log,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushJson {
    pub branch: String,
    /// The branch's head after the push.
    pub commit: String,
    pub actor: Login,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckSuiteJson {
    pub conclusion: AttemptConclusion,
    pub commit: String,
    /// `None` where it has no head branch, as for a fork's commit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub actor: Login,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitStatusJson {
    pub state: StatusState,
    /// The status's name, such as `ci/build`.
    pub context: String,
    pub commit: String,
    pub actor: Login,
}

/// The state of a commit status that is an event: one that is no longer
/// pending.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusState {
    Success,
    Failure,
    Error,
}

impl StatusState {
    /// The state named `name`, whatever its case, such as `failure`.
    pub fn from_name(name: &str) -> Option<StatusState> {
        [
            StatusState::Success,
            StatusState::Failure,
            StatusState::Error,
        ]
        .into_iter()
        .find(|state| state.name().eq_ignore_ascii_case(name))
    }

    pub fn name(self) -> &'static str {
        match self {
            StatusState::Success => "success",
            StatusState::Failure => "failure",
            StatusState::Error => "error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRunJson {
    pub workflow: String,
    pub attempt: NonZeroU32,
    pub conclusion: AttemptConclusion,
    pub commit: String,
    pub url: String,
    /// `None` for a workflow run of a fork's commit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Who caused the attempt.
    pub actor: Login,
}

#[cfg(test)]
mod tests {
    use std::fmt;

    use chrono::TimeZone as _;
    use serde::de::{MapAccess, SeqAccess, Visitor};
    use serde_json::{Value, json};

    use super::*;
    use crate::checks::{AppId, CheckRun, Reporter, WorkflowId};
    use crate::store::schemas;
    use crate::workflow_run::Conclusion;

    /// JSON with each object's keys in the order in which they are written.
    #[derive(Clone, Debug)]
    enum Ordered {
        Object(Vec<(String, Ordered)>),
        Array(Vec<Ordered>),
        Scalar(Value),
    }

    impl Ordered {
        fn get(&self, key: &str) -> Option<&Ordered> {
            match self {
                Ordered::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
                Ordered::Array(_) | Ordered::Scalar(_) => None,
            }
        }

        fn str(&self, key: &str) -> Option<&str> {
            match self.get(key)? {
                Ordered::Scalar(value) => value.as_str(),
                Ordered::Object(_) | Ordered::Array(_) => None,
            }
        }
    }

    impl<'de> Deserialize<'de> for Ordered {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Ordered, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = Ordered;
                fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                    f.write_str("JSON")
                }
                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Ordered, A::Error> {
                    let mut entries = vec![];
                    while let Some(entry) = map.next_entry()? {
                        entries.push(entry);
                    }
                    Ok(Ordered::Object(entries))
                }
                fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Ordered, A::Error> {
                    let mut items = vec![];
                    while let Some(item) = seq.next_element()? {
                        items.push(item);
                    }
                    Ok(Ordered::Array(items))
                }
                fn visit_bool<E>(self, v: bool) -> Result<Ordered, E> {
                    Ok(Ordered::Scalar(v.into()))
                }
                fn visit_i64<E>(self, v: i64) -> Result<Ordered, E> {
                    Ok(Ordered::Scalar(v.into()))
                }
                fn visit_u64<E>(self, v: u64) -> Result<Ordered, E> {
                    Ok(Ordered::Scalar(v.into()))
                }
                fn visit_f64<E>(self, v: f64) -> Result<Ordered, E> {
                    Ok(Ordered::Scalar(v.into()))
                }
                fn visit_str<E>(self, v: &str) -> Result<Ordered, E> {
                    Ok(Ordered::Scalar(v.into()))
                }
                fn visit_unit<E>(self) -> Result<Ordered, E> {
                    Ok(Ordered::Scalar(Value::Null))
                }
            }
            d.deserialize_any(V)
        }
    }

    /// The schema that `reference` names, relative to the store's schema
    /// `base`, with the ID of the store's schema that holds it.
    fn resolve(base: &str, reference: &str) -> (String, Ordered) {
        let (id, pointer) = reference.split_once('#').unwrap_or((reference, ""));
        let id = if id.is_empty() { base } else { id };
        let text = schemas::SCHEMAS
            .iter()
            .find_map(|(known, text)| (*known == id).then_some(*text))
            .unwrap_or_else(|| panic!("no store schema {id}"));
        let mut schema: Ordered = serde_json::from_str(text).unwrap();
        for part in pointer.split('/').filter(|p| !p.is_empty()) {
            schema = schema
                .get(part)
                .unwrap_or_else(|| panic!("{reference}"))
                .clone();
        }
        (id.to_string(), schema)
    }

    /// Asserts that each object in `rendered` has its keys in the order in
    /// which the store's schema `id`, followed through its `$ref`s, lists
    /// them.
    fn assert_schema_order(rendered: &str, id: &str) {
        let (base, schema) = resolve(id, id);
        let value: Ordered = serde_json::from_str(rendered).unwrap();
        follow(&base, &schema, &value, "");
    }

    fn follow(base: &str, schema: &Ordered, value: &Ordered, at: &str) {
        if let Some(reference) = schema.str("$ref") {
            let (base, target) = resolve(base, reference);
            return follow(&base, &target, value, at);
        }
        if let Some(Ordered::Array(shapes)) = schema.get("oneOf") {
            let event = value.get("event");
            let shape = shapes
                .iter()
                .map(|shape| match shape.str("$ref") {
                    Some(reference) => resolve(base, reference),
                    None => (base.to_string(), shape.clone()),
                })
                .find(|(_, shape)| {
                    let constant = shape.get("properties").and_then(|p| p.get("event"));
                    match (constant.and_then(|c| c.get("const")), event) {
                        (Some(Ordered::Scalar(c)), Some(Ordered::Scalar(e))) => c == e,
                        _ => false,
                    }
                })
                .unwrap_or_else(|| panic!("{at}: no shape of the schema's oneOf"));
            return follow(&shape.0, &shape.1, value, at);
        }
        match value {
            Ordered::Object(entries) => {
                let Some(Ordered::Object(properties)) = schema.get("properties") else {
                    panic!("{at}: an object where the schema lists no properties");
                };
                let order: Vec<&str> = properties.iter().map(|(k, _)| k.as_str()).collect();
                let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
                let in_order: Vec<&str> =
                    order.iter().copied().filter(|k| keys.contains(k)).collect();
                assert_eq!(keys, in_order, "{at}: the schema's order is {order:?}");
                for (key, child) in entries {
                    let property = schema.get("properties").unwrap().get(key).unwrap();
                    follow(base, property, child, &format!("{at}/{key}"));
                }
            }
            Ordered::Array(items) => {
                let each = schema
                    .get("items")
                    .unwrap_or_else(|| panic!("{at}: an array where the schema has no items"));
                for (n, item) in items.iter().enumerate() {
                    follow(base, each, item, &format!("{at}/{n}"));
                }
            }
            Ordered::Scalar(_) => {}
        }
    }

    fn assert_valid(rendered: &str, id: &str) {
        let validator = schemas::validator(&json!({"$ref": id})).unwrap();
        let value: Value = serde_json::from_str(rendered).unwrap();
        let errors: Vec<String> = validator
            .iter_errors(&value)
            .map(|e| format!("{}: {e}", e.instance_path().as_str()))
            .collect();
        assert!(errors.is_empty(), "{errors:?}\n{rendered}");
    }

    fn at(hour: u32, minute: u32) -> Timestamp {
        chrono::Utc
            .with_ymd_and_hms(2026, 12, 1, hour, minute, 0)
            .unwrap()
    }

    fn comment(id: &str, author: &str, body: &str, time: Timestamp) -> CommentJson {
        CommentJson {
            id: id.into(),
            url: format!("https://github.com/owner/widgets/issues/42#issuecomment-{id}"),
            author: Login::new(author),
            body: body.into(),
            created_at: time,
        }
    }

    fn issue() -> IssueJson {
        IssueJson {
            number: Number(42),
            url: "https://github.com/owner/widgets/issues/42".into(),
            state: IssueState::Open,
            title: "Export fails".into(),
            body: "Exporting a large report fails.".into(),
            author: Login::new("alice"),
            labels: vec!["bug".into(), "ready-for-agent".into()],
            parent: Some(Number(40)),
            comments: vec![
                comment("1", "bob", "It fails for me too.", at(9, 0)),
                comment("2", "alice", "Over 10 MB.", at(9, 30)),
            ],
        }
    }

    fn review(id: &str, state: ReviewState, body: &str) -> ReviewJson {
        ReviewJson {
            id: id.into(),
            author: Login::new("carol"),
            state,
            body: body.into(),
            created_at: at(11, 0),
        }
    }

    fn thread(id: &str, line: Option<u32>) -> ThreadJson {
        ThreadJson {
            id: id.into(),
            path: "src/export.rs".into(),
            line: line.and_then(NonZeroU32::new),
            outdated: false,
            comments: NonEmpty::new(
                comment("10", "carol", "Stream this.", at(11, 0)),
                vec![comment("11", "linewright", "Done.", at(12, 0))],
            ),
        }
    }

    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

    fn fields() -> PullFieldsJson {
        PullFieldsJson {
            number: Number(50),
            url: "https://github.com/owner/widgets/pull/50".into(),
            state: PullState::Open,
            is_draft: true,
            title: "Stream the export".into(),
            body: "It streams the report.".into(),
            author: Login::new("linewright"),
            head: "linewright/42-export-fails".into(),
            base: "main".into(),
            comments: vec![comment("3", "bob", "Thanks!", at(10, 0))],
            reviews: vec![
                review("R1", ReviewState::ChangesRequested, "A few things."),
                review("R2", ReviewState::Approved, ""),
            ],
            threads: vec![thread("T1", Some(12)), thread("T2", None)],
        }
    }

    fn pull() -> PullJson {
        PullJson::new(fields(), &CommitChecks::from_runs(HEAD.into(), []))
    }

    fn run(id: u64, name: &str, reporter: Reporter, state: CheckState) -> CheckRun {
        CheckRun {
            id,
            check: Check {
                name: NonBlank::new(name).unwrap(),
                reporter,
                state,
                description: None,
                url: None,
            },
        }
    }

    #[test_log::test]
    fn an_issue_with_comments_and_a_parent_renders_in_its_schemas_order() {
        let rendered = render(&issue());

        assert_eq!(
            rendered,
            r#"{
  "number": 42,
  "url": "https://github.com/owner/widgets/issues/42",
  "state": "open",
  "title": "Export fails",
  "body": "Exporting a large report fails.",
  "author": "alice",
  "labels": [
    "bug",
    "ready-for-agent"
  ],
  "parent": 40,
  "comments": [
    {
      "id": "1",
      "url": "https://github.com/owner/widgets/issues/42#issuecomment-1",
      "author": "bob",
      "body": "It fails for me too.",
      "created_at": "2026-12-01T09:00:00Z"
    },
    {
      "id": "2",
      "url": "https://github.com/owner/widgets/issues/42#issuecomment-2",
      "author": "alice",
      "body": "Over 10 MB.",
      "created_at": "2026-12-01T09:30:00Z"
    }
  ]
}"#
        );
        assert_valid(&rendered, schemas::ISSUE);
        assert_schema_order(&rendered, schemas::ISSUE);
    }

    #[test_log::test]
    fn an_issue_without_a_parent_leaves_the_key_out() {
        let rendered = render(&IssueJson {
            parent: None,
            state: IssueState::Closed,
            comments: vec![],
            ..issue()
        });

        assert!(!rendered.contains("\"parent\""), "{rendered}");
        assert!(rendered.contains("\"state\": \"closed\""), "{rendered}");
        assert_valid(&rendered, schemas::ISSUE);
    }

    #[test_log::test]
    fn a_pull_request_with_reviews_and_threads_renders_in_its_schemas_order() {
        let rendered = render(&pull());

        assert_eq!(
            rendered.lines().take(13).collect::<Vec<_>>().join("\n"),
            r#"{
  "number": 50,
  "url": "https://github.com/owner/widgets/pull/50",
  "state": "open",
  "is_draft": true,
  "title": "Stream the export",
  "body": "It streams the report.",
  "author": "linewright",
  "head": "linewright/42-export-fails",
  "base": "main",
  "head_commit": "0123456789abcdef0123456789abcdef01234567",
  "comments": [
    {"#
        );
        assert!(
            rendered.contains(
                r#"
    {
      "id": "R1",
      "author": "carol",
      "state": "changes_requested",
      "body": "A few things.",
      "created_at": "2026-12-01T11:00:00Z"
    },"#
            ),
            "{rendered}"
        );
        assert!(
            rendered.contains(
                r#"
    {
      "id": "T1",
      "path": "src/export.rs",
      "line": 12,
      "outdated": false,
      "comments": ["#
            ),
            "{rendered}"
        );
        assert!(
            rendered.contains(
                r#"
    {
      "id": "T2",
      "path": "src/export.rs",
      "outdated": false,"#
            ),
            "{rendered}"
        );
        assert_valid(&rendered, schemas::PULL_REQUEST);
        assert_schema_order(&rendered, schemas::PULL_REQUEST);
    }

    #[test_log::test]
    fn a_pull_request_renders_the_checks_on_its_head_last_each_with_what_it_has() {
        let job = Reporter::Job {
            job: JobId(std::num::NonZeroU64::new(4242).unwrap()),
            workflow: WorkflowId(std::num::NonZeroU64::new(9).unwrap()),
            event: NonBlank::new("pull_request").unwrap(),
        };
        let mut failed = run(4242, "test", job, CheckState::Failed);
        failed.check.description = NonBlank::new("1 test failed");
        failed.check.url = Some(
            "https://github.com/owner/widgets/actions/runs/9/job/4242"
                .parse()
                .unwrap(),
        );
        let checks = CommitChecks::from_runs(
            HEAD.into(),
            [
                failed,
                run(1, "lint", Reporter::Status, CheckState::Passed),
                run(
                    7,
                    "review",
                    Reporter::App(AppId(946_600)),
                    CheckState::Running,
                ),
            ],
        );

        let rendered = render(&PullJson::new(fields(), &checks));

        assert!(
            rendered.ends_with(
                r#"
  "checks": [
    {
      "name": "lint",
      "state": "passed"
    },
    {
      "name": "review",
      "state": "running"
    },
    {
      "name": "test",
      "state": "failed",
      "description": "1 test failed",
      "url": "https://github.com/owner/widgets/actions/runs/9/job/4242",
      "job": 4242
    }
  ]
}"#
            ),
            "{rendered}"
        );
        assert!(
            rendered.contains(&format!("\n  \"head_commit\": \"{HEAD}\",\n")),
            "{rendered}"
        );
        assert_valid(&rendered, schemas::PULL_REQUEST);
        assert_schema_order(&rendered, schemas::PULL_REQUEST);
    }

    #[test_log::test]
    fn what_a_run_holds_renders_each_part_it_has() {
        let both = render(&ItemJson {
            issue: Some(issue()),
            pull_request: Some(pull()),
        });
        let issue_only = render(&ItemJson {
            issue: Some(issue()),
            pull_request: None,
        });
        let neither = render(&ItemJson::default());

        assert!(
            both.starts_with("{\n  \"issue\": {\n    \"number\": 42,"),
            "{both}"
        );
        assert!(
            both.contains("\n  \"pull_request\": {\n    \"number\": 50,"),
            "{both}"
        );
        assert!(!issue_only.contains("pull_request"), "{issue_only}");
        assert_eq!(neither, "{}");
        for rendered in [both, issue_only, neither] {
            assert_valid(&rendered, schemas::ITEM);
            assert_schema_order(&rendered, schemas::ITEM);
        }
    }

    fn every_event() -> Vec<EventJson> {
        let alice = || Login::new("alice");
        let run = |branch: Option<&str>, conclusion| {
            EventJson::WorkflowRunCompleted(WorkflowRunJson {
                workflow: "CI".into(),
                attempt: NonZeroU32::new(2).unwrap(),
                conclusion,
                commit: "0123456789abcdef0123456789abcdef01234567".into(),
                url: "https://github.com/owner/widgets/actions/runs/7/attempts/2".into(),
                branch: branch.map(str::to_string),
                actor: Login::new("dependabot[bot]"),
            })
        };
        vec![
            EventJson::IssueLabeled {
                label: "ready-for-agent".into(),
                actor: alice(),
            },
            EventJson::IssueCreated { actor: alice() },
            EventJson::IssueAssigned { actor: alice() },
            EventJson::IssueCommented { actor: alice() },
            EventJson::IssueClosed { actor: alice() },
            EventJson::PullRequestConflicted,
            run(
                Some("main"),
                AttemptConclusion::Known(Conclusion::StartupFailure),
            ),
            run(None, AttemptConclusion::Other("unheard_of".into())),
            EventJson::CronFired {
                schedule: "0 6 * * 1".into(),
                time: at(6, 0),
            },
            EventJson::PullRequestOpened { actor: alice() },
            EventJson::PullRequestClosed { actor: alice() },
            EventJson::PullRequestMerged { actor: alice() },
            EventJson::PullRequestCommented { actor: alice() },
            EventJson::PullRequestReviewSubmitted { actor: alice() },
            EventJson::IssueMentioned { actor: alice() },
            EventJson::PullRequestReady { actor: alice() },
            EventJson::PullRequestReopened { actor: alice() },
            EventJson::PullRequestSynchronized { actor: alice() },
            EventJson::PullRequestLabeled {
                label: "needs-review".into(),
                actor: alice(),
            },
            EventJson::PullRequestEnqueued { actor: alice() },
            EventJson::PullRequestDequeued { actor: alice() },
            EventJson::PullRequestAssigned { actor: alice() },
            EventJson::PullRequestMentioned { actor: alice() },
            EventJson::PullRequestReviewRequested { actor: alice() },
            EventJson::Push(PushJson {
                branch: "main".into(),
                commit: "0123456789abcdef0123456789abcdef01234567".into(),
                actor: alice(),
            }),
            EventJson::CheckSuiteCompleted(CheckSuiteJson {
                conclusion: AttemptConclusion::Known(Conclusion::Failure),
                commit: "0123456789abcdef0123456789abcdef01234567".into(),
                branch: None,
                actor: alice(),
            }),
            EventJson::CommitStatus(CommitStatusJson {
                state: StatusState::Error,
                context: "ci/build".into(),
                commit: "0123456789abcdef0123456789abcdef01234567".into(),
                actor: Login::new("circleci[bot]"),
            }),
            EventJson::PullRequestChecksCompleted(ChecksCompletedJson::success(CommitId::from(
                "0123456789abcdef0123456789abcdef01234567",
            ))),
            EventJson::PullRequestChecksCompleted(ChecksCompletedJson::failure(
                CommitId::from("0123456789abcdef0123456789abcdef01234567"),
                NonEmpty::new(
                    FailedCheckJson::new(
                        &Check {
                            description: NonBlank::new("Failed in 2m"),
                            url: Some(
                                Url::parse(
                                    "https://github.com/owner/widgets/actions/runs/7/job/41",
                                )
                                .unwrap(),
                            ),
                            ..crate::testing::job_check("build", 41, CheckState::Failed)
                        },
                        Some("error: it does not build".into()),
                    ),
                    vec![FailedCheckJson::new(
                        &crate::testing::status_check("ci/lint", CheckState::Failed),
                        None,
                    )],
                ),
            )),
        ]
    }

    #[test_log::test]
    fn every_event_renders_valid_in_its_schemas_order() {
        for event in every_event() {
            let rendered = render(&event);

            assert_valid(&rendered, schemas::EVENT);
            assert_schema_order(&rendered, schemas::EVENT);
            assert!(rendered.starts_with("{\n  \"event\": \""), "{rendered}");
        }
    }

    #[test_log::test]
    fn every_event_reads_back_as_it_was_written() {
        for event in every_event() {
            let written = serde_json::to_value(&event).unwrap();

            assert_eq!(serde_json::from_value::<EventJson>(written).unwrap(), event);
        }
    }

    #[test_log::test]
    fn an_event_renders_its_name_then_what_it_carries() {
        let rendered: Vec<String> = every_event().iter().map(render).collect();

        assert_eq!(
            rendered[0],
            "{\n  \"event\": \"issue_labeled\",\n  \"label\": \"ready-for-agent\",\n  \"actor\": \"alice\"\n}"
        );
        assert_eq!(
            rendered[3],
            "{\n  \"event\": \"issue_commented\",\n  \"actor\": \"alice\"\n}"
        );
        assert_eq!(
            rendered[5],
            "{\n  \"event\": \"pull_request_conflicted\"\n}"
        );
        assert_eq!(
            rendered[6],
            r#"{
  "event": "workflow_run_completed",
  "workflow": "CI",
  "attempt": 2,
  "conclusion": "startup_failure",
  "commit": "0123456789abcdef0123456789abcdef01234567",
  "url": "https://github.com/owner/widgets/actions/runs/7/attempts/2",
  "branch": "main",
  "actor": "dependabot[bot]"
}"#
        );
        assert!(!rendered[7].contains("branch"), "{}", rendered[7]);
        assert_eq!(
            rendered[24],
            "{\n  \"event\": \"push\",\n  \"branch\": \"main\",\n  \"commit\": \"0123456789abcdef0123456789abcdef01234567\",\n  \"actor\": \"alice\"\n}"
        );
        assert_eq!(
            rendered[25],
            "{\n  \"event\": \"check_suite_completed\",\n  \"conclusion\": \"failure\",\n  \"commit\": \"0123456789abcdef0123456789abcdef01234567\",\n  \"actor\": \"alice\"\n}"
        );
        assert_eq!(
            rendered[26],
            "{\n  \"event\": \"commit_status\",\n  \"state\": \"error\",\n  \"context\": \"ci/build\",\n  \"commit\": \"0123456789abcdef0123456789abcdef01234567\",\n  \"actor\": \"circleci[bot]\"\n}"
        );
        assert_eq!(
            rendered[27],
            "{\n  \"event\": \"pull_request_checks_completed\",\n  \"commit\": \"0123456789abcdef0123456789abcdef01234567\",\n  \"conclusion\": \"success\",\n  \"failed_checks\": []\n}"
        );
        assert_eq!(
            rendered[28],
            r#"{
  "event": "pull_request_checks_completed",
  "commit": "0123456789abcdef0123456789abcdef01234567",
  "conclusion": "failure",
  "failed_checks": [
    {
      "name": "build",
      "description": "Failed in 2m",
      "url": "https://github.com/owner/widgets/actions/runs/7/job/41",
      "job": 41,
      "log": "error: it does not build"
    },
    {
      "name": "ci/lint"
    }
  ]
}"#
        );
        assert_eq!(
            rendered[8],
            "{\n  \"event\": \"cron_fired\",\n  \"schedule\": \"0 6 * * 1\",\n  \"time\": \"2026-12-01T06:00:00Z\"\n}"
        );
    }
}

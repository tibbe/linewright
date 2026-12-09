//! The key `outputs` of a stage's result schema, made from the stage's
//! `can`: one shape of entry for each output, as the store's outputs
//! schema defines it, limited by the output's settings.

use serde_json::{Map, Value, json};

use super::name_glob::{NameGlob, pattern_after};
use super::names::{OutputName, SettingName};
use super::settings::{Can, Settings, Target};
use crate::store::schemas::{self, OUTPUTS};

/// The schema of `outputs` that `can` allows: `false`, which nothing
/// matches, where it names no output. Each `$ref` in it names the store's
/// outputs schema by its `$id`.
pub fn schema(can: &Can) -> Value {
    if can.is_empty() {
        return Value::Bool(false);
    }
    let shapes: Vec<Value> = can.iter().map(shape).collect();
    json!({
        "description": "The writes to the store that the agent asks for, in the order to make them.",
        "type": "array",
        "items": { "oneOf": shapes },
    })
}

/// The shape of an entry for the output of `settings`.
fn shape(settings: &Settings) -> Value {
    let output = settings.output();
    let mut shape = schemas::schema(OUTPUTS)["definitions"][output.name()].clone();
    rebase(&mut shape);
    let object = shape
        .as_object_mut()
        .expect("an output's shape is an object");
    let properties = object
        .get_mut("properties")
        .and_then(Value::as_object_mut)
        .expect("an output's shape has properties");
    match output {
        OutputName::CreateIssue => {
            let allowed = settings.texts(SettingName::AllowedLabels);
            if settings.has(SettingName::AllowedLabels) {
                let labels = properties
                    .get_mut("labels")
                    .expect("create_issue has labels");
                let description = labels["description"].clone();
                *labels = json!({
                    "description": description,
                    "anyOf": [
                        { "type": "array", "items": { "type": "string", "enum": allowed } },
                        { "type": "string", "enum": allowed },
                    ],
                });
            }
        }
        OutputName::AddLabels | OutputName::RemoveLabels => {
            let labels = properties
                .get_mut("labels")
                .and_then(Value::as_object_mut)
                .expect("a label output has labels");
            if output == OutputName::AddLabels {
                let max = settings.count(SettingName::MaxLabels).unwrap_or(10);
                labels.insert("maxItems".into(), json!(max));
            }
            let items = labels
                .get_mut("items")
                .and_then(Value::as_object_mut)
                .expect("labels has items");
            globs(items, settings, "");
        }
        OutputName::AssignToUser | OutputName::UnassignFromUser => {
            {
                let key = "assignees";
                if let Some(items) = properties
                    .get_mut(key)
                    .and_then(|list| list.get_mut("items"))
                    .and_then(Value::as_object_mut)
                {
                    globs(items, settings, LOGIN_PREFIX);
                }
            }
            if let Some(one) = properties
                .get_mut("assignee")
                .and_then(Value::as_object_mut)
            {
                globs(one, settings, LOGIN_PREFIX);
            }
        }
        OutputName::UpdateIssue | OutputName::UpdatePullRequest => {
            for (setting, key) in [
                (SettingName::Title, "title"),
                (SettingName::Body, "body"),
                (SettingName::Status, "status"),
            ] {
                if !settings.flag(setting) {
                    properties.remove(key);
                }
            }
        }
        OutputName::AddComment => {
            let ids = settings.texts(SettingName::AllowsCommentIds);
            if settings.target() == Target::Any && !ids.is_empty() {
                let mut allowed: Vec<Value> = Vec::new();
                for id in ids {
                    allowed.push(json!(id));
                    if let Ok(number) = id.parse::<u64>() {
                        allowed.push(json!(number));
                    }
                }
                properties["comment_id"]["enum"] = Value::Array(allowed);
            } else {
                properties.remove("comment_id");
            }
        }
        OutputName::SetIssueField => {
            if settings.has(SettingName::AllowedFields) {
                limit(
                    properties,
                    "field_name",
                    settings,
                    SettingName::AllowedFields,
                );
                properties.remove("field_node_id");
                require(object, "field_name");
            }
        }
        OutputName::SetIssueType => {
            if settings.has(SettingName::Allowed) {
                let mut allowed = settings.name_globs(SettingName::Allowed).to_vec();
                allowed.push(NameGlob::new(""));
                properties["issue_type"]["pattern"] = json!(pattern_after("", &allowed));
            }
        }
        OutputName::SetIssueStatus => {
            if settings.has(SettingName::Allowed) {
                properties["status"]["pattern"] =
                    json!(pattern_after("", settings.name_globs(SettingName::Allowed)));
            }
        }
        OutputName::SubmitPullRequestReview => {
            limit(properties, "event", settings, SettingName::AllowedEvents);
            if settings.has(SettingName::AllowedEvents)
                && !settings
                    .texts(SettingName::AllowedEvents)
                    .iter()
                    .any(|event| event == "COMMENT")
            {
                require(object, "event");
            }
        }
        OutputName::AddReviewer => {
            for (key, setting) in [
                ("reviewers", SettingName::AllowedReviewers),
                ("team_reviewers", SettingName::AllowedTeamReviewers),
            ] {
                if settings.has(setting)
                    && let Some(items) = properties.get_mut(key).and_then(|l| l.get_mut("items"))
                {
                    items["enum"] = json!(settings.texts(setting));
                }
            }
        }
        OutputName::CloseIssue
        | OutputName::HideComment
        | OutputName::LinkSubIssue
        | OutputName::AssignMilestone
        | OutputName::CreatePullRequest
        | OutputName::PushToPullRequestBranch
        | OutputName::MarkPullRequestAsReadyForReview
        | OutputName::ClosePullRequest
        | OutputName::MergePullRequest
        | OutputName::CreatePullRequestReviewComment
        | OutputName::ReplyToPullRequestReviewComment
        | OutputName::ResolvePullRequestReviewThread => {}
    }
    if settings.target() == Target::Any
        && let Some(key) = number_key(output)
    {
        require(object, key);
    }
    shape
}

/// Has the shape `object` require the key `key`.
fn require(object: &mut Map<String, Value>, key: &str) {
    let required = object
        .entry("required")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .expect("`required` is a list");
    if !required.contains(&json!(key)) {
        required.push(json!(key));
    }
}

/// The key of the number of the item that `output` writes to, where the
/// agent gives it.
fn number_key(output: OutputName) -> Option<&'static str> {
    match output {
        OutputName::AddComment | OutputName::AddLabels | OutputName::RemoveLabels => {
            Some("item_number")
        }
        OutputName::UpdateIssue
        | OutputName::CloseIssue
        | OutputName::AssignMilestone
        | OutputName::AssignToUser
        | OutputName::UnassignFromUser
        | OutputName::SetIssueType
        | OutputName::SetIssueStatus
        | OutputName::SetIssueField => Some("issue_number"),
        OutputName::LinkSubIssue => Some("parent_issue_number"),
        OutputName::PushToPullRequestBranch
        | OutputName::UpdatePullRequest
        | OutputName::MarkPullRequestAsReadyForReview
        | OutputName::ClosePullRequest
        | OutputName::MergePullRequest
        | OutputName::AddReviewer
        | OutputName::CreatePullRequestReviewComment
        | OutputName::SubmitPullRequestReview
        | OutputName::ReplyToPullRequestReviewComment => Some("pull_request_number"),
        OutputName::CreateIssue
        | OutputName::CreatePullRequest
        | OutputName::HideComment
        | OutputName::ResolvePullRequestReviewThread => None,
    }
}

/// Limits the property `key` to the values of the list `setting`, where
/// it is given.
fn limit(
    properties: &mut Map<String, Value>,
    key: &str,
    settings: &Settings,
    setting: SettingName,
) {
    if settings.has(setting)
        && let Some(property) = properties.get_mut(key)
    {
        property["enum"] = json!(settings.texts(setting));
    }
}

/// What may come before a login that an output gives, which Linewright
/// leaves out.
const LOGIN_PREFIX: &str = "@?";

/// Limits a schema of a name, which may follow a text that `prefix`
/// matches, to those that `allowed` matches and `blocked` does not.
fn globs(schema: &mut Map<String, Value>, settings: &Settings, prefix: &str) {
    let allowed = settings.name_globs(SettingName::Allowed);
    if settings.has(SettingName::Allowed) {
        schema.insert("pattern".into(), json!(pattern_after(prefix, allowed)));
    }
    let blocked = settings.name_globs(SettingName::Blocked);
    if !blocked.is_empty() {
        schema.insert(
            "not".into(),
            json!({ "pattern": pattern_after(prefix, blocked) }),
        );
    }
}

/// Makes each `$ref` local to the store's outputs schema name it by its
/// `$id`, so that the shape can stand in another schema.
fn rebase(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(reference)) = map.get_mut("$ref")
                && reference.starts_with('#')
            {
                *reference = format!("{OUTPUTS}{reference}");
            }
            for entry in map.values_mut() {
                rebase(entry);
            }
        }
        Value::Array(entries) => entries.iter_mut().for_each(rebase),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

//! The store's schemas, part of the binary, and the registry that resolves
//! their `linewright:` IDs for JSON Schema (draft-07) checks.

use std::sync::LazyLock;

use jsonschema::{Draft, Registry, Resource, ValidationError, Validator};
use serde_json::Value;

/// Each of the store's schemas, by its `$id`, as Linewright has it.
pub(crate) const SCHEMAS: [(&str, &str); 5] = [
    (ISSUE, include_str!("../../store/issue.schema.json")),
    (
        PULL_REQUEST,
        include_str!("../../store/pull-request.schema.json"),
    ),
    (ITEM, include_str!("../../store/item.schema.json")),
    (EVENT, include_str!("../../store/event.schema.json")),
    (
        OPERATIONS,
        include_str!("../../store/operations.schema.json"),
    ),
];

/// The `$id` of the schema of an issue.
pub const ISSUE: &str = "linewright:issue";
/// The `$id` of the schema of a pull request.
pub const PULL_REQUEST: &str = "linewright:pull-request";
/// The `$id` of the schema of what a run holds, `{{item}}`.
pub const ITEM: &str = "linewright:item";
/// The `$id` of the schema of what started a run, `{{event}}`.
pub const EVENT: &str = "linewright:event";
/// The `$id` of the schema of what each operation reads from a result.
pub const OPERATIONS: &str = "linewright:operations";

static PARSED: LazyLock<Vec<(&'static str, Value)>> = LazyLock::new(|| {
    SCHEMAS
        .iter()
        .map(|(id, text)| {
            let value: Value = serde_json::from_str(text).expect("a store schema is JSON");
            (*id, value)
        })
        .collect()
});

static REGISTRY: LazyLock<Registry<'static>> = LazyLock::new(|| {
    Registry::new()
        .draft(Draft::Draft7)
        .extend(
            PARSED
                .iter()
                .map(|(id, value)| (*id, Resource::from_contents(value.clone()))),
        )
        .and_then(jsonschema::RegistryBuilder::prepare)
        .expect("the store's schemas make a registry")
});

/// The registry of the store's schemas, by their `linewright:` IDs.
pub fn registry() -> &'static Registry<'static> {
    &REGISTRY
}

/// The store's schema whose `$id` is `id`, such as [`ISSUE`].
///
/// # Panics
///
/// If `id` is none of the store's schemas' IDs.
pub fn schema(id: &str) -> &'static Value {
    PARSED
        .iter()
        .find_map(|(known, value)| (*known == id).then_some(value))
        .unwrap_or_else(|| panic!("{id} is not a schema of the store"))
}

/// A draft-07 validator of `schema`, whose `$ref`s may name the store's
/// schemas by their `linewright:` IDs, and which checks `format`s.
///
/// # Errors
///
/// When `schema` is not a draft-07 JSON Schema, or refers to what neither it
/// nor the registry holds.
pub fn validator(schema: &Value) -> Result<Validator, ValidationError<'static>> {
    jsonschema::options()
        .with_draft(Draft::Draft7)
        .with_registry(registry())
        .should_validate_formats(true)
        .build(schema)
}

/// A key that an operation reads from a result, which the store's
/// operations schema defines under its name.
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
    pub const ALL: [ResultKey; 7] = [
        ResultKey::Comment,
        ResultKey::Issues,
        ResultKey::Type,
        ResultKey::Assignees,
        ResultKey::PullRequest,
        ResultKey::PullRequestBody,
        ResultKey::Replies,
    ];

    /// The key's name in a result, such as `pull_request`.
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

    /// The key named `name`, or `None` where no operation reads it.
    pub fn from_name(name: &str) -> Option<ResultKey> {
        ResultKey::ALL.into_iter().find(|key| key.name() == name)
    }

    /// The key's definition in the operations schema. Its `$ref`s are
    /// relative to that schema, which [`ResultKey::reference`] names.
    pub fn definition(self) -> &'static Value {
        schema(OPERATIONS)
            .pointer(&format!("/definitions/{}", self.name()))
            .expect("the operations schema defines each key that an operation reads")
    }

    /// A `$ref` to the key's definition through the registry, such as
    /// `linewright:operations#/definitions/comment`.
    pub fn reference(self) -> String {
        format!("{OPERATIONS}#/definitions/{}", self.name())
    }
}

impl std::fmt::Display for ResultKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn valid(schema: &Value, value: &Value) -> bool {
        validator(schema).unwrap().is_valid(value)
    }

    #[test_log::test]
    fn a_schema_refers_to_the_stores_schemas_by_their_ids() {
        let comment = json!({"$ref": "linewright:issue#/definitions/comment"});

        assert!(valid(
            &comment,
            &json!({
                "id": "IC_1",
                "url": "https://github.com/owner/widgets/issues/1#issuecomment-1",
                "author": "alice",
                "body": "It fails.",
                "created_at": "2026-12-01T12:00:00Z"
            })
        ));
        assert!(!valid(&comment, &json!({"id": "IC_1"})));
    }

    #[test_log::test]
    fn the_item_schema_reaches_the_issue_and_pull_request_schemas() {
        let item = json!({"$ref": ITEM});

        assert!(valid(&item, &json!({})));
        assert!(!valid(&item, &json!({"issue": {"number": 1}})));
        assert!(!valid(&item, &json!({"pull_request": {"number": 1}})));
    }

    #[test_log::test]
    fn formats_are_checked() {
        assert!(!valid(
            &json!({"$ref": "linewright:event#/definitions/cron_fired"}),
            &json!({"event": "cron_fired", "schedule": "0 6 * * 1", "time": "Monday"})
        ));
    }

    #[test_log::test]
    fn each_key_that_an_operation_reads_has_its_definition() {
        let reads = [
            ("comment", json!("Looks good.")),
            (
                "issues",
                json!([{"id": "a", "title": "Do A", "body": "", "blocked_by": ["b"]}]),
            ),
            ("type", json!("Bug")),
            ("assignees", json!(["@alice", "bob"])),
            (
                "pull_request",
                json!({"title": "Do A", "body": "It does A."}),
            ),
            ("pull_request_body", json!("It does A.")),
            (
                "replies",
                json!([{"thread": "PRRT_1", "body": "Done.", "resolve": true}]),
            ),
        ];

        for (name, value) in reads {
            let key = ResultKey::from_name(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(key.name(), name);
            assert!(key.definition().is_object(), "{name}");
            assert!(
                valid(&json!({"$ref": key.reference()}), &value),
                "{name}: {value}"
            );
        }
        assert_eq!(ResultKey::from_name("summary"), None);
    }

    #[test_log::test]
    fn a_definition_holds_its_keys_limits() {
        let issue = json!({"$ref": ResultKey::Issues.reference()});

        assert!(!valid(
            &issue,
            &json!([{"id": "Not An Id", "title": "Do A", "body": ""}])
        ));
        assert!(!valid(
            &json!({"$ref": ResultKey::Assignees.reference()}),
            &json!(["-alice"])
        ));
        assert_eq!(
            ResultKey::Comment.definition().get("type"),
            Some(&json!("string"))
        );
    }
}

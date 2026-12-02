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
    (OUTPUTS, include_str!("../../store/outputs.schema.json")),
];

/// The `$id` of the schema of an issue.
pub const ISSUE: &str = "linewright:issue";
/// The `$id` of the schema of a pull request.
pub const PULL_REQUEST: &str = "linewright:pull-request";
/// The `$id` of the schema of what a run holds, `{{item}}`.
pub const ITEM: &str = "linewright:item";
/// The `$id` of the schema of what started a run, `{{event}}`.
pub const EVENT: &str = "linewright:event";
/// The `$id` of the schema of what the agent gives for each output.
pub const OUTPUTS: &str = "linewright:outputs";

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
    fn the_outputs_schema_defines_each_output_by_its_name() {
        let comment = json!({"$ref": "linewright:outputs#/definitions/add_comment"});

        assert!(valid(
            &comment,
            &json!({"type": "add_comment", "body": "Looks good."})
        ));
        assert!(!valid(&comment, &json!({"type": "add_comment"})));
        assert!(valid(
            &json!({"$ref": "linewright:outputs#/definitions/create_issue"}),
            &json!({"type": "create_issue", "title": "Do A", "body": "", "depends-on": "a"})
        ));
    }
}

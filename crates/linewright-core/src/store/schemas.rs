//! The store's schemas, part of the binary, and the registry that resolves
//! their `linewright:` IDs for JSON Schema (draft-07) checks.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use jsonschema::{Draft, ReferencingError, Registry, Resource, ValidationError, Validator};
use percent_encoding::percent_decode_str;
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

/// `schema` as the agent reads it: each `$ref` replaced by the schema that
/// it refers to, as `validator` resolves it, so that the two accept the
/// same values. A `$ref` back to a schema that holds it stays a `$ref`,
/// and the entries of `definitions` that such a `$ref` leads into stay
/// with it; no other `definitions` are left.
///
/// # Errors
///
/// When a `$ref` of `schema` leads to what neither it nor the registry
/// holds.
pub fn written_out(schema: &Value) -> Result<Value, ReferencingError> {
    let mut written = jsonschema::options()
        .with_draft(Draft::Draft7)
        .with_registry(registry())
        .dereference(schema)?;
    let kept = definitions_led_into(&written);
    keep_definitions(&mut written, &mut Vec::new(), &kept);
    Ok(written)
}

/// Where a schema's keyword `definitions` holds an entry: the path of the
/// entry from the root, by the segments of its JSON Pointer.
type Entry = Vec<String>;

/// The entries of `definitions` in `schema` that its `$ref`s lead into:
/// those of the schema outside `definitions`, and those of the entries
/// that they lead into, in turn.
fn definitions_led_into(schema: &Value) -> BTreeSet<Entry> {
    let mut kept = BTreeSet::new();
    let mut unread = vec![Vec::new()];
    while let Some(at) = unread.pop() {
        let mut references = Vec::new();
        if let Some(read) = at_path(schema, &at) {
            references_outside_definitions(read, &mut references);
        }
        for reference in references {
            for entry in entries_on(schema, &reference) {
                if kept.insert(entry.clone()) {
                    unread.push(entry);
                }
            }
        }
    }
    kept
}

/// The value at `path` in `value`.
fn at_path<'v>(value: &'v Value, path: &[String]) -> Option<&'v Value> {
    path.iter().try_fold(value, |value, segment| match value {
        Value::Object(map) => map.get(segment),
        Value::Array(entries) => entries.get(segment.parse::<usize>().ok()?),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    })
}

/// The segments of the JSON Pointer of each `$ref` to the schema's own
/// document in `value`, but for those in a `definitions`, or in the values
/// that keywords such as `const` hold.
fn references_outside_definitions(value: &Value, found: &mut Vec<Vec<String>>) {
    match value {
        Value::Object(map) => {
            for (keyword, entry) in map {
                match (keyword.as_str(), entry) {
                    ("$ref", Value::String(reference)) => found.extend(pointer(reference)),
                    ("definitions" | "const" | "enum" | "default" | "examples", _) => {}
                    ("properties" | "patternProperties" | "dependencies", Value::Object(named)) => {
                        for schema in named.values() {
                            references_outside_definitions(schema, found);
                        }
                    }
                    (_, entry) => references_outside_definitions(entry, found),
                }
            }
        }
        Value::Array(entries) => {
            for entry in entries {
                references_outside_definitions(entry, found);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// The segments of the JSON Pointer that `reference` gives in its own
/// document, `None` where it leads to another document or names an anchor.
fn pointer(reference: &str) -> Option<Vec<String>> {
    let fragment = reference.strip_prefix('#')?;
    let fragment = percent_decode_str(fragment).decode_utf8().ok()?;
    if fragment.is_empty() {
        return Some(Vec::new());
    }
    let rest = fragment.strip_prefix('/')?;
    Some(
        rest.split('/')
            .map(|segment| segment.replace("~1", "/").replace("~0", "~"))
            .collect(),
    )
}

/// Each entry of a `definitions` keyword that the path `to` in `schema`
/// passes through or ends at.
fn entries_on(schema: &Value, to: &[String]) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut at = schema;
    let mut index = 0;
    while index < to.len() {
        let Value::Object(map) = at else {
            let Some(next) = at_path(at, &to[index..=index]) else {
                break;
            };
            at = next;
            index += 1;
            continue;
        };
        let keyword = to[index].as_str();
        let Some(value) = map.get(keyword) else {
            break;
        };
        match keyword {
            "const" | "enum" | "default" | "examples" => break,
            "definitions" | "properties" | "patternProperties" | "dependencies" => {
                let Some(name) = to.get(index + 1) else {
                    break;
                };
                if keyword == "definitions" {
                    entries.push(to[..index + 2].to_vec());
                }
                let Some(next) = value.get(name) else {
                    break;
                };
                at = next;
                index += 2;
            }
            _ => {
                at = value;
                index += 1;
            }
        }
    }
    entries
}

/// `value`, at `path`, without the entries of its `definitions` that `kept`
/// does not hold, and without a `definitions` that is left with none.
fn keep_definitions(value: &mut Value, path: &mut Vec<String>, kept: &BTreeSet<Entry>) {
    match value {
        Value::Object(map) => {
            if let Some(Value::Object(definitions)) = map.get_mut("definitions") {
                path.push("definitions".to_string());
                definitions.retain(|name, _| {
                    path.push(name.clone());
                    let keep = kept.contains(path);
                    path.pop();
                    keep
                });
                path.pop();
                if definitions.is_empty() {
                    map.remove("definitions");
                }
            }
            for (keyword, entry) in map.iter_mut() {
                path.push(keyword.clone());
                match (keyword.as_str(), entry) {
                    ("const" | "enum" | "default" | "examples", _) => {}
                    (
                        "definitions" | "properties" | "patternProperties" | "dependencies",
                        Value::Object(named),
                    ) => {
                        for (name, schema) in named.iter_mut() {
                            path.push(name.clone());
                            keep_definitions(schema, path, kept);
                            path.pop();
                        }
                    }
                    (_, entry) => keep_definitions(entry, path, kept),
                }
                path.pop();
            }
        }
        Value::Array(entries) => {
            for (index, entry) in entries.iter_mut().enumerate() {
                path.push(index.to_string());
                keep_definitions(entry, path, kept);
                path.pop();
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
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

    #[test_log::test]
    fn a_property_named_as_a_keyword_is_kept_in_the_written_out_schema() {
        let schema = json!({"type": "object", "properties": {
            "definitions": {"type": "string"},
            "const": {"$ref": "#/definitions/text"}},
            "definitions": {"text": {"type": "string", "minLength": 2}}});

        assert_eq!(
            written_out(&schema).unwrap(),
            json!({"type": "object", "properties": {
                "definitions": {"type": "string"},
                "const": {"type": "string", "minLength": 2}}})
        );
    }

    #[test_log::test]
    fn a_cycle_into_a_definition_keeps_the_definitions_that_it_leads_through() {
        let schema = json!({"properties": {"a": {"$ref": "#/definitions/a"}},
            "definitions": {
                "a": {"properties": {"b": {"$ref": "#/definitions/b"}}},
                "b": {"properties": {"a": {"$ref": "#/definitions/a"}}, "required": ["a"]},
                "unused": {"type": "string"}}});

        let written = written_out(&schema).unwrap();

        let kept: Vec<&String> = written["definitions"].as_object().unwrap().keys().collect();
        assert_eq!(kept, ["a", "b"], "{written:#}");
        for value in [
            json!({"a": {"b": {"a": {"b": {"a": {}}}}}}),
            json!({"a": {"b": {"a": {"b": {}}}}}),
        ] {
            assert_eq!(
                validator(&written).unwrap().is_valid(&value),
                validator(&schema).unwrap().is_valid(&value),
                "{value}"
            );
        }
    }
}

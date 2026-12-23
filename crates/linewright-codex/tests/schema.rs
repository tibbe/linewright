//! The protocol types against the schema of the `codex app-server` whose
//! version `schema/VERSION` names, as
//! `codex app-server generate-json-schema --out schema` wrote it.

use linewright_codex::protocol::drift;
use serde_json::Value;

fn snapshot() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/schema/codex_app_server_protocol.schemas.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The node of `schema` at `path`, a JSON pointer.
fn at<'a>(schema: &'a mut Value, path: &str) -> &'a mut Value {
    schema
        .pointer_mut(path)
        .unwrap_or_else(|| panic!("the snapshot has {path}"))
}

/// `schema` with the property `from` of the object at `path` renamed `to`.
fn renamed(mut schema: Value, path: &str, from: &str, to: &str) -> Value {
    let properties = at(&mut schema, path).as_object_mut().unwrap();
    let property = properties.remove(from).unwrap();
    properties.insert(to.into(), property);
    schema
}

/// `schema` with the value `value` taken out of the array at `path`.
fn without_value(mut schema: Value, path: &str, value: &str) -> Value {
    at(&mut schema, path)
        .as_array_mut()
        .unwrap()
        .retain(|listed| listed != value);
    schema
}

#[test_log::test]
fn the_types_read_every_message_as_the_snapshot_defines_it() {
    assert_eq!(drift(&snapshot()), Vec::<String>::new());
}

#[test_log::test]
fn a_field_the_types_read_renamed_in_the_schema_is_drift() {
    let schema = renamed(
        snapshot(),
        "/definitions/v2/TurnCompletedNotification/properties",
        "threadId",
        "conversationId",
    );

    assert_eq!(
        drift(&schema),
        ["v2/TurnCompletedNotification has no field `threadId`, which TurnCompleted reads"]
    );
}

#[test_log::test]
fn a_field_the_types_send_removed_from_the_schema_is_drift() {
    let mut schema = snapshot();
    at(&mut schema, "/definitions/v2/ThreadStartParams/properties")
        .as_object_mut()
        .unwrap()
        .remove("approvalPolicy");

    assert_eq!(
        drift(&schema),
        ["v2/ThreadStartParams has no field `approvalPolicy`, which ThreadStartParams reads"]
    );
}

#[test_log::test]
fn a_field_of_an_item_the_types_read_renamed_in_the_schema_is_drift() {
    let mut schema = snapshot();
    let items = at(&mut schema, "/definitions/v2/ThreadItem/oneOf")
        .as_array_mut()
        .unwrap();
    let agent_message = items
        .iter_mut()
        .find(|item| item["properties"]["type"]["enum"][0] == "agentMessage")
        .unwrap();
    let text = agent_message["properties"]
        .as_object_mut()
        .unwrap()
        .remove("text")
        .unwrap();
    agent_message["properties"]["content"] = text;

    assert_eq!(
        drift(&schema),
        ["v2/ThreadItem (agentMessage) has no field `text`, which AgentMessage reads"]
    );
}

#[test_log::test]
fn a_value_the_types_read_removed_from_the_schema_is_drift() {
    let schema = without_value(snapshot(), "/definitions/v2/TurnStatus/enum", "failed");

    assert_eq!(
        drift(&schema),
        ["v2/TurnStatus has no value `failed`, which TurnStatus reads"]
    );
}

#[test_log::test]
fn an_error_info_the_harness_classifies_removed_from_the_schema_is_drift() {
    let mut schema = snapshot();
    let infos = at(&mut schema, "/definitions/v2/CodexErrorInfo/anyOf")
        .as_array_mut()
        .unwrap();
    infos.retain(|info| info["required"][0] != "httpConnectionFailed");

    assert_eq!(
        drift(&schema),
        ["v2/CodexErrorInfo has no value `httpConnectionFailed`, which TRANSIENT_ERRORS reads"]
    );
}

#[test_log::test]
fn the_http_status_of_an_error_info_renamed_in_the_schema_is_drift() {
    let schema = renamed(
        snapshot(),
        "/definitions/v2/CodexErrorInfo/anyOf/2/properties/httpConnectionFailed/properties",
        "httpStatusCode",
        "statusCode",
    );

    assert_eq!(
        drift(&schema),
        [
            "v2/CodexErrorInfo has no field `httpStatusCode` in `httpConnectionFailed`, which TRANSIENT_ERRORS reads"
        ]
    );
}

#[test_log::test]
fn a_method_the_harness_calls_renamed_in_the_schema_is_drift() {
    let mut schema = snapshot();
    for request in at(&mut schema, "/definitions/ClientRequest/oneOf")
        .as_array_mut()
        .unwrap()
    {
        if request["properties"]["method"]["enum"][0] == "turn/start" {
            request["properties"]["method"]["enum"][0] = "turn/begin".into();
        }
    }

    assert_eq!(drift(&schema), ["ClientRequest has no method `turn/start`"]);
}

#[test_log::test]
fn a_type_whose_definition_is_gone_from_the_schema_is_drift() {
    let mut schema = snapshot();
    at(&mut schema, "/definitions/v2")
        .as_object_mut()
        .unwrap()
        .remove("TurnError");

    assert_eq!(drift(&schema), ["TurnError is not defined at v2/TurnError"]);
}

use std::collections::BTreeMap;

use linewright_core::domain::Number;
use linewright_core::input;
use linewright_core::store::RecordedItem;
use linewright_core::testing::*;
use serde_json::{Value, json};

/// Comments GitHub listed for tibbe/linewright#1130 on 2026-11-12, written
/// at 20:41:48, 20:42:19 and 21:25:33 on 2026-11-10.
const COMMENTS_1130: &str = include_str!("../../src/store/fixtures/rest-issue-1130-comments.json");

#[test_log::test]
fn an_items_comments_are_those_written_at_or_before_the_start() {
    let comments: Value = serde_json::from_str(COMMENTS_1130).unwrap();
    let issue = json!({"number": 1130});
    let item = RecordedItem {
        number: Number(1130),
        resources: BTreeMap::from([
            ("issues/1130".to_string(), issue.clone()),
            ("issues/1130/comments".to_string(), comments.clone()),
        ]),
    };

    let cut = input::cut_comments_at(vec![item], at("2026-11-10T20:42:19Z"));

    assert_eq!(
        cut,
        [RecordedItem {
            number: Number(1130),
            resources: BTreeMap::from([
                ("issues/1130".to_string(), issue),
                (
                    "issues/1130/comments".to_string(),
                    Value::Array(comments.as_array().unwrap()[..2].to_vec()),
                ),
            ]),
        }]
    );
}

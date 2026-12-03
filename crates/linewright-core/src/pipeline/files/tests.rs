use serde_json::json;

use super::*;
use crate::session_env::{PassEnv, SetEnv};
use crate::testing::VARIABLES;

/// The pipeline of one agent stage, `a`, of the worker `w`, which sends
/// `p.md` and takes `r.json`, with `next` as given.
fn pipeline_with_next(next: &str) -> String {
    format!(
        "workers:\n  w: {{}}\non:\n  - event: issue_labeled\n    then: a\nstages:\n  a:\n    \
         worker: w\n    prompt: p.md\n    result: r.json\n    next:\n{next}"
    )
}

/// The pipeline of `pipeline_with_next` of `done`, whose stage's agent can
/// ask for `can`, given as a mapping's lines under `can:`, or for no
/// output where it is empty.
fn pipeline_asking(can: &str) -> String {
    let can = if can.is_empty() {
        String::new()
    } else {
        format!("    can:\n{can}")
    };
    format!(
        "workers:\n  w: {{}}\non:\n  - event: issue_labeled\n    then: a\nstages:\n  a:\n    \
         worker: w\n    prompt: p.md\n    result: r.json\n{can}    next:\n      done: {{}}\n"
    )
}

/// A schema of one shape, whose outcome is `done`.
const DONE: &str =
    r#"{"type": "object", "properties": {"outcome": {"const": "done"}}, "required": ["outcome"]}"#;

/// The files `files`, by path, beside `pipeline_asking("")` with the
/// prompt `p.md` and the schema `DONE` at `r.json`, where `files` gives
/// none of them.
fn with(files: &[(&str, &str)]) -> FilesRead {
    let pipeline = pipeline_asking("");
    let mut read: BTreeMap<String, Vec<u8>> = [
        (PIPELINE_FILE, pipeline.as_str()),
        ("p.md", "Do {{item}}."),
        ("r.json", DONE),
    ]
    .into_iter()
    .chain(files.iter().copied())
    .map(|(path, text)| (path.to_string(), text.as_bytes().to_vec()))
    .collect();
    read.retain(|_, text| !text.is_empty());
    FilesRead::new(read)
}

/// The problems of `read`, without the operator's settings, as
/// "FILE: PROBLEM".
fn problems(read: &FilesRead) -> Vec<String> {
    problems_with(read, None)
}

fn problems_with(read: &FilesRead, operator: Option<&SessionEnv>) -> Vec<String> {
    match check(read, operator) {
        Ok(_) => Vec::new(),
        Err(problems) => problems.iter().map(ToString::to_string).collect(),
    }
}

#[track_caller]
fn assert_problems(read: &FilesRead, expected: &[&str]) {
    assert_eq!(problems(read), expected);
}

/// The problems of the schema `schema` at `r.json`, of a stage whose
/// `next` is `next`.
fn schema_problems(schema: &str, next: &str) -> Vec<String> {
    problems(&with(&[
        (PIPELINE_FILE, &pipeline_with_next(next)),
        ("r.json", schema),
    ]))
}

#[test_log::test]
fn files_without_problems_give_the_pipeline_its_prompts_and_a_contract_per_agent_stage() {
    let read = with(&[("config.yaml", "model: opus\n"), (".hidden/notes.md", "x")]);

    let files = check(&read, None).unwrap();

    let a = StageName::new("a").unwrap();
    assert_eq!(files.pipeline().stages().iter().count(), 1);
    assert_eq!(files.prompt("p.md"), Some("Do {{item}}."));
    let outcomes: Vec<&str> = files
        .contract(&a)
        .unwrap()
        .outcomes()
        .iter()
        .map(Outcome::as_str)
        .collect();
    assert_eq!(outcomes, ["done"]);
    assert_eq!(files.read(), &read);
}

#[test_log::test]
fn a_result_schema_that_is_not_json_or_no_json_schema_has_that_problem() {
    let not_json = schema_problems("{", "      done: {}\n");
    let no_schema = schema_problems(r#"{"type": 3}"#, "      done: {}\n");

    assert_eq!(not_json.len(), 1, "{not_json:?}");
    assert!(
        not_json[0].starts_with("r.json: is not JSON: "),
        "{not_json:?}"
    );
    assert_eq!(no_schema.len(), 1, "{no_schema:?}");
    assert!(
        no_schema[0].starts_with("r.json: is not a JSON Schema: "),
        "{no_schema:?}"
    );
}

#[test_log::test]
fn a_result_schema_of_no_object_or_with_a_oneof_of_no_shapes_has_that_problem() {
    for (schema, problem) in [
        (r#"{"type": "string"}"#, "is not a JSON Schema of an object"),
        (
            r#"{"oneOf": [{"type": "string"}]}"#,
            "is not a JSON Schema of an object",
        ),
        (
            r#"{"type": "object", "oneOf": [true]}"#,
            "has a `oneOf` that is not a list of shapes",
        ),
    ] {
        assert_eq!(
            schema_problems(schema, "      done: {}\n"),
            [format!("r.json: {problem}")],
            "{schema}"
        );
    }
}

#[test_log::test]
fn a_shape_without_a_required_outcome_of_strings_has_that_problem() {
    for (schema, problem) in [
        (
            r#"{"type": "object", "properties": {"outcome": {"const": "done"}}}"#,
            "has a shape that does not require `outcome`",
        ),
        (
            r#"{"type": "object", "properties": {"outcome": {"type": "string"}},
                "required": ["outcome"]}"#,
            "has a shape whose `outcome` is neither a `const` nor an `enum` of strings",
        ),
        (
            r#"{"type": "object", "properties": {"outcome": {"enum": ["done", 2]}},
                "required": ["outcome"]}"#,
            "has a shape whose `outcome` is neither a `const` nor an `enum` of strings",
        ),
    ] {
        assert_eq!(
            schema_problems(schema, "      done: {}\n"),
            [format!("r.json: {problem}")],
            "{schema}"
        );
    }
}

#[test_log::test]
fn an_outcome_in_two_shapes_has_that_problem() {
    let schema = r#"{"oneOf": [
        {"type": "object", "properties": {"outcome": {"const": "done"}}, "required": ["outcome"]},
        {"type": "object", "properties": {"outcome": {"enum": ["done", "stuck"]}},
         "required": ["outcome"]}
    ]}"#;

    assert_eq!(
        schema_problems(schema, "      done: {}\n      stuck: {}\n"),
        ["r.json: has the outcome `done` in two shapes"]
    );
}

#[test_log::test]
fn the_outcomes_of_shapes_under_oneof_and_enum_are_the_stages() {
    let schema = r##"{"oneOf": [
        {"$ref": "#/definitions/done"},
        {"type": "object", "properties": {"outcome": {"enum": ["stuck", "gave-up"]}},
         "required": ["outcome"]}
    ], "definitions": {"done": {"type": "object", "properties": {"outcome": {"const": "done"}},
        "required": ["outcome"]}}}"##;
    let read = with(&[
        (
            PIPELINE_FILE,
            &pipeline_with_next("      done: {}\n      stuck: {}\n      gave-up: {}\n"),
        ),
        ("r.json", schema),
    ]);

    let files = check(&read, None).unwrap();

    let outcomes: Vec<&str> = files
        .contract(&StageName::new("a").unwrap())
        .unwrap()
        .outcomes()
        .iter()
        .map(Outcome::as_str)
        .collect();
    assert_eq!(outcomes, ["done", "gave-up", "stuck"]);
}

#[test_log::test]
fn next_has_an_entry_for_each_outcome_of_the_schema_and_no_other() {
    assert_problems(
        &with(&[(PIPELINE_FILE, &pipeline_with_next("      finished: {}\n"))]),
        &[
            "pipeline.yaml: the stage `a`'s `next` has no entry for the outcome `done`, which \
             `r.json` allows",
            "pipeline.yaml: the stage `a`'s `next` has an entry for `finished`, which is not an \
             outcome that `r.json` allows",
        ],
    );
}

#[test_log::test]
fn a_ref_that_does_not_start_with_a_hash_points_outside_the_schemas_file() {
    for reference in [
        "other.json#/definitions/x",
        "other.json",
        "../../outside.json",
        "https://example.com/s.json",
        "linewright:outputs#/definitions/output_id",
    ] {
        let schema = format!(
            r#"{{"type": "object", "properties": {{"outcome": {{"const": "done"}},
                "summary": {{"$ref": "{reference}"}}}}, "required": ["outcome"]}}"#
        );

        assert_eq!(
            problems(&with(&[
                ("r.json", &schema),
                ("other.json", r#"{"type": 5}"#),
            ])),
            [
                "other.json: is no file that Linewright uses: the pipeline does not name it"
                    .to_string(),
                format!(
                    "r.json: has the `$ref` `{reference}`, which points outside the schema's file"
                ),
            ],
            "{reference}"
        );
    }
}

#[test_log::test]
fn a_ref_to_no_part_of_the_file_points_to_no_part_of_the_schema() {
    for (reference, in_unused) in [
        ("#/definitions/missing", false),
        ("#/definitions/missing", true),
        ("#/definitions/a%ff", false),
        ("#/definitions/a~2", false),
        ("#/properties/list/items/01", false),
        ("#definitions", false),
        ("#/definitions/a/$id", false),
    ] {
        let (summary, unused) = if in_unused {
            ("#/definitions/a", reference)
        } else {
            (reference, "#/definitions/a")
        };
        let schema = format!(
            r#"{{"type": "object", "properties": {{"outcome": {{"const": "done"}},
                "summary": {{"$ref": "{summary}"}},
                "list": {{"items": [{{"type": "string"}}, {{"type": "integer"}}]}}}},
                "required": ["outcome"],
                "definitions": {{"a": {{"$id": "a", "type": "string"}}, "a~2": {{}}, "a%ff": {{}},
                    "unused": {{"$ref": "{unused}"}}}}}}"#
        );

        assert_eq!(
            schema_problems(&schema, "      done: {}\n"),
            [format!(
                "r.json: has the `$ref` `{reference}`, which points to no part of the schema"
            )],
            "{reference}, in an unused definition: {in_unused}"
        );
    }
}

#[test_log::test]
fn every_bad_ref_has_its_problem_in_the_order_found() {
    let schema = r##"{"type": "object", "properties": {"outcome": {"const": "done"},
        "a": {"$ref": "#/definitions/x"}, "b": {"$ref": "y.json"},
        "c": {"$ref": "#/definitions/a%20b"}, "d": {"$ref": "#/properties/list/items/1"},
        "list": {"items": [{}, {}]}},
        "required": ["outcome"], "definitions": {"a b": {}}}"##;

    assert_eq!(
        schema_problems(schema, "      done: {}\n"),
        [
            "r.json: has the `$ref` `#/definitions/x`, which points to no part of the schema",
            "r.json: has the `$ref` `y.json`, which points outside the schema's file",
        ]
    );
}

#[test_log::test]
fn a_file_that_only_a_schema_refers_to_is_no_file_that_linewright_uses() {
    let schema = r#"{"type": "object", "properties": {"outcome": {"const": "done"},
        "summary": {"$ref": "common.json"}}, "required": ["outcome"]}"#;

    assert_problems(
        &with(&[("r.json", schema), ("common.json", r#"{"type": "string"}"#)]),
        &[
            "common.json: is no file that Linewright uses: the pipeline does not name it",
            "r.json: has the `$ref` `common.json`, which points outside the schema's file",
        ],
    );
}

#[test_log::test]
fn a_result_schema_that_gives_outputs_has_that_problem() {
    let root = r#"{"type": "object", "properties": {"outcome": {"const": "done"},
        "outputs": {"type": "array"}}, "required": ["outcome"]}"#;
    let shapes = r#"{"oneOf": [{"type": "object", "properties": {"outcome": {"const": "done"},
        "outputs": {"type": "array"}}, "required": ["outcome"]}]}"#;

    for schema in [root, shapes] {
        assert_eq!(
            schema_problems(schema, "      done: {}\n"),
            ["r.json: has the key `outputs`: Linewright defines it from the stage's `can`"]
        );
    }
}

/// The contract of the stage `a`, whose agent can ask for `can`, and
/// whose result schema is `schema`.
fn contract_of(can: &str, schema: &str) -> Contract {
    let read = with(&[(PIPELINE_FILE, &pipeline_asking(can)), ("r.json", schema)]);
    let files = check(&read, None).unwrap();
    files
        .contract(&StageName::new("a").unwrap())
        .unwrap()
        .clone()
}

/// What the validator of `contract` says of `result`: each message, or
/// none.
fn messages(contract: &Contract, result: &Value) -> Vec<String> {
    contract
        .validator()
        .iter_errors(result)
        .map(|error| error.to_string())
        .collect()
}

#[test_log::test]
fn a_contract_holds_the_outputs_that_can_allows_and_no_others() {
    let contract = contract_of(
        "      add_comment: {}\n      create_issue: { max: 2 }\n",
        DONE,
    );
    let comment = json!({"type": "add_comment", "body": "Done."});
    let issue =
        json!({"type": "create_issue", "title": "Do it", "body": "", "temporary_id": "lw_abc"});

    for (result, valid) in [
        (json!({"outcome": "done"}), true),
        (json!({"outcome": "done", "outputs": []}), true),
        (
            json!({"outcome": "done", "outputs": [comment, issue]}),
            true,
        ),
        (
            json!({"outcome": "done", "outputs": [{"type": "add_comment"}]}),
            false,
        ),
        (
            json!({"outcome": "done", "outputs": [{"type": "add_labels", "labels": ["x"]}]}),
            false,
        ),
        (
            json!({"outcome": "done", "outputs": [{"type": "create_issue", "title": "A",
                "body": "", "temporary_id": "x"}]}),
            false,
        ),
    ] {
        assert_eq!(contract.validator().is_valid(&result), valid, "{result}");
    }

    let composed = contract.schema();
    let refs = references(composed);
    assert_ne!(refs, Vec::<String>::new());
    assert!(
        refs.iter().all(|reference| reference.starts_with('#')),
        "{refs:?}"
    );
    let alone = jsonschema::draft7::new(composed).unwrap();
    assert!(alone.is_valid(&json!({"outcome": "done", "outputs": [comment]})));
    assert!(!alone.is_valid(&json!({"outcome": "done", "outputs": [{"type": "add_comment"}]})));
}

#[test_log::test]
fn a_stage_that_can_ask_for_no_output_has_no_outputs_in_its_contract() {
    let contract = contract_of("", DONE);

    assert_eq!(contract.schema()["properties"].get("outputs"), None);
}

#[test_log::test]
fn the_settings_that_limit_what_the_agent_gives_are_in_the_contract() {
    let contract = contract_of(
        "      add_labels:\n        allowed: [\"area/*\", bug]\n        blocked: [area/secret]\n        \
         max-labels: 2\n        target: \"*\"\n      create_issue: { allowed-labels: [bug, feature] }\n      \
         add_comment: { target: \"*\", allows-comment-ids: [IC_1] }\n",
        DONE,
    );
    let labels = |labels: Value| {
        json!({"outcome": "done", "outputs": [{"type": "add_labels", "labels": labels,
            "item_number": 7}]})
    };

    assert_eq!(
        messages(&contract, &labels(json!(["area/ui", "bug"]))),
        Vec::<String>::new()
    );
    assert_ne!(
        messages(&contract, &labels(json!(["feature"]))),
        Vec::<String>::new()
    );
    assert_ne!(
        messages(&contract, &labels(json!(["area/secret"]))),
        Vec::<String>::new()
    );
    assert_ne!(
        messages(&contract, &labels(json!(["bug", "area/a", "area/b"]))),
        Vec::<String>::new()
    );
    assert_ne!(
        messages(
            &contract,
            &json!({"outcome": "done", "outputs": [{"type": "add_labels", "labels": ["bug"]}]})
        ),
        Vec::<String>::new(),
        "the number is required where `target` is \"*\""
    );
    let issue = |given: Value| {
        json!({"outcome": "done", "outputs": [{"type": "create_issue", "title": "A", "body": "",
            "labels": given}]})
    };
    assert!(contract.validator().is_valid(&issue(json!(["bug"]))));
    assert!(contract.validator().is_valid(&issue(json!("feature"))));
    assert!(!contract.validator().is_valid(&issue(json!(["wontfix"]))));
    assert!(!contract.validator().is_valid(&issue(json!("wontfix"))));
    let comment = |id: Value| {
        json!({"outcome": "done", "outputs": [{"type": "add_comment", "body": "B",
            "item_number": 1, "comment_id": id}]})
    };
    assert!(contract.validator().is_valid(&comment(json!("IC_1"))));
    assert!(!contract.validator().is_valid(&comment(json!("IC_2"))));
}

#[test_log::test]
fn a_comment_id_is_no_field_of_add_comment_unless_target_is_any_item() {
    let contract = contract_of("      add_comment: { allows-comment-ids: [IC_1] }\n", DONE);

    assert!(
        !contract
            .validator()
            .is_valid(&json!({"outcome": "done", "outputs": [
            {"type": "add_comment", "body": "B", "comment_id": "IC_1"}]}))
    );
}

/// Each `$ref` in `schema`.
fn references(schema: &Value) -> Vec<String> {
    match schema {
        Value::Object(map) => map
            .iter()
            .flat_map(|(key, value)| match (key.as_str(), value) {
                ("$ref", Value::String(reference)) => vec![reference.clone()],
                _ => references(value),
            })
            .collect(),
        Value::Array(entries) => entries.iter().flat_map(references).collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Vec::new(),
    }
}

#[test_log::test]
fn a_contract_holds_only_the_stores_parts_that_its_outputs_reach() {
    let contract = contract_of("      add_comment: {}\n      create_issue: {}\n", DONE);
    let schema = contract.schema();

    let keys: Vec<&String> = schema["definitions"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["linewright:depends-on", "linewright:output_id"]);
    let refs = references(schema);
    assert!(
        refs.contains(&"#/definitions/linewright:output_id".to_string()),
        "{refs:?}"
    );
    for reference in &refs {
        let pointer = reference.strip_prefix('#').unwrap();
        assert!(schema.pointer(pointer).is_some(), "{reference}");
    }
    assert_eq!(schema.get("$id"), None);
    assert_eq!(schema.get("$schema"), None);
    assert_eq!(schema.get("title"), None);
    assert_eq!(schema["type"], json!("object"));
}

#[test_log::test]
fn a_repository_definition_named_like_a_stores_part_keeps_its_meaning() {
    let schema = r##"{"type": "object", "properties": {"outcome": {"const": "done"},
        "next": {"$ref": "#/definitions/linewright:depends-on"}},
        "required": ["outcome", "next"],
        "definitions": {"linewright:depends-on": {"type": "integer"}}}"##;
    let contract = contract_of("      add_comment: {}\n", schema);
    let composed = contract.schema();

    assert_eq!(
        composed["definitions"]["linewright:depends-on"],
        json!({"type": "integer"})
    );
    assert_ne!(composed["definitions"].get("linewright:depends-on-2"), None);
    assert!(references(composed).contains(&"#/definitions/linewright:depends-on-2".to_string()));
    let comment = |depends: Value| {
        json!({"outcome": "done", "next": 3,
            "outputs": [{"type": "add_comment", "body": "B", "depends-on": depends}]})
    };
    for validator in [
        contract.validator(),
        &jsonschema::draft7::new(composed).unwrap(),
    ] {
        assert!(validator.is_valid(&comment(json!("x"))));
        assert!(!validator.is_valid(&comment(json!(3))));
        assert!(!validator.is_valid(&json!({"outcome": "done", "next": "x"})));
    }
}

#[test_log::test]
fn a_recursive_schema_passes_and_its_contract_means_what_it_says() {
    let schema = r##"{"oneOf": [
        {"type": "object", "properties": {"outcome": {"const": "done"},
         "tree": {"$ref": "#/definitions/tree"}}, "required": ["outcome", "tree"]},
        {"type": "object", "properties": {"outcome": {"const": "stuck"},
         "why": {"$ref": "#"}}, "required": ["outcome"]}],
        "definitions": {"tree": {"type": "object", "required": ["name"],
            "properties": {"name": {"type": "string"},
                "children": {"type": "array", "items": {"$ref": "#/definitions/tree"}}}}}}"##;
    let read = with(&[
        (
            PIPELINE_FILE,
            &pipeline_asking("      add_comment: {}\n")
                .replace("      done: {}\n", "      done: {}\n      stuck: {}\n"),
        ),
        ("r.json", schema),
    ]);
    let files = check(&read, None).unwrap();
    let contract = files.contract(&StageName::new("a").unwrap()).unwrap();
    let alone = jsonschema::draft7::new(contract.schema()).unwrap();

    for (result, valid) in [
        (
            json!({"outcome": "done", "tree": {"name": "a", "children": [{"name": "b",
                "children": [{"name": "c"}]}]},
                "outputs": [{"type": "add_comment", "body": "Done."}]}),
            true,
        ),
        (
            json!({"outcome": "done", "tree": {"name": "a", "children": [{"name": "b",
                "children": [{"children": []}]}]}}),
            false,
        ),
        (
            json!({"outcome": "done", "tree": {"name": "a"}, "outputs": [{"type": "add_comment"}]}),
            false,
        ),
        (
            json!({"outcome": "stuck", "why": {"outcome": "done", "tree": {"name": "a"}}}),
            true,
        ),
        (
            json!({"outcome": "stuck", "why": {"outcome": "done"}}),
            false,
        ),
        (json!({"outcome": "other"}), false),
    ] {
        assert_eq!(contract.validator().is_valid(&result), valid, "{result}");
        assert_eq!(alone.is_valid(&result), valid, "{result}");
    }
    assert_eq!(contract.schema()["type"], json!("object"));
}

/// Each key `definitions` in `schema`, at any depth.
fn definitions_in(schema: &Value) -> usize {
    match schema {
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| usize::from(key == "definitions") + definitions_in(value))
            .sum(),
        Value::Array(entries) => entries.iter().map(definitions_in).sum(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => 0,
    }
}

#[test_log::test]
fn a_written_out_schema_holds_what_it_refers_to_where_it_refers_to_it() {
    let schema = r##"{"type": "object", "properties": {"outcome": {"const": "done"},
        "summary": {"$ref": "#/definitions/summary"}},
        "required": ["outcome", "summary"],
        "definitions": {"summary": {"$ref": "#/definitions/text"},
        "text": {"type": "string", "minLength": 3}}}"##;
    let read = with(&[
        (
            PIPELINE_FILE,
            &pipeline_asking("      add_comment: {}\n      add_labels: { allowed: [bug] }\n"),
        ),
        ("r.json", schema),
    ]);
    let files = check(&read, None).unwrap();
    let contract = files.contract(&StageName::new("a").unwrap()).unwrap();
    let written = contract.written_out();

    assert_eq!(references(written), Vec::<String>::new());
    assert_eq!(definitions_in(written), 0, "{written:#}");
    let alone = jsonschema::draft7::new(written).unwrap();
    for result in [
        json!({"outcome": "done", "summary": "Fine"}),
        json!({"outcome": "done", "summary": "No"}),
        json!({"outcome": "done"}),
        json!({"outcome": "other", "summary": "Fine"}),
        json!({"outcome": "done", "summary": "Fine",
            "outputs": [{"type": "add_comment", "body": "Done."}]}),
        json!({"outcome": "done", "summary": "Fine", "outputs": [{"type": "add_comment"}]}),
        json!({"outcome": "done", "summary": "Fine",
            "outputs": [{"type": "add_labels", "labels": ["bug"]}]}),
        json!({"outcome": "done", "summary": "Fine",
            "outputs": [{"type": "add_labels", "labels": ["wontfix"]}]}),
        json!({"outcome": "done", "summary": "Fine",
            "outputs": [{"type": "create_issue", "title": "A", "body": ""}]}),
    ] {
        assert_eq!(
            alone.is_valid(&result),
            contract.validator().is_valid(&result),
            "{result}"
        );
    }
}

#[test_log::test]
fn a_recursive_schema_keeps_its_cycle_as_a_ref_with_its_target_under_definitions() {
    let schema = r##"{"type": "object", "properties": {"outcome": {"const": "done"},
        "tree": {"$ref": "#/definitions/tree"}}, "required": ["outcome"],
        "definitions": {"unused": {"type": "string"},
        "tree": {"type": "object", "properties": {"name": {"type": "string"},
        "children": {"type": "array", "items": {"$ref": "#/definitions/tree"}}},
        "required": ["name"]}}}"##;
    let read = with(&[("r.json", schema)]);
    let files = check(&read, None).unwrap();
    let contract = files.contract(&StageName::new("a").unwrap()).unwrap();
    let written = contract.written_out();

    let refs = references(written);
    assert_ne!(refs, Vec::<String>::new());
    assert!(
        refs.iter()
            .all(|reference| reference == "#/definitions/tree"),
        "{written:#}"
    );
    let definitions = written["definitions"].as_object().unwrap();
    assert_eq!(definitions.keys().collect::<Vec<_>>(), ["tree"]);
    assert_eq!(written["properties"]["tree"]["required"], json!(["name"]));
    let alone = jsonschema::draft7::new(written).unwrap();
    for result in [
        json!({"outcome": "done", "tree": {"name": "a", "children": [{"name": "b"}]}}),
        json!({"outcome": "done", "tree": {"name": "a",
            "children": [{"name": "b", "children": [{"children": []}]}]}}),
        json!({"outcome": "done", "tree": {"children": []}}),
    ] {
        assert_eq!(
            alone.is_valid(&result),
            contract.validator().is_valid(&result),
            "{result}"
        );
    }
}

#[test_log::test]
fn a_schema_that_two_stages_name_has_its_problems_once() {
    let pipeline = "workers:\n  w: {}\nstages:\n  a:\n    worker: w\n    prompt: p.md\n    \
                    result: r.json\n    next:\n      done:\n        then: b\n  b:\n    worker: \
                    w\n    prompt: p.md\n    result: r.json\n    next:\n      done: {}\n";

    assert_problems(
        &with(&[
            (PIPELINE_FILE, pipeline),
            ("r.json", r#"{"type": "string"}"#),
        ]),
        &["r.json: is not a JSON Schema of an object"],
    );
}

#[test_log::test]
fn a_prompt_with_another_placeholder_has_that_problem() {
    assert_problems(
        &with(&[(
            "p.md",
            "{{facts}}\n{{item}}\n{{event}}\n{{ticket}} and {{ticket}}, {{ item }}",
        )]),
        &[
            "p.md: uses the placeholder `{{ticket}}`: a prompt's placeholders are `{{facts}}`, \
             `{{item}}` and `{{event}}`",
            "p.md: uses the placeholder `{{ item }}`: a prompt's placeholders are `{{facts}}`, \
             `{{item}}` and `{{event}}`",
        ],
    );
}

#[test_log::test]
fn a_prompt_or_a_result_schema_that_is_not_a_file_under_linewright_has_that_problem() {
    let pipeline = pipeline_asking("")
        .replace("p.md", "../p.md")
        .replace("r.json", "results/r.json");

    assert_problems(
        &with(&[(PIPELINE_FILE, &pipeline), ("p.md", ""), ("r.json", "")]),
        &[
            "pipeline.yaml: the stage `a` names the prompt `../p.md`, which is not a file under \
             `.linewright/`",
            "pipeline.yaml: the stage `a` names the result schema `results/r.json`, which is not \
             a file under `.linewright/`",
        ],
    );
}

#[test_log::test]
fn a_file_that_nothing_names_and_is_not_hidden_has_that_problem() {
    assert_problems(
        &with(&[
            ("prompts/old.md", "x"),
            (".github/notes.md", "x"),
            ("prompts/.draft.md", "x"),
        ]),
        &["prompts/old.md: is no file that Linewright uses: the pipeline does not name it"],
    );
}

#[test_log::test]
fn the_pipeline_files_problems_come_first_then_each_other_files() {
    let pipeline = pipeline_asking("").replace("w: {}", "w: {colour: blue}");

    assert_problems(
        &with(&[
            (PIPELINE_FILE, &pipeline),
            ("config.yaml", "colour: blue\n"),
            ("a.md", "x"),
        ]),
        &[
            "pipeline.yaml: the worker `w` has the key `colour`: a worker's keys are the session \
             settings, `model`, `effort`, `session-timeout`, `session-env` and `session-pass-env`",
            "a.md: is no file that Linewright uses: the pipeline does not name it",
            "config.yaml: the repository's file has an unknown setting `colour`: the \
             repository's file holds `model`, `effort`, `session-timeout`, `session-env`, \
             `session-pass-env`, `maintenance` and `setup`",
        ],
    );
}

#[test_log::test]
fn without_a_pipeline_file_config_yaml_is_still_checked_and_every_other_file_is_unnamed() {
    let read = FilesRead::new([
        ("config.yaml".to_string(), b"effort: huge\n".to_vec()),
        ("p.md".to_string(), b"x".to_vec()),
    ]);

    assert_problems(
        &read,
        &[
            "pipeline.yaml: the file is not there",
            "config.yaml: the setting `effort` is \"huge\": it is `low`, `medium`, `high`, \
             `xhigh` or `max`",
            "p.md: is no file that Linewright uses: the pipeline does not name it",
        ],
    );
}

#[test_log::test]
fn a_pipeline_file_that_does_not_parse_leaves_unknown_which_files_it_names() {
    assert_eq!(
        problems(&with(&[(PIPELINE_FILE, "stages: [")])).len(),
        1,
        "only the pipeline file's own problem"
    );
}

#[test_log::test]
fn each_problem_of_config_yaml_is_in_the_specs_words() {
    let holds = "`model`, `effort`, `session-timeout`, `session-env`, `session-pass-env`, \
                 `maintenance` and `setup`";
    for (file, problem) in [
        (
            "max-runs: 9\n",
            format!(
                "the setting `max-runs` is the operator's: the repository's file holds {holds}"
            ),
        ),
        (
            "scorer:\n  model: opus\n",
            format!("the setting `scorer` is the operator's: the repository's file holds {holds}"),
        ),
        (
            "colour: blue\n",
            format!(
                "the repository's file has an unknown setting `colour`: the repository's file \
                 holds {holds}"
            ),
        ),
        (
            "setup: npm ci\n",
            "the setting `setup` is \"npm ci\", not a mapping: `setup` is a mapping holding \
             `command`, `max-age` and `timeout`; the command each session starts with is \
             `maintenance`"
                .to_string(),
        ),
        (
            "setup:\n  script: make\n",
            "`setup` has an unknown setting `script`: it holds `command`, `max-age` and `timeout`"
                .to_string(),
        ),
        (
            "model: [opus]\n",
            "the setting `model` is [\"opus\"], not a string, number or boolean".to_string(),
        ),
        (
            "session-pass-env: [A, [B]]\n",
            "the setting `session-pass-env` holds [\"B\"], not a variable's name".to_string(),
        ),
        (
            "session-env:\n  A: [x]\n",
            "the setting `session-env` sets `A` to [\"x\"], not a string".to_string(),
        ),
        (
            "session-env: [A]\n",
            "the setting `session-env` is [\"A\"], not a mapping of variables' values such as \
             `RUST_LOG: info`; `session-pass-env` names variables to pass"
                .to_string(),
        ),
        (
            "session-env: a\n",
            "the setting `session-env` is \"a\", not a mapping of variables' values such as \
             `RUST_LOG: info`"
                .to_string(),
        ),
        (
            "session-timeout: long\n",
            "the setting `session-timeout` is \"long\": expected number at 0".to_string(),
        ),
        (
            "effort: huge\n",
            "the setting `effort` is \"huge\": it is `low`, `medium`, `high`, `xhigh` or `max`"
                .to_string(),
        ),
        (
            "model: \"\"\n",
            "the setting `model` is empty: it names a model".to_string(),
        ),
    ] {
        assert_eq!(
            problems(&with(&[("config.yaml", file)])),
            [format!("config.yaml: {problem}")],
            "{file}"
        );
    }
}

/// The operator's settings: `session-pass-env` of `A` and `B_*`, and
/// `session-env` setting `SET`.
fn operator() -> SessionEnv {
    SessionEnv::new(
        PassEnv::new(["A".to_string(), "B_*".to_string()]).unwrap(),
        SetEnv::new([("SET".to_string(), "1".to_string())], &VARIABLES).unwrap(),
    )
}

#[test_log::test]
fn the_repositorys_variables_are_checked_against_the_operators_where_they_are_known() {
    let config = "session-pass-env: [A, B_C, B_*, B*, C]\nsession-env:\n  SET: 2\n  OWN: 3\n";
    let pipeline =
        pipeline_asking("").replace("w: {}", "w: {session-pass-env: [D], session-env: {SET: x}}");
    let read = with(&[(PIPELINE_FILE, &pipeline), ("config.yaml", config)]);

    assert_eq!(
        problems_with(&read, Some(&operator())),
        [
            "pipeline.yaml: the worker `w`: the setting `session-pass-env` names `D`, which the \
             operator's `session-pass-env` does not cover",
            "pipeline.yaml: the worker `w`: the setting `session-env` sets `SET`, which the \
             operator's `session-env` sets",
            "config.yaml: the setting `session-pass-env` names `B*`, which the operator's \
             `session-pass-env` does not cover",
            "config.yaml: the setting `session-pass-env` names `C`, which the operator's \
             `session-pass-env` does not cover",
            "config.yaml: the setting `session-env` sets `SET`, which the operator's \
             `session-env` sets",
        ]
    );
    assert_problems(&read, &[]);
}

#[test_log::test]
fn lines_put_each_problem_under_the_directory_given() {
    let problems = check(&FilesRead::default(), None).unwrap_err();

    assert_eq!(
        lines(".linewright", &problems),
        [".linewright/pipeline.yaml: the file is not there"]
    );
    assert_eq!(
        lines("repo/.linewright/", &problems),
        ["repo/.linewright/pipeline.yaml: the file is not there"]
    );
}

#[test_log::test]
fn a_ref_that_leads_back_to_itself_is_a_problem() {
    let schema = r##"{"type": "object", "oneOf": [{"$ref": "#/definitions/a"}],
        "definitions": {"a": {"$ref": "#/definitions/b"}, "b": {"$ref": "#/definitions/a"}}}"##;

    assert_eq!(
        schema_problems(schema, "      done: {}\n"),
        ["r.json: is not a JSON Schema: the `$ref` `#/definitions/a` leads back to itself"]
    );
}

#[test_log::test]
fn a_ref_into_a_shape_still_leads_there_in_the_contract() {
    let schema = r##"{"oneOf": [
        {"type": "object", "properties": {"outcome": {"const": "done"},
         "size": {"type": "integer", "maximum": 3}}, "required": ["outcome"]},
        {"type": "object", "properties": {"outcome": {"const": "more"},
         "size": {"$ref": "#/oneOf/0/properties/size"}}, "required": ["outcome"]}]}"##;
    let read = with(&[
        (
            PIPELINE_FILE,
            &pipeline_with_next("      done: {}\n      more: {}\n"),
        ),
        ("r.json", schema),
    ]);

    let files = check(&read, None).unwrap();

    let validator = files
        .contract(&StageName::new("a").unwrap())
        .unwrap()
        .validator();
    assert!(validator.is_valid(&json!({"outcome": "more", "size": 2})));
    assert!(!validator.is_valid(&json!({"outcome": "more", "size": 4})));
}

#[test_log::test]
fn a_shape_with_a_ref_keeps_the_refs_that_point_into_it_in_the_contract() {
    let schema = r##"{"$ref": "#/definitions/main", "type": "object",
        "properties": {"outcome": {"const": "done"}}, "required": ["outcome"],
        "definitions": {"main": {"type": "object", "properties": {"outcome": {"const": "done"},
            "size": {"$ref": "#/definitions/size"}}, "required": ["outcome"]},
            "size": {"type": "integer", "maximum": 3}}}"##;
    let contract = contract_of("      add_comment: {}\n", schema);
    let comment = json!([{"type": "add_comment", "body": "Done."}]);

    for validator in [
        contract.validator(),
        &jsonschema::draft7::new(contract.schema()).unwrap(),
    ] {
        assert!(validator.is_valid(&json!({"outcome": "done", "size": 2, "outputs": comment})));
        assert!(!validator.is_valid(&json!({"outcome": "done", "size": 4})));
        assert!(
            !validator.is_valid(&json!({"outcome": "done", "outputs": [{"type": "add_comment"}]}))
        );
    }
}

#[test_log::test]
fn a_percent_encoded_ref_names_the_definition_it_encodes() {
    let schema = r##"{"type": "object", "properties": {"outcome": {"const": "done"},
        "summary": {"$ref": "#/definitions/a%20b~1c"}}, "required": ["outcome"],
        "definitions": {"a b/c": {"type": "string"}}}"##;
    let read = with(&[("r.json", schema)]);

    let files = check(&read, None).unwrap();

    let validator = files
        .contract(&StageName::new("a").unwrap())
        .unwrap()
        .validator();
    assert!(validator.is_valid(&json!({"outcome": "done", "summary": "x"})));
    assert!(!validator.is_valid(&json!({"outcome": "done", "summary": 1})));
}

#[test_log::test]
fn a_ref_in_a_value_that_a_schema_holds_is_no_ref() {
    let schema = r#"{"type": "object", "properties": {"outcome": {"const": "done"},
        "link": {"const": {"$ref": "https://example.com/s.json"}}}, "required": ["outcome"]}"#;
    let read = with(&[("r.json", schema)]);

    let files = check(&read, None).unwrap();

    let validator = files
        .contract(&StageName::new("a").unwrap())
        .unwrap()
        .validator();
    assert!(validator.is_valid(&json!({
        "outcome": "done",
        "link": {"$ref": "https://example.com/s.json"}
    })));
}

#[test_log::test]
fn an_outcome_given_twice_in_one_enum_is_in_one_shape() {
    let schema = r#"{"type": "object", "properties": {"outcome": {"enum": ["done", "done"]}},
        "required": ["outcome"]}"#;

    assert_eq!(
        schema_problems(schema, "      done: {}\n"),
        Vec::<String>::new()
    );
}

#[test_log::test]
fn the_repositorys_session_env_does_not_set_what_linewright_sets_for_every_session() {
    assert_problems(
        &with(&[("config.yaml", "session-env:\n  TMPDIR: /tmp\n")]),
        &[
            "config.yaml: the setting `session-env` sets `TMPDIR`: Linewright sets `TMPDIR` for \
           sessions itself",
        ],
    );
}

use serde_json::json;

use super::*;
use crate::session_env::{PassEnv, SetEnv};
use crate::testing::VARIABLES;

/// The pipeline of one agent stage, `a`, of the worker `w`, which sends
/// `p.md` and takes `r.json`, with `next` as given.
fn pipeline_with_next(next: &str) -> String {
    format!(
        "workers:\n  w: {{}}\non:\n  - event: workitem.labeled\n    then: a\nstages:\n  a:\n    \
         worker: w\n    prompt: p.md\n    result: r.json\n    next:\n{next}"
    )
}

/// `pipeline_with_next` of `done`, doing `actions`.
fn pipeline_doing(actions: &str) -> String {
    pipeline_with_next(&format!("      done:\n        do: [{actions}]\n"))
}

/// A schema of one shape, whose outcome is `done`.
const DONE: &str =
    r#"{"type": "object", "properties": {"outcome": {"const": "done"}}, "required": ["outcome"]}"#;

/// The files `files`, by path, beside `pipeline_doing("")` with the
/// prompt `p.md` and the schema `DONE` at `r.json`, where `files` gives
/// none of them.
fn with(files: &[(&str, &str)]) -> FilesRead {
    let pipeline = pipeline_doing("");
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
fn a_reference_outside_linewright_or_to_no_file_or_to_no_json_has_that_problem() {
    let refers = |to: &str| {
        format!(
            r#"{{"type": "object", "properties": {{"outcome": {{"const": "done"}},
                "summary": {{"$ref": "{to}"}}}}, "required": ["outcome"]}}"#
        )
    };
    for (reference, other, problem) in [
        (
            "../../outside.json",
            None,
            "refers to `../../outside.json`, outside `.linewright/`",
        ),
        (
            "https://example.com/s.json",
            None,
            "refers to `https://example.com/s.json`, outside `.linewright/`",
        ),
        (
            "linewright:nothing",
            None,
            "refers to `linewright:nothing`, outside `.linewright/`",
        ),
        (
            "common.json",
            None,
            "refers to `common.json`, and `results/common.json` is not a file under \
             `.linewright/`",
        ),
        (
            "common.json",
            Some("not json"),
            "refers to `common.json`, and `results/common.json` is not JSON",
        ),
        (
            "common.json#/definitions/summary",
            Some("{}"),
            "refers to `common.json#/definitions/summary`, which `results/common.json` does not \
             hold",
        ),
        (
            "#/definitions/summary",
            None,
            "refers to `#/definitions/summary`, which `results/r.json` does not hold",
        ),
        (
            "linewright:issue#/definitions/nothing",
            None,
            "refers to `linewright:issue#/definitions/nothing`, which `linewright:issue` does \
             not hold",
        ),
    ] {
        let pipeline = pipeline_doing("").replace("r.json", "results/r.json");
        let schema = refers(reference);
        let mut files = vec![
            (PIPELINE_FILE, pipeline.as_str()),
            ("r.json", ""),
            ("results/r.json", schema.as_str()),
        ];
        files.extend(other.map(|text| ("results/common.json", text)));

        assert_eq!(
            problems(&with(&files)),
            [format!("results/r.json: {problem}")],
            "{reference}"
        );
    }
}

#[test_log::test]
fn a_file_that_a_schema_refers_to_is_one_of_the_pipelines_files_and_has_its_own_problems() {
    let schema = r#"{"type": "object", "properties": {"outcome": {"const": "done"},
        "summary": {"$ref": "common.json#/definitions/summary"},
        "comment": {"$ref": "linewright:issue#/definitions/comment"}},
        "required": ["outcome"]}"#;
    let common = r#"{"definitions": {"summary": {"$ref": "deeper.json"}}}"#;

    assert_problems(
        &with(&[("r.json", schema), ("common.json", common)]),
        &[
            "common.json: refers to `deeper.json`, and `deeper.json` is not a file under \
           `.linewright/`",
        ],
    );
    assert_problems(
        &with(&[
            ("r.json", schema),
            ("common.json", common),
            ("deeper.json", r#"{"type": "string"}"#),
        ]),
        &[],
    );
}

#[test_log::test]
fn a_key_that_an_action_reads_given_with_a_keyword_of_its_definition_has_that_problem() {
    let schema = r#"{"type": "object", "properties": {"outcome": {"enum": ["done", "more"]},
        "comment": {"description": "What it found.", "type": "string", "pattern": "x",
                    "maxLength": 9},
        "issues": {"maxItems": 2}},
        "required": ["outcome"]}"#;
    let next = "      done:\n        do: [comment]\n      more:\n        do: [comment, \
                workitem.create]\n";

    assert_eq!(
        schema_problems(schema, next),
        [
            "r.json: gives the key `comment`, which an action of the outcome `done` and `more` \
             reads, its `pattern` and `type`: Linewright defines them, and a stage's schema does \
             not repeat that definition"
        ]
    );
}

#[test_log::test]
fn a_contract_holds_the_definition_of_each_key_read_and_a_stages_own_limits() {
    let schema = r#"{"type": "object", "properties": {"outcome": {"const": "done"},
        "issues": {"description": "The tickets.", "maxItems": 1}},
        "required": ["outcome"]}"#;
    let read = with(&[
        (PIPELINE_FILE, &pipeline_doing("workitem.create")),
        ("r.json", schema),
    ]);
    let files = check(&read, None).unwrap();
    let contract = files.contract(&StageName::new("a").unwrap()).unwrap();
    let issue = |id: &str| json!({"id": id, "title": "Do it", "body": ""});

    let one = json!({"outcome": "done", "issues": [issue("a")]});
    let two = json!({"outcome": "done", "issues": [issue("a"), issue("b")]});
    let no_title = json!({"outcome": "done", "issues": [{"id": "a", "body": ""}]});
    assert!(contract.validator().is_valid(&one));
    assert!(!contract.validator().is_valid(&two));
    assert!(!contract.validator().is_valid(&no_title));

    let bundled = contract.harness_schema();
    let refs = references(bundled);
    assert_ne!(refs, Vec::<String>::new());
    assert!(
        refs.iter().all(|reference| reference.starts_with('#')),
        "{refs:?}"
    );
    assert_eq!(bundled["type"], json!("object"));
    let alone = jsonschema::draft7::new(bundled).unwrap();
    for (result, valid) in [(&one, true), (&two, false), (&no_title, false)] {
        assert_eq!(alone.is_valid(result), valid, "{result}");
    }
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
fn a_bundled_schema_of_shapes_holds_the_files_it_refers_to() {
    let schema = r#"{"oneOf": [
        {"type": "object", "properties": {"outcome": {"const": "done"},
         "summary": {"$ref": "common.json#/definitions/summary"}},
         "required": ["outcome", "summary"]},
        {"type": "object", "properties": {"outcome": {"const": "stuck"}},
         "required": ["outcome"]}]}"#;
    let common = r##"{"definitions": {"summary": {"$ref": "#/definitions/text"},
        "text": {"type": "string", "minLength": 3}}}"##;
    let read = with(&[
        (
            PIPELINE_FILE,
            &pipeline_with_next("      done:\n        do: [comment]\n      stuck: {}\n"),
        ),
        ("r.json", schema),
        ("common.json", common),
    ]);
    let files = check(&read, None).unwrap();
    let contract = files.contract(&StageName::new("a").unwrap()).unwrap();
    let alone = jsonschema::draft7::new(contract.harness_schema()).unwrap();

    for (result, valid) in [
        (
            json!({"outcome": "done", "summary": "Fine", "comment": "Done."}),
            true,
        ),
        (
            json!({"outcome": "done", "summary": "No", "comment": "Done."}),
            false,
        ),
        (
            json!({"outcome": "done", "summary": "Fine", "comment": " "}),
            false,
        ),
        (json!({"outcome": "stuck", "comment": " "}), true),
        (json!({"outcome": "other"}), false),
    ] {
        assert_eq!(contract.validator().is_valid(&result), valid, "{result}");
        assert_eq!(alone.is_valid(&result), valid, "{result}");
    }
    assert_eq!(contract.harness_schema()["type"], json!("object"));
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
    let pipeline = pipeline_doing("")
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
    let pipeline = pipeline_doing("").replace("w: {}", "w: {colour: blue}");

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
        pipeline_doing("").replace("w: {}", "w: {session-pass-env: [D], session-env: {SET: x}}");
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
fn a_shape_in_another_file_resolves_its_own_refs_in_that_file() {
    let schema = r#"{"oneOf": [{"$ref": "shapes.json#/done"}]}"#;
    let shapes = r##"{"definitions": {"outcome": {"const": "done"}},
        "done": {"type": "object", "required": ["outcome"],
                 "properties": {"outcome": {"$ref": "#/definitions/outcome"}}}}"##;
    let read = with(&[
        (PIPELINE_FILE, &pipeline_doing("comment")),
        ("r.json", schema),
        ("shapes.json", shapes),
    ]);

    let files = check(&read, None).unwrap();

    let contract = files.contract(&StageName::new("a").unwrap()).unwrap();
    assert!(
        contract
            .validator()
            .is_valid(&json!({"outcome": "done", "comment": "Done."}))
    );
    assert!(
        !contract
            .validator()
            .is_valid(&json!({"outcome": "done", "comment": " "}))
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
            &pipeline_with_next("      done:\n        do: [comment]\n      more: {}\n"),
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
fn a_percent_encoded_ref_names_the_file_and_the_definition_it_encodes() {
    let schema = r#"{"type": "object", "properties": {"outcome": {"const": "done"},
        "summary": {"$ref": "my%20defs.json#/definitions/a%20b"}}, "required": ["outcome"]}"#;
    let read = with(&[
        ("r.json", schema),
        (
            "my defs.json",
            r#"{"definitions": {"a b": {"type": "string"}}}"#,
        ),
    ]);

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
fn the_files_that_a_schema_with_a_problem_refers_to_are_still_named() {
    let schema = r#"{"type": 5, "properties": {"summary": {"$ref": "common.json"}}}"#;
    let found = problems(&with(&[
        ("r.json", schema),
        ("common.json", r#"{"type": "string"}"#),
    ]));

    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("r.json: is not a JSON Schema: "),
        "{found:?}"
    );
}

#[test_log::test]
fn a_file_that_a_schema_refers_to_that_is_no_json_schema_has_that_problem() {
    let schema = r#"{"type": "object", "properties": {"outcome": {"const": "done"},
        "summary": {"$ref": "common.json"}}, "required": ["outcome"]}"#;
    let found = problems(&with(&[
        ("r.json", schema),
        ("common.json", r#"{"type": 5}"#),
    ]));

    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("common.json: is not a JSON Schema: "),
        "{found:?}"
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

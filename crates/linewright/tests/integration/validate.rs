use std::path::Path;

use crate::programs::{lw_asking, lw_in};

const PIPELINE: &str = "workers:\n  w: {}\non:\n  - event: issue_labeled\n    then: a\n\
                        stages:\n  a:\n    worker: w\n    prompt: prompts/a.md\n    result: \
                        results/a.schema.json\n    can:\n      add_comment: {}\n    next:\n      done: {}\n";

const SCHEMA: &str = r#"{"type": "object", "properties": {"outcome": {"const": "done"}},
    "required": ["outcome"]}"#;

/// Writes `files`, by their paths under `dir`, into `dir`.
fn write(dir: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

#[test_log::test(tokio::test)]
async fn validate_prints_each_problem_with_its_file_and_fails() {
    let cwd = tempfile::tempdir().unwrap();
    let work_dir = tempfile::tempdir().unwrap();
    let runtime_dir = tempfile::tempdir().unwrap();
    write(
        &cwd.path().join(".linewright"),
        &[
            ("pipeline.yaml", &format!("{PIPELINE}colour: blue\n")),
            ("prompts/a.md", "Fix {{ticket}}."),
            ("results/a.schema.json", SCHEMA),
            ("config.yaml", "effort: huge\n"),
        ],
    );

    let ran = lw_asking(
        work_dir.path(),
        runtime_dir.path(),
        cwd.path(),
        &["validate"],
    )
    .await;

    assert_eq!(ran.code, Some(1), "{}", ran.stderr);
    assert_eq!(
        ran.stdout,
        ".linewright/pipeline.yaml: `colour` is not a key of a pipeline: its keys are `workers`, \
         `on` and `stages`\n\
         .linewright/config.yaml: the setting `effort` is \"huge\": it is `low`, `medium`, \
         `high`, `xhigh` or `max`\n\
         .linewright/prompts/a.md: uses the placeholder `{{ticket}}`: a prompt's placeholders \
         are `{{facts}}`, `{{item}}` and `{{event}}`\n"
    );
}

#[test_log::test(tokio::test)]
async fn validate_on_files_without_problems_prints_nothing_and_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let work_dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("files");
    write(
        &files,
        &[
            ("pipeline.yaml", PIPELINE),
            ("prompts/a.md", "Work on {{item}}."),
            ("results/a.schema.json", SCHEMA),
        ],
    );

    let ran = lw_in(work_dir.path(), &["validate", files.to_str().unwrap()]).await;

    assert_eq!(ran.code, Some(0), "{}", ran.stderr);
    assert_eq!(ran.stdout, "");
}

#[test_log::test(tokio::test)]
async fn validate_writes_the_directory_as_given() {
    let dir = tempfile::tempdir().unwrap();
    let work_dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("files");
    write(&files, &[("pipeline.yaml", "colour: blue\n")]);
    let given = format!("{}/", files.display());

    let ran = lw_in(work_dir.path(), &["validate", &given]).await;

    assert_eq!(ran.code, Some(1), "{}", ran.stderr);
    assert!(
        ran.stdout
            .starts_with(&format!("{}/pipeline.yaml: ", files.display())),
        "{}",
        ran.stdout
    );
}

#[test_log::test(tokio::test)]
async fn validate_help_says_what_it_checks_and_what_dir_is() {
    let work_dir = tempfile::tempdir().unwrap();

    let ran = lw_in(work_dir.path(), &["validate", "--help"]).await;

    assert_eq!(ran.code, Some(0), "{}", ran.stderr);
    assert!(
        ran.stdout.starts_with(
            "Check the pipeline in DIR as `serve` would.\n\nNeeds neither `serve` nor the \
             network. Prints each problem with its file, and fails if it found any.\n"
        ),
        "{}",
        ran.stdout
    );
    assert!(
        ran.stdout
            .contains("[DIR]\n          The directory of Linewright's files"),
        "{}",
        ran.stdout
    );
}

#[test_log::test(tokio::test)]
async fn validate_passes_the_pipeline_to_start_from() {
    let work_dir = tempfile::tempdir().unwrap();
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/default/.linewright");

    let ran = lw_in(work_dir.path(), &["validate", example.to_str().unwrap()]).await;

    assert_eq!(ran.code, Some(0), "{}", ran.stderr);
    assert_eq!(ran.stdout, "");
}

#[test_log::test(tokio::test)]
async fn validate_passes_linewrights_own_pipeline() {
    let work_dir = tempfile::tempdir().unwrap();
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.linewright");

    let ran = lw_in(work_dir.path(), &["validate", own.to_str().unwrap()]).await;

    assert_eq!(ran.code, Some(0), "{}", ran.stderr);
    assert_eq!(ran.stdout, "");
}

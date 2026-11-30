//! `scripts/check spec`: no line outside Markdown reaches the spec by a
//! relative path, and the image's build names none of it.

use crate::comment_check::reports_of;

/// A step up a directory, apart from the paths it starts, so that this file
/// reaches no spec itself.
const UP: &str = "../";

#[test_log::test]
fn a_path_that_reaches_the_spec_fails() {
    let logo = format!("const G: &str = include_str!(\"{UP}{UP}{UP}docs/specs/assets/g.svg\");");
    let glossary = format!("    root().join(\"{UP}GLOSSARY.md\")");

    assert_eq!(
        reports_of(
            "spec",
            &[
                ("docs/specs/assets/g.svg", "<svg/>\n"),
                ("crates/web/src/logos.rs", &format!("{logo}\n")),
                (
                    "scripts/terms.rs",
                    &format!("fn terms() -> PathBuf {{\n{glossary}\n}}\n")
                ),
            ]
        ),
        [
            format!("crates/web/src/logos.rs:1:{logo}"),
            format!("scripts/terms.rs:2:{glossary}"),
        ]
    );
}

#[test_log::test]
fn an_image_whose_build_takes_the_spec_fails() {
    let dockerfile = "FROM rust\n\
                      RUN --mount=type=bind,source=docs/specs/assets,target=docs/specs/assets \\\n    \
                      cargo build\n";

    assert_eq!(
        reports_of(
            "spec",
            &[
                ("Dockerfile", dockerfile),
                (".dockerignore", "*\n!crates/\n!docs/specs/assets/\n"),
            ]
        ),
        [
            ".dockerignore:3:!docs/specs/assets/",
            "Dockerfile:2:RUN --mount=type=bind,source=docs/specs/assets,target=docs/specs/assets \\",
        ]
    );
}

#[test_log::test]
fn a_spec_file_named_as_data_or_in_markdown_passes() {
    let code = "fn f() -> &'static str {\n    \"docs/specs/invoices.md\"\n}\n";
    let config = "spec-glob: \"{docs/specs/**/*.md,GLOSSARY.md}\"\n";
    let guide = format!("See [the spec]({UP}docs/specs/product.md).\n");

    assert_eq!(
        reports_of(
            "spec",
            &[
                ("src/f.rs", code),
                ("linewright.yaml", config),
                ("docs/guide.md", &guide),
            ]
        ),
        Vec::<String>::new()
    );
}

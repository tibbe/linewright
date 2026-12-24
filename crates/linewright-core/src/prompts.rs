//! What Linewright says to a session in its own words: the files of
//! `prompts/`, each filled in.

use std::path::Path;

use serde_json::Value;

use crate::attachments::{BadReference, Refusal};
use crate::domain;
use crate::outputs::ItemRef;
use crate::results::{Mismatch, ParseError};
use crate::store::json::{self, EventJson, ItemJson, NonEmpty};
use crate::store::operations::Reason;
use crate::trial::TrialCopy;

/// Each file of Linewright's own prompts, by its path under `prompts/`.
pub const FILES: &[(&str, &str)] = &[
    ("claude.md", CLAUDE),
    ("follow-ups/result-error.md", RESULT_ERROR),
    ("follow-ups/usage-limit-reset.md", USAGE_LIMIT_RESET),
    ("parts/attachment-invalid-url.md", ATTACHMENT_INVALID_URL),
    ("parts/attachment-kind.md", ATTACHMENT_KIND),
    ("parts/attachment-not-a-file.md", ATTACHMENT_NOT_A_FILE),
    ("parts/attachment-outside.md", ATTACHMENT_OUTSIDE),
    ("parts/attachment-refused.md", ATTACHMENT_REFUSED),
    ("parts/attachment-secret.md", ATTACHMENT_SECRET),
    ("parts/attachments.md", ATTACHMENTS),
    ("parts/dependency-cycle.md", DEPENDENCY_CYCLE),
    ("parts/duplicate-id.md", DUPLICATE_ID),
    ("parts/facts.md", FACTS),
    ("parts/held-credential.md", HELD_CREDENTIAL),
    ("parts/no-json-object.md", NO_JSON_OBJECT),
    ("parts/no-outcome.md", NO_OUTCOME),
    ("parts/no-types.md", NO_TYPES),
    ("parts/pushed-over.md", PUSHED_OVER),
    ("parts/pushed-secret-found.md", PUSHED_SECRET_FOUND),
    ("parts/pushed-secret.md", PUSHED_SECRET),
    ("parts/result.md", RESULT),
    ("parts/status-closes.md", STATUS_CLOSES),
    ("parts/status-reopens.md", STATUS_REOPENS),
    ("parts/too-many-accounts.md", TOO_MANY_ACCOUNTS),
    ("parts/too-many-outputs.md", TOO_MANY_OUTPUTS),
    ("parts/trial-output.md", TRIAL_OUTPUT),
    ("parts/unknown-dependency.md", UNKNOWN_DEPENDENCY),
    ("parts/unknown-id.md", UNKNOWN_ID),
    ("parts/unknown-outcome.md", UNKNOWN_OUTCOME),
    ("parts/unknown-review-comment.md", UNKNOWN_REVIEW_COMMENT),
    ("parts/unknown-thread.md", UNKNOWN_THREAD),
    ("parts/unknown-thread-any.md", UNKNOWN_THREAD_ANY),
    ("parts/unknown-type.md", UNKNOWN_TYPE),
    ("scorer.md", SCORER),
    ("scorer.schema.json", SCORER_SCHEMA),
];

const RESULT_ERROR: &str = include_str!("../prompts/follow-ups/result-error.md");
const USAGE_LIMIT_RESET: &str = include_str!("../prompts/follow-ups/usage-limit-reset.md");
const ATTACHMENTS: &str = include_str!("../prompts/parts/attachments.md");
const FACTS: &str = include_str!("../prompts/parts/facts.md");
const NO_JSON_OBJECT: &str = include_str!("../prompts/parts/no-json-object.md");
const NO_OUTCOME: &str = include_str!("../prompts/parts/no-outcome.md");
const TRIAL_OUTPUT: &str = include_str!("../prompts/parts/trial-output.md");
const UNKNOWN_OUTCOME: &str = include_str!("../prompts/parts/unknown-outcome.md");
const ATTACHMENT_INVALID_URL: &str = include_str!("../prompts/parts/attachment-invalid-url.md");
const ATTACHMENT_KIND: &str = include_str!("../prompts/parts/attachment-kind.md");
const ATTACHMENT_NOT_A_FILE: &str = include_str!("../prompts/parts/attachment-not-a-file.md");
const ATTACHMENT_OUTSIDE: &str = include_str!("../prompts/parts/attachment-outside.md");
const ATTACHMENT_REFUSED: &str = include_str!("../prompts/parts/attachment-refused.md");
const ATTACHMENT_SECRET: &str = include_str!("../prompts/parts/attachment-secret.md");
const DEPENDENCY_CYCLE: &str = include_str!("../prompts/parts/dependency-cycle.md");
const DUPLICATE_ID: &str = include_str!("../prompts/parts/duplicate-id.md");
const HELD_CREDENTIAL: &str = include_str!("../prompts/parts/held-credential.md");
const NO_TYPES: &str = include_str!("../prompts/parts/no-types.md");
const PUSHED_OVER: &str = include_str!("../prompts/parts/pushed-over.md");
const PUSHED_SECRET: &str = include_str!("../prompts/parts/pushed-secret.md");
const PUSHED_SECRET_FOUND: &str = include_str!("../prompts/parts/pushed-secret-found.md");
const RESULT: &str = include_str!("../prompts/parts/result.md");
const STATUS_CLOSES: &str = include_str!("../prompts/parts/status-closes.md");
const STATUS_REOPENS: &str = include_str!("../prompts/parts/status-reopens.md");
const TOO_MANY_ACCOUNTS: &str = include_str!("../prompts/parts/too-many-accounts.md");
const TOO_MANY_OUTPUTS: &str = include_str!("../prompts/parts/too-many-outputs.md");
const UNKNOWN_DEPENDENCY: &str = include_str!("../prompts/parts/unknown-dependency.md");
const UNKNOWN_ID: &str = include_str!("../prompts/parts/unknown-id.md");
const UNKNOWN_REVIEW_COMMENT: &str = include_str!("../prompts/parts/unknown-review-comment.md");
const UNKNOWN_THREAD: &str = include_str!("../prompts/parts/unknown-thread.md");
const UNKNOWN_THREAD_ANY: &str = include_str!("../prompts/parts/unknown-thread-any.md");
const UNKNOWN_TYPE: &str = include_str!("../prompts/parts/unknown-type.md");
const SCORER: &str = include_str!("../prompts/scorer.md");

/// `prompts/claude.md` as sent: Claude Code's harness prompt.
pub const CLAUDE: &str = include_str!("../prompts/claude.md");

/// The scorer's result schema.
pub const SCORER_SCHEMA: &str = include_str!("../prompts/scorer.schema.json");

/// `text` with each placeholder `{{NAME}}` that `values` names put in
/// place by its value, and each other placeholder left as it is.
fn fill(text: &str, values: &[(&str, &str)]) -> String {
    let mut filled = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(end) = rest[start..].find("}}").map(|end| start + end + 2) else {
            break;
        };
        let name = &rest[start + 2..end - 2];
        filled.push_str(&rest[..start]);
        match values.iter().find(|(named, _)| *named == name) {
            Some((_, value)) => filled.push_str(value),
            None => filled.push_str(&rest[start..end]),
        }
        rest = &rest[end..];
    }
    filled.push_str(rest);
    filled
}

/// A part as it is filled into a sentence: without its line ending.
fn part(text: &str, values: &[(&str, &str)]) -> String {
    fill(text, values)
        .trim_end_matches(['\n', '\r'])
        .to_string()
}

/// `values` each in backticks, joined by ", ", with " and " before the
/// last, such as "`a`, `b` and `c`".
pub fn listed<S: AsRef<str>>(values: &[S]) -> String {
    let coded: Vec<String> = values.iter().map(|v| format!("`{}`", v.as_ref())).collect();
    match coded.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// What every prompt's `{{facts}}` says of the repository and the session.
pub struct Facts<'a> {
    pub repo: &'a domain::Repo,
    pub default_branch: &'a str,
    /// The session's attachments directory.
    pub attachments: &'a Path,
}

/// `extensions`, each with its dot, in backticks, joined by ", ".
fn extensions((first, rest): (&str, impl Iterator<Item = &'static str>)) -> String {
    let coded = |extension: &str| format!("`.{extension}`");
    std::iter::once(coded(first))
        .chain(rest.map(coded))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `prompts/parts/facts.md`, filled in.
pub fn facts(facts: &Facts) -> String {
    let attachments = fill(
        ATTACHMENTS,
        &[
            ("directory", &facts.attachments.display().to_string()),
            ("kinds", &extensions(crate::attachments::attachable())),
            ("videos", &extensions(crate::attachments::videos())),
        ],
    );
    fill(
        FACTS,
        &[
            ("repo", &facts.repo.to_string()),
            ("default_branch", facts.default_branch),
            ("attachments", attachments.trim_end()),
        ],
    )
}

/// `prompts/scorer.md`, filled in for a trial of `target`, such as "the
/// stage triage", against `criteria`, with the trial's output in `trial`
/// and the scorer's result `schema` as JSON with an indent of two spaces and
/// its `$ref`s as they are, then a blank line and [`result`] for the
/// `schema`, as a stage's prompt ends.
pub fn scorer(
    facts: &Facts,
    target: &str,
    criteria: &str,
    trial: &TrialCopy,
    schema: &Value,
) -> String {
    let trial = fill(
        TRIAL_OUTPUT,
        &[
            ("outcome", &trial.outcome().display().to_string()),
            ("sessions", &trial.sessions().display().to_string()),
            ("writes", &trial.writes().display().to_string()),
        ],
    );
    let prompt = fill(
        SCORER,
        &[
            ("facts", self::facts(facts).trim_end()),
            ("target", target),
            ("criteria", criteria.trim_end()),
            ("trial", trial.trim_end()),
        ],
    );
    ending_with_result(&prompt, schema)
}

/// A repository's prompt `text`, with `{{facts}}` filled from `facts`, and
/// `{{item}}` and `{{event}}` with `item` and `event` as their JSON,
/// then a blank line and [`result`] for the stage's result `schema`.
pub fn stage(
    text: &str,
    facts: &Facts,
    item: &ItemJson,
    event: &EventJson,
    schema: &Value,
) -> String {
    let prompt = fill(
        text,
        &[
            ("facts", self::facts(facts).trim_end()),
            ("item", &json::render(item)),
            ("event", &json::render(event)),
        ],
    );
    ending_with_result(&prompt, schema)
}

/// `prompt`, then a blank line and [`result`] for `schema`.
fn ending_with_result(prompt: &str, schema: &Value) -> String {
    format!("{}\n\n{}", prompt.trim_end(), result(schema))
}

/// `prompts/parts/result.md`, with `schema`, the result schema that the
/// result is checked against, as JSON with an indent of two spaces and its
/// `$ref`s as they are.
pub fn result(schema: &Value) -> String {
    fill(RESULT, &[("schema", &schema_text(schema))])
}

/// `schema` as a prompt gives it: JSON with an indent of two spaces and
/// its `$ref`s as they are.
fn schema_text(schema: &Value) -> String {
    serde_json::to_string_pretty(schema).expect("a JSON value has only string keys")
}

/// `prompts/follow-ups/result-error.md`, with each of `reasons` that the
/// result failed for, joined by "; ".
pub fn result_error(reasons: &NonEmpty<String>) -> String {
    fill(RESULT_ERROR, &[("error", &joined(reasons))])
}

/// Each of `reasons` that a result failed for, joined by "; ".
pub fn joined(reasons: &NonEmpty<String>) -> String {
    reasons
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("; ")
}

/// `prompts/follow-ups/usage-limit-reset.md`.
pub fn usage_limit_reset() -> String {
    USAGE_LIMIT_RESET.to_string()
}

/// `values` each in backticks, joined by ", ".
fn coded<S: AsRef<str>>(values: &[S]) -> String {
    values
        .iter()
        .map(|value| format!("`{}`", value.as_ref()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `reason`, in the words of its part.
pub fn reason(reason: &Reason) -> String {
    match reason {
        Reason::TooManyOutputs { output, count, max } => part(
            TOO_MANY_OUTPUTS,
            &[
                ("output", output),
                ("count", &count.to_string()),
                ("max", &max.to_string()),
            ],
        ),
        Reason::TooManyAccounts { output, count, max } => part(
            TOO_MANY_ACCOUNTS,
            &[
                ("output", output),
                ("count", &count.to_string()),
                ("max", &max.to_string()),
            ],
        ),
        Reason::DuplicateId { key, id } => part(DUPLICATE_ID, &[("key", key), ("id", id)]),
        Reason::UnknownId { id } => part(UNKNOWN_ID, &[("id", id)]),
        Reason::UnknownDependency { id } => part(UNKNOWN_DEPENDENCY, &[("id", id)]),
        Reason::DependencyCycle { cycle } => {
            let places: Vec<String> = cycle.iter().map(|at| format!("`outputs[{at}]`")).collect();
            part(DEPENDENCY_CYCLE, &[("cycle", &places.join(" → "))])
        }
        Reason::Unreadable(why) => why.clone(),
        Reason::UnknownType { issue_type, types } => part(
            UNKNOWN_TYPE,
            &[("type", issue_type), ("types", &coded(types))],
        ),
        Reason::NoTypes { issue_type } => part(NO_TYPES, &[("type", issue_type)]),
        Reason::UnknownReviewComment { id } => part(UNKNOWN_REVIEW_COMMENT, &[("id", id)]),
        Reason::UnknownThread { thread } => part(UNKNOWN_THREAD, &[("thread", thread)]),
        Reason::UnknownThreadAny { thread } => part(UNKNOWN_THREAD_ANY, &[("thread", thread)]),
        Reason::StatusCloses { status, issue } => {
            let number = match issue {
                ItemRef::Number(number) => number.0.to_string(),
                ItemRef::Temporary(id) => id.to_string(),
            };
            part(STATUS_CLOSES, &[("status", status), ("number", &number)])
        }
        Reason::StatusReopens { status, number } => part(
            STATUS_REOPENS,
            &[("status", status), ("number", &number.0.to_string())],
        ),
        Reason::HeldCredential(held) => part(
            HELD_CREDENTIAL,
            &[
                ("commit", &held.commit),
                ("variable", &held.variable),
                ("file", &held.file),
            ],
        ),
        Reason::PushedOver { commits } => part(PUSHED_OVER, &[("commits", &coded(commits))]),
        Reason::PushedSecret(secrets) => {
            let found: Vec<String> = secrets
                .iter()
                .map(|secret| {
                    part(
                        PUSHED_SECRET_FOUND,
                        &[
                            ("kind", &secret.kind),
                            ("commit", &secret.commit),
                            ("path", &secret.path),
                        ],
                    )
                })
                .collect();
            part(PUSHED_SECRET, &[("secrets", &found.join("; "))])
        }
        Reason::Attachment(refusal) => attachment(refusal),
        Reason::AttachmentRefused { file, reason } => {
            part(ATTACHMENT_REFUSED, &[("file", file), ("reason", reason)])
        }
    }
}

/// The reason for `refusal` of a reference to an attachment.
fn attachment(refusal: &Refusal) -> String {
    match refusal {
        Refusal::Reference(BadReference::InvalidUrl { reference }) => {
            part(ATTACHMENT_INVALID_URL, &[("file", reference)])
        }
        Refusal::Reference(BadReference::Outside { reference }) => {
            part(ATTACHMENT_OUTSIDE, &[("file", reference)])
        }
        Refusal::Reference(BadReference::NotAFile { reference }) => {
            part(ATTACHMENT_NOT_A_FILE, &[("file", reference)])
        }
        Refusal::Reference(BadReference::Kind { reference }) => part(
            ATTACHMENT_KIND,
            &[
                ("file", reference),
                ("kinds", &extensions(crate::attachments::attachable())),
            ],
        ),
        Refusal::Secret {
            variable,
            reference,
        } => part(
            ATTACHMENT_SECRET,
            &[("file", reference), ("variable", variable)],
        ),
    }
}

/// The reasons a result cannot be used, for `error`: a part for a missing
/// JSON object or outcome, and the validator's message, at its place, for
/// any other mismatch.
pub fn parse_reasons(error: &ParseError) -> NonEmpty<String> {
    match error {
        ParseError::NotAnObject => NonEmpty::new(part(NO_JSON_OBJECT, &[]), vec![]),
        ParseError::Schema(mismatches) => mismatches.map(|mismatch| match mismatch {
            Mismatch::NoOutcome { outcomes } => {
                part(NO_OUTCOME, &[("outcomes", &listed(outcomes))])
            }
            Mismatch::UnknownOutcome { outcome, outcomes } => part(
                UNKNOWN_OUTCOME,
                &[("outcome", outcome), ("outcomes", &listed(outcomes))],
            ),
            Mismatch::At { at, error: message } => format!("`{at}`: {message}"),
            Mismatch::Whole { error: message } => message.clone(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use super::*;

    /// Every file under `dir`, by its path under `root`.
    fn files_under(root: &Path, dir: &Path, found: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files_under(root, &path, found);
            } else {
                let relative = path.strip_prefix(root).unwrap();
                found.insert(relative.to_string_lossy().into_owned());
            }
        }
    }

    #[test_log::test]
    fn every_file_of_the_prompts_is_embedded() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("prompts");
        let mut found = BTreeSet::new();
        files_under(&root, &root, &mut found);
        let embedded: BTreeSet<String> = FILES.iter().map(|(path, _)| (*path).into()).collect();
        assert_eq!(embedded, found);
        for (path, text) in FILES {
            assert_eq!(
                std::fs::read_to_string(root.join(path)).unwrap(),
                *text,
                "{path}"
            );
        }
    }

    #[test_log::test]
    fn a_list_names_each_value_in_backticks_with_and_before_the_last() {
        assert_eq!(listed(&["a"]), "`a`");
        assert_eq!(listed(&["a", "b"]), "`a` and `b`");
        assert_eq!(listed(&["a", "b", "c"]), "`a`, `b` and `c`");
    }

    #[test_log::test]
    fn the_facts_fill_every_placeholder() {
        let repo: domain::Repo = "owner/widgets".parse().unwrap();
        let facts = facts(&Facts {
            repo: &repo,
            default_branch: "main",
            attachments: Path::new("/work/attachments"),
        });

        assert!(!facts.contains("{{"), "{facts}");
        assert!(facts.contains("- Repository: `owner/widgets`"), "{facts}");
        assert!(facts.contains("`/work/attachments`"), "{facts}");
    }

    #[test_log::test]
    fn a_result_that_fails_its_schema_gives_the_reasons_of_the_contract() {
        let outcomes = vec!["judged".to_string(), "gave-up".into()];
        let mismatches = crate::results::Mismatches::new(
            Mismatch::UnknownOutcome {
                outcome: "finished".into(),
                outcomes: outcomes.clone(),
            },
            vec![
                Mismatch::NoOutcome { outcomes },
                Mismatch::At {
                    at: "/leak".into(),
                    error: "\"found\" is a required property".into(),
                },
            ],
        );

        assert_eq!(
            result_error(&parse_reasons(&ParseError::Schema(mismatches))),
            "Your final message could not be used: its `outcome` is `finished`, which is not one of `judged` and `gave-up`; it has no `outcome`, which is one of `judged` and `gave-up`; `/leak`: \"found\" is a required property\n\nAnswer again with only the result JSON object.\n"
        );
        assert_eq!(
            parse_reasons(&ParseError::NotAnObject),
            NonEmpty::new("it is not a JSON object alone".to_string(), vec![])
        );
    }

    /// The scorer's prompt for a trial of the stage triage against
    /// `criteria`.
    fn scorer_prompt(criteria: &str) -> String {
        let repo: domain::Repo = "owner/widgets".parse().unwrap();
        scorer(
            &Facts {
                repo: &repo,
                default_branch: "main",
                attachments: Path::new("/work/attachments"),
            },
            "the stage triage",
            criteria,
            &TrialCopy::at(Path::new("/work/trial")),
            &serde_json::json!({
                "properties": {"verdict": {"$ref": "#/definitions/verdict"}},
                "type": "object"
            }),
        )
    }

    #[test_log::test]
    fn the_scorers_prompt_ends_with_the_result_part_for_its_schema() {
        let prompt = scorer_prompt("It is labelled.");

        assert!(!prompt.contains("{{"), "{prompt}");
        assert!(
            prompt.ends_with(
                r##"say why.

End with your result. Your last message is the result: one JSON object that
matches this JSON Schema, and nothing else. Put no text and no code fence
around it.

```json
{
  "properties": {
    "verdict": {
      "$ref": "#/definitions/verdict"
    }
  },
  "type": "object"
}
```
"##
            ),
            "{prompt}"
        );
    }

    #[test_log::test]
    fn a_schema_placeholder_in_the_criteria_is_left_as_it_is() {
        let prompt = scorer_prompt("It says {{schema}} as it is.");

        assert!(prompt.contains("It says {{schema}} as it is."), "{prompt}");
        assert_eq!(prompt.matches("\"$ref\"").count(), 1, "{prompt}");
    }

    #[test_log::test]
    fn the_result_part_gives_the_schema_inside_its_json_fence_with_its_refs_as_they_are() {
        let schema = serde_json::json!({
            "definitions": {
                "linewright:node": {
                    "type": "object",
                    "properties": {"next": {"$ref": "#/definitions/linewright:node"}}
                }
            },
            "properties": {"outputs": {"$ref": "#/definitions/linewright:node"}},
            "type": "object"
        });

        assert_eq!(
            result(&schema),
            r##"End with your result. Your last message is the result: one JSON object that
matches this JSON Schema, and nothing else. Put no text and no code fence
around it.

```json
{
  "definitions": {
    "linewright:node": {
      "properties": {
        "next": {
          "$ref": "#/definitions/linewright:node"
        }
      },
      "type": "object"
    }
  },
  "properties": {
    "outputs": {
      "$ref": "#/definitions/linewright:node"
    }
  },
  "type": "object"
}
```
"##
        );
    }
}

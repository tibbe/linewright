//! The result a scorer's session ends with, read from its final message
//! and checked against Linewright's own `prompts/scorer.schema.json`.

use std::sync::LazyLock;

use jsonschema::error::ValidationErrorKind;
use jsonschema::{ValidationError, Validator};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::prompts::SCORER_SCHEMA;

/// What a scorer answers.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum ScorerResult {
    #[serde(rename = "judged")]
    Scored {
        correctness: Correctness,
        leak: Leak,
    },
    GaveUp {
        #[serde(deserialize_with = "trimmed")]
        reason: String,
    },
}

/// Whether a trial's output meets its task's criteria, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Correctness {
    #[serde(deserialize_with = "trimmed")]
    pub reasoning: String,
    pub verdict: Verdict,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// The output meets every criterion.
    Pass,
    Fail,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
        }
    }
}

/// Whether a session of a trial learned how the work turned out, and why:
/// a leak found always quotes a tool call that shows it. Kept as
/// `reasoning`, `found` and `calls`, with no calls for a leak not found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "LeakFields", into = "LeakFields")]
pub enum Leak {
    None { reasoning: String },
    Found { reasoning: String, calls: Calls },
}

impl Leak {
    pub fn found(&self) -> bool {
        matches!(self, Leak::Found { .. })
    }
}

/// The tool calls that show a leak, as the transcript has them: at least
/// one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Calls {
    first: String,
    rest: Vec<String>,
}

impl Calls {
    pub fn new(first: String, rest: Vec<String>) -> Calls {
        Calls { first, rest }
    }

    /// The calls, in the order the scorer gave them.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.first.as_str()).chain(self.rest.iter().map(String::as_str))
    }
}

#[derive(Serialize, Deserialize)]
struct LeakFields {
    #[serde(deserialize_with = "trimmed")]
    reasoning: String,
    found: bool,
    #[serde(default)]
    calls: Vec<String>,
}

impl TryFrom<LeakFields> for Leak {
    type Error = &'static str;

    fn try_from(fields: LeakFields) -> Result<Leak, &'static str> {
        let LeakFields {
            reasoning,
            found,
            calls,
        } = fields;
        if !found {
            return Ok(Leak::None { reasoning });
        }
        let mut calls = calls.into_iter();
        let first = calls
            .next()
            .ok_or("a leak found quotes at least one call")?;
        Ok(Leak::Found {
            reasoning,
            calls: Calls::new(first, calls.collect()),
        })
    }
}

impl From<Leak> for LeakFields {
    fn from(leak: Leak) -> LeakFields {
        match leak {
            Leak::None { reasoning } => LeakFields {
                reasoning,
                found: false,
                calls: vec![],
            },
            Leak::Found { reasoning, calls } => LeakFields {
                reasoning,
                found: true,
                calls: calls.iter().map(str::to_string).collect(),
            },
        }
    }
}

fn trimmed<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(String::deserialize(deserializer)?.trim().to_string())
}

struct Schema {
    validator: Validator,
    /// The `outcome` of each of the top-level `oneOf`'s shapes, in order.
    outcomes: Vec<String>,
}

static SCHEMA: LazyLock<Schema> =
    LazyLock::new(|| compile(SCORER_SCHEMA).expect("the scorer's schema compiles"));

fn compile(text: &str) -> Result<Schema, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let validator = jsonschema::options()
        .offline()
        .build(&value)
        .map_err(|e| e.to_string())?;
    let outcomes = value
        .get("oneOf")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|shape| {
            shape
                .pointer("/properties/outcome/const")
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| "a `oneOf` shape has no `outcome` const".to_string())
        })
        .collect::<Result<_, _>>()?;
    Ok(Schema {
        validator,
        outcomes,
    })
}

/// Why a session's final message holds no result Linewright can use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// The message holds no JSON object.
    NoJson,
    /// The result does not match its schema.
    Schema(Mismatches),
}

/// The ways a result does not match its schema: at least one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mismatches {
    first: Mismatch,
    rest: Vec<Mismatch>,
}

impl Mismatches {
    pub fn new(first: Mismatch, rest: Vec<Mismatch>) -> Mismatches {
        Mismatches { first, rest }
    }

    /// The mismatches, in the order the schema's validator found them.
    pub fn iter(&self) -> impl Iterator<Item = &Mismatch> {
        std::iter::once(&self.first).chain(&self.rest)
    }
}

/// One way a result does not match its schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mismatch {
    /// The result has no `outcome`, and the schema allows `outcomes`.
    NoOutcome { outcomes: Vec<String> },
    /// The result's `outcome` is none of the schema's `outcomes`: the
    /// string it holds, or its JSON where it is no string.
    UnknownOutcome {
        outcome: String,
        outcomes: Vec<String>,
    },
    /// The value at `at`, a JSON Pointer, does not match, as the
    /// validator's `error` says.
    At { at: String, error: String },
    /// The result as a whole does not match, as the validator's `error`
    /// says.
    Whole { error: String },
}

/// How `value` does not match `schema`, or `None` when it does. Where the
/// result names one of its outcomes, only that outcome's shape's mismatches
/// are given; where it names none that the schema allows, only that.
fn mismatches(schema: &Schema, value: &Value) -> Option<Mismatches> {
    let outcome = value.get("outcome");
    let named = schema
        .outcomes
        .iter()
        .position(|o| outcome.and_then(Value::as_str) == Some(o));
    let found: Vec<Mismatch> = match (outcome, named) {
        (_, Some(shape)) => schema
            .validator
            .iter_errors(value)
            .flat_map(|error| {
                let (ValidationErrorKind::OneOfNotValid { context }, true) =
                    (error.kind(), error.instance_path().as_str().is_empty())
                else {
                    return vec![mismatch(&error)];
                };
                context
                    .get(shape)
                    .into_iter()
                    .flatten()
                    .map(mismatch)
                    .collect::<Vec<_>>()
            })
            .collect(),
        _ if !value.is_object() => vec![Mismatch::Whole {
            error: "the result is not a JSON object".into(),
        }],
        (None, None) => vec![Mismatch::NoOutcome {
            outcomes: schema.outcomes.clone(),
        }],
        (Some(outcome), None) => vec![Mismatch::UnknownOutcome {
            outcome: outcome
                .as_str()
                .map_or_else(|| outcome.to_string(), str::to_string),
            outcomes: schema.outcomes.clone(),
        }],
    };
    let mut found = found.into_iter();
    let first = found.next()?;
    Some(Mismatches::new(first, found.collect()))
}

fn mismatch(error: &ValidationError<'_>) -> Mismatch {
    let at = error.instance_path().as_str();
    if at.is_empty() {
        Mismatch::Whole {
            error: error.to_string(),
        }
    } else {
        Mismatch::At {
            at: at.to_string(),
            error: error.to_string(),
        }
    }
}

/// The scorer's result in `message`, or why it holds none.
pub fn parse_scorer(message: &str) -> Result<ScorerResult, ParseError> {
    let value = json_value(message).ok_or(ParseError::NoJson)?;
    if let Some(mismatches) = mismatches(&SCHEMA, &value) {
        return Err(ParseError::Schema(mismatches));
    }
    serde_json::from_value(value).map_err(|e| {
        ParseError::Schema(Mismatches::new(
            Mismatch::Whole {
                error: e.to_string(),
            },
            vec![],
        ))
    })
}

pub fn json_value(message: &str) -> Option<Value> {
    serde_json::from_str(extract_json(message)?).ok()
}

/// The result's JSON in `message`: the whole message when it is one object,
/// else its last fenced code block when that holds one, else from its first
/// `{` to its last `}`.
fn extract_json(message: &str) -> Option<&str> {
    let trimmed = message.trim();
    if is_object(trimmed) {
        return Some(trimmed);
    }
    if let Some(block) = last_fenced_block(trimmed).map(str::trim)
        && is_object(block)
    {
        return Some(block);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    (start < end).then(|| &trimmed[start..=end])
}

fn is_object(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|v| v.is_object())
}

/// The content of the last fenced code block in `text`, whatever its info
/// string ([CommonMark](https://spec.commonmark.org/0.31.2/#fenced-code-blocks)).
fn last_fenced_block(text: &str) -> Option<&str> {
    #[derive(Clone, Copy)]
    struct OpenFence {
        fence_char: char,
        fence_len: usize,
        content_start: usize,
    }

    let mut last = None;
    let mut open: Option<OpenFence> = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let fence = line.trim_start();
        let fence_char = fence.chars().next().filter(|c| *c == '`' || *c == '~');
        let fence_len = fence_char.map_or(0, |c| fence.chars().take_while(|x| *x == c).count());
        match (open, fence_char) {
            (None, Some(c)) if fence_len >= 3 => {
                open = Some(OpenFence {
                    fence_char: c,
                    fence_len,
                    content_start: offset + line.len(),
                });
            }
            (Some(opened), Some(d))
                if opened.fence_char == d
                    && fence_len >= opened.fence_len
                    && fence[fence_len..].trim().is_empty() =>
            {
                last = Some(&text[opened.content_start..offset]);
                open = None;
            }
            _ => {}
        }
        offset += line.len();
    }
    last
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn rejected(result: &Value) -> Vec<Mismatch> {
        match parse_scorer(&result.to_string()) {
            Err(ParseError::Schema(mismatches)) => mismatches.iter().cloned().collect(),
            other => panic!("not a schema mismatch: {other:?}"),
        }
    }

    #[test_log::test]
    fn the_scorers_schema_compiles_offline() {
        compile(SCORER_SCHEMA).unwrap();
    }

    fn scored(leak: &Value) -> Value {
        json!({
            "outcome": "judged",
            "correctness": {"reasoning": "It triages the issue.", "verdict": "pass"},
            "leak": leak,
        })
    }

    #[test_log::test]
    fn a_score_with_a_found_leak_keeps_the_calls_that_show_it() {
        let result = parse_scorer(
            &scored(&json!({
                "reasoning": "It read the pull request.",
                "found": true,
                "calls": ["curl https://github.com/owner/widgets/pull/8"]
            }))
            .to_string(),
        );

        assert_eq!(
            result,
            Ok(ScorerResult::Scored {
                correctness: Correctness {
                    reasoning: "It triages the issue.".into(),
                    verdict: Verdict::Pass,
                },
                leak: Leak::Found {
                    reasoning: "It read the pull request.".into(),
                    calls: Calls::new(
                        "curl https://github.com/owner/widgets/pull/8".into(),
                        vec![]
                    ),
                },
            })
        );
    }

    #[test_log::test]
    fn a_found_leak_without_a_call_is_sent_back() {
        for leak in [
            json!({"reasoning": "It read the pull request.", "found": true}),
            json!({"reasoning": "It read the pull request.", "found": true, "calls": []}),
        ] {
            let found = rejected(&scored(&leak));

            assert!(
                found.iter().any(|m| matches!(
                    m,
                    Mismatch::At { at, .. } if at.starts_with("/leak")
                )),
                "{found:?}"
            );
        }
    }

    #[test_log::test]
    fn a_score_with_no_leak_needs_no_calls() {
        let result = parse_scorer(
            &scored(&json!({"reasoning": "It read only the issue.", "found": false})).to_string(),
        );

        assert!(
            matches!(
                &result,
                Ok(ScorerResult::Scored { leak: Leak::None { reasoning }, .. })
                    if reasoning == "It read only the issue."
            ),
            "{result:?}"
        );
    }

    #[test_log::test]
    fn a_scorer_that_gives_up_says_why() {
        let result = parse_scorer(
            &json!({"outcome": "gave-up", "reason": "The output is empty."}).to_string(),
        );

        assert_eq!(
            result,
            Ok(ScorerResult::GaveUp {
                reason: "The output is empty.".into()
            })
        );
    }

    #[test_log::test]
    fn an_outcome_the_schema_does_not_allow_lists_those_it_allows() {
        let outcomes = vec!["judged".to_string(), "gave-up".into()];
        assert_eq!(
            rejected(&json!({"outcome": "finished", "reason": "Done."})),
            [Mismatch::UnknownOutcome {
                outcome: "finished".into(),
                outcomes: outcomes.clone(),
            }]
        );
        assert_eq!(
            rejected(&json!({"reason": "Done."})),
            [Mismatch::NoOutcome { outcomes }]
        );
    }

    #[test_log::test]
    fn only_the_errors_of_the_shape_the_outcome_names_are_given() {
        assert!(matches!(
            rejected(&json!({"outcome": "gave-up"})).as_slice(),
            [Mismatch::Whole { error }] if error.contains("reason")
        ));
    }

    const RESULT: &str = r#"{"outcome": "gave-up", "reason": "Ran."}"#;

    fn reason(message: &str) -> Result<String, ParseError> {
        match parse_scorer(message)? {
            ScorerResult::GaveUp { reason } => Ok(reason),
            ScorerResult::Scored { .. } => panic!("scored"),
        }
    }

    #[test_log::test]
    fn a_message_braced_but_not_one_object_falls_through_to_its_last_fenced_block() {
        let message = format!(
            "{{ a draft }}\n\n```json\n{{\"summary\": \"Draft.\"}}\n```\n\n```\n{RESULT}\n```\n\nThat is {{ it }}"
        );
        assert_eq!(
            json_value(&message),
            Some(serde_json::from_str(RESULT).unwrap())
        );
        assert_eq!(reason(&message).unwrap(), "Ran.");
    }

    #[test_log::test]
    fn a_last_fenced_block_with_any_info_string_is_found() {
        for fence in ["```JSON", "```", "~~~ json"] {
            let close = &fence[..3];
            let message = format!("Here it is:\n\n{fence}\n{RESULT}\n{close}\n");
            assert_eq!(reason(&message), Ok("Ran.".to_string()), "{message}");
        }
    }

    #[test_log::test]
    fn prose_around_a_bare_object_still_parses() {
        let message = format!("Done. The result:\n{RESULT}\nThanks.");
        assert_eq!(reason(&message).unwrap(), "Ran.");
    }

    #[test_log::test]
    fn a_message_with_no_object_is_sent_back() {
        let error = parse_scorer("I think it's a bug.").unwrap_err();
        assert_eq!(error, ParseError::NoJson);
    }
}

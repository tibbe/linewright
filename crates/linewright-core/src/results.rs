//! The result a session's turn ends with, read from its last message, and
//! checked against a stage's contract or Linewright's own
//! `prompts/scorer.schema.json`.

use std::sync::{Arc, LazyLock};

use jsonschema::error::ValidationErrorKind;
use jsonschema::{ValidationError, Validator};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::prompts::SCORER_SCHEMA;
use crate::redaction::Redaction;
use crate::store::json::NonEmpty;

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
    value: Arc<Value>,
    validator: Validator,
    /// The `outcome` of each of the top-level `oneOf`'s shapes, in order,
    /// with the shape's index.
    shapes: Vec<(String, Option<usize>)>,
}

static SCHEMA: LazyLock<Schema> =
    LazyLock::new(|| compile(SCORER_SCHEMA).expect("the scorer's schema compiles"));

fn compile(text: &str) -> Result<Schema, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let validator = jsonschema::options()
        .offline()
        .build(&value)
        .map_err(|e| e.to_string())?;
    let shapes = value
        .get("oneOf")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, shape)| {
            shape
                .pointer("/properties/outcome/const")
                .and_then(Value::as_str)
                .map(|outcome| (outcome.to_string(), Some(index)))
                .ok_or_else(|| "a `oneOf` shape has no `outcome` const".to_string())
        })
        .collect::<Result<_, _>>()?;
    Ok(Schema {
        value: Arc::new(value),
        validator,
        shapes,
    })
}

/// A JSON object: the only thing a result can be.
#[derive(Clone, Debug, PartialEq)]
pub struct ResultObject(Value);

impl ResultObject {
    /// The object, as a JSON value.
    pub fn as_value(&self) -> &Value {
        &self.0
    }

    /// The object as JSON with an indent of two spaces.
    pub fn pretty(&self) -> String {
        serde_json::to_string_pretty(&self.0).expect("a JSON value has only string keys")
    }
}

impl From<serde_json::Map<String, Value>> for ResultObject {
    fn from(object: serde_json::Map<String, Value>) -> ResultObject {
        ResultObject(Value::Object(object))
    }
}

/// The result a turn's last `message` gives: one JSON object, with nothing
/// around it but whitespace, each string value in it redacted by
/// `redaction` however the message escaped it. Its keys are left as they
/// are.
///
/// # Errors
///
/// [`ParseError::NotAnObject`] where the message is anything else, such as
/// an object with text or a code fence around it.
pub fn read(message: &str, redaction: &Redaction) -> Result<ResultObject, ParseError> {
    match serde_json::from_str::<Value>(message) {
        Ok(object @ Value::Object(_)) => Ok(ResultObject(redacted(object, redaction))),
        _ => Err(ParseError::NotAnObject),
    }
}

/// `value` with each string value in it redacted by `redaction`.
fn redacted(value: Value, redaction: &Redaction) -> Value {
    match value {
        Value::String(text) => Value::String(redaction.apply(&text)),
        Value::Array(values) => Value::Array(
            values
                .into_iter()
                .map(|entry| redacted(entry, redaction))
                .collect(),
        ),
        Value::Object(entries) => Value::Object(
            entries
                .into_iter()
                .map(|(key, entry)| (key, redacted(entry, redaction)))
                .collect(),
        ),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_)) => other,
    }
}

/// Why a session's turn ended with no result Linewright can use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// The turn's last message is not a JSON object alone.
    NotAnObject,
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

    /// What `f` makes of each mismatch, in the same order.
    pub fn map<T>(&self, f: impl Fn(&Mismatch) -> T) -> NonEmpty<T> {
        NonEmpty::new(f(&self.first), self.rest.iter().map(f).collect())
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

/// The outcomes of a schema in the order of its shapes, each with the index
/// in its top-level `oneOf` of its shape, `None` for the root.
type Shapes<'a> = &'a [(String, Option<usize>)];

/// How `value` does not match the schema of `validator`, whose outcomes and
/// shapes are `shapes`, or `None` when it does. Where the result names one of
/// its outcomes, only that outcome's shape's mismatches are given; where it
/// names none that the schema allows, only that.
fn mismatches(validator: &Validator, shapes: Shapes<'_>, value: &Value) -> Option<Mismatches> {
    let outcomes = || -> Vec<String> { shapes.iter().map(|(o, _)| o.clone()).collect() };
    let outcome = value.get("outcome");
    let named = shapes
        .iter()
        .find(|(o, _)| outcome.and_then(Value::as_str) == Some(o.as_str()))
        .map(|(_, shape)| *shape);
    let found: Vec<Mismatch> = match (outcome, named) {
        (_, Some(shape)) => validator
            .iter_errors(value)
            .flat_map(|error| {
                let (ValidationErrorKind::OneOfNotValid { context }, true, Some(shape)) = (
                    error.kind(),
                    error.instance_path().as_str().is_empty(),
                    shape,
                ) else {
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
        (None, None) => vec![Mismatch::NoOutcome {
            outcomes: outcomes(),
        }],
        (Some(outcome), None) => vec![Mismatch::UnknownOutcome {
            outcome: outcome
                .as_str()
                .map_or_else(|| outcome.to_string(), str::to_string),
            outcomes: outcomes(),
        }],
    };
    let mut found = found.into_iter();
    let first = found.next()?;
    Some(Mismatches::new(first, found.collect()))
}

/// The outcome of `result`, a stage's, checked against the stage's
/// `contract`.
///
/// # Errors
///
/// The ways the result does not match the contract's schema.
pub fn check_stage(
    contract: &crate::pipeline::Contract,
    result: &ResultObject,
) -> Result<crate::pipeline::Outcome, Mismatches> {
    let value = result.as_value();
    let shapes: Vec<(String, Option<usize>)> = contract
        .shapes()
        .iter()
        .map(|(outcome, shape)| (outcome.as_str().to_string(), *shape))
        .collect();
    if let Some(mismatches) = mismatches(contract.validator(), &shapes, value) {
        return Err(mismatches);
    }
    let named = value.get("outcome").and_then(Value::as_str);
    contract
        .shapes()
        .iter()
        .find(|(outcome, _)| Some(outcome.as_str()) == named)
        .map(|(outcome, _)| outcome.clone())
        .ok_or_else(|| {
            Mismatches::new(
                Mismatch::NoOutcome {
                    outcomes: shapes.into_iter().map(|(outcome, _)| outcome).collect(),
                },
                vec![],
            )
        })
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

/// The scorer's result that `result` holds.
///
/// # Errors
///
/// The ways the result does not match the scorer's schema.
pub fn parse_scorer(result: &ResultObject) -> Result<ScorerResult, Mismatches> {
    let value = result.as_value();
    if let Some(mismatches) = mismatches(&SCHEMA.validator, &SCHEMA.shapes, value) {
        return Err(mismatches);
    }
    serde_json::from_value(value.clone()).map_err(|e| {
        Mismatches::new(
            Mismatch::Whole {
                error: e.to_string(),
            },
            vec![],
        )
    })
}

/// The scorer's schema, as the result is checked against it.
pub fn scorer_schema() -> Arc<Value> {
    SCHEMA.value.clone()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn object(value: Value) -> ResultObject {
        let Value::Object(object) = value else {
            panic!("not an object: {value}");
        };
        object.into()
    }

    fn rejected(result: &Value) -> Vec<Mismatch> {
        match parse_scorer(&object(result.clone())) {
            Err(mismatches) => mismatches.iter().cloned().collect(),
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
        let result = parse_scorer(&object(scored(&json!({
            "reasoning": "It read the pull request.",
            "found": true,
            "calls": ["curl https://github.com/owner/widgets/pull/8"]
        }))));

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
        let result = parse_scorer(&object(scored(
            &json!({"reasoning": "It read only the issue.", "found": false}),
        )));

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
        let result = parse_scorer(&object(
            json!({"outcome": "gave-up", "reason": "The output is empty."}),
        ));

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

    #[test_log::test]
    fn a_last_message_that_is_a_json_object_alone_is_read() {
        let read = read(
            " \n{\"outcome\": \"gave-up\", \"reason\": \"Empty.\"}\n\t",
            &Redaction::default(),
        )
        .unwrap();

        assert_eq!(
            read.as_value(),
            &json!({"outcome": "gave-up", "reason": "Empty."})
        );
    }

    #[test_log::test]
    fn a_secret_in_a_result_is_redacted_however_its_json_escapes_it() {
        let redaction = crate::testing::redaction_of(&[("GH_TOKEN", "ghp/s3cr3t")]);

        let read = read(
            r#"{"reason": "It is ghp\/s3cr\u0033t.", "outputs": [{"body": "ghp/s3cr3t"}]}"#,
            &redaction,
        )
        .unwrap();

        assert_eq!(
            read.as_value(),
            &json!({"reason": "It is [redacted].", "outputs": [{"body": "[redacted]"}]})
        );
    }

    #[test_log::test]
    fn a_last_message_that_is_not_a_json_object_alone_is_sent_back() {
        for message in [
            "",
            "Done.",
            "Here is my result: {\"outcome\": \"gave-up\"}",
            "```json\n{\"outcome\": \"gave-up\"}\n```",
            "{\"outcome\": \"gave-up\"} That is all.",
            "{\"outcome\": \"gave-up\"}\n{\"outcome\": \"gave-up\"}",
            "[{\"outcome\": \"gave-up\"}]",
            "\"gave-up\"",
        ] {
            assert_eq!(
                read(message, &Redaction::default()),
                Err(ParseError::NotAnObject),
                "{message:?}"
            );
        }
    }
}

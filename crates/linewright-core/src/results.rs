//! The result a scorer's session ends with, as the harness gives it, and
//! checked against Linewright's own `prompts/scorer.schema.json`.

use std::sync::{Arc, LazyLock};

use jsonschema::error::ValidationErrorKind;
use jsonschema::{ValidationError, Validator};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::prompts::SCORER_SCHEMA;
use crate::store::schemas;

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
    /// The schema, written out as the agent reads it.
    written_out: Arc<Value>,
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
    let written_out = schemas::written_out(&value).map_err(|e| e.to_string())?;
    Ok(Schema {
        written_out: Arc::new(written_out),
        validator,
        shapes,
    })
}

/// Why a session's turn ended with no result Linewright can use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// The turn ended with no result.
    NoResult,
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
        _ if !value.is_object() => vec![Mismatch::Whole {
            error: "the result is not a JSON object".into(),
        }],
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

/// The outcome of the structured `result` that a stage's turn ended with,
/// checked against the stage's `contract`, or why it is none.
///
/// # Errors
///
/// [`ParseError::NoResult`] where the turn gave none, and the ways the
/// result does not match the contract's schema otherwise.
pub fn check_stage(
    contract: &crate::pipeline::Contract,
    result: Option<&Value>,
) -> Result<crate::pipeline::Outcome, ParseError> {
    let value = result.ok_or(ParseError::NoResult)?;
    let shapes: Vec<(String, Option<usize>)> = contract
        .shapes()
        .iter()
        .map(|(outcome, shape)| (outcome.as_str().to_string(), *shape))
        .collect();
    if let Some(mismatches) = mismatches(contract.validator(), &shapes, value) {
        return Err(ParseError::Schema(mismatches));
    }
    let named = value.get("outcome").and_then(Value::as_str);
    contract
        .shapes()
        .iter()
        .find(|(outcome, _)| Some(outcome.as_str()) == named)
        .map(|(outcome, _)| outcome.clone())
        .ok_or_else(|| {
            ParseError::Schema(Mismatches::new(
                Mismatch::NoOutcome {
                    outcomes: shapes.into_iter().map(|(outcome, _)| outcome).collect(),
                },
                vec![],
            ))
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

/// The scorer's result in the structured `result` its turn ended with, or
/// why it is none.
pub fn parse_scorer(result: Option<&Value>) -> Result<ScorerResult, ParseError> {
    let value = result.ok_or(ParseError::NoResult)?;
    if let Some(mismatches) = mismatches(&SCHEMA.validator, &SCHEMA.shapes, value) {
        return Err(ParseError::Schema(mismatches));
    }
    serde_json::from_value(value.clone()).map_err(|e| {
        ParseError::Schema(Mismatches::new(
            Mismatch::Whole {
                error: e.to_string(),
            },
            vec![],
        ))
    })
}

/// The scorer's schema, as the harness is given it, written out as for a
/// stage's (`Contract::written_out`). It has no `$ref`, so it is the file
/// as it is.
pub fn scorer_schema() -> Arc<Value> {
    SCHEMA.written_out.clone()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn rejected(result: &Value) -> Vec<Mismatch> {
        match parse_scorer(Some(result)) {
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
        let result = parse_scorer(Some(&scored(&json!({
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
        let result = parse_scorer(Some(&scored(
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
        let result = parse_scorer(Some(
            &json!({"outcome": "gave-up", "reason": "The output is empty."}),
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
    fn a_turn_with_no_result_is_sent_back() {
        assert_eq!(parse_scorer(None).unwrap_err(), ParseError::NoResult);
    }

    #[test_log::test]
    fn the_scorers_schema_written_out_is_the_file_as_it_is() {
        let file: Value = serde_json::from_str(SCORER_SCHEMA).unwrap();

        assert_eq!(*scorer_schema(), file);
    }
}

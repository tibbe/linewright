use std::path::Path;

use serde_json::{Value, json};

use super::harness::Answer;
use super::trial_runs::entries;
use crate::cost::Usd;
use crate::trial::SessionSpent;

/// A scorer's result: the verdict `verdict`, and a leak found when `calls`
/// quotes any.
pub fn scored_as(verdict: &str, calls: &[&str]) -> Answer {
    json!({
        "outcome": "judged",
        "correctness": {"reasoning": format!("It is a {verdict}."), "verdict": verdict},
        "leak": {
            "reasoning": "I read every transcript.",
            "found": !calls.is_empty(),
            "calls": calls,
        },
    })
    .into()
}

/// The score kept in the output `out`.
pub fn score_in(out: &Path) -> Value {
    let text = std::fs::read_to_string(out.join("score.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// The names in the scorers' directory of the output `out`.
pub fn scorer_records(out: &Path) -> Vec<String> {
    let dir = out.join("scorer");
    if !dir.exists() {
        return vec![];
    }
    entries(&dir)
}

/// A scorer's session that started at noon on 17 November 2026 and cost
/// `money`.
pub fn scorer_session(money: Option<Usd>) -> SessionSpent {
    SessionSpent {
        started_at: "2026-11-17T12:00:00Z".parse().expect("a time"),
        money,
    }
}

//! A compiled-in catalog of what models charge per token, to estimate the
//! dollar cost of tokens that a harness counts but does not price.

use crate::cost::{Tokens, Usd};
use crate::work_settings::Effort;

/// What a model charges, in US dollars per million tokens of each kind.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rates {
    input: f64,
    output: f64,
    cache_write: f64,
    cache_read: f64,
}

impl Rates {
    const fn per_million(input: f64, output: f64, cache_write: f64, cache_read: f64) -> Rates {
        Rates {
            input,
            output,
            cache_write,
            cache_read,
        }
    }

    fn cost(self, tokens: Tokens) -> Option<Usd> {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a count past 2^53 tokens is priced to within a token"
        )]
        let dollars = (tokens.input as f64 * self.input
            + tokens.output as f64 * self.output
            + tokens.cache_write as f64 * self.cache_write
            + tokens.cache_read as f64 * self.cache_read)
            / 1_000_000.0;
        Usd::new(dollars)
    }
}

// Claude's standard API rates, with 5-minute cache writes, from
// <https://platform.claude.com/docs/en/about-claude/pricing> as of
// 2026-12-22. Claude Haiku 5.5 charges more for a request whose prompt is
// over 100,000 tokens, which a session's summed tokens cannot tell apart: it
// has its lower rates here.
const CLAUDE: &[(&str, Rates)] = &[
    (
        "claude-fable-5-2",
        Rates::per_million(8.0, 40.0, 10.0, 0.20),
    ),
    (
        "claude-mythos-5-2",
        Rates::per_million(8.0, 40.0, 10.0, 0.20),
    ),
    (
        "claude-fable-5-1",
        Rates::per_million(10.0, 50.0, 12.50, 0.25),
    ),
    (
        "claude-mythos-5-1",
        Rates::per_million(10.0, 50.0, 12.50, 0.25),
    ),
    ("claude-fable-5", Rates::per_million(10.0, 50.0, 12.50, 1.0)),
    (
        "claude-mythos-5",
        Rates::per_million(10.0, 50.0, 12.50, 1.0),
    ),
    ("claude-opus-5-6", Rates::per_million(4.0, 20.0, 5.0, 0.20)),
    ("claude-opus-5-5", Rates::per_million(4.0, 20.0, 5.0, 0.20)),
    ("claude-opus-5", Rates::per_million(5.0, 25.0, 6.25, 0.50)),
    ("claude-opus-4-8", Rates::per_million(5.0, 25.0, 6.25, 0.50)),
    ("claude-opus-4-7", Rates::per_million(5.0, 25.0, 6.25, 0.50)),
    ("claude-opus-4-6", Rates::per_million(5.0, 25.0, 6.25, 0.50)),
    ("claude-opus-4-5", Rates::per_million(5.0, 25.0, 6.25, 0.50)),
    (
        "claude-opus-4-1",
        Rates::per_million(15.0, 75.0, 18.75, 1.50),
    ),
    ("claude-opus-4", Rates::per_million(15.0, 75.0, 18.75, 1.50)),
    (
        "claude-sonnet-5-6",
        Rates::per_million(2.0, 10.0, 2.50, 0.10),
    ),
    (
        "claude-sonnet-5-5",
        Rates::per_million(2.0, 10.0, 2.50, 0.10),
    ),
    ("claude-sonnet-5", Rates::per_million(2.0, 10.0, 2.50, 0.20)),
    (
        "claude-sonnet-4-6",
        Rates::per_million(3.0, 15.0, 3.75, 0.30),
    ),
    (
        "claude-sonnet-4-5",
        Rates::per_million(3.0, 15.0, 3.75, 0.30),
    ),
    ("claude-sonnet-4", Rates::per_million(3.0, 15.0, 3.75, 0.30)),
    (
        "claude-haiku-5-5",
        Rates::per_million(0.10, 0.50, 0.125, 0.01),
    ),
    ("claude-haiku-4-5", Rates::per_million(1.0, 5.0, 1.25, 0.10)),
];

// The Gemini API's standard paid rates from
// <https://aistudio.google.com/docs/pricing> as of 2026-12-22, for the models
// <https://antigravity.google/docs/business/models.md> lists that the former
// gives rates for. Each has the rates the page gives from 2027 on: Gemini 3.6
// and 3.8 Flash's from 2027-01-01, which replace lower introductory ones, and
// the Gemini 4 models' cache writes at 1.25 times input from 2027-01-12. Other
// models' cache writes cost input. Gemini 3.1 Pro charges more for a prompt
// over 200,000 tokens, which a session's summed tokens cannot tell apart: it
// has its lower rates here.
const GEMINI: &[(&str, Rates)] = &[
    ("gemini-4-carbon", Rates::per_million(4.0, 20.0, 5.0, 0.20)),
    ("gemini-4-neon", Rates::per_million(3.0, 15.0, 3.75, 0.15)),
    (
        "gemini-4-hydrogen",
        Rates::per_million(1.50, 7.50, 1.875, 0.075),
    ),
    ("gemini-helium", Rates::per_million(1.50, 7.50, 1.50, 0.075)),
    (
        "gemini-3.8-flash",
        Rates::per_million(1.50, 7.50, 1.50, 0.15),
    ),
    (
        "gemini-3.6-flash",
        Rates::per_million(1.50, 7.50, 1.50, 0.15),
    ),
    (
        "gemini-3.1-pro-preview",
        Rates::per_million(2.0, 12.0, 2.0, 0.20),
    ),
];

/// The catalog's estimate of what `tokens` of `model` cost, by the model's
/// name as its harness gives it. A dated snapshot (`-20250929`), a bracketed
/// variant (`[1m]`) and an effort level (`-high`) at the end of the name
/// count as the model itself. `None` for a model the catalog lacks.
pub fn estimate(model: &str, tokens: Tokens) -> Option<Usd> {
    rates(model).and_then(|rates| rates.cost(tokens))
}

fn rates(model: &str) -> Option<Rates> {
    let model = model.split_once('[').map_or(model, |(name, _)| name);
    let model = strip_date(model);
    let model = Effort::ALL
        .iter()
        .find_map(|effort| model.strip_suffix(effort.name())?.strip_suffix('-'))
        .unwrap_or(model);
    CLAUDE
        .iter()
        .chain(GEMINI)
        .find(|(name, _)| *name == model)
        .map(|&(_, rates)| rates)
}

/// `model` without a trailing `-YYYYMMDD`.
fn strip_date(model: &str) -> &str {
    match model.rsplit_once('-') {
        Some((name, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => model,
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    fn tokens(input: u64, output: u64, cache_write: u64, cache_read: u64) -> Tokens {
        Tokens {
            input,
            output,
            cache_write,
            cache_read,
        }
    }

    fn dollars(model: &str, tokens: Tokens) -> Option<f64> {
        estimate(model, tokens).map(Usd::dollars)
    }

    #[test_log::test]
    fn each_kind_of_token_costs_its_models_rate() {
        let cost = dollars(
            "claude-opus-5-5",
            tokens(1_000_000, 100_000, 200_000, 10_000_000),
        )
        .unwrap();

        assert!(
            (cost - (4.0 + 2.0 + 1.0 + 2.0)).abs() < 1e-9,
            "Claude Opus 5.5 costs $4 input, $20 output, $5 cache write and $0.20 cache read \
             a million tokens, not {cost}"
        );
    }

    #[test_log::test]
    fn a_gemini_model_is_priced_by_its_rates() {
        let cost = dollars(
            "gemini-4-neon",
            tokens(2_000_000, 1_000_000, 1_000_000, 1_000_000),
        )
        .unwrap();

        assert!(
            (cost - (6.0 + 15.0 + 3.75 + 0.15)).abs() < 1e-9,
            "Gemini 4 Neon costs $3 input, $15 output, $3.75 cache write and $0.15 cache read \
             a million tokens, not {cost}"
        );
    }

    #[rstest]
    #[case::a_dated_snapshot("claude-sonnet-4-5-20250929", "claude-sonnet-4-5")]
    #[case::a_bracketed_variant("claude-opus-4-6[1m]", "claude-opus-4-6")]
    #[case::an_effort_level("claude-opus-5-5-high", "claude-opus-5-5")]
    #[case::an_extra_high_effort_level("gemini-4-neon-xhigh", "gemini-4-neon")]
    #[test_log::test]
    fn a_name_with_a_suffix_is_priced_as_its_model(#[case] named: &str, #[case] model: &str) {
        let used = tokens(1000, 2000, 3000, 4000);

        assert_eq!(dollars(named, used), dollars(model, used));
        assert!(dollars(model, used).is_some());
    }

    #[rstest]
    #[case::an_unknown_model("claude-judge-1")]
    #[case::a_composite_model("gemini-pro-orchestrator")]
    #[case::an_empty_name("")]
    #[test_log::test]
    fn a_model_the_catalog_lacks_has_no_estimate(#[case] model: &str) {
        assert_eq!(estimate(model, tokens(1000, 2000, 3000, 4000)), None);
    }

    #[test_log::test]
    fn no_tokens_cost_nothing() {
        assert_eq!(dollars("claude-haiku-4-5", Tokens::default()), Some(0.0));
    }
}

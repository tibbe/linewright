//! What a turn's model requests used, counted from the usage Codex tells
//! of each thread: the session's own and its sub-agents'.

use std::collections::BTreeMap;

use linewright_core::cost::{Figures, Spend, Tokens, TurnSpend};

use crate::protocol::{ThreadTokenUsage, TokenUsage};

/// What a thread's requests in the turn used: what its requests had used
/// before the turn, and what they have used by its last notice.
#[derive(Clone, Copy, Debug)]
struct Counted {
    before: TokenUsage,
    by_now: TokenUsage,
}

/// The usage of each thread a turn counts, by the thread's ID, as Codex
/// counts a turn's: the thread's total less its total at the turn's start:
/// <https://github.com/openai/codex/blob/main/codex-rs/core/src/tasks/mod.rs>.
#[derive(Debug, Default)]
pub(crate) struct Usage {
    counted: BTreeMap<String, Counted>,
    /// What each thread not yet counted is known to have used before the
    /// turn.
    known: BTreeMap<String, TokenUsage>,
}

impl Usage {
    /// Takes `total` as what `thread`'s requests used before the turn, such
    /// as the usage Codex restores when it resumes a thread. Once the turn
    /// counts the thread, it changes nothing.
    pub fn before_turn(&mut self, thread: &str, total: TokenUsage) {
        if !self.counted.contains_key(thread) {
            self.known.insert(thread.to_string(), total);
        }
    }

    /// Counts what `thread`'s requests have used as `usage` tells it, each
    /// request once however often it is told. A thread whose usage before
    /// the turn is not known used, before the turn, what its first notice's
    /// total holds beyond that notice's last request.
    pub fn told(&mut self, thread: &str, usage: ThreadTokenUsage) {
        let known = self.known.remove(thread);
        self.counted
            .entry(thread.to_string())
            .and_modify(|counted| counted.by_now = usage.total)
            .or_insert_with(|| Counted {
                before: known.unwrap_or_else(|| beyond(usage.total, usage.last)),
                by_now: usage.total,
            });
    }

    /// The turn's spend, each thread's counted under the model `model_of`
    /// gives it.
    pub fn spend(&self, model_of: impl Fn(&str) -> String) -> TurnSpend {
        let figures = self
            .counted
            .iter()
            .map(|(thread, counted)| {
                let spend = Spend {
                    tokens: Some(tokens(beyond(counted.by_now, counted.before))),
                    usd: None,
                };
                Figures([(model_of(thread), spend)].into())
            })
            .fold(Figures::default(), |all, thread| all.plus(&thread));
        TurnSpend::OfTurn(figures)
    }
}

/// What `after` used beyond `before`.
fn beyond(after: TokenUsage, before: TokenUsage) -> TokenUsage {
    TokenUsage {
        input_tokens: after.input_tokens.saturating_sub(before.input_tokens),
        cached_input_tokens: after
            .cached_input_tokens
            .saturating_sub(before.cached_input_tokens),
        cache_write_input_tokens: after
            .cache_write_input_tokens
            .saturating_sub(before.cache_write_input_tokens),
        output_tokens: after.output_tokens.saturating_sub(before.output_tokens),
    }
}

/// `usage` in Linewright's categories, which do not overlap: Codex's input
/// includes its cached input and its cache-write input.
fn tokens(usage: TokenUsage) -> Tokens {
    Tokens {
        input: usage
            .input_tokens
            .saturating_sub(usage.cached_input_tokens)
            .saturating_sub(usage.cache_write_input_tokens),
        output: usage.output_tokens,
        cache_write: usage.cache_write_input_tokens,
        cache_read: usage.cached_input_tokens,
    }
}

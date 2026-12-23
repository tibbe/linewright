//! The effort levels Codex takes for each model.

use linewright_core::work_settings::Effort;

const UP_TO_MAX: &[Effort] = &Effort::ALL;

const UP_TO_XHIGH: &[Effort] = &[Effort::Low, Effort::Medium, Effort::High, Effort::Xhigh];

/// Each model, by the name `model/list` gives it, and those of the
/// reasoning efforts it lists for it that are Linewright's levels:
/// <https://developers.openai.com/codex/app-server#models>. Codex 0.180.0
/// listed these.
const MODELS: [(&str, &[Effort]); 12] = [
    ("gpt-6.3-astra", UP_TO_MAX),
    ("gpt-6.2-sol", UP_TO_MAX),
    ("gpt-6.2-astra", UP_TO_MAX),
    ("gpt-6.1-terra", UP_TO_MAX),
    ("gpt-6.1-sol", UP_TO_MAX),
    ("gpt-6-astra", UP_TO_MAX),
    ("gpt-6-sol", UP_TO_MAX),
    ("gpt-6-luna", UP_TO_MAX),
    ("gpt-5.6-sol", UP_TO_MAX),
    ("gpt-5.6-terra", UP_TO_MAX),
    ("gpt-5.6-luna", UP_TO_MAX),
    ("gpt-5.5", UP_TO_XHIGH),
];

/// The levels Codex takes for `model`: `None` for a model not known to take
/// only some.
pub(crate) fn levels(model: &str) -> Option<&'static [Effort]> {
    MODELS
        .iter()
        .find(|(name, _)| *name == model)
        .map(|&(_, levels)| levels)
}

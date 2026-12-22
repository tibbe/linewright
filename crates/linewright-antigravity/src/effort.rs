//! The effort levels Antigravity CLI takes for each model.

use linewright_core::work_settings::Effort;

const UP_TO_XHIGH: &[Effort] = &[Effort::Low, Effort::Medium, Effort::High, Effort::Xhigh];

const UP_TO_HIGH: &[Effort] = &[Effort::Low, Effort::Medium, Effort::High];

const MEDIUM_AND_HIGH: &[Effort] = &[Effort::Medium, Effort::High];

/// Each model, by the slug `agy models` lists it by less any effort, and the
/// levels it lists for it, which `--effort` takes:
/// <https://antigravity.google/docs/cli/headless#select-a-model-effort-or-agent>,
/// <https://antigravity.google/docs/models>.
const MODELS: [(&str, &[Effort]); 8] = [
    ("gemini-4-neon", UP_TO_XHIGH),
    ("gemini-4-carbon", UP_TO_HIGH),
    ("gemini-helium", UP_TO_XHIGH),
    ("gemini-4-hydrogen", UP_TO_XHIGH),
    ("gemini-4-argon", MEDIUM_AND_HIGH),
    ("gemini-3.8-flash", MEDIUM_AND_HIGH),
    ("gemini-3.7-flash", MEDIUM_AND_HIGH),
    ("gemini-3.6-flash", MEDIUM_AND_HIGH),
];

/// The part of an Orchestrator model's slug that names it, as in
/// `gemini-pro-orchestrator` and `gemini-pro-orchestrator-neon`. Its planner
/// and executor take their effort from `/model`, and `--effort` does not
/// apply to it: <https://antigravity.google/docs/models#orchestrator>.
const ORCHESTRATOR: &str = "orchestrator";

/// The effort levels Antigravity CLI takes for the model it names `model`,
/// which may end in an effort level (`gemini-4-neon-high`): none for an
/// Orchestrator model, and `None` for a model not known to take only some.
pub(crate) fn levels(model: &str) -> Option<&'static [Effort]> {
    if model.split('-').any(|part| part == ORCHESTRATOR) {
        return Some(&[]);
    }
    let model = Effort::ALL
        .iter()
        .find_map(|effort| model.strip_suffix(effort.name())?.strip_suffix('-'))
        .unwrap_or(model);
    MODELS
        .iter()
        .find(|(name, _)| *name == model)
        .map(|&(_, levels)| levels)
}

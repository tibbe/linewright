use linewright_core::work_settings::Effort;

const EVERY_LEVEL: &[Effort] = &Effort::ALL;

const NO_XHIGH: &[Effort] = &[Effort::Low, Effort::Medium, Effort::High, Effort::Max];

/// The effort levels Claude Code takes for the model it names `model`, or
/// `None` where the name is no model ID of Claude's, such as the alias
/// `opus`, whose model depends on the provider. An ID may carry a
/// provider's prefix (`anthropic.`), a date or a suffix (`[1m]`).
///
/// The levels of each model, and that a model the table leaves out has no
/// effort setting:
/// <https://code.claude.com/docs/en/model-config#choose-an-effort-level>.
/// The IDs that put a version below 4 first, such as `claude-3-7-sonnet`,
/// are of models older than any in it.
pub(crate) fn levels(model: &str) -> Option<&'static [Effort]> {
    let (_, id) = model.split_once("claude-")?;
    let mut parts = id.split(|c: char| !c.is_ascii_alphanumeric());
    let family = parts.next()?;
    if let Some(major) = version_part(family) {
        return (major < 4).then_some(&[]);
    }
    let major = version_part(parts.next()?)?;
    let minor = parts.next().and_then(version_part).unwrap_or(0);
    let version = (major, minor);
    let levels: &[Effort] = match family {
        "fable" => EVERY_LEVEL,
        "opus" if version >= (4, 7) => EVERY_LEVEL,
        "sonnet" if version >= (5, 0) => EVERY_LEVEL,
        "haiku" if version >= (5, 5) => EVERY_LEVEL,
        "opus" | "sonnet" if version == (4, 6) => NO_XHIGH,
        "opus" | "sonnet" | "haiku" => &[],
        _ => return None,
    };
    Some(levels)
}

/// The number `part` of a model ID is, where it is a version's part rather
/// than a date.
fn version_part(part: &str) -> Option<u32> {
    if part.is_empty() || part.len() > 2 {
        return None;
    }
    part.parse().ok()
}

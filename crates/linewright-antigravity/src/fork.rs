//! Where a copy of a session forks its conversation.

use crate::acp::{ForkPoint, ReplayedTurn};

/// Why a copy of a session cannot fork its conversation.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unforkable {
    #[error("the conversation holds {replayed} turn(s), fewer than the {kept} of the copy")]
    FewerTurns { replayed: usize, kept: usize },
    /// The copy ends before the conversation's last turn, and `agy` at the
    /// version, if it names one, cannot fork after an earlier one.
    #[error(
        "the copy ends at an earlier turn, and agy {} cannot fork after one",
        .0.as_deref().unwrap_or("of an unnamed version")
    )]
    TooOld(Option<String>),
    #[error("turn {0} of the conversation, where the copy ends, holds no message to fork after")]
    NoMessage(usize),
}

/// The first version of `agy` that forks after the turn of the message that
/// `_meta.jetbrains.air.fork` names, where earlier ones fork the whole
/// conversation: <https://antigravity.google/docs/changelog>.
const FORKS_AFTER_A_TURN: [u64; 3] = [1, 6, 0];

/// Where to fork a conversation that `agy` at `version` replays as
/// `replayed`, for a copy of a session holding `kept` of its turns: at its
/// latest point when it holds that many, and else after a message of turn
/// `kept`.
///
/// # Errors
///
/// [`Unforkable::FewerTurns`] when the conversation holds fewer turns than
/// the copy, [`Unforkable::TooOld`] when it holds more and `agy`'s version
/// is before 1.6.0 or is not one of `MAJOR.MINOR.PATCH`, and
/// [`Unforkable::NoMessage`] when turn `kept` holds no message of the
/// agent's.
pub fn fork_point(
    kept: usize,
    replayed: &[ReplayedTurn],
    version: Option<&str>,
) -> Result<ForkPoint, Unforkable> {
    if replayed.len() == kept {
        return Ok(ForkPoint::Latest);
    }
    if replayed.len() < kept {
        return Err(Unforkable::FewerTurns {
            replayed: replayed.len(),
            kept,
        });
    }
    if !version.is_some_and(forks_after_a_turn) {
        return Err(Unforkable::TooOld(version.map(str::to_string)));
    }
    kept.checked_sub(1)
        .and_then(|at| replayed.get(at))
        .and_then(|turn| turn.messages.last())
        .map(|message| ForkPoint::AfterTurnWith(message.clone()))
        .ok_or(Unforkable::NoMessage(kept))
}

/// Whether `agy` at `version`, `MAJOR.MINOR.PATCH` with any pre-release
/// after a `-` or build after a `+`, forks after a turn: a pre-release of
/// the first that does comes before it: <https://semver.org/#spec-item-11>.
fn forks_after_a_turn(version: &str) -> bool {
    let built = version
        .split_once('+')
        .map_or(version, |(release, _)| release);
    let (release, pre_release) = match built.split_once('-') {
        Some((release, _)) => (release, true),
        None => (built, false),
    };
    let parts: Option<Vec<u64>> = release.split('.').map(|part| part.parse().ok()).collect();
    match parts.as_deref() {
        Some(&[major, minor, patch]) => {
            let at = [major, minor, patch];
            at > FORKS_AFTER_A_TURN || (at == FORKS_AFTER_A_TURN && !pre_release)
        }
        _ => false,
    }
}

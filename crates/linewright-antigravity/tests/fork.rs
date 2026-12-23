//! Where a copy of an Antigravity session forks its conversation.

use linewright_antigravity::acp::{ForkPoint, MessageId, ReplayedTurn};
use linewright_antigravity::fork::{Unforkable, fork_point};

/// A replay of turns holding the messages `step-N` of each of `turns`.
fn replay(turns: Vec<Vec<u32>>) -> Vec<ReplayedTurn> {
    turns
        .into_iter()
        .map(|messages| ReplayedTurn {
            messages: messages
                .into_iter()
                .map(|n| MessageId(format!("step-{n}")))
                .collect(),
        })
        .collect()
}

fn after(message: &str) -> ForkPoint {
    ForkPoint::AfterTurnWith(MessageId(message.into()))
}

#[rstest::rstest]
#[case::whole(2, vec![vec![1], vec![3, 5]], Some("1.6.3"), Ok(ForkPoint::Latest))]
#[case::whole_on_agy_before_1_6_0(2, vec![vec![1], vec![3]], Some("1.5.28"), Ok(ForkPoint::Latest))]
#[case::whole_with_an_interrupted_last_turn(2, vec![vec![1], vec![]], Some("1.6.3"), Ok(ForkPoint::Latest))]
#[case::after_the_last_message_of_turn_n(2, vec![vec![1], vec![3, 5], vec![7]], Some("1.6.3"), Ok(after("step-5")))]
#[case::on_agy_1_6_0(1, vec![vec![1], vec![3]], Some("1.6.0"), Ok(after("step-1")))]
#[case::on_a_later_minor_version(1, vec![vec![1], vec![3]], Some("1.10.0"), Ok(after("step-1")))]
#[case::on_a_later_major_version(1, vec![vec![1], vec![3]], Some("2.0.0"), Ok(after("step-1")))]
#[case::on_a_build_of_1_6_0(1, vec![vec![1], vec![3]], Some("1.6.0+abc"), Ok(after("step-1")))]
#[case::fewer_turns(3, vec![vec![1], vec![3]], Some("1.6.3"), Err(Unforkable::FewerTurns { replayed: 2, kept: 3 }))]
#[case::on_agy_before_1_6_0(1, vec![vec![1], vec![3]], Some("1.5.30"), Err(Unforkable::TooOld(Some("1.5.30".into()))))]
#[case::on_a_pre_release_of_1_6_0(1, vec![vec![1], vec![3]], Some("1.6.0-rc.1"), Err(Unforkable::TooOld(Some("1.6.0-rc.1".into()))))]
#[case::on_an_unnamed_version(1, vec![vec![1], vec![3]], None, Err(Unforkable::TooOld(None)))]
#[case::on_a_version_of_another_form(1, vec![vec![1], vec![3]], Some("1.6"), Err(Unforkable::TooOld(Some("1.6".into()))))]
#[case::turn_n_without_a_message(1, vec![vec![], vec![3]], Some("1.6.3"), Err(Unforkable::NoMessage(1)))]
#[test_log::test]
fn a_copy_forks_at_the_latest_point_after_turn_n_or_not_at_all(
    #[case] kept: usize,
    #[case] replayed: Vec<Vec<u32>>,
    #[case] version: Option<&str>,
    #[case] expected: Result<ForkPoint, Unforkable>,
) {
    assert_eq!(fork_point(kept, &replay(replayed), version), expected);
}

#[rstest::rstest]
#[case::fewer_turns(
    Unforkable::FewerTurns { replayed: 1, kept: 2 },
    "the conversation holds 1 turn(s), fewer than the 2 of the copy"
)]
#[case::too_old(
    Unforkable::TooOld(Some("1.5.30".into())),
    "the copy ends at an earlier turn, and agy 1.5.30 cannot fork after one"
)]
#[case::of_an_unnamed_version(
    Unforkable::TooOld(None),
    "the copy ends at an earlier turn, and agy of an unnamed version cannot fork after one"
)]
#[case::no_message(
    Unforkable::NoMessage(2),
    "turn 2 of the conversation, where the copy ends, holds no message to fork after"
)]
#[test_log::test]
fn why_a_copy_cannot_fork_says_what_holds_it_back(#[case] why: Unforkable, #[case] says: &str) {
    assert_eq!(why.to_string(), says);
}

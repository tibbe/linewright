use std::sync::Arc;
use std::time::Duration;

use linewright_core::harness::{
    GhReach, Harness, HarnessKind, Purpose, Reporter, SessionRef, SessionSpec, UsageLimit,
};
use linewright_core::session_env::Given;
use linewright_core::testing::*;
use linewright_core::usage_limit::UsageLimitWaits;
use linewright_core::work_settings::Effort;
use rstest::rstest;
use serde_json::json;

#[rstest]
#[case::a_reset_to_come_is_waited_for("2026-10-13T07:50:00Z", "2026-10-13T07:50:00Z")]
#[case::a_reset_that_has_passed_is_waited_out_for_a_minute(
    "2026-10-13T05:00:00Z",
    "2026-10-13T06:01:00Z"
)]
#[case::a_reset_now_is_waited_out_for_a_minute("2026-10-13T06:00:00Z", "2026-10-13T06:01:00Z")]
#[test_log::test]
fn a_refused_session_waits_until(#[case] resets_at: &str, #[case] until: &str) {
    let limit = UsageLimit {
        resets_at: at(resets_at),
    };

    assert_eq!(limit.wait_until(at("2026-10-13T06:00:00Z")), at(until));
}

/// The session of the stage `stage`, recorded in `dir`.
fn stage_session(dir: &std::path::Path, stage: &str) -> SessionSpec {
    SessionSpec {
        purpose: Purpose::Stage(stage.into()),
        session: format!("session-of-{stage}"),
        dir: dir.to_path_buf(),
        scratch: dir.to_path_buf(),
        record: dir.to_path_buf(),
        attachments: dir.join("attachments"),
        prompt: format!("Do the {stage}."),
        model: model("claude/opus"),
        effort: Some(Effort::High),
        environment: Arc::new(Given::default()),
        gh: GhReach::Direct,
        waits: UsageLimitWaits::default().session(
            Arc::new(linewright_core::testing::FakeClock::new()),
            Duration::from_hours(1),
            HarnessKind::Claude,
        ),
        session_timeout: Duration::from_hours(1),
        report: Reporter::new(|_| {}),
    }
}

#[test_log::test(tokio::test)]
async fn the_scripted_harness_answers_each_stage_as_scripted_and_keeps_what_each_turn_was_given() {
    let dir = tempfile::tempdir().unwrap();
    let harness = ScriptedHarness::default();
    harness.on_stage("design", |_| Ok(json!({"outcome": "designed"}).into()));
    harness.on_stage("implement", |_| Ok(json!({"outcome": "done"}).into()));
    let design = stage_session(dir.path(), "design");
    let implement = stage_session(dir.path(), "implement");

    let designed = harness.start(&design).await.unwrap();
    let implemented = harness
        .resume(
            &implement,
            &SessionRef::Id(designed.session.clone()),
            "Build it.",
        )
        .await
        .unwrap();

    assert_eq!(designed.message, r#"{"outcome":"designed"}"#);
    assert_eq!(implemented.message, r#"{"outcome":"done"}"#);
    assert_eq!(designed.session, "session-of-design");
    assert_eq!(implemented.session, "session-of-design");
    assert_eq!(
        harness.turns(),
        [
            ScriptedTurn {
                purpose: Purpose::Stage("design".into()),
                from: None,
                prompt: "Do the design.".into(),
                effort: Some(Effort::High),
            },
            ScriptedTurn {
                purpose: Purpose::Stage("implement".into()),
                from: Some(SessionRef::Id("session-of-design".into())),
                prompt: "Build it.".into(),
                effort: Some(Effort::High),
            },
        ]
    );
}

#[rstest]
#[case::a_level_it_has_passes_unchanged(Effort::High, Some(Effort::High))]
#[case::a_level_between_two_equally_near_goes_to_the_lower(Effort::Medium, Some(Effort::Low))]
#[case::a_level_nearer_one_goes_to_it(Effort::Xhigh, Some(Effort::High))]
#[test_log::test]
fn a_models_effort_is_its_nearest_level_ties_toward_the_lower(
    #[case] resolved: Effort,
    #[case] mapped: Option<Effort>,
) {
    let harness = ScriptedHarness::default();
    harness.supports_effort("few-levels", &[Effort::Low, Effort::High, Effort::Max]);

    assert_eq!(
        harness.effort(model("claude/few-levels").name(), resolved),
        mapped
    );
}

#[test_log::test]
fn a_level_beyond_a_models_levels_goes_to_its_nearest_and_its_other_models_keep_every_level() {
    let harness = ScriptedHarness::default();
    harness.supports_effort("low-to-medium", &[Effort::Low, Effort::Medium]);

    assert_eq!(
        harness.effort(model("claude/low-to-medium").name(), Effort::Max),
        Some(Effort::Medium)
    );
    for effort in Effort::ALL {
        assert_eq!(
            harness.effort(model("claude/any").name(), effort),
            Some(effort)
        );
    }
}

#[test_log::test]
fn a_model_without_effort_gets_none() {
    let harness = ScriptedHarness::default();
    harness.supports_effort("orchestrator", &[]);

    for effort in Effort::ALL {
        assert_eq!(
            harness.effort(model("claude/orchestrator").name(), effort),
            None
        );
    }
}

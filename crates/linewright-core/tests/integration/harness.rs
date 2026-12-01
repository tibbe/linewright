use std::sync::Arc;
use std::time::Duration;

use linewright_core::harness::{
    GhReach, Harness, Purpose, Reporter, SessionRef, SessionSpec, UsageLimit,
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

/// The session of the stage `stage`, recorded in `dir`, ending with a result
/// of `schema`.
fn stage_session(dir: &std::path::Path, stage: &str, schema: serde_json::Value) -> SessionSpec {
    SessionSpec {
        purpose: Purpose::Stage(stage.into()),
        session: format!("session-of-{stage}"),
        result_schema: Arc::new(schema),
        dir: dir.to_path_buf(),
        scratch: dir.to_path_buf(),
        record: dir.to_path_buf(),
        attachments: dir.join("attachments"),
        prompt: format!("Do the {stage}."),
        model: model("opus"),
        effort: Effort::High,
        environment: Arc::new(Given::default()),
        gh: GhReach::Direct,
        waits: UsageLimitWaits::default()
            .session(tokio::time::Instant::now(), Duration::from_hours(1)),
        report: Reporter::new(|_| {}),
    }
}

#[test_log::test(tokio::test)]
async fn the_scripted_harness_answers_each_stage_as_scripted_and_keeps_what_each_turn_was_given() {
    let dir = tempfile::tempdir().unwrap();
    let harness = ScriptedHarness::default();
    harness.on_stage("design", |_| Ok(json!({"outcome": "designed"}).into()));
    harness.on_stage("implement", |_| Ok(json!({"outcome": "done"}).into()));
    let design = stage_session(dir.path(), "design", json!({"title": "design"}));
    let implement = stage_session(dir.path(), "implement", json!({"title": "implement"}));

    let designed = harness.start(&design).await.unwrap();
    let implemented = harness
        .resume(
            &implement,
            &SessionRef::Id(designed.session.clone()),
            "Build it.",
        )
        .await
        .unwrap();

    assert_eq!(designed.result, Some(json!({"outcome": "designed"})));
    assert_eq!(implemented.result, Some(json!({"outcome": "done"})));
    assert_eq!(designed.session, "session-of-design");
    assert_eq!(implemented.session, "session-of-design");
    assert_eq!(
        harness.turns(),
        [
            ScriptedTurn {
                purpose: Purpose::Stage("design".into()),
                from: None,
                prompt: "Do the design.".into(),
                result_schema: json!({"title": "design"}),
            },
            ScriptedTurn {
                purpose: Purpose::Stage("implement".into()),
                from: Some(SessionRef::Id("session-of-design".into())),
                prompt: "Build it.".into(),
                result_schema: json!({"title": "implement"}),
            },
        ]
    );
}

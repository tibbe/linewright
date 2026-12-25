//! The starter pipeline in `examples/default/` takes an issue to a pull
//! request, and answers the events on that pull request with `shepherd`:
//! a failed check has it push a fix, and the fix's passing checks have it
//! merge the pull request.

use chrono::TimeDelta;
use linewright_core::domain::{CheckState, PullState};
use linewright_core::harness::Purpose;
use linewright_core::testing::*;
use linewright_shell::testing::exports;
use linewright_shell::testing::*;
use serde_json::{Value, json};

/// A world whose repository holds the starter pipeline, with Linewright's
/// login in place of `linewright-bot` as the quick start says, seen once.
async fn with_the_starter_pipeline() -> World {
    let mut world = World::new(crate::WRAPPER).await;
    let example = repository().join("examples/default/.linewright");
    let files: Vec<(String, String)> = exports::files_under(&example)
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(example.join(&path)).unwrap();
            (
                format!(".linewright/{}", path.display()),
                text.replace("linewright-bot", LINEWRIGHT),
            )
        })
        .collect();
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    world
        .store
        .commit("maintainer", "main", &files, "Add the starter pipeline")
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
}

/// The event in `prompt`: the JSON object after its heading
/// `### The event`.
fn event_of(prompt: &str) -> Value {
    let event = prompt
        .split_once("### The event")
        .unwrap_or_else(|| panic!("a prompt with the event: {prompt}"))
        .1;
    let start = event.find('{').unwrap();
    serde_json::Deserializer::from_str(&event[start..])
        .into_iter::<Value>()
        .next()
        .unwrap()
        .unwrap()
}

/// Has `implement` open a pull request, and `shepherd` push a fix for
/// failed checks, and merge the pull request once its checks pass.
fn script_implement_and_shepherd(world: &World) {
    world.harness.on_stage("implement", |call| {
        commit_in(
            &call.spec.dir,
            &[("src/report.txt", "streamed\n")],
            "Stream the report",
        );
        Ok(json!({
            "outcome": "done",
            "outputs": [{ "type": "create_pull_request", "title": "Stream the report", "body": "It streams." }]
        })
        .into())
    });
    world.harness.on_stage("shepherd", |call| {
        let prompt = call.followup.unwrap_or(&call.spec.prompt);
        let event = event_of(prompt);
        Ok(match event["conclusion"].as_str() {
            Some("failure") => {
                commit_in(
                    &call.spec.dir,
                    &[("src/report.txt", "streamed with rows\n")],
                    "Stream the report's rows",
                );
                json!({ "outcome": "pushed", "outputs": [{ "type": "push_to_pull_request_branch" }] })
            }
            _ => json!({
                "outcome": "merged",
                "outputs": [{ "type": "merge_pull_request", "merge_method": "rebase" }]
            }),
        }
        .into())
    });
}

/// The conclusion of the event of each turn of `shepherd`, in order.
fn shepherd_conclusions(world: &World) -> Vec<Value> {
    world
        .harness
        .turns()
        .iter()
        .filter(|turn| turn.purpose == Purpose::Stage("shepherd".into()))
        .map(|turn| event_of(&turn.prompt)["conclusion"].clone())
        .collect()
}

#[test_log::test(tokio::test)]
async fn an_issue_gets_a_pull_request_whose_failed_check_shepherd_fixes_and_whose_passing_checks_it_merges()
 {
    let mut world = with_the_starter_pipeline().await;
    script_implement_and_shepherd(&world);
    world.store.open_issue(
        "alice",
        "Stream the report",
        "Please.",
        &["ready-for-agent", "linewright:designed"],
    );
    world.poll().await;
    let [pull] = world.store.pulls()[..] else {
        panic!("one pull request: {:?}", world.store.pulls());
    };

    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .set_checks(
            pull,
            vec![check("build", CheckState::Failed, "##[error]no rows")],
        )
        .await
        .unwrap();
    world.poll().await;

    assert_eq!(shepherd_conclusions(&world), [json!("failure")]);
    assert_eq!(
        world.store.pull_read(pull).await.state,
        PullState::Open { draft: false }
    );

    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .set_checks(pull, vec![check("build", CheckState::Passed, "built")])
        .await
        .unwrap();
    world.poll().await;

    assert_eq!(
        shepherd_conclusions(&world),
        [json!("failure"), json!("success")]
    );
    let state = world.store.pull_read(pull).await.state;
    assert!(matches!(state, PullState::Merged { .. }), "{state:?}");
    assert_eq!(
        world.store.file("main", "src/report.txt").await.unwrap(),
        "streamed with rows\n"
    );
}

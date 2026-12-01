use std::time::Duration;

use linewright_core::drain::{self, Said, Timeout, Waiting, Was};
use linewright_core::factory::{Factory, ServeEnd};
use linewright_core::testing::*;
use linewright_core::webhook::Pending;
use linewright_core::winding_up::Remaining;

struct Served {
    world: World,
    serving: Serving,
}

impl Served {
    /// Serves `world`'s repository with a factory of its own, and waits for
    /// its first poll.
    async fn start(world: World) -> Served {
        let factory = Factory::start(
            world.store.clone(),
            world.harness.clone(),
            world.clock.clone(),
            config(&world.dir.path().join("work")).await,
        )
        .await
        .unwrap();
        let serving = Serving::start(factory, Duration::from_millis(10), Pending::default());
        let mut served = serving.served.clone();
        tokio::time::timeout(Duration::from_secs(10), served.wait_for(Option::is_some))
            .await
            .expect("the first poll")
            .unwrap();
        Served { world, serving }
    }
}

#[test_log::test(tokio::test)]
async fn a_drain_with_nothing_in_flight_ends_serving_as_drained() {
    let served = Served::start(World::new().await).await;

    served.serving.drain();

    assert_eq!(served.serving.ended().await, ServeEnd::Drained);
    drop(served.world);
}

fn run(id: &str) -> linewright_core::runs::RunId {
    id.parse().unwrap()
}

#[test_log::test]
fn a_drain_with_no_run_in_flight_says_only_that_serve_exited() {
    let mut waiting = Waiting::default();

    assert_eq!(waiting.seen(&[]), []);
    assert_eq!(waiting.exited(), [Said::Exited]);
}

#[test_log::test]
fn a_drain_names_each_run_in_flight_once_and_again_as_it_ends() {
    let mut waiting = Waiting::default();

    let first = waiting.seen(&[run("1/triage-1")]);
    let again = waiting.seen(&[run("1/triage-1"), run("2/implement-1")]);
    let one_ended = waiting.seen(&[run("2/implement-1")]);
    let exited = waiting.exited();

    assert_eq!(
        first,
        [Said::WaitingFor {
            run: run("1/triage-1")
        }]
    );
    assert_eq!(
        again,
        [Said::WaitingFor {
            run: run("2/implement-1")
        }]
    );
    assert_eq!(
        one_ended,
        [Said::Ended {
            run: run("1/triage-1")
        }]
    );
    assert_eq!(
        exited,
        [
            Said::Ended {
                run: run("2/implement-1")
            },
            Said::Exited
        ]
    );
}

fn clone(name: &str) -> Remaining {
    Remaining::Clone { name: name.into() }
}

fn build(id: u64) -> Remaining {
    Remaining::Build {
        id: id.to_string().parse().unwrap(),
    }
}

#[test_log::test]
fn a_drain_names_each_thing_serve_waits_for_before_it_exits_once_and_again_as_it_ends() {
    let mut waiting = Waiting::default();

    let first = waiting.seen_exiting(&[clone("issue-1-AbC123"), build(7)]);
    let one_ended = waiting.seen_exiting(&[build(7)]);
    let none_new = waiting.seen_exiting(&[build(7)]);
    let exited = waiting.exited();

    assert_eq!(
        first,
        [
            Said::WaitingForExit {
                what: clone("issue-1-AbC123")
            },
            Said::WaitingForExit { what: build(7) }
        ]
    );
    assert_eq!(
        one_ended,
        [Said::EndedForExit {
            what: clone("issue-1-AbC123")
        }]
    );
    assert_eq!(none_new, []);
    assert_eq!(
        exited,
        [Said::EndedForExit { what: build(7) }, Said::Exited]
    );
}

/// As `drain` prints the runs it waits for.
#[test_log::test]
fn a_drain_says_what_serve_waits_for_before_it_exits_and_that_it_ended() {
    let said = [
        Said::WaitingForExit {
            what: clone("issue-12-AbC123"),
        },
        Said::EndedForExit { what: build(7) },
        Said::WaitingForExit {
            what: Remaining::LeftClones,
        },
    ];

    let lines: Vec<String> = said.iter().map(|said| drain::render(said, false)).collect();

    assert_eq!(
        lines,
        [
            "waiting for: the removal of clone issue-12-AbC123\n",
            "ended: the removal of build 7\n",
            "waiting for: the removal of the clones left behind\n",
        ]
    );
}

/// `drain`'s output is the monitoring commands': with `--json`, the same as
/// JSON.
#[test_log::test]
fn each_thing_a_drain_says_is_one_json_object_on_a_line() {
    let said = [
        Said::Taken { was: Was::Serving },
        Said::WaitingFor {
            run: run("1/triage-1"),
        },
        Said::Ended {
            run: run("1/triage-1"),
        },
        Said::BecameAStop,
        Said::WaitingForExit {
            what: clone("issue-12-AbC123"),
        },
        Said::EndedForExit { what: build(7) },
        Said::EndedForExit {
            what: Remaining::LeftClones,
        },
        Said::Exited,
    ];

    let json: Vec<String> = said.iter().map(drain::json).collect();

    assert_eq!(
        json,
        [
            "{\"event\":\"taken\",\"was\":\"serving\"}\n",
            "{\"event\":\"waiting-for\",\"run\":\"1/triage-1\"}\n",
            "{\"event\":\"ended\",\"run\":\"1/triage-1\"}\n",
            "{\"event\":\"became-a-stop\"}\n",
            "{\"event\":\"waiting-for-exit\",\"what\":{\"what\":\"clone\",\"name\":\"issue-12-AbC123\"}}\n",
            "{\"event\":\"ended-for-exit\",\"what\":{\"what\":\"build\",\"id\":7}}\n",
            "{\"event\":\"ended-for-exit\",\"what\":{\"what\":\"left-clones\"}}\n",
            "{\"event\":\"exited\"}\n",
        ]
    );
}

#[test_log::test]
fn a_drain_says_where_serve_was_in_ending_when_it_took_it() {
    let taken = [
        (linewright_core::ending::Ending::Serving, "drain: begun\n"),
        (
            linewright_core::ending::Ending::Draining { deadline: None },
            "drain: already under way\n",
        ),
        (
            linewright_core::ending::Ending::Stopping {
                by: linewright_core::ending::StopBy::Signal,
            },
            "stop: already under way\n",
        ),
    ];

    for (ending, line) in taken {
        let was = Was::of(ending).unwrap();
        assert_eq!(
            drain::render(&Said::Taken { was }, false),
            line,
            "{ending:?}"
        );
    }
    assert_eq!(Was::of(linewright_core::ending::Ending::Exited), None);
}

#[test_log::test]
fn a_drains_timeout_is_a_duration_its_deadline_that_long_after_it_is_taken() {
    let timeout = Timeout::parse("1h").unwrap();

    assert_eq!(
        timeout.deadline(at("2026-10-01T12:00:00Z")),
        Some(at("2026-10-01T13:00:00Z"))
    );
    assert_eq!(
        Timeout::parse("90m")
            .unwrap()
            .deadline(at("2026-10-01T12:00:00Z")),
        Some(at("2026-10-01T13:30:00Z"))
    );
    assert_eq!(
        Timeout::from(i64::MAX).deadline(at("2026-10-01T12:00:00Z")),
        None
    );
}

#[test_log::test]
fn a_timeout_that_is_not_a_duration_says_so() {
    assert_eq!(
        Timeout::parse("soon"),
        Err("\"soon\" is not a duration (2h)".to_string())
    );
}

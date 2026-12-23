mod advance;
mod dispatch;
mod ended;
mod groups;
mod next;
mod reason;
mod stop;

use std::num::NonZeroU32;

use chrono::TimeZone as _;

use super::*;
use crate::domain::Login;
use crate::git::CommitId;
use crate::pipeline::{Pipeline, check_pipeline};
use crate::store::events::{Actor, ItemState};

/// A pipeline with every kind of stage: an issue is designed, then
/// implemented; its pull request's checks are fixed in a loop of two
/// rounds, and it is readied to merge. A review is reworked once the run on
/// its pull request lets go of it; merged docs, failed workflows, which skip
/// while one is scouted, and a weekly schedule are scouted.
const PIPELINE: &str = r#"
workers:
  w: {}
on:
  - event: issue_labeled
    filter:
      labels: { in: [ready-for-agent], not_in: [needs-design] }
    then: implement
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
      states: [open]
    then: design
  - event: pull_request_review_submitted
    overlap: queue
    then: rework
  - event: pull_request_merged
    filter:
      paths: ["docs/**"]
    then: scout
  - event: workflow_run_completed
    filter:
      conclusions: [failure]
    overlap: skip
    then: scout
  - event: cron_fired
    schedule:
      cron: "0 6 * * 1"
    then: scout
stages:
  design:
    worker: w
    prompt: p.md
    result: r.json
    next:
      designed:
        then: implement
      nothing: {}
  implement:
    worker: w
    prompt: p.md
    result: r.json
    next:
      done:
        then: checks
  rework:
    worker: w
    prompt: p.md
    result: r.json
    next:
      done:
        then: checks
  checks:
    loop: 2
    start: ci
    stages:
      ci:
        worker: w
        prompt: p.md
        result: r.json
        next:
          passed:
            then: end
          failed:
            then: fix
      fix:
        worker: w
        prompt: p.md
        result: r.json
        next:
          done:
            then: ci
    next:
      passed:
        then: ready
  ready:
    worker: w
    prompt: p.md
    result: r.json
    next:
      allowed: {}
      behind: {}
  scout:
    worker: w
    prompt: p.md
    result: r.json
    next:
      done: {}
"#;

fn pipeline() -> Pipeline {
    match check_pipeline(Some(PIPELINE)) {
        Ok(pipeline) => pipeline,
        Err(problems) => panic!("{problems:#?}"),
    }
}

/// Tuesday 1 December 2026, `h:m` UTC.
fn at(h: u32, m: u32) -> Timestamp {
    chrono::Utc
        .with_ymd_and_hms(2026, 12, 1, h, m, 0)
        .single()
        .unwrap()
}

fn id(n: u64) -> RunId {
    RunId::new(n).unwrap()
}

fn entry(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}

fn round(n: u32) -> NonZeroU32 {
    entry(n)
}

fn stage(name: &str) -> StageName {
    StageName::new(name).unwrap()
}

/// The stage `name` of [`PIPELINE`] in round `n` of the loop `checks`,
/// where it is one of the loop's.
fn position(name: &str, n: u32) -> Position {
    let frames = match name {
        "ci" | "fix" => vec![Frame {
            group: stage("checks"),
            round: round(n),
        }],
        _ => vec![],
    };
    Position {
        stage: stage(name),
        frames: Frames::new(frames),
    }
}

/// The head of a pull request in these tests.
fn commit() -> CommitId {
    CommitId::from("31859654f564891332c6299a483b8e11c0be1484")
}

/// A commit pushed onto a pull request after [`commit`].
fn pushed_later() -> CommitId {
    CommitId::from("580ec58e05fc85d62e3ea36f2aae628cf4f4b84c")
}

fn outcome(name: &str) -> Outcome {
    Outcome::new(name)
}

fn labeled(item: u64, label: &str, when: Timestamp) -> Event {
    Event {
        json: EventJson::IssueLabeled {
            label: label.into(),
            actor: Login::new("alice"),
        },
        item: Some(Number(item)),
        schedule: None,
        at: when,
        facts: EventFacts {
            actor: Some(Actor::of(Login::new("alice"), &Login::new("linewright"))),
            state: Some(ItemState::Open),
            ..EventFacts::default()
        },
    }
}

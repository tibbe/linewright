mod advance;
mod dispatch;
mod reason;
mod stop;
mod wait;

use std::num::NonZeroU32;

use chrono::TimeZone as _;

use super::*;
use crate::domain::Login;
use crate::pipeline::{Pipeline, check_pipeline};
use crate::store::events::{Actor, ItemState};

/// A pipeline with every kind of stage: an issue is designed, then
/// implemented; its pull request's checks are fixed in a loop of two
/// rounds, and it merges once allowed. Feedback is reworked, merged docs
/// are labeled, and failed workflows and a weekly schedule are scouted.
const PIPELINE: &str = r#"
workers:
  w: {}
on:
  - event: workitem.labeled
    labels: [ready-for-agent, "linewright:designed"]
    then: implement
  - event: workitem.labeled
    labels: [ready-for-agent]
    do:
      - workitem.label.add: [seen]
    then: design
  - event: pr.feedback
    then: rework
  - event: pr.merged
    paths: ["docs/**"]
    do:
      - workitem.label.add: [docs]
  - event: workflow-run.completed
    conclusions: [failure]
    then: scout
  - schedule: "0 6 * * 1"
    then: scout
stages:
  design:
    worker: w
    prompt: p.md
    result: r.json
    next:
      designed:
        do:
          - comment
        then: implement
      nothing:
        do:
          - comment
          - workitem.label.add: [ready-for-human]
  implement:
    worker: w
    prompt: p.md
    result: r.json
    next:
      done:
        do:
          - branch.push
          - pr.create: { draft: true }
        then: checks
  rework:
    worker: w
    prompt: p.md
    result: r.json
    next:
      done:
        do:
          - branch.push
        then: checks
  checks:
    loop: 2
    start: ci
    stages:
      ci:
        wait: checks
        deadline: 6h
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
            do:
              - branch.push
            then: ci
    then: ready
  ready:
    wait: merge-allowed
    deadline: 90m
    next:
      allowed:
        do:
          - pr.merge
      behind:
        do:
          - pr.update-branch
  scout:
    worker: w
    prompt: p.md
    result: r.json
    next:
      done:
        do:
          - workitem.create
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

fn position(name: &str, n: u32) -> Position {
    Position {
        stage: stage(name),
        round: round(n),
    }
}

fn outcome(name: &str) -> Outcome {
    Outcome::new(name)
}

fn labeled(item: u64, label: &str, when: Timestamp) -> Event {
    Event {
        json: EventJson::WorkitemLabeled {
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

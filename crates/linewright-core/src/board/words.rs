//! The board's words: an item's status, its status detail and what it
//! waits for, as the screens and the tools show them.

use crate::domain::IssueCloseReason;
use crate::engine::Hold;
use crate::phrase::Phrase;

use super::{Card, Ended, Held, Placed, Running, StatusDetail, StatusFact, Stop, WaitFor};

/// `card`'s status detail, the line under its title, ending with when it
/// entered its column where it says so; `None` for the title alone.
pub fn status_detail(card: &Card) -> Option<Phrase> {
    let detail = card.detail.as_ref().and_then(worded);
    let entered = card.entered.map(|at| Phrase::default().time(at));
    match (detail, entered) {
        (Some(detail), Some(entered)) => Some(detail.text(" · ").then(entered)),
        (detail, entered) => detail.or(entered),
    }
}

/// The description of an item's Status on its Item: its status detail; or, for
/// an item without a card, "no required label" where it lacks the label, and
/// "finished" and when for an issue whose lane finished, " · " between them;
/// `None` for nothing.
pub fn status_description(fact: &StatusFact) -> Option<Phrase> {
    let (no_required_label, finished) = match fact {
        StatusFact::Card(Placed { card, .. }) => return status_detail(card),
        StatusFact::LaneHead {
            no_required_label,
            finished,
            ..
        } => (*no_required_label, *finished),
        StatusFact::LeftAlone { no_required_label } => (*no_required_label, None),
    };
    let texts: Vec<Phrase> = no_required_label
        .then(|| "no required label".into())
        .into_iter()
        .chain(finished.map(|at| Phrase::from("finished ").time(at)))
        .collect();
    (!texts.is_empty()).then(|| Phrase::join(texts, " · "))
}

/// How `ended` ended, in the board's words.
fn ended_words(ended: Ended) -> Phrase {
    match ended {
        Ended::ClosedIn(pull) => Phrase::from("closed in ").pull_request(pull),
        Ended::Closed(Some(IssueCloseReason::Completed)) => "closed as completed".into(),
        Ended::Closed(Some(IssueCloseReason::NotPlanned)) => "closed as not planned".into(),
        Ended::Closed(Some(IssueCloseReason::Duplicate)) => "closed as a duplicate".into(),
        Ended::Closed(None) => "closed".into(),
        Ended::Merged => "merged".into(),
        Ended::ClosedUnmerged => "closed without merging".into(),
    }
}

/// A thing an item waits for, as a line of Waiting for.
pub fn waiting_for_line(wait: &WaitFor) -> Phrase {
    match wait {
        WaitFor::Run(id) => Phrase::from(format!("run {id}, until it ends or comes to a wait")),
        WaitFor::Blocked(blockers) => {
            let until = if blockers.len() == 1 {
                ", until it is closed"
            } else {
                ", until they are closed"
            };
            Phrase::list(blockers.iter().map(|n| Phrase::default().issue(*n)), "and").text(until)
        }
        WaitFor::Hold(Hold::Drain) => Phrase::from("the drain, until ")
            .code("serve")
            .text(" restarts"),
        WaitFor::Hold(Hold::UsageLimit {
            harness,
            resets_at: Some(at),
        }) => Phrase::from(format!("the {harness} usage limit, until ")).time(*at),
        WaitFor::Hold(Hold::UsageLimit {
            harness,
            resets_at: None,
        }) => format!("the {harness} usage limit, until no session waits for it").into(),
        WaitFor::Hold(Hold::DailyCost { until }) => {
            Phrase::from("the daily cost limit, until ").time(*until)
        }
        WaitFor::Hold(Hold::Environment) => "the environment, until it is built".into(),
        WaitFor::Hold(Hold::Files) => {
            "the repository's files, until the default branch has files that Linewright can use"
                .into()
        }
        WaitFor::Queued => Phrase::from("a place among the working runs, until fewer than ")
            .code("max-runs")
            .text(" runs work"),
    }
}

/// What ends `hold`.
pub fn ends(hold: Hold) -> Phrase {
    match hold {
        Hold::Drain => Phrase::default().code("serve").text(" restarts"),
        Hold::UsageLimit { harness, .. } => {
            format!("no session waits for the {harness} usage limit").into()
        }
        Hold::DailyCost { .. } => "the next day begins".into(),
        Hold::Environment => "the environment is built".into(),
        Hold::Files => "the default branch has files that Linewright can use".into(),
    }
}

/// `detail` in the board's words; `None` for nothing but the time.
fn worded(detail: &StatusDetail) -> Option<Phrase> {
    Some(match detail {
        StatusDetail::RunFailed => "run failed".into(),
        StatusDetail::AssignedTo(people) => Phrase::from("assigned to ").then(Phrase::list(
            people.iter().map(|person| Phrase::from(person.to_string())),
            "and",
        )),
        StatusDetail::WaitsForAPerson => return None,
        StatusDetail::BlockedBy(issue) => Phrase::from("blocked by ").issue(*issue),
        StatusDetail::Held(held) => held_worded(*held),
        StatusDetail::Running(running) => running_worded(running),
        StatusDetail::Review {
            pull_request,
            author,
            stops,
        } => {
            let phrase = Phrase::default().pull_request(*pull_request);
            let phrase = match author {
                Some(author) => phrase.text(format!(" by {author}")),
                None => phrase,
            };
            match stops {
                Some(stop) => phrase.text(" · ").then(stop_worded(stop)),
                None => phrase,
            }
        }
        StatusDetail::MergeStop(stop) => stop_worded(stop),
        StatusDetail::Ended { ended, at } => ended_words(*ended).text(" · ").time(*at),
    })
}

fn held_worded(held: Held) -> Phrase {
    match held {
        Held::Paused(hold) => Phrase::from("paused until ").then(ends(hold)),
        Held::Queued => "queued".into(),
    }
}

/// The stage a run is at and for how long, kept up as it goes on.
fn running_worded(running: &Running) -> Phrase {
    let elapsed = Phrase::default().duration(running.seconds, Some(running.since));
    match &running.stage {
        Some(stage) => Phrase::from(format!("{stage} · ")).then(elapsed),
        None => elapsed,
    }
}

fn stop_worded(stop: &Stop) -> Phrase {
    match stop {
        Stop::Held(held) => held_worded(*held),
        Stop::ChecksFailed => "checks failed".into(),
        Stop::ChecksRunning => "checks running".into(),
        Stop::Conflicts => "conflicts".into(),
        Stop::Behind { branch } => format!("behind {branch}").into(),
        Stop::Draft => "draft".into(),
        Stop::ChangesRequested => "changes requested".into(),
        Stop::ReviewRequired => "review required".into(),
        Stop::Approved => "approved".into(),
    }
}

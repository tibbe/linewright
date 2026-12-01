//! The board's words: a card's line and what an item waits for, as the
//! screens and the tools show them.

use crate::domain::IssueCloseReason;
use crate::engine::Hold;
use crate::phrase::Phrase;

use super::{Card, CardLine, Ended, Held, Running, Stop, WaitFor};

/// The line under `card`'s title, ending with when it entered its column
/// where it says so; `None` for the title alone.
pub fn card_line(card: &Card) -> Option<Phrase> {
    let line = card.line.as_ref().and_then(worded);
    let entered = card.entered.map(|at| Phrase::default().time(at));
    match (line, entered) {
        (Some(line), Some(entered)) => Some(line.text(" · ").then(entered)),
        (line, entered) => line.or(entered),
    }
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
            resets_at: Some(at),
        }) => Phrase::from("the usage limit, until ").time(*at),
        WaitFor::Hold(Hold::UsageLimit { resets_at: None }) => {
            "the usage limit, until no session waits for it".into()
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
fn ends(hold: Hold) -> Phrase {
    match hold {
        Hold::Drain => Phrase::default().code("serve").text(" restarts"),
        Hold::UsageLimit { .. } => "no session waits for it".into(),
        Hold::Environment => "the environment is built".into(),
        Hold::Files => "the default branch has files that Linewright can use".into(),
    }
}

/// `line` in the board's words; `None` for nothing but the time.
fn worded(line: &CardLine) -> Option<Phrase> {
    Some(match line {
        CardLine::RunFailed => "run failed".into(),
        CardLine::AssignedTo(people) => Phrase::from("assigned to ").then(Phrase::list(
            people.iter().map(|person| Phrase::from(person.to_string())),
            "and",
        )),
        CardLine::WaitsForAPerson => return None,
        CardLine::BlockedBy(issue) => Phrase::from("blocked by ").issue(*issue),
        CardLine::Held(held) => held_worded(*held),
        CardLine::Running(running) => running_worded(running),
        CardLine::Review {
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
        CardLine::MergeStop(stop) => stop_worded(stop),
        CardLine::Ended { ended, at } => ended_words(*ended).text(" · ").time(*at),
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

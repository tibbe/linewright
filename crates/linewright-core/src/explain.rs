//! `lw explain`: what Linewright knows of an issue or a pull request.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::board::{self, Column, ItemSeen, Placed, Related, StatusFact};
use crate::domain::{Number, Timestamp};
use crate::phrase::Phrase;
use crate::repo_files::FileError;
use crate::runs::{self, Recorded, Run, RunId};
use crate::status::{Paint, View, file_error};

/// What `explain` answers of an item: where it stands, what Linewright waits
/// for on it, the items it relates to and its runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Explanation {
    pub number: Number,
    pub title: String,
    /// Whether it is a pull request.
    pub pull_request: bool,
    #[serde(flatten)]
    pub standing: Standing,
    pub last_read: Timestamp,
    /// Each thing Linewright waits for before it acts on it next.
    #[serde(default)]
    pub waiting_for: Vec<String>,
    /// The files of the repository's Linewright cannot use, by path.
    #[serde(default)]
    pub unusable_files: Vec<FileError>,
    /// The issue that it is a sub-issue of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_issue: Option<Number>,
    /// Its sub-issues, for an issue that has any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_issues: Option<SubIssues>,
    /// The open or merged pull requests that close it.
    #[serde(default)]
    pub pull_requests: Vec<Number>,
    /// The issues that it closes.
    #[serde(default)]
    pub closes: Vec<Number>,
    /// The run that filed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filed_by: Option<RunId>,
    /// Its runs in flight: the one that works on it first, then the one
    /// that waits on it.
    /// An older `serve`'s answer gives its one run in flight as
    /// `run_in_flight`, which reads as a list of it.
    #[serde(default, alias = "run_in_flight", deserialize_with = "one_or_more")]
    pub runs_in_flight: Vec<Run>,
    /// The latest failed run on it that can be resumed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_run: Option<RunId>,
    #[serde(flatten)]
    pub runs: ItemRuns,
}

/// A list of runs, or one run on its own, as a list.
fn one_or_more<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Run>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMore {
        More(Vec<Run>),
        One(Box<Run>),
    }
    Ok(match OneOrMore::deserialize(deserializer)? {
        OneOrMore::More(runs) => runs,
        OneOrMore::One(run) => vec![*run],
    })
}

/// Where an item stands. Its JSON gives the status by its name in
/// kebab-case, null for an item without one; reading it fails on a card's
/// line without a status, or a lacking label beside one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "StandingAnswer", try_from = "StandingAnswer")]
pub enum Standing {
    /// Its status, with the line of its card where the card has one.
    Status {
        status: Column,
        card_line: Option<String>,
    },
    /// No status: Linewright leaves it alone. `lacks_label` is the required
    /// label, where it lacks it.
    LeftAlone { lacks_label: Option<String> },
}

#[derive(Serialize, Deserialize)]
struct StandingAnswer {
    status: Option<Column>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    card_line: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lacks_label: Option<String>,
}

impl From<Standing> for StandingAnswer {
    fn from(standing: Standing) -> StandingAnswer {
        match standing {
            Standing::Status { status, card_line } => StandingAnswer {
                status: Some(status),
                card_line,
                lacks_label: None,
            },
            Standing::LeftAlone { lacks_label } => StandingAnswer {
                status: None,
                card_line: None,
                lacks_label,
            },
        }
    }
}

impl TryFrom<StandingAnswer> for Standing {
    type Error = &'static str;

    fn try_from(answer: StandingAnswer) -> Result<Standing, &'static str> {
        match answer {
            StandingAnswer {
                status: Some(status),
                card_line,
                lacks_label: None,
            } => Ok(Standing::Status { status, card_line }),
            StandingAnswer {
                status: None,
                card_line: None,
                lacks_label,
            } => Ok(Standing::LeftAlone { lacks_label }),
            StandingAnswer { status: None, .. } => Err("a card's line without a status"),
            StandingAnswer { .. } => Err("a lacking required label beside a status"),
        }
    }
}

/// An issue's sub-issues, and how many of them are closed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubIssues {
    pub items: Vec<Number>,
    pub closed: usize,
}

/// An item's latest [`PAST_RUNS_SHOWN`] runs, newest first, with how many
/// were left out. Reading its JSON fails on runs not cut so.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(into = "ItemRunsAnswer", try_from = "ItemRunsAnswer")]
pub struct ItemRuns {
    runs_of: Number,
    past_runs: Vec<Run>,
    past_runs_left_out: usize,
}

#[derive(Serialize, Deserialize)]
struct ItemRunsAnswer {
    runs_of: Number,
    /// Newest first.
    past_runs: Vec<Run>,
    past_runs_left_out: usize,
}

impl From<ItemRuns> for ItemRunsAnswer {
    fn from(runs: ItemRuns) -> ItemRunsAnswer {
        ItemRunsAnswer {
            runs_of: runs.runs_of,
            past_runs: runs.past_runs,
            past_runs_left_out: runs.past_runs_left_out,
        }
    }
}

impl TryFrom<ItemRunsAnswer> for ItemRuns {
    type Error = String;

    fn try_from(answer: ItemRunsAnswer) -> Result<ItemRuns, String> {
        let shown = answer.past_runs.len();
        if shown > PAST_RUNS_SHOWN || (answer.past_runs_left_out > 0 && shown < PAST_RUNS_SHOWN) {
            return Err(format!(
                "{shown} past runs shown and {} left out is no cut to the latest {PAST_RUNS_SHOWN}",
                answer.past_runs_left_out
            ));
        }
        Ok(ItemRuns {
            runs_of: answer.runs_of,
            past_runs: answer.past_runs,
            past_runs_left_out: answer.past_runs_left_out,
        })
    }
}

pub const PAST_RUNS_SHOWN: usize = 3;

impl ItemRuns {
    /// The past runs, those that ended, that held `item`.
    fn of(recorded: &[Recorded], item: Number, now: Timestamp) -> ItemRuns {
        let mut past: Vec<&Recorded> = recorded
            .iter()
            .filter(|run| run.on(item) && !run.outcome().in_flight())
            .collect();
        runs::newest_first(&mut past);
        let past_runs_left_out = past.len().saturating_sub(PAST_RUNS_SHOWN);
        past.truncate(PAST_RUNS_SHOWN);
        ItemRuns {
            runs_of: item,
            past_runs: past
                .into_iter()
                .map(|run| run.clone().listed(now, false))
                .collect(),
            past_runs_left_out,
        }
    }

    /// The runs shown, newest first.
    pub fn runs(&self) -> &[Run] {
        &self.past_runs
    }
}

/// What `explain` answers of `read`, #N as `serve` read it from GitHub at
/// `now`, with `view`'s facts and the runs `recorded`.
pub fn explain(view: &View, recorded: &[Recorded], read: &ItemSeen, now: Timestamp) -> Explanation {
    let number = read.number();
    let facts = board::item_facts(&view.work, recorded, read, &[], now);
    let left_alone = |no_required_label: bool| Standing::LeftAlone {
        lacks_label: view
            .work
            .require_label
            .clone()
            .filter(|_| no_required_label),
    };
    let standing = match &facts.status {
        StatusFact::Card(Placed { column, card }) => Standing::Status {
            status: *column,
            card_line: board::status_detail(card).map(|detail| detail.to_string()),
        },
        StatusFact::LaneHead {
            own: Some(Placed { column, .. }),
            ..
        } => Standing::Status {
            status: *column,
            card_line: None,
        },
        StatusFact::LaneHead {
            own: None,
            no_required_label,
            ..
        }
        | StatusFact::LeftAlone { no_required_label } => left_alone(*no_required_label),
    };
    let numbers = |items: &[Related]| items.iter().map(Related::number).collect();
    let on = |run: &&Recorded| run.on(number);
    Explanation {
        number,
        title: read.title().to_string(),
        pull_request: read.is_pull(),
        standing,
        last_read: now,
        waiting_for: facts
            .waiting_for
            .iter()
            .map(|wait| board::waiting_for_line(wait).to_string())
            .collect(),
        unusable_files: view.unusable.clone(),
        parent_issue: facts.parent,
        sub_issues: facts.sub_issues.as_ref().map(|sub_issues| SubIssues {
            items: numbers(&sub_issues.items),
            closed: sub_issues.closed,
        }),
        pull_requests: numbers(&facts.pull_requests),
        closes: numbers(&facts.closes),
        filed_by: facts.filed_by,
        runs_in_flight: runs::in_flight_on(recorded, number)
            .into_iter()
            .map(|run| run.clone().listed(now, false))
            .collect(),
        failed_run: recorded
            .iter()
            .filter(on)
            .filter(|run| run.resumable(recorded))
            .max_by_key(|run| (run.started_at, run.id))
            .map(|run| run.id),
        runs: ItemRuns::of(recorded, number, now),
    }
}

/// `explanation` as `explain` writes it: a line for each part it has, as
/// "LABEL: VALUE": #N and its title, its status, when it was last read, what
/// it waits for, the files Linewright cannot use, the items it relates to,
/// the run that filed it, its runs in flight, its failed run and its past
/// runs.
pub fn render(explanation: &Explanation, colour: bool) -> String {
    let paint = Paint(colour);
    let issue_list = |numbers: &[Number]| {
        Phrase::join(numbers.iter().map(|n| Phrase::default().issue(*n)), ", ").to_string()
    };
    let mut lines: Vec<(String, String)> = vec![
        (
            paint.bold(format!("#{}", explanation.number.0)),
            explanation.title.clone(),
        ),
        ("status".into(), status_value(explanation)),
        (
            "last read".into(),
            Phrase::default().time(explanation.last_read).to_string(),
        ),
    ];
    let mut line = |label: &str, value: String| lines.push((label.into(), value));
    for wait in &explanation.waiting_for {
        line("waiting for", wait.clone());
    }
    for file in &explanation.unusable_files {
        line(
            "repository file Linewright cannot use",
            file_error(file).to_string(),
        );
    }
    if let Some(parent) = explanation.parent_issue {
        line("parent issue", issue_list(&[parent]));
    }
    if let Some(sub_issues) = &explanation.sub_issues {
        line(
            "sub-issues",
            format!(
                "{} ({} of {} closed)",
                issue_list(&sub_issues.items),
                sub_issues.closed,
                sub_issues.items.len()
            ),
        );
    }
    if !explanation.pull_requests.is_empty() {
        line("pull requests", issue_list(&explanation.pull_requests));
    }
    if !explanation.closes.is_empty() {
        line("closes", issue_list(&explanation.closes));
    }
    if let Some(run) = explanation.filed_by {
        line("filed by", format!("run {run}"));
    }
    for run in &explanation.runs_in_flight {
        line("run in flight", runs::render_run(run, paint));
    }
    if let Some(run) = explanation.failed_run {
        line(
            "failed run",
            format!("{run}, which `lw resume {run}` resumes"),
        );
    }
    let item_runs = &explanation.runs;
    for run in &item_runs.past_runs {
        line("past run", runs::render_run(run, paint));
    }
    if item_runs.past_runs_left_out > 0 {
        let how = format!("lw runs {}", item_runs.runs_of.0);
        line(
            "left out",
            runs::left_out_phrase(item_runs.past_runs_left_out, &how).to_string(),
        );
    }
    let mut text = String::new();
    for (label, value) in lines {
        let _ = writeln!(text, "{label}: {value}");
    }
    text
}

/// The value of the line "status".
fn status_value(explanation: &Explanation) -> String {
    match &explanation.standing {
        Standing::Status {
            status,
            card_line: Some(line),
        } => format!("{} — {line}", status.name()),
        Standing::Status {
            status,
            card_line: None,
        } => status.name().to_owned(),
        Standing::LeftAlone {
            lacks_label: Some(label),
        } => format!(
            "none: Linewright leaves it alone, and no run starts on it without the label \
             `{label}`"
        ),
        Standing::LeftAlone { lacks_label: None } => "none: Linewright leaves it alone".to_owned(),
    }
}

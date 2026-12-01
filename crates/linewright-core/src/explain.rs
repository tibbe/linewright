//! `lw explain`: what Linewright knows of an issue or a pull request.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::domain::{Item, Number, Timestamp};
use crate::phrase::Phrase;
use crate::repo_files::FileError;
use crate::runs::{self, Recorded, Run};
use crate::status::{Paint, View, unusable_file};
use crate::store::AnyItem;

/// What `explain` answers of an item: its title, when `serve` last read
/// it, Linewright's own facts and its runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Explanation {
    pub number: Number,
    pub title: String,
    /// Whether it is a pull request.
    pub pull_request: bool,
    pub last_read: Timestamp,
    /// The files of the repository's Linewright cannot use, by path.
    #[serde(default)]
    pub unusable_files: Vec<FileError>,
    #[serde(flatten)]
    pub runs: ItemRuns,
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
    fn of(recorded: &[Recorded], item: Number, now: Timestamp) -> ItemRuns {
        let mut past: Vec<&Recorded> = recorded.iter().filter(|run| run.held(item)).collect();
        past.sort_by_key(|run| std::cmp::Reverse((run.started_at, run.id)));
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
pub fn explain(view: &View, recorded: &[Recorded], read: &AnyItem, now: Timestamp) -> Explanation {
    let number = read.number();
    let unusable_files = view.unusable.clone();
    Explanation {
        number,
        title: read.title().to_string(),
        pull_request: matches!(read.item(), Item::Pull(_)),
        last_read: now,
        unusable_files,
        runs: ItemRuns::of(recorded, number, now),
    }
}

/// `explanation` as `explain` writes it: its heading, then a line for each
/// fact.
pub fn render(explanation: &Explanation, colour: bool) -> String {
    let paint = Paint(colour);
    let mut text = String::new();
    let _ = writeln!(
        text,
        "{}: {}",
        paint.bold(format!("#{}", explanation.number.0)),
        explanation.title
    );
    let _ = writeln!(
        text,
        "last read: {}",
        Phrase::default().time(explanation.last_read)
    );
    for file in &explanation.unusable_files {
        let _ = writeln!(text, "{}", paint.red(unusable_file(file)));
    }
    let runs = &explanation.runs;
    for run in &runs.past_runs {
        let _ = writeln!(text, "past run: {}", runs::render_run(run, paint));
    }
    if runs.past_runs_left_out > 0 {
        let how = format!("lw runs {}", runs.runs_of.0);
        let left_out = runs::left_out_phrase(runs.past_runs_left_out, &how);
        let _ = writeln!(text, "left out: {left_out}");
    }
    text
}

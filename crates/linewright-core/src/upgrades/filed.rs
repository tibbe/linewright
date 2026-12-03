//! The record of the issues that each run an earlier release kept filed:
//! what its kept session's result asked to file, by the rules of the
//! releases before outputs, matched to the issues that Linewright's account
//! opened while it ran.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use chrono::{DurationRound as _, TimeDelta};
use serde::Deserialize;

use crate::domain::{Number, Timestamp};
use crate::runs::{EarlierRun, Recorded, RunId};
use crate::store::OpenedIssue;

/// The file of a session's record that holds the result the run applied.
const RESULT: &str = "result.json";

/// How the title of the tracking issue that a spec change's design filed
/// began, before a spec change had an issue of its own.
const TRACKING_TITLE: &str = "Spec change: ";

/// The stage whose runs filed nothing.
const TRIAGE: &str = "triage";

/// How the directory of the sessions on spec change #N was named, before a
/// spec change had an issue of its own.
const SPEC_CHANGE_SESSIONS: &str = "pr-";

/// An issue that an earlier result asked to file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The tracking issue of the tickets cut from a spec change, titled
    /// "Spec change: " and the spec change's title.
    Tracking,
    /// A ticket, or an automation's issue.
    Issue { title: String },
    /// A spec gap, which the earlier release did not file where one so
    /// titled was filed already.
    SpecGap { title: String },
}

/// What an earlier session's result asked to file, in the order filed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EarlierResult {
    pub asked: Vec<Asked>,
}

/// The parts of every earlier result's shape that filing read.
#[derive(Deserialize)]
struct Shape {
    outcome: Option<String>,
    tickets: Option<Vec<Titled>>,
    #[serde(default)]
    spec_gaps: Vec<Titled>,
    #[serde(default)]
    issues: Vec<Titled>,
    summary: Option<String>,
}

#[derive(Deserialize)]
struct Titled {
    title: String,
}

impl EarlierResult {
    /// What the result kept in the session's record `dir` asked to file;
    /// `None` where the record holds no result that the earlier release
    /// read, or none that can be read.
    pub fn read(dir: &Path) -> Option<EarlierResult> {
        let text = std::fs::read_to_string(dir.join(RESULT)).ok()?;
        let on_spec_change = dir
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(SPEC_CHANGE_SESSIONS));
        let shape = serde_json::from_str::<Shape>(&text).ok()?;
        EarlierResult::of(shape, on_spec_change)
    }

    /// What `shape` asked to file; `None` for a shape no earlier release
    /// gave. Only a spec change's tickets had a tracking issue filed for
    /// them, and only where there were any. The first releases gave a spec
    /// change's tickets as a result with no outcome.
    fn of(shape: Shape, on_spec_change: bool) -> Option<EarlierResult> {
        let titles = |list: Vec<Titled>| list.into_iter().map(|titled| titled.title);
        let cut = |tickets: Vec<Titled>, tracked: bool| {
            (tracked && !tickets.is_empty())
                .then_some(Asked::Tracking)
                .into_iter()
                .chain(titles(tickets).map(|title| Asked::Issue { title }))
        };
        let gaps = titles(shape.spec_gaps).map(|title| Asked::SpecGap { title });
        let asked = match (shape.outcome.as_deref(), shape.tickets) {
            (Some("designed"), tickets) => cut(tickets.unwrap_or_default(), on_spec_change)
                .chain(gaps)
                .collect(),
            (Some("blocked" | "done"), _) => gaps.collect(),
            (Some(_), _) => vec![],
            (None, Some(tickets)) => cut(tickets, true).collect(),
            (None, None) if shape.summary.is_some() => titles(shape.issues)
                .map(|title| Asked::Issue { title })
                .collect(),
            (None, None) => return None,
        };
        Some(EarlierResult { asked })
    }
}

/// What the record of a run's sessions holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    /// A session's files are gone.
    Gone,
    /// None of its sessions holds a result.
    NoResult,
    /// What its sessions' results asked to file.
    Asked(Vec<EarlierResult>),
}

/// Why the record of the issues that a run filed is not made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    NoSessionFiles,
    NoResult,
    /// It has no stage to hold what it filed, as an automation's run has
    /// none.
    NoStage,
    /// Another run matched the issue `number` too.
    Shared {
        number: Number,
    },
    /// It never ended, so the issues it filed cannot be told from those
    /// that later runs filed.
    NoEnd,
    NotFound {
        title: String,
    },
    Matched {
        title: String,
        times: usize,
    },
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Why::NoSessionFiles => write!(f, "its session files are gone"),
            Why::NoResult => write!(f, "its session files hold no result"),
            Why::NoStage => write!(
                f,
                "it has no stage to hold outputs, as an automation run has none"
            ),
            Why::NoEnd => write!(f, "it never ended"),
            Why::Shared { number } => write!(f, "another run matched {number} too"),
            Why::NotFound { title } => write!(f, "no issue titled {title:?} was found"),
            Why::Matched { title, times } => {
                write!(f, "the issue titled {title:?} matched {times} issues")
            }
        }
    }
}

/// A run whose record of the issues it filed is not made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unmade {
    pub run: RunId,
    pub item: Option<Number>,
    pub why: Why,
}

/// The record of the issues that the runs an earlier release kept filed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filed {
    /// The issues each run filed, oldest first.
    pub made: BTreeMap<EarlierRun, Vec<Number>>,
    /// In the order of the runs given.
    pub unmade: Vec<Unmade>,
}

/// The issues that each of `runs`, kept by an earlier release, filed, of
/// those that Linewright's account `opened`: each issue its sessions asked
/// to file matched to the one opened between the run's start and its end
/// with that title, and matched by no other run. A run is made wholly or
/// not at all; one that filed nothing, such as a triage run, is neither. A
/// run that a later release kept is left out.
pub fn filed(runs: &[(Recorded, Kept)], opened: &[OpenedIssue]) -> Filed {
    let decided: Vec<(&Recorded, OfRun)> = runs
        .iter()
        .filter(|(run, _)| run.started_by.is_none())
        .map(|(run, kept)| (run, of_run(run, kept, opened)))
        .collect();
    let mut runs_of: BTreeMap<Number, usize> = BTreeMap::new();
    for (_, numbers) in decided
        .iter()
        .filter_map(|(_, of)| of.as_ref().ok()?.as_ref())
    {
        for number in numbers {
            *runs_of.entry(*number).or_default() += 1;
        }
    }
    let mut filed = Filed::default();
    for (run, of) in decided {
        let shared = |numbers: &[Number]| {
            numbers
                .iter()
                .find(|number| runs_of.get(number).is_some_and(|&matched| matched > 1))
                .map(|&number| Why::Shared { number })
        };
        let of = of.and_then(|of| match of {
            Some((_, numbers)) if let Some(why) = shared(&numbers) => Err(why),
            of => Ok(of),
        });
        match of {
            Ok(None) => {}
            Ok(Some((earlier, numbers))) => {
                filed.made.insert(earlier, numbers);
            }
            Err(why) => filed.unmade.push(Unmade {
                run: run.id,
                item: run.item,
                why,
            }),
        }
    }
    filed
}

/// The issues that a run filed, oldest first, `None` where it filed none.
type OfRun = Result<Option<(EarlierRun, Vec<Number>)>, Why>;

/// The issues that `run` filed.
fn of_run(run: &Recorded, kept: &Kept, opened: &[OpenedIssue]) -> OfRun {
    if run.stage() == Some(TRIAGE) {
        return Ok(None);
    }
    let asked: Vec<&Asked> = match kept {
        Kept::Gone => return Err(Why::NoSessionFiles),
        Kept::NoResult => return Err(Why::NoResult),
        Kept::Asked(results) => results.iter().flat_map(|result| &result.asked).collect(),
    };
    if asked.is_empty() {
        return Ok(None);
    }
    let earlier = EarlierRun::of(run).ok_or(Why::NoStage)?;
    let start = opened_from(run);
    let end = run.state.ended_at().ok_or(Why::NoEnd)?;
    let during: Vec<&OpenedIssue> = opened
        .iter()
        .filter(|issue| issue.created_at >= start && issue.created_at <= end)
        .collect();
    let mut matched: Vec<&OpenedIssue> = vec![];
    for Wanted { key, count, gap } in wanted(&asked) {
        let found: Vec<&OpenedIssue> = during
            .iter()
            .copied()
            .filter(|issue| key.matches(&issue.title))
            .collect();
        let skipped = gap && found.is_empty() && key.filed_before(start, opened);
        if found.len() == count || skipped {
            matched.extend(found);
        } else if found.len() < count {
            return Err(Why::NotFound { title: key.title() });
        } else {
            return Err(Why::Matched {
                title: key.title(),
                times: found.len(),
            });
        }
    }
    if matched.is_empty() {
        return Ok(None);
    }
    matched.sort_by_key(|issue| (issue.created_at, issue.number));
    Ok(Some((
        earlier,
        matched.into_iter().map(|issue| issue.number).collect(),
    )))
}

/// The earliest time an issue that `run` filed can have been opened at:
/// its start, in the whole seconds that the store gives an issue's time in.
pub fn opened_from(run: &Recorded) -> Timestamp {
    run.started_at
        .duration_trunc(TimeDelta::seconds(1))
        .unwrap_or(run.started_at)
}

/// How an asked issue's title is matched.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Key {
    Tracking,
    Title(String),
}

impl Key {
    fn matches(&self, title: &str) -> bool {
        match self {
            Key::Tracking => title.starts_with(TRACKING_TITLE),
            Key::Title(asked) => title.trim() == asked,
        }
    }

    /// Whether Linewright opened an issue so titled, its case aside, before
    /// `start`.
    fn filed_before(&self, start: Timestamp, opened: &[OpenedIssue]) -> bool {
        match self {
            Key::Tracking => false,
            Key::Title(title) => opened.iter().any(|issue| {
                issue.created_at < start && issue.title.trim().eq_ignore_ascii_case(title)
            }),
        }
    }

    fn title(&self) -> String {
        match self {
            Key::Tracking => format!("{TRACKING_TITLE}…"),
            Key::Title(title) => title.clone(),
        }
    }
}

/// The issues so matched that a run asked to file.
struct Wanted {
    key: Key,
    count: usize,
    /// Whether each is a spec gap, which the earlier release skipped where
    /// one so titled was filed already.
    gap: bool,
}

/// What `asked` wants, in the order first asked.
fn wanted(asked: &[&Asked]) -> Vec<Wanted> {
    let mut wanted: Vec<Wanted> = vec![];
    for one in asked {
        let (key, gap) = match one {
            Asked::Tracking => (Key::Tracking, false),
            Asked::Issue { title } => (Key::Title(title.trim().to_owned()), false),
            Asked::SpecGap { title } => (Key::Title(title.trim().to_owned()), true),
        };
        match wanted.iter_mut().find(|seen| seen.key == key) {
            Some(seen) => {
                seen.count += 1;
                seen.gap &= gap;
            }
            None => wanted.push(Wanted { key, count: 1, gap }),
        }
    }
    wanted
}

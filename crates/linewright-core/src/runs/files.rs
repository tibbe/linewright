//! The file form of a run: its record, and its sessions' directories, under
//! a directory.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::{
    Ending, Ran, Recorded, RunId, RunOf, SessionEntry, SessionKept, Started, StartedBy, State,
    cost_of, entries, is_locked,
};
use crate::cost::{RunCost, SessionCost};
use crate::domain::{Number, Timestamp};
use crate::records;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Record {
    #[serde(flatten)]
    pub(super) of: RunOf,
    pub(super) n: u32,
    /// Of an automation's run; absent from those recorded before it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) started_by: Option<StartedBy>,
    pub(super) started_at: Timestamp,
    pub(super) end: Option<End>,
    pub(super) sessions: Vec<RecordedSession>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) answered_until: Option<Timestamp>,
}

impl Record {
    pub(super) fn id(&self) -> RunId {
        RunId {
            of: self.of.clone(),
            n: self.n,
        }
    }

    /// The run this record keeps, each session's directory under `dir`: in
    /// flight when it has no end and `in_flight`, and interrupted when it
    /// has none and not.
    fn recorded(self, dir: &Path, in_flight: bool) -> Result<Recorded> {
        let state = match self.end {
            Some(End { at, ending }) => State::Ended { at, ending },
            None if in_flight => State::InFlight,
            None => State::Interrupted,
        };
        let sessions = self
            .sessions
            .iter()
            .map(|session| session.entry(dir))
            .collect();
        Ok(Recorded::new(
            Started::new(self.id(), self.started_by).map_err(anyhow::Error::msg)?,
            self.started_at,
            state,
            sessions,
            self.answered_until,
        ))
    }

    /// The record of `recorded`, each session's directory relative to `dir`
    /// where it is under it.
    pub(super) fn of(recorded: &Recorded, dir: &Path) -> Record {
        let Started { id, by } = recorded.started();
        Record {
            of: id.of,
            n: id.n,
            started_by: by,
            started_at: recorded.started_at,
            end: match recorded.state {
                State::Ended { at, ending } => Some(End { at, ending }),
                State::InFlight | State::Interrupted => None,
            },
            sessions: recorded
                .sessions
                .iter()
                .map(|session| RecordedSession::of(session, dir))
                .collect(),
            answered_until: recorded.answered_until,
        }
    }
}

/// A session as its run's record keeps it, its directory relative to the
/// directory of [`RunFiles`] that the record is under.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum RecordedSession {
    Ran {
        dir: PathBuf,
        #[serde(flatten)]
        ran: Ran,
        /// Absent from those recorded before costs were kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost: Option<SessionCost>,
    },
    /// As records kept before they kept what a session ran with.
    Dir(PathBuf),
}

impl RecordedSession {
    /// `session`, its directory relative to `dir` where it is under it.
    pub(super) fn of(session: &SessionEntry, dir: &Path) -> RecordedSession {
        let SessionEntry { dir: session, kept } = session;
        let session = session.strip_prefix(dir).unwrap_or(session).to_path_buf();
        match kept {
            Some(SessionKept { ran, cost }) => RecordedSession::Ran {
                dir: session,
                ran: ran.clone(),
                cost: cost.clone(),
            },
            None => RecordedSession::Dir(session),
        }
    }

    /// The session, its directory under `dir`.
    pub(super) fn entry(&self, dir: &Path) -> SessionEntry {
        match self {
            RecordedSession::Ran {
                dir: session,
                ran,
                cost,
            } => SessionEntry {
                dir: dir.join(session),
                kept: Some(SessionKept {
                    ran: ran.clone(),
                    cost: cost.clone(),
                }),
            },
            RecordedSession::Dir(session) => dir.join(session).into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(super) struct End {
    pub(super) at: Timestamp,
    pub(super) ending: Ending,
}

/// The file form of runs under a directory: each run's record at
/// `runs/items/N/<stage>-<n>.json`, or `runs/automations/NAME/<n>.json`,
/// and its sessions' directories under `sessions/`.
#[derive(Clone, Debug)]
pub struct RunFiles {
    dir: PathBuf,
}

impl RunFiles {
    pub fn new(dir: &Path) -> RunFiles {
        RunFiles {
            dir: dir.to_path_buf(),
        }
    }

    fn runs_dir(&self) -> PathBuf {
        self.dir.join("runs")
    }

    fn item_dir(&self, item: Number) -> PathBuf {
        self.runs_dir().join("items").join(item.0.to_string())
    }

    fn dir_of(&self, of: &RunOf) -> PathBuf {
        match of {
            RunOf::Work { item, .. } => self.item_dir(*item),
            RunOf::Automation { automation } => self
                .runs_dir()
                .join(AUTOMATIONS)
                .join(automation.file_name()),
        }
    }

    /// Writes `recorded` here, each session's directory kept relative to
    /// this directory where it is under it. A run with no end is written
    /// with none.
    pub fn write(&self, recorded: &Recorded) -> Result<()> {
        let path = self.record_path(&recorded.id);
        records::save(&path, &Record::of(recorded, &self.dir), "a run's record")
    }

    /// Run `id`, kept here, or `None` when it has no record here. A run
    /// with no end reads as in flight if its lock was held as its record was
    /// read, and as interrupted if not: a run writes its end before it lets
    /// go of its lock.
    ///
    /// # Errors
    ///
    /// When its record cannot be read.
    pub fn read(&self, id: &RunId) -> Result<Option<Recorded>> {
        self.read_at(&self.record_path(id))
    }

    /// The runs of `item` kept here, as [`RunFiles::read`] reads each.
    ///
    /// # Errors
    ///
    /// When the runs' directory or a record cannot be read.
    pub(crate) fn read_of_item(&self, item: Number) -> Result<Vec<Recorded>> {
        let records = entries(&self.item_dir(item))?.into_iter().filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        });
        let mut recorded = vec![];
        for path in records {
            recorded.extend(self.read_at(&path)?);
        }
        Ok(recorded)
    }

    /// The run whose record is at `path`, as [`RunFiles::read`] reads it.
    /// It never holds the run's lock while the run takes it.
    fn read_at(&self, path: &Path) -> Result<Option<Recorded>> {
        if !path
            .try_exists()
            .with_context(|| format!("reading {}", path.display()))?
        {
            return Ok(None);
        }
        let lock = path.with_extension("lock");
        let held_before = is_locked(&lock);
        let Some(record) = read_record(path)? else {
            return Ok(None);
        };
        record
            .recorded(&self.dir, held_before || is_locked(&lock))
            .map(Some)
            .with_context(|| format!("reading {}", path.display()))
    }

    /// What run `id`, kept here, cost, as [`Recorded::cost`] gives it.
    ///
    /// # Errors
    ///
    /// When its record cannot be read.
    pub fn cost(&self, id: &RunId) -> Result<RunCost> {
        let path = self.record_path(id);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let record: Record =
            serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))?;
        let sessions: Vec<SessionEntry> = record
            .sessions
            .iter()
            .map(|session| session.entry(&self.dir))
            .collect();
        Ok(cost_of(&sessions))
    }

    /// Where the record of run `id` is kept here.
    pub(super) fn record_path(&self, id: &RunId) -> PathBuf {
        self.dir_of(&id.of).join(record_file(id))
    }
}

const AUTOMATIONS: &str = "automations";

/// The record at `path`, or `None` when there is none.
fn read_record(path: &Path) -> Result<Option<Record>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    serde_json::from_str(&text)
        .map(Some)
        .with_context(|| format!("reading {}", path.display()))
}

fn record_file(id: &RunId) -> String {
    format!("{}{}.json", file_prefix(&id.of), id.n)
}

fn file_prefix(of: &RunOf) -> String {
    match of {
        RunOf::Work { stage, .. } => format!("{}-", stage.name()),
        RunOf::Automation { .. } => String::new(),
    }
}

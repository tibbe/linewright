//! The file form of a run: its record, and its sessions' directories, under
//! a directory.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::{
    AtStart, Outcome, Ran, Recorded, RunId, SessionEntry, SessionKept, StageVisit, StartedBy,
    State, cost_of,
};
use crate::cost::{RunCost, SessionCost};
use crate::domain::{Number, Timestamp};
use crate::records;

/// A run's record, as its file holds it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Record {
    id: RunId,
    started_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started_by: Option<StartedBy>,
    item: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item_at_start: Option<AtStart>,
    pull: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    branch: Option<String>,
    outcome: Outcome,
    discarded: bool,
    ended_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    stages: Vec<StageVisit>,
    sessions: Vec<RecordedSession>,
}

impl Record {
    /// The run this record keeps, each session's directory under `dir`.
    fn recorded(self, dir: &Path) -> Result<Recorded> {
        let state = State::of_parts(
            self.outcome,
            self.ended_at,
            self.reason,
            self.discarded,
            None,
        )?;
        Ok(Recorded {
            id: self.id,
            started_at: self.started_at,
            started_by: self.started_by,
            item: self.item,
            at_start: self.item_at_start,
            pull: self.pull,
            branch: self.branch,
            files: None,
            state,
            stages: self.stages,
            sessions: self
                .sessions
                .iter()
                .map(|session| session.entry(dir))
                .collect(),
        })
    }

    /// The record of `recorded`, each session's directory relative to `dir`
    /// where it is under it.
    fn of(recorded: &Recorded, dir: &Path) -> Record {
        Record {
            id: recorded.id,
            started_at: recorded.started_at,
            started_by: recorded.started_by.clone(),
            item: recorded.item,
            item_at_start: recorded.at_start,
            pull: recorded.pull,
            branch: recorded.branch.clone(),
            outcome: recorded.outcome(),
            discarded: recorded.state.discarded(),
            ended_at: recorded.state.ended_at(),
            reason: recorded.state.reason().map(str::to_owned),
            stages: recorded.stages.clone(),
            sessions: recorded
                .sessions
                .iter()
                .map(|session| RecordedSession::of(session, dir))
                .collect(),
        }
    }
}

/// A session as its run's record keeps it, its directory relative to the
/// directory of [`RunFiles`] that the record is under.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum RecordedSession {
    Ran {
        dir: PathBuf,
        /// Absent from the sessions of runs an earlier release kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worker: Option<String>,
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
    fn of(session: &SessionEntry, dir: &Path) -> RecordedSession {
        let SessionEntry {
            dir: session,
            worker,
            kept,
        } = session;
        let session = session.strip_prefix(dir).unwrap_or(session).to_path_buf();
        match kept {
            Some(SessionKept { ran, cost }) => RecordedSession::Ran {
                dir: session,
                worker: worker.clone(),
                ran: ran.clone(),
                cost: cost.clone(),
            },
            None => RecordedSession::Dir(session),
        }
    }

    /// The session, its directory under `dir`.
    fn entry(&self, dir: &Path) -> SessionEntry {
        match self {
            RecordedSession::Ran {
                dir: session,
                worker,
                ran,
                cost,
            } => SessionEntry {
                dir: dir.join(session),
                worker: worker.clone(),
                kept: Some(SessionKept {
                    ran: ran.clone(),
                    cost: cost.clone(),
                }),
            },
            RecordedSession::Dir(session) => dir.join(session).into(),
        }
    }
}

/// The file form of runs under a directory: each run's record at
/// `runs/ID.json`, and its sessions' directories under `sessions/`.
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

    /// Writes `recorded` here, each session's directory kept relative to
    /// this directory where it is under it.
    ///
    /// # Errors
    ///
    /// When the record cannot be written.
    pub fn write(&self, recorded: &Recorded) -> Result<()> {
        let path = self.record_path(recorded.id);
        records::save(&path, &Record::of(recorded, &self.dir), "a run's record")
    }

    /// Run `id`, kept here, or `None` when it has no record here.
    ///
    /// # Errors
    ///
    /// When its record cannot be read.
    pub fn read(&self, id: RunId) -> Result<Option<Recorded>> {
        let path = self.record_path(id);
        read_record(&path)?
            .map(|record| record.recorded(&self.dir))
            .transpose()
            .with_context(|| format!("reading {}", path.display()))
    }

    /// Every run kept here.
    ///
    /// # Errors
    ///
    /// When the runs' directory or a record cannot be read.
    pub(crate) fn read_all(&self) -> Result<Vec<Recorded>> {
        let records = super::entries(&self.runs_dir())?
            .into_iter()
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            });
        let mut recorded = vec![];
        for path in records {
            if let Some(record) = read_record(&path)? {
                recorded.push(
                    record
                        .recorded(&self.dir)
                        .with_context(|| format!("reading {}", path.display()))?,
                );
            }
        }
        Ok(recorded)
    }

    /// What run `id`, kept here, cost, as [`Recorded::cost`] gives it.
    ///
    /// # Errors
    ///
    /// When its record cannot be read.
    pub fn cost(&self, id: RunId) -> Result<RunCost> {
        let path = self.record_path(id);
        let record = read_record(&path)?
            .with_context(|| format!("reading {}: there is none", path.display()))?;
        let recorded = record
            .recorded(&self.dir)
            .with_context(|| format!("reading {}", path.display()))?;
        Ok(cost_of(&recorded.sessions))
    }

    /// Where the record of run `id` is kept here.
    fn record_path(&self, id: RunId) -> PathBuf {
        self.runs_dir().join(format!("{id}.json"))
    }
}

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

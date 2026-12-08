use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::domain::{Number, Timestamp};
use crate::runs::files::RunFiles;
use crate::runs::{self, Ran, Recorded, RunId, Runs, State};
use crate::transcript::{
    self, After, FollowedLine, Follower, InFlight, Live, Made, ReadTo, SessionRecord, Transcript,
    Upto, Verbosity, Written,
};
use crate::trial::scorer;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "QueryString", into = "QueryString")]
pub enum Which {
    /// The run that works on the item, else the run that waits on it, else
    /// its latest run that started a session.
    Item(Number),
    /// The run `id`, which must be a run on `item` when one is given.
    Run { id: RunId, item: Option<Number> },
}

#[derive(Serialize, Deserialize)]
struct QueryString {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run: Option<RunId>,
}

impl From<Which> for QueryString {
    fn from(which: Which) -> QueryString {
        match which {
            Which::Item(item) => QueryString {
                item: Some(item),
                run: None,
            },
            Which::Run { id, item } => QueryString {
                item,
                run: Some(id),
            },
        }
    }
}

impl TryFrom<QueryString> for Which {
    type Error = &'static str;

    fn try_from(query: QueryString) -> Result<Which, &'static str> {
        Which::new(query.item, query.run)
    }
}

impl Which {
    pub fn new(item: Option<Number>, run: Option<RunId>) -> Result<Which, &'static str> {
        match (item, run) {
            (item, Some(id)) => Ok(Which::Run { id, item }),
            (Some(item), None) => Ok(Which::Item(item)),
            (None, None) => Err("an item or a run is needed"),
        }
    }

    pub fn item(&self) -> Option<Number> {
        match self {
            Which::Item(item) => Some(*item),
            Which::Run { item, .. } => *item,
        }
    }
}

/// A run as its transcript follows it: when it started, how it stands, and
/// its sessions. A trial's scorer is followed as a run of one session.
#[derive(Clone, Debug, PartialEq)]
pub struct Followed {
    pub id: RunId,
    pub started_at: Timestamp,
    pub state: State,
    pub sessions: Vec<FollowedSession>,
}

/// A session as a transcript follows it: where its record is, and what its
/// run's record keeps of it.
#[derive(Clone, Debug, PartialEq)]
pub struct FollowedSession {
    pub dir: PathBuf,
    pub of: SessionOf,
}

/// Whose a followed session is.
#[derive(Clone, Debug, PartialEq)]
pub enum SessionOf {
    /// A run's worker's, with what it ran with.
    Worker { worker: String, ran: Ran },
    /// A trial's scorer's, which no worker runs, with what it ran with
    /// once it keeps its score.
    Scorer { ran: Option<Ran> },
}

impl FollowedSession {
    /// Its worker; `None` for a trial's scorer.
    pub fn worker(&self) -> Option<&str> {
        match &self.of {
            SessionOf::Worker { worker, .. } => Some(worker),
            SessionOf::Scorer { .. } => None,
        }
    }

    /// What it ran with; `None` for a trial's scorer until it keeps its
    /// score.
    pub fn ran(&self) -> Option<&Ran> {
        match &self.of {
            SessionOf::Worker { ran, .. } => Some(ran),
            SessionOf::Scorer { ran } => ran.as_ref(),
        }
    }
}

impl Followed {
    /// Whether it has ended, and while it is in flight, which of its
    /// sessions works.
    pub fn live(&self) -> Live {
        match self.state {
            State::Working { session } => Live::InFlight { working: session },
            State::Waiting => Live::InFlight { working: None },
            State::Done { .. } | State::Cancelled { .. } | State::Failed { .. } => Live::Ended,
        }
    }
}

impl From<&Recorded> for Followed {
    fn from(recorded: &Recorded) -> Followed {
        Followed {
            id: recorded.id,
            started_at: recorded.started_at,
            state: recorded.state.clone(),
            sessions: recorded
                .sessions
                .iter()
                .map(|session| FollowedSession {
                    dir: session.dir.clone(),
                    of: SessionOf::Worker {
                        worker: session.worker.clone(),
                        ran: session.ran.clone(),
                    },
                })
                .collect(),
        }
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum NoSuchRun {
    #[error("{0} has no runs")]
    NoRuns(Number),
    #[error("there is no run {0}")]
    NoRun(RunId),
    #[error("{run} is not a run on {item}")]
    NotOf { run: RunId, item: Number },
}

pub fn pick(recorded: &[Recorded], which: &Which) -> Result<Recorded, NoSuchRun> {
    match which {
        Which::Run { id, item } => {
            let run = recorded
                .iter()
                .find(|run| run.id == *id)
                .cloned()
                .ok_or(NoSuchRun::NoRun(*id))?;
            match item {
                Some(item) if !run.on(*item) => Err(NoSuchRun::NotOf {
                    run: run.id,
                    item: *item,
                }),
                _ => Ok(run),
            }
        }
        Which::Item(number) => {
            if let Some(run) = runs::in_flight_on(recorded, *number).first() {
                return Ok((*run).clone());
            }
            let mut runs: Vec<Recorded> = recorded
                .iter()
                .filter(|run| run.on(*number))
                .cloned()
                .collect();
            runs.sort_by_key(|run| (run.started_at, run.id));
            let latest = runs
                .iter()
                .rposition(|run| !run.sessions.is_empty())
                .or(runs.len().checked_sub(1))
                .ok_or(NoSuchRun::NoRuns(*number))?;
            Ok(runs.swap_remove(latest))
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LogsError {
    #[error(transparent)]
    NoSuchRun(#[from] NoSuchRun),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// Why `which` names no run of none.
fn no_run_among_none(which: &Which) -> NoSuchRun {
    match which {
        Which::Item(number) => NoSuchRun::NoRuns(*number),
        Which::Run { id, .. } => NoSuchRun::NoRun(*id),
    }
}

/// Where runs are kept: in the database, as files under a directory, or,
/// for the scorer of a trial, in the trial's output in that directory.
#[derive(Clone)]
pub enum KeptRuns {
    Database(Runs),
    Files(RunFiles),
    Scorer(PathBuf),
}

impl KeptRuns {
    /// Run `id`, or `None` if it has no record; a record that does not read
    /// fails.
    async fn try_read_run(&self, id: &RunId) -> anyhow::Result<Option<Followed>> {
        match self {
            KeptRuns::Scorer(output) => scorer::followed(output, id),
            KeptRuns::Database(_) | KeptRuns::Files(_) => {
                Ok(self.read_recorded(id).await?.as_ref().map(Followed::from))
            }
        }
    }

    /// The record of run `id`, or `None` if it has none, as of a trial's
    /// scorer, which is no recorded run; a record that does not read fails.
    async fn read_recorded(&self, id: &RunId) -> anyhow::Result<Option<Recorded>> {
        match self {
            KeptRuns::Database(runs) => runs.get(*id).await,
            KeptRuns::Files(files) => files.read(*id),
            KeptRuns::Scorer(_) => Ok(None),
        }
    }

    /// As [`KeptRuns::try_read_run`], with a record that does not read
    /// logged and taken as none.
    async fn read_run(&self, id: &RunId) -> Option<Followed> {
        self.try_read_run(id)
            .await
            .inspect_err(|e| warn!(run = %id, error = format!("{e:#}"), "ignoring a run's record"))
            .ok()
            .flatten()
    }

    /// The runs among which `which` is picked, where they are recorded
    /// runs.
    async fn read_for(&self, which: &Which) -> anyhow::Result<Vec<Recorded>> {
        match (self, which) {
            (KeptRuns::Database(runs), Which::Item(item)) => {
                let held = runs::Query {
                    item: Some(*item),
                    ..runs::Query::default()
                };
                Ok(runs.list(&held).await?.0)
            }
            (KeptRuns::Files(files), Which::Item(_)) => files.read_all(),
            (KeptRuns::Scorer(_), Which::Item(_)) => Ok(vec![]),
            (_, Which::Run { id, .. }) => Ok(self
                .read_recorded(id)
                .await
                .with_context(|| format!("reading the record of {id}"))?
                .into_iter()
                .collect()),
        }
    }
}

/// The run `which` names. A run named by its ID whose record does not read
/// is an error, not a run that is missing. Its record is read once, so a
/// record that stops reading in between is never taken as missing. A
/// trial's scorer is on no item.
async fn pick_from(kept: &KeptRuns, which: &Which) -> Result<Followed, LogsError> {
    if let (KeptRuns::Scorer(_), Which::Run { id, item }) = (kept, which) {
        let scorer = kept
            .try_read_run(id)
            .await
            .with_context(|| format!("reading the record of {id}"))?
            .ok_or(NoSuchRun::NoRun(*id))?;
        return match item {
            Some(item) => Err(NoSuchRun::NotOf {
                run: *id,
                item: *item,
            }
            .into()),
            None => Ok(scorer),
        };
    }
    let recorded = kept.read_for(which).await?;
    Ok(Followed::from(&pick(&recorded, which)?))
}

/// The run `which` names of the runs `kept`, as its transcript follows it,
/// `None` where there is no such run.
///
/// # Errors
///
/// When the runs cannot be read, or the record of a run named by its ID
/// does not read.
pub async fn picked(kept: &KeptRuns, which: &Which) -> anyhow::Result<Option<Followed>> {
    match pick_from(kept, which).await {
        Ok(followed) => Ok(Some(followed)),
        Err(LogsError::NoSuchRun(_)) => Ok(None),
        Err(LogsError::Other(e)) => Err(e),
    }
}

/// The record of the run `which` names of the runs `kept`: never a trial's
/// scorer, which is no recorded run, and `None` where there is no such run.
///
/// # Errors
///
/// When the runs cannot be read, or the record of a run named by its ID
/// does not read.
pub async fn picked_recorded(kept: &KeptRuns, which: &Which) -> anyhow::Result<Option<Recorded>> {
    let recorded = kept.read_for(which).await?;
    Ok(pick(&recorded, which).ok())
}

/// The transcript of the run `which` names of `runs`, or of none where there
/// is no database.
pub async fn answer(runs: Option<&Runs>, which: &Which) -> Result<Transcript, LogsError> {
    let runs = runs.ok_or_else(|| no_run_among_none(which))?;
    let run = pick_from(&KeptRuns::Database(runs.clone()), which).await?;
    Ok(transcript_of(&run)?)
}

/// The transcript of `run`, as its sessions' records hold it now. While the
/// run is in flight, a line still being written waits.
pub fn transcript_of(run: &Followed) -> anyhow::Result<Transcript> {
    let live = run.live();
    let mut records = run
        .sessions
        .iter()
        .map(|session| {
            let record = SessionRecord::read(&session.dir)
                .with_context(|| format!("reading the session in {}", session.dir.display()))?;
            Ok(SessionRecord {
                worker: session.worker().map(str::to_owned),
                ran: session.ran().cloned(),
                ..record
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    if !live.ended() {
        for record in &mut records {
            record
                .output
                .truncate(transcript::whole_lines(&record.output).len());
        }
    }
    let sessions = records
        .iter()
        .enumerate()
        .map(|(i, record)| transcript::parse(record, Written::of(i + 1, live)))
        .collect();
    let mut transcript = Transcript {
        run: run.id,
        in_flight: match live {
            Live::Ended => None,
            Live::InFlight { working } => Some(InFlight {
                working,
                read: Upto::default(),
            }),
        },
        sessions,
    };
    let read = followed_from(&transcript, &records);
    if let Some(in_flight) = &mut transcript.in_flight {
        in_flight.read = read;
    }
    Ok(transcript)
}

/// What `transcript`, read from `records`, shows: each session it shows,
/// read to its whole lines, and the run's line, before the first session's
/// own; nothing where it shows no session.
fn followed_from(transcript: &Transcript, records: &[SessionRecord]) -> Upto {
    let shown: Vec<After> = records
        .iter()
        .enumerate()
        .filter(|&(i, _)| transcript::lines::shows_session(transcript, i + 1))
        .map(|(i, record)| {
            After::Read(ReadTo {
                session: i + 1,
                line: record.output.lines().count(),
            })
        })
        .collect();
    if shown.is_empty() {
        return Upto::default();
    }
    let run_line = After::Line(Made {
        read: transcript::START,
        nth: 1,
    });
    Upto::of([run_line].into_iter().chain(shown))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "FollowQueryString", into = "FollowQueryString")]
pub struct FollowQuery {
    pub which: Which,
    pub verbosity: Verbosity,
}

#[derive(Serialize, Deserialize)]
struct FollowQueryString {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run: Option<RunId>,
    #[serde(default)]
    verbose: bool,
}

impl From<FollowQuery> for FollowQueryString {
    fn from(query: FollowQuery) -> FollowQueryString {
        let QueryString { item, run } = query.which.into();
        FollowQueryString {
            item,
            run,
            verbose: query.verbosity == Verbosity::Full,
        }
    }
}

impl TryFrom<FollowQueryString> for FollowQuery {
    type Error = &'static str;

    fn try_from(query: FollowQueryString) -> Result<FollowQuery, &'static str> {
        Ok(FollowQuery {
            which: Which::new(query.item, query.run)?,
            verbosity: Verbosity::of(query.verbose),
        })
    }
}

/// How often a followed run's records are read again.
const FOLLOW_EVERY: Duration = Duration::from_millis(100);

/// A run's records, read as they grow.
pub struct RunRecords {
    kept: KeptRuns,
    run: RunId,
    sessions: Vec<SessionRecord>,
    live: Live,
}

impl RunRecords {
    /// The records of the run `which` names of the runs `kept`.
    pub async fn start(kept: KeptRuns, which: &Which) -> Result<RunRecords, LogsError> {
        let run = pick_from(&kept, which).await?.id;
        Ok(RunRecords {
            kept,
            run,
            sessions: vec![],
            live: Live::InFlight { working: None },
        })
    }

    pub fn run(&self) -> &RunId {
        &self.run
    }

    /// Reads what the run's records hold now: whether it has ended, the
    /// session its stage works in, and each of its sessions' records, with
    /// what it ran with.
    pub async fn read(&mut self) -> anyhow::Result<()> {
        let recorded = self
            .kept
            .read_run(&self.run)
            .await
            .with_context(|| format!("reading the record of {}", self.run))?;
        self.live = recorded.live();
        for (i, session) in recorded.sessions.iter().enumerate() {
            if i == self.sessions.len() {
                self.sessions.push(SessionRecord {
                    worker: session.worker().map(str::to_owned),
                    ran: session.ran().cloned(),
                    ..SessionRecord::default()
                });
            }
            self.sessions[i]
                .read_more(&session.dir)
                .with_context(|| format!("reading the session in {}", session.dir.display()))?;
        }
        Ok(())
    }

    /// What `made` makes of the run's records, read again until it makes
    /// something or the run has ended; `None` once the run had ended when
    /// they were last read.
    #[expect(
        clippy::disallowed_methods,
        reason = "files other processes write as they go, which nothing announces"
    )]
    pub async fn next<T>(
        &mut self,
        mut made: impl FnMut(&RunRecords) -> Vec<T>,
    ) -> anyhow::Result<Option<Vec<T>>> {
        if self.ended() {
            return Ok(None);
        }
        loop {
            self.read().await?;
            let made = made(self);
            if !made.is_empty() || self.ended() {
                return Ok(Some(made));
            }
            tokio::time::sleep(FOLLOW_EVERY).await;
        }
    }

    /// Its sessions' records, as last read, in order.
    pub fn sessions(&self) -> &[SessionRecord] {
        &self.sessions
    }

    /// Whether the run had ended when its records were last read, and if
    /// not, the session its stage worked in.
    pub fn live(&self) -> Live {
        self.live
    }

    /// Whether the run had ended when its records were last read.
    pub fn ended(&self) -> bool {
        self.live.ended()
    }
}

/// A run's transcript followed as `logs` shows it.
pub struct Following {
    records: RunRecords,
    follower: Follower,
}

impl Following {
    pub async fn start(
        runs: Option<&Runs>,
        which: &Which,
        verbosity: Verbosity,
        after: Upto,
    ) -> Result<Following, LogsError> {
        let runs = runs.ok_or_else(|| no_run_among_none(which))?;
        let records = RunRecords::start(KeptRuns::Database(runs.clone()), which).await?;
        let follower = Follower::new(*records.run(), verbosity, after);
        Ok(Following { records, follower })
    }

    pub fn run(&self) -> &RunId {
        self.records.run()
    }

    /// The next lines to show, each with where it was made, once there are
    /// some or the run has ended; `None` once it has and every line has
    /// been given.
    pub async fn next(&mut self) -> anyhow::Result<Option<Vec<FollowedLine>>> {
        let Following { records, follower } = self;
        records.next(|records| lines(follower, records)).await
    }

    /// Whether the run had ended when its records were last read.
    pub fn ended(&self) -> bool {
        self.records.ended()
    }

    /// The next lines to show of what the run's records hold now, without
    /// waiting for more.
    pub async fn read(&mut self) -> anyhow::Result<Vec<FollowedLine>> {
        self.records.read().await?;
        Ok(lines(&mut self.follower, &self.records))
    }
}

/// The next lines `follower` makes of `records` as last read.
fn lines(follower: &mut Follower, records: &RunRecords) -> Vec<FollowedLine> {
    follower.read(records.sessions(), records.live())
}

//! The work directory's runs, kept in its database.

mod rows;

#[cfg(feature = "test-utils")]
pub use rows::keep_operator_env;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use anyhow::Result;
use chrono::NaiveDate;
use tracing::warn;

use crate::database::Database;
use linewright_core::cost::{Figures, Money, TurnDollars};
use linewright_core::daily_cost::{self, Limit};
use linewright_core::domain::{Number, Timestamp};
use linewright_core::engine::{self, LastTimes, Limits, Moved, ScheduleKey};
use linewright_core::git::CommitId;
use linewright_core::input::Input;
use linewright_core::merge_notice::MergeNotice;
use linewright_core::pipeline::{EntryKey, StageName};
pub use linewright_core::runs::*;
use linewright_core::session::{Earlier, SessionOrigin};
use linewright_core::status::DayCostShown;

#[derive(Clone, Debug)]
pub struct Runs {
    db: Database,
}

impl Runs {
    pub fn new(db: Database) -> Runs {
        Runs { db }
    }

    fn work_dir(&self) -> &Path {
        self.db.work_dir()
    }

    /// The database the runs are kept in.
    pub fn database(&self) -> &Database {
        &self.db
    }

    /// Keeps `files`, once whatever how many runs start from them.
    pub async fn keep_files(&self, files: &Files) -> Result<FilesId> {
        rows::keep_files(self.db.pool(), files).await
    }

    /// The files kept as `id`.
    pub async fn files(&self, id: FilesId) -> Result<Option<Files>> {
        rows::files(self.db.pool(), id).await
    }

    /// Records a run that begins, working, at no stage yet, and gives it its
    /// ID.
    pub async fn begin(&self, begin: &Begin) -> Result<RunId> {
        rows::begin(self.db.pool(), begin).await
    }

    /// What the entries' limits count on each of `items`: the runs that
    /// entries started on it, when a person last acted on it, and when
    /// Linewright last refused an event through each entry on it.
    pub async fn limits(&self, items: &BTreeSet<Number>) -> Result<Limits> {
        rows::limits(self.db.pool(), items).await
    }

    /// Records that a person acted on `item` at `at`, unless one is
    /// recorded to have acted on it later.
    pub async fn person_acted(&self, item: Number, at: Timestamp) -> Result<()> {
        rows::person_acted(self.db.pool(), item, at).await
    }

    /// Records that Linewright refused an event through the entry `entry`
    /// on `item` at `at`, for its limit.
    pub async fn limit_refused(&self, entry: &EntryKey, item: Number, at: Timestamp) -> Result<()> {
        rows::limit_refused(self.db.pool(), entry, item, at).await
    }

    /// The notice that a skipped merge last posted on the pull request
    /// `pull`, where one is recorded.
    pub async fn merge_notice(&self, pull: Number) -> Result<Option<MergeNotice>> {
        rows::merge_notice(self.db.pool(), pull).await
    }

    /// Records that a skipped merge posted `notice` on the pull request
    /// `pull`, in place of any notice recorded on it before.
    pub async fn merge_noticed(&self, pull: Number, notice: &MergeNotice) -> Result<()> {
        rows::merge_noticed(self.db.pool(), pull, notice).await
    }

    /// Records that run `run` came to the agent stage at `to`, at `at`,
    /// working there, having moved there by `moved`: it ends the groups
    /// that `moved` ends, with the outcome of the stage that ended them, and
    /// enters those it enters, all at once.
    ///
    /// # Errors
    ///
    /// Where `run` is not in flight, the groups open in its record are not
    /// those around `to` once `moved` is applied, or the record cannot be
    /// written.
    pub async fn arrive(
        &self,
        run: RunId,
        moved: &Moved,
        to: &engine::Position,
        at: Timestamp,
    ) -> Result<Arrived> {
        rows::arrive(self.db.pool(), run, moved, to, at).await
    }

    /// Records that the stage of `visit` ended at `at` with `outcome`, the
    /// outputs of whose result made `outputs`, its turns having cost `cost`, or
    /// what [`Runs::accepted`] recorded where `cost` is `None`.
    pub async fn stage_ended(
        &self,
        run: RunId,
        visit: Visit,
        outcome: &str,
        outputs: &[Output],
        cost: Option<&Figures>,
        at: Timestamp,
    ) -> Result<()> {
        rows::stage_ended(self.db.pool(), run, visit, outcome, outputs, cost, at).await
    }

    /// Records that the turns of the stage of `visit` have cost `cost`,
    /// `None` where that is not known.
    pub async fn stage_cost(&self, run: RunId, visit: Visit, cost: Option<&Figures>) -> Result<()> {
        rows::stage_cost(self.db.pool(), run, visit, cost).await
    }

    /// Records that run `run` holds the pull request `pull`.
    pub async fn hold_pull(&self, run: RunId, pull: Number) -> Result<()> {
        rows::hold_pull(self.db.pool(), run, pull).await
    }

    /// Records, before it is made, that the write `key` begins to write
    /// `intent`.
    pub async fn write_begun(
        &self,
        key: &WriteKey,
        intent: &serde_json::Value,
        at: Timestamp,
    ) -> Result<()> {
        rows::write_begun(self.db.pool(), key, intent, at).await
    }

    /// Records that the write `key` is done, having written `written`.
    pub async fn write_done(
        &self,
        key: &WriteKey,
        written: &serde_json::Value,
        at: Timestamp,
    ) -> Result<()> {
        rows::write_done(self.db.pool(), key, written, at).await
    }

    /// Forgets the journal of the writes and the ends of the outputs of the
    /// result of `visit` of run `run`, and that result, which went back to
    /// its session: those of the result that replaces it are journalled
    /// from the first.
    pub async fn forget_writes(&self, run: RunId, visit: Visit) -> Result<()> {
        rows::forget_writes(self.db.pool(), run, visit).await
    }

    /// Records that the stage of `visit` ended with `result`, accepted, its
    /// turns having cost `cost`, before the outputs of its result.
    pub async fn accepted(
        &self,
        run: RunId,
        visit: Visit,
        result: &serde_json::Value,
        cost: Option<&Figures>,
    ) -> Result<()> {
        rows::accepted(self.db.pool(), run, visit, result, cost).await
    }

    /// Records `clone`, by its name under `clones`, as run `run`'s clone, or
    /// that it has none.
    pub async fn keep_clone(&self, run: RunId, clone: Option<&str>) -> Result<()> {
        rows::keep_clone(self.db.pool(), run, clone).await
    }

    /// Run `run`'s clone, by its name under `clones`, if the record keeps
    /// one.
    pub async fn clone_of(&self, run: RunId) -> Result<Option<String>> {
        rows::clone_of(self.db.pool(), run).await
    }

    /// Records `head` as the head of run `run`'s branch in the store when it
    /// last took or pushed it.
    pub async fn took(&self, run: RunId, head: &CommitId) -> Result<()> {
        rows::took(self.db.pool(), run, head).await
    }

    /// The clones that runs keep, by their names under `clones`: those of
    /// the runs in flight and of the failed runs not discarded.
    pub async fn clones(&self) -> Result<Vec<String>> {
        rows::clones(self.db.pool()).await
    }

    /// The journal of run `run`'s writes, in the order of their keys.
    pub async fn writes(&self, run: RunId) -> Result<Vec<Journalled>> {
        rows::writes(self.db.pool(), run).await
    }

    /// Forgets the write `key`, begun, so that it is made again as if never
    /// begun.
    pub async fn forget_write(&self, key: &WriteKey) -> Result<()> {
        rows::forget_write(self.db.pool(), key).await
    }

    /// Records that the output `key` ended as `end`.
    pub async fn output_ended(&self, key: &OutputKey, end: &End) -> Result<()> {
        rows::output_ended(self.db.pool(), key, end).await
    }

    /// The ends of run `run`'s outputs.
    pub async fn ends(&self, run: RunId) -> Result<BTreeMap<OutputKey, End>> {
        rows::ends(self.db.pool(), run).await
    }

    /// Forgets the ends of the outputs `outputs` of the result of `visit`,
    /// so that they are made again.
    pub async fn clear_ends(&self, run: RunId, visit: Visit, outputs: &[u32]) -> Result<()> {
        rows::clear_ends(self.db.pool(), run, visit, outputs).await
    }

    /// Keeps `session`, as it is now, as the session of its number in run
    /// `run`, with `next` saying whether later stages go on in it.
    ///
    /// # Errors
    ///
    /// When the run has no session of that number, or the database fails.
    pub async fn keep_session(
        &self,
        run: RunId,
        session: &NumberedSession,
        next: Next,
    ) -> Result<()> {
        rows::keep_session(self.db.pool(), self.work_dir(), run, session, next).await
    }

    /// Records that the stage's `visit` of run `run` works in `session`,
    /// adding it to the run's sessions where it is new, and gives its
    /// number.
    ///
    /// # Errors
    ///
    /// When the run has no such visit or session, or the database fails.
    pub async fn stage_session(
        &self,
        run: RunId,
        visit: Visit,
        session: StageSession<'_>,
    ) -> Result<SessionNumber> {
        rows::stage_session(self.db.pool(), self.work_dir(), run, visit, session).await
    }

    /// The session of `worker` that a session of the worker in run
    /// `before` continues: the most recently started of the worker's
    /// sessions of the runs before it that held `item`, whatever their
    /// outcomes, leaving out each that no turn of started.
    ///
    /// # Errors
    ///
    /// When the database fails or the session's row cannot be read.
    pub async fn earlier_session(
        &self,
        item: Number,
        worker: &str,
        before: RunId,
    ) -> Result<Option<Earlier>> {
        rows::earlier_session(self.db.pool(), self.work_dir(), item, worker, before).await
    }

    /// The files that run `run` started from, if it is kept.
    ///
    /// # Errors
    ///
    /// When the database fails or the files cannot be read.
    pub async fn run_files(&self, run: RunId) -> Result<Option<Files>> {
        rows::run_files(self.db.pool(), run).await
    }

    /// The workers, by name, of the sessions of run `run` that worked at
    /// the visits of `stage` or at the visits within them, at any depth.
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn workers_within(&self, run: RunId, stage: &StageName) -> Result<Vec<String>> {
        rows::workers_within(self.db.pool(), run, stage).await
    }

    /// Each worker, by name, whose latest session in run `run` to work at
    /// the visit `from` or a later one continued an earlier session, with
    /// that earlier session, in the order the run started them.
    ///
    /// # Errors
    ///
    /// When the database fails or a session's row cannot be read.
    pub async fn continued_sessions(
        &self,
        run: RunId,
        from: Visit,
    ) -> Result<Vec<(String, Earlier)>> {
        rows::continued_sessions(self.db.pool(), self.work_dir(), run, from).await
    }

    /// Where the latest session of `worker` in run `run` started from,
    /// whether or not later stages go on in it, if the run has one.
    ///
    /// # Errors
    ///
    /// When the database fails or the session's row cannot be read.
    pub async fn interrupted_origin(
        &self,
        run: RunId,
        worker: &str,
    ) -> Result<Option<SessionOrigin>> {
        rows::interrupted_origin(self.db.pool(), self.work_dir(), run, worker).await
    }

    /// Records that a turn of the session `number` of run `run` started at
    /// `at`: its first, where none started before, and the last time it
    /// worked, unless it worked later.
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn turn_started(
        &self,
        run: RunId,
        number: SessionNumber,
        at: Timestamp,
    ) -> Result<()> {
        rows::turn_started(self.db.pool(), run, number, at).await
    }

    /// Records that the session `number` of run `run`, once a turn of it
    /// started, last worked at `at`, unless it worked later.
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn worked(&self, run: RunId, number: SessionNumber, at: Timestamp) -> Result<()> {
        rows::worked(self.db.pool(), run, number, at).await
    }

    /// Records that a turn of the session `number` of run `run` ended at
    /// `at`, having given `dollars` of its cost: the turn's own cost, beyond
    /// what the record has of the session's turns before it where `dollars`
    /// are the session's so far.
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn turn_cost(
        &self,
        run: RunId,
        number: SessionNumber,
        at: Timestamp,
        dollars: TurnDollars,
    ) -> Result<()> {
        let before = match dollars {
            TurnDollars::OfTurn(_) => Money::ZERO,
            TurnDollars::OfSessionSoFar(_) => {
                rows::session_turn_costs(self.db.pool(), run, number).await?
            }
        };
        rows::turn_cost(self.db.pool(), run, number, at, dollars.cost(before)).await
    }

    /// The day's cost of `day`: the sum of the dollar costs of the turns of
    /// runs' sessions that ended in it.
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn day_cost(&self, day: NaiveDate) -> Result<Money> {
        let start = daily_cost::start_of(day);
        rows::cost_between(self.db.pool(), start, daily_cost::start_of_next_day(start)).await
    }

    /// The day's cost as of `now`, out of `limit`.
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn day_cost_of(&self, limit: Limit, now: Timestamp) -> Result<DayCostShown> {
        let spent = self.day_cost(daily_cost::day_of(now)).await?;
        Ok(DayCostShown::of(spent, limit, now))
    }

    /// The latest session of `worker` in run `run` that later stages go on
    /// in, with its number, if it has one.
    ///
    /// # Errors
    ///
    /// When the database fails or the session's row cannot be read.
    pub async fn session(&self, run: RunId, worker: &str) -> Result<Option<NumberedSession>> {
        rows::session(self.db.pool(), self.work_dir(), run, worker).await
    }

    /// Records that run `run` ended done at `at`, ending each group whose
    /// visit is still open with the outcome of its last stage. A run that
    /// fails or is cancelled leaves its groups open.
    pub async fn done(&self, run: RunId, at: Timestamp) -> Result<()> {
        rows::end(self.db.pool(), run, Outcome::Done, None, at).await
    }

    /// Records that run `run` failed at `at`, for `reason`.
    pub async fn fail(&self, run: RunId, reason: &impl fmt::Display, at: Timestamp) -> Result<()> {
        rows::end(
            self.db.pool(),
            run,
            Outcome::Failed,
            Some(&reason.to_string()),
            at,
        )
        .await
    }

    /// Records that run `run` was cancelled at `at`.
    pub async fn cancel(&self, run: RunId, at: Timestamp) -> Result<()> {
        rows::end(self.db.pool(), run, Outcome::Cancelled, None, at).await
    }

    /// Records that a person asked at `at` to resume the failed run `run`:
    /// it is resuming from then until it goes on or is discarded. Where it
    /// is resuming already, it stays as it is. Gives the time since which
    /// it is resuming.
    pub async fn ask_resume(
        &self,
        run: RunId,
        at: Timestamp,
    ) -> Result<Result<Timestamp, NotFailed>> {
        rows::ask_resume(self.db.pool(), run, at).await
    }

    /// Records that the resuming run `run` is kept failed, no longer
    /// resuming, as it cannot be taken up to go on.
    pub async fn keep_failed(&self, run: RunId) -> Result<()> {
        rows::keep_failed(self.db.pool(), run).await
    }

    /// The failed runs that are resuming, by ID, each with when a person
    /// asked to resume it.
    pub async fn resuming(&self) -> Result<Vec<(RunId, Timestamp)>> {
        rows::resuming(self.db.pool()).await
    }

    /// Records that the resuming run `run` goes on, working.
    pub async fn resume(&self, run: RunId) -> Result<Result<(), NotResuming>> {
        rows::resume(self.db.pool(), run).await
    }

    /// Records that the failed run `run`, kept or resuming, was discarded.
    pub async fn discard(&self, run: RunId) -> Result<Result<(), NotFailed>> {
        rows::discard(self.db.pool(), run).await
    }

    /// Run `run` as it goes on, whatever its outcome, such as a failed run
    /// about to be resumed; `None` where there is no such run.
    pub async fn as_it_goes_on(&self, run: RunId) -> Result<Option<InFlight>> {
        rows::as_it_goes_on(self.db.pool(), self.work_dir(), run).await
    }

    /// How many runs are in flight.
    pub async fn working(&self) -> Result<usize> {
        rows::working(self.db.pool()).await
    }

    /// The runs in flight, by ID.
    pub async fn in_flight(&self) -> Result<Vec<InFlight>> {
        rows::in_flight(self.db.pool(), self.work_dir()).await
    }

    /// Keeps `event`, on `item`, which happened at `at`, as an event that
    /// waits.
    pub async fn wait_event(
        &self,
        item: Option<Number>,
        at: Timestamp,
        event: &serde_json::Value,
    ) -> Result<WaitingEventId> {
        rows::wait_event(self.db.pool(), item, at, event).await
    }

    /// The events that wait, in the order in which they happened.
    pub async fn waiting_events(&self) -> Result<Vec<WaitingEvent>> {
        rows::waiting_events(self.db.pool()).await
    }

    /// Forgets the event that waits as `id`, once it is handled.
    pub async fn event_handled(&self, id: WaitingEventId) -> Result<()> {
        rows::event_handled(self.db.pool(), id).await
    }

    /// Records `at` as the last time of `schedule`.
    pub async fn schedule_ran(&self, schedule: &ScheduleKey, at: Timestamp) -> Result<()> {
        rows::schedule_ran(self.db.pool(), &schedule_row(schedule), at).await
    }

    /// The last time of each schedule, leaving out, with a warning, a row
    /// that names no schedule.
    pub async fn schedules(&self) -> Result<LastTimes> {
        Ok(rows::schedules(self.db.pool())
            .await?
            .into_iter()
            .filter_map(|(row, at)| match schedule_of_row(&row) {
                Ok(schedule) => Some((schedule, at)),
                Err(error) => {
                    warn!(
                        error = format!("{error:#}"),
                        "a schedule's last time is left out"
                    );
                    None
                }
            })
            .collect())
    }

    /// The runs `query` asks for, newest first, and how many of them its
    /// limit left out.
    pub async fn list(&self, query: &Query) -> Result<(Vec<Recorded>, usize)> {
        rows::list(self.db.pool(), self.work_dir(), query).await
    }

    /// The input run `id` recorded at its start, `None` when it recorded
    /// none.
    pub async fn read_input(&self, id: RunId) -> Result<Option<Input>> {
        rows::read_input(self.db.pool(), id).await
    }

    /// Records `input` as what run `id` was given at its start, in place of
    /// any it recorded before.
    pub async fn record_input(&self, id: RunId, input: &Input) -> Result<()> {
        rows::record_input(self.db.pool(), id, None, input).await
    }

    /// Records `input` as what run `id` was given as the stage of `visit`
    /// started, in place of any it recorded before.
    pub async fn record_stage_input(&self, id: RunId, visit: Visit, input: &Input) -> Result<()> {
        rows::record_input(self.db.pool(), id, Some(visit), input).await
    }

    /// The input run `id` recorded as the stage of `visit` started, `None`
    /// when it recorded none.
    pub async fn read_stage_input(&self, id: RunId, visit: Visit) -> Result<Option<Input>> {
        rows::read_stage_input(self.db.pool(), id, visit).await
    }

    /// A record that does not read is logged and taken as missing.
    pub async fn read_run(&self, id: RunId) -> Option<Recorded> {
        self.get(id)
            .await
            .inspect_err(|e| warn!(run = %id, error = format!("{e:#}"), "ignoring a run's record"))
            .ok()
            .flatten()
    }

    /// Run `id`, `None` if it is not kept; a record that does not read
    /// fails.
    pub async fn get(&self, id: RunId) -> Result<Option<Recorded>> {
        rows::get(self.db.pool(), self.work_dir(), id).await
    }

    /// When each session of run `id` started, in the order the run started
    /// them, as [`Recorded::sessions`] lists them: the earliest start of
    /// the stage visits that worked in it, `None` for one that none did.
    pub async fn session_starts(&self, id: RunId) -> Result<Vec<Option<Timestamp>>> {
        rows::session_starts(self.db.pool(), id).await
    }

    /// As [`Runs::read`], with a failure to read logged and taken as no
    /// runs.
    pub async fn read_or_none(&self) -> Vec<Recorded> {
        self.read().await.unwrap_or_else(|e| {
            warn!(error = format!("{e:#}"), "reading the runs' records failed");
            vec![]
        })
    }

    /// Every run, newest first.
    pub async fn read(&self) -> Result<Vec<Recorded>> {
        Ok(self.list(&Query::default()).await?.0)
    }

    /// The names of the stages that runs went through, in the order of the
    /// names.
    pub async fn stages(&self) -> Result<Vec<String>> {
        rows::stages(self.db.pool()).await
    }
}

pub async fn list(runs: &Runs, query: &Query, now: Timestamp) -> Result<Listing, ListError> {
    if let Some(item) = query.item {
        let held = Query {
            item: Some(item),
            limit: Some(1),
            ..Query::default()
        };
        if runs.list(&held).await?.0.is_empty() {
            return Err(NoRuns(item).into());
        }
    }
    let (recorded, left_out) = runs.list(query).await?;
    let sessions = query.item.is_some();
    Ok(Listing {
        runs: recorded
            .into_iter()
            .map(|run| run.listed(now, sessions))
            .collect(),
        left_out,
    })
}

/// `listing` as `lw runs` writes it, coloured where `colour`.
#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error(transparent)]
    NoRuns(#[from] NoRuns),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// The runs `query` asks for, of `runs`, or of none where there is no
/// database.
pub async fn answer(
    runs: Option<&Runs>,
    query: &Query,
    now: Timestamp,
) -> Result<Listing, ListError> {
    match runs {
        Some(runs) => list(runs, query, now).await,
        None => match query.item {
            Some(item) => Err(NoRuns(item).into()),
            None => Ok(Listing {
                runs: vec![],
                left_out: 0,
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::runs::{at_top, begun, come_to, in_groups, labeled, moving, ran};
    use chrono::TimeDelta;
    use linewright_core::cost::{SessionCost, Spend, Tokens, Usd};
    use linewright_core::domain::{CommentId, Openness};
    use linewright_core::merge_notice::{Notice, NoticeReason, NoticeReasons};
    use linewright_core::testing::at;
    use linewright_core::transcript::Live;
    use linewright_core::work_settings::Effort;
    use std::num::NonZeroU32;
    use std::time::Duration;

    async fn runs_in(work_dir: &Path) -> Runs {
        Runs::new(
            Database::upgrade(work_dir, &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap_or_else(|e| panic!("opening the database: {e:#}")),
        )
    }

    fn figures() -> Figures {
        Figures(BTreeMap::from([(
            "claude-opus-5-5".to_owned(),
            Spend {
                tokens: Some(Tokens {
                    input: 1,
                    output: 2,
                    cache_write: 3,
                    cache_read: 4,
                }),
                usd: Usd::new(0.25),
            },
        )]))
    }

    /// A visit to `stage` from 12:00 to 12:01, of `kind`.
    fn visit_of(stage: &str, kind: VisitKind) -> StageVisit {
        StageVisit {
            stage: stage.to_owned(),
            round: NonZeroU32::MIN,
            kind,
            outcome: Some("done".to_owned()),
            started_at: at("2026-10-14T12:00:00Z"),
            ended_at: Some(at("2026-10-14T12:01:00Z")),
        }
    }

    #[test_log::test]
    fn a_group_with_no_agent_stage_costs_nothing() {
        let empty = visit_of(
            "checking",
            VisitKind::Group {
                stages: StageVisits::default(),
            },
        );

        assert_eq!(empty.cost().map(|cost| cost.all()), Some(Spend::ZERO));
    }

    #[test_log::test]
    fn a_run_id_is_a_number_from_1_and_nothing_else() {
        assert_eq!("1234".parse::<RunId>().map(RunId::get), Ok(1234));
        for not_one in [
            "43/implement-1",
            "abc",
            "0",
            "",
            "+5",
            "-1",
            " 5",
            "5x",
            "012",
            "a\"b",
        ] {
            assert_eq!(
                not_one.parse::<RunId>(),
                Err(format!("\"{not_one}\" is not a run ID")),
            );
        }
        assert_eq!(
            serde_json::from_value::<RunId>(serde_json::json!("12")).unwrap(),
            RunId::new(12).unwrap()
        );
        assert_eq!(
            serde_json::to_value(RunId::new(12).unwrap()).unwrap(),
            serde_json::json!(12)
        );
        assert!(serde_json::from_value::<RunId>(serde_json::json!(0)).is_err());
    }

    #[test_log::test(tokio::test)]
    async fn a_stages_accepted_result_is_kept_until_it_goes_back_with_its_writes_and_ends() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let run = begun(&runs, Some(42), "2026-10-14T12:00:00Z").await;
        let design = come_to(&runs, run, "design", at("2026-10-14T12:00:01Z"))
            .await
            .unwrap();
        let result = serde_json::json!({"outcome": "designed", "comment": "Stream it."});
        let key = WriteKey {
            run,
            visit: design,
            output: 0,
            write: 0,
        };

        runs.accepted(run, design, &result, Some(&figures()))
            .await
            .unwrap();
        runs.write_begun(
            &key,
            &serde_json::json!({"write": "comment"}),
            at("2026-10-14T12:01:00Z"),
        )
        .await
        .unwrap();
        runs.output_ended(&key.output(), &End::Done { warnings: vec![] })
            .await
            .unwrap();

        let [in_flight] = &runs.in_flight().await.unwrap()[..] else {
            panic!("one run in flight");
        };
        assert_eq!(in_flight.result, Some(result));
        runs.forget_writes(run, design).await.unwrap();
        assert_eq!(runs.in_flight().await.unwrap()[0].result, None);
        assert_eq!(runs.writes(run).await.unwrap(), []);
        assert_eq!(runs.ends(run).await.unwrap(), BTreeMap::new());
        runs.stage_ended(
            run,
            design,
            "designed",
            &[],
            None,
            at("2026-10-14T12:02:00Z"),
        )
        .await
        .unwrap();
        assert_eq!(
            runs.get(run).await.unwrap().unwrap().stages.top()[0].cost(),
            Some(figures()),
            "the cost recorded with the result stays"
        );
    }

    /// Starts the session of `worker` in run `run`, at a stage it came to
    /// at `at`, running on `model` and starting from `origin`, and gives
    /// its number; its first turn starts at `turned`, if any.
    async fn session_of(
        runs: &Runs,
        (run, worker, at_time): (RunId, &str, &str),
        model: &str,
        origin: SessionOrigin,
        turned: Option<&str>,
    ) -> SessionNumber {
        let visit = come_to(runs, run, worker, at(at_time)).await.unwrap();
        let session = WorkerSession {
            ran: ran(model, None, None),
            origin,
            ..worker_session(runs.work_dir(), &format!("{worker}-{run}"))
        };
        let session = WorkerSession {
            worker: worker.to_owned(),
            ..session
        };
        let number = runs
            .stage_session(run, visit, StageSession::New(&session))
            .await
            .unwrap();
        if let Some(turned) = turned {
            runs.turn_started(run, number, at(turned)).await.unwrap();
        }
        number
    }

    #[test_log::test(tokio::test)]
    async fn a_workers_earlier_session_is_its_latest_started_of_the_runs_before_on_the_item_or_its_pull_request()
     {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let first = begun(&runs, Some(43), "2026-12-01T09:00:00Z").await;
        runs.hold_pull(first, Number(50)).await.unwrap();
        let opened = (first, "implement", "2026-12-01T09:00:00Z");
        session_of(
            &runs,
            opened,
            "claude/opus",
            SessionOrigin::Fresh(None),
            Some("2026-12-01T09:01:00Z"),
        )
        .await;
        runs.fail(first, &"it failed", at("2026-12-01T09:30:00Z"))
            .await
            .unwrap();
        let second = begun(&runs, Some(50), "2026-12-02T09:00:00Z").await;
        let reviewed = (second, "implement", "2026-12-02T09:00:00Z");
        let latest = session_of(
            &runs,
            reviewed,
            "claude/opus",
            SessionOrigin::Fresh(None),
            Some("2026-12-02T09:01:00Z"),
        )
        .await;
        runs.worked(second, latest, at("2026-12-02T09:20:00Z"))
            .await
            .unwrap();
        let never_turned = (second, "implement", "2026-12-02T09:30:00Z");
        session_of(
            &runs,
            never_turned,
            "claude/opus",
            SessionOrigin::Fresh(None),
            None,
        )
        .await;
        runs.done(second, at("2026-12-02T09:40:00Z")).await.unwrap();
        let elsewhere = begun(&runs, Some(51), "2026-12-03T09:00:00Z").await;
        let other_item = (elsewhere, "implement", "2026-12-03T09:00:00Z");
        session_of(
            &runs,
            other_item,
            "claude/opus",
            SessionOrigin::Fresh(None),
            Some("2026-12-03T09:01:00Z"),
        )
        .await;
        runs.done(elsewhere, at("2026-12-03T09:40:00Z"))
            .await
            .unwrap();
        let third = begun(&runs, Some(50), "2026-12-04T09:00:00Z").await;

        let earlier = runs
            .earlier_session(Number(50), "implement", third)
            .await
            .unwrap();

        assert_eq!(
            earlier,
            Some(Earlier {
                from: linewright_core::session::EarlierFrom::Run {
                    session: SessionOf {
                        run: second,
                        number: latest,
                    },
                    harness: linewright_core::harness::HarnessKind::Claude,
                    last_worked: at("2026-12-02T09:20:00Z"),
                },
                record: work_dir.path().join(format!(
                    "sessions/issue-42/implement-{second}/transcript.jsonl"
                )),
            }),
            "the latest session whose turn started, not the one that never turned"
        );
        assert_eq!(
            runs.earlier_session(Number(50), "implement", second)
                .await
                .unwrap()
                .map(|before| before.from),
            Some(linewright_core::session::EarlierFrom::Run {
                session: SessionOf {
                    run: first,
                    number: SessionNumber(0),
                },
                harness: linewright_core::harness::HarnessKind::Claude,
                last_worked: at("2026-12-01T09:01:00Z"),
            }),
            "the run on the issue held the pull request, and failed"
        );
        assert_eq!(
            runs.earlier_session(Number(50), "review", third)
                .await
                .unwrap(),
            None
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_sessions_origin_is_kept_and_read_back_as_it_started() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let first = begun(&runs, Some(43), "2026-12-01T09:00:00Z").await;
        let opened = (first, "implement", "2026-12-01T09:00:00Z");
        session_of(
            &runs,
            opened,
            "claude/opus",
            SessionOrigin::Fresh(None),
            Some("2026-12-01T09:01:00Z"),
        )
        .await;
        runs.done(first, at("2026-12-01T09:30:00Z")).await.unwrap();
        let second = begun(&runs, Some(43), "2026-12-02T09:00:00Z").await;
        let earlier = runs
            .earlier_session(Number(43), "implement", second)
            .await
            .unwrap()
            .unwrap();
        let continuing = SessionOrigin::Continues(earlier);
        let stale = SessionOrigin::Fresh(Some(linewright_core::session::FreshReason::Stale {
            run: first,
            after: TimeDelta::days(14),
        }));
        let other =
            SessionOrigin::Fresh(Some(linewright_core::session::FreshReason::OtherHarness {
                run: first,
                harness: linewright_core::harness::HarnessKind::Antigravity,
            }));
        let refused = SessionOrigin::Fresh(Some(
            linewright_core::session::FreshReason::CannotContinue {
                run: first,
                error: "No conversation found".to_owned(),
            },
        ));

        for (worker, origin) in [
            ("implement", &continuing),
            ("design", &stale),
            ("review", &other),
            ("triage", &refused),
        ] {
            let at_time = (second, worker, "2026-12-02T09:00:00Z");
            session_of(&runs, at_time, "claude/opus", origin.clone(), None).await;

            assert_eq!(
                runs.interrupted_origin(second, worker)
                    .await
                    .unwrap()
                    .as_ref(),
                Some(origin),
                "{worker}"
            );
        }
    }

    /// Starts the session of `worker` in run `run` at its visit `visit`,
    /// starting from `origin`, and starts its first turn at `turned`.
    async fn session_at(
        runs: &Runs,
        (run, visit): (RunId, Visit),
        worker: &str,
        origin: SessionOrigin,
        turned: &str,
    ) {
        let session = WorkerSession {
            worker: worker.to_owned(),
            ran: ran("claude/opus", None, None),
            origin,
            ..worker_session(runs.work_dir(), &format!("{worker}-{run}"))
        };
        let number = runs
            .stage_session(run, visit, StageSession::New(&session))
            .await
            .unwrap();
        runs.turn_started(run, number, at(turned)).await.unwrap();
    }

    #[test_log::test(tokio::test)]
    async fn a_run_continued_the_earlier_session_of_each_worker_whose_latest_session_from_a_visit_did()
     {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let first = begun(&runs, Some(43), "2026-12-01T09:00:00Z").await;
        for worker in ["fixer", "announcer", "reviewer"] {
            let visit = come_to(&runs, first, worker, at("2026-12-01T09:00:00Z"))
                .await
                .unwrap();
            let fresh = SessionOrigin::Fresh(None);
            session_at(&runs, (first, visit), worker, fresh, "2026-12-01T09:01:00Z").await;
        }
        runs.done(first, at("2026-12-01T09:30:00Z")).await.unwrap();
        let second = begun(&runs, Some(43), "2026-12-02T09:00:00Z").await;
        let earlier = async |worker| {
            runs.earlier_session(Number(43), worker, second)
                .await
                .unwrap()
                .unwrap()
        };
        let (fixed, announced) = (earlier("fixer").await, earlier("announcer").await);
        let at_visit = async |moved: &engine::Moved, to: &engine::Position, time: &str| {
            runs.arrive(second, moved, to, at(time))
                .await
                .unwrap()
                .visit
        };
        let into_loop = (moving(0, &["loop"]), in_groups("fix", &[("loop", 1)]));
        let fix = at_visit(&into_loop.0, &into_loop.1, "2026-12-02T09:00:00Z").await;
        let fixing = SessionOrigin::Continues(fixed.clone());
        session_at(
            &runs,
            (second, fix),
            "fixer",
            fixing,
            "2026-12-02T09:01:00Z",
        )
        .await;
        let announce = at_visit(&moving(1, &[]), &at_top("announce"), "2026-12-02T09:10:00Z").await;
        let announcing = SessionOrigin::Continues(announced.clone());
        session_at(
            &runs,
            (second, announce),
            "announcer",
            announcing,
            "2026-12-02T09:11:00Z",
        )
        .await;
        let review = come_to(&runs, second, "review", at("2026-12-02T09:20:00Z"))
            .await
            .unwrap();
        let fresh = SessionOrigin::Fresh(None);
        session_at(
            &runs,
            (second, review),
            "reviewer",
            fresh,
            "2026-12-02T09:21:00Z",
        )
        .await;

        assert_eq!(
            runs.continued_sessions(second, fix).await.unwrap(),
            [
                ("fixer".to_owned(), fixed.clone()),
                ("announcer".to_owned(), announced.clone())
            ],
            "the reviewer's session started fresh"
        );
        assert_eq!(
            runs.continued_sessions(second, announce).await.unwrap(),
            [("announcer".to_owned(), announced.clone())],
            "the fixer's session worked only before"
        );
        assert_eq!(
            runs.workers_within(second, &StageName::new("loop").unwrap())
                .await
                .unwrap(),
            ["fixer"]
        );

        let again = come_to(&runs, second, "fix", at("2026-12-02T09:30:00Z"))
            .await
            .unwrap();
        let refused = SessionOrigin::Fresh(Some(
            linewright_core::session::FreshReason::CannotContinue {
                run: first,
                error: "No conversation found".to_owned(),
            },
        ));
        session_at(
            &runs,
            (second, again),
            "fixer",
            refused,
            "2026-12-02T09:31:00Z",
        )
        .await;

        assert_eq!(
            runs.continued_sessions(second, fix).await.unwrap(),
            [("announcer".to_owned(), announced)],
            "the fixer's latest session started fresh"
        );
    }

    /// A worker's session, kept in `work_dir`'s record as `worker`'s.
    fn worker_session(work_dir: &Path, worker: &str) -> WorkerSession {
        WorkerSession {
            worker: worker.to_owned(),
            harness: format!("{worker}-session"),
            record: work_dir.join(format!("sessions/issue-42/{worker}")),
            counted: Duration::from_secs(60),
            ran: ran("opus", Some("claude-opus-5-5"), Some(Effort::High)),
            cost: SessionCost::default(),
            origin: SessionOrigin::Fresh(None),
        }
    }

    /// Starts `session` as the session of run `run`'s stage at `visit`,
    /// and keeps it as one that later stages go on in.
    async fn kept_as_it_goes_on(
        runs: &Runs,
        run: RunId,
        visit: Visit,
        session: &WorkerSession,
    ) -> NumberedSession {
        let number = runs
            .stage_session(run, visit, StageSession::New(session))
            .await
            .unwrap();
        let numbered = NumberedSession {
            number,
            session: session.clone(),
        };
        runs.keep_session(run, &numbered, Next::GoesOnInIt)
            .await
            .unwrap();
        numbered
    }

    #[test_log::test(tokio::test)]
    async fn a_run_works_in_the_session_its_stage_names_until_the_stage_ends() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let run = begun(&runs, Some(42), "2026-10-14T12:00:00Z").await;
        let live = async || runs.get(run).await.unwrap().unwrap().live();
        let mut time = at("2026-10-14T12:00:01Z");
        for worker in ["builder", "reviewer"] {
            let visit = come_to(&runs, run, worker, time).await.unwrap();
            kept_as_it_goes_on(&runs, run, visit, &worker_session(work_dir.path(), worker)).await;
            time += TimeDelta::minutes(1);
            runs.stage_ended(run, visit, "done", &[], None, time)
                .await
                .unwrap();
        }
        assert_eq!(live().await, Live::InFlight { working: None });
        let rework = come_to(&runs, run, "rework", time).await.unwrap();
        assert_eq!(
            live().await,
            Live::InFlight { working: None },
            "before its session starts"
        );

        let builder = runs.session(run, "builder").await.unwrap().unwrap();
        runs.stage_session(run, rework, StageSession::GoesOn(builder.number))
            .await
            .unwrap();

        assert_eq!(live().await, Live::InFlight { working: Some(1) });
        runs.stage_ended(run, rework, "done", &[], None, time)
            .await
            .unwrap();
        assert_eq!(live().await, Live::InFlight { working: None });
        runs.done(run, time).await.unwrap();
        assert_eq!(live().await, Live::Ended);
    }

    #[test_log::test(tokio::test)]
    async fn a_new_session_is_its_stages_and_the_runs_as_it_starts_and_goes_on_once_kept_so() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let run = begun(&runs, Some(42), "2026-10-14T12:00:00Z").await;
        let visit = come_to(&runs, run, "design", at("2026-10-14T12:00:01Z"))
            .await
            .unwrap();
        let started = worker_session(work_dir.path(), "designer");

        let number = runs
            .stage_session(run, visit, StageSession::New(&started))
            .await
            .unwrap();

        let recorded = runs.get(run).await.unwrap().unwrap();
        assert_eq!(recorded.live(), Live::InFlight { working: Some(1) });
        assert_eq!(recorded.sessions.len(), 1, "{:?}", recorded.sessions);
        assert_eq!(
            runs.session(run, "designer").await.unwrap(),
            None,
            "no later stage goes on in it yet"
        );
        let mut cost_so_far = started.clone();
        cost_so_far.cost = SessionCost {
            time: Some(Duration::from_secs(90)),
            spend: Some(figures()),
        };
        let first = NumberedSession {
            number,
            session: cost_so_far,
        };
        runs.keep_session(run, &first, Next::StartsAnew)
            .await
            .unwrap();
        assert_eq!(runs.session(run, "designer").await.unwrap(), None);
        assert_eq!(
            runs.get(run).await.unwrap().unwrap().sessions[0].cost,
            first.session.cost,
            "a session that the stage starts anew after keeps its cost"
        );

        let mut again = worker_session(work_dir.path(), "designer");
        again.record = work_dir.path().join("sessions/issue-42/designer-2");
        let second = kept_as_it_goes_on(&runs, run, visit, &again).await;

        assert_ne!(second.number, first.number);
        assert_eq!(
            runs.get(run).await.unwrap().unwrap().live(),
            Live::InFlight { working: Some(2) },
            "the session after the one it started anew after"
        );
        assert_eq!(
            runs.session(run, "designer").await.unwrap(),
            Some(second.clone())
        );
        runs.keep_session(run, &second, Next::StartsAnew)
            .await
            .unwrap();
        assert_eq!(
            runs.session(run, "designer").await.unwrap(),
            Some(second),
            "a session that later stages go on in stays so"
        );
        let elsewhere = runs
            .stage_session(run, visit, StageSession::GoesOn(SessionNumber(7)))
            .await;
        assert!(elsewhere.is_err(), "the run has no session 7");
        let unknown = NumberedSession {
            number: SessionNumber(7),
            session: again,
        };
        assert!(
            runs.keep_session(run, &unknown, Next::GoesOnInIt)
                .await
                .is_err(),
            "the run has no session 7 to keep"
        );
    }

    #[test_log::test(tokio::test)]
    async fn the_clones_kept_are_those_of_runs_in_flight_and_of_failed_runs_not_discarded() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let mut ids = Vec::new();
        for (n, name) in ["working", "failed", "discarded", "done", "cancelled"]
            .into_iter()
            .enumerate()
        {
            let run = begun(&runs, Some(40 + n as u64), "2026-10-14T12:00:00Z").await;
            runs.keep_clone(run, Some(name)).await.unwrap();
            ids.push(run);
        }
        let ended = at("2026-10-14T13:00:00Z");
        runs.fail(ids[1], &"it failed", ended).await.unwrap();
        runs.fail(ids[2], &"it failed", ended).await.unwrap();
        runs.discard(ids[2]).await.unwrap().unwrap();
        runs.done(ids[3], ended).await.unwrap();
        runs.cancel(ids[4], ended).await.unwrap();
        let without = begun(&runs, Some(50), "2026-10-14T12:00:00Z").await;
        runs.keep_clone(without, None).await.unwrap();

        assert_eq!(runs.clones().await.unwrap(), ["working", "failed"]);
    }

    /// A run on issue #42 that opened pull request #50, whose issue was
    /// closed at 11:00 when the run started at 12:00.
    fn on_42_with_50() -> Recorded {
        Recorded {
            item: Some(StartedItem {
                number: Number(42),
                at_start: AtStart::of(closed_at("2026-10-14T11:00:00Z")),
            }),
            pull: Some(Number(50)),
            ..Recorded::new(
                RunId::new(1).unwrap(),
                labeled("ready-for-agent"),
                at("2026-10-14T12:00:00Z"),
                State::Working { session: None },
            )
        }
    }

    fn closed_at(time: &str) -> Openness {
        Openness::Closed { at: at(time) }
    }

    #[test_log::test]
    fn an_item_closed_at_the_runs_start_is_closed_before_it_until_it_is_reopened_and_closed_again()
    {
        let run = on_42_with_50();

        assert_eq!(
            run.closing(Number(42), closed_at("2026-10-14T11:00:00Z")),
            Closing::BeforeStart,
            "still closed by the close it was closed by"
        );
        assert_eq!(
            run.closing(Number(42), Openness::Open),
            Closing::Open,
            "reopened"
        );
        assert_eq!(
            run.closing(Number(42), closed_at("2026-10-14T13:00:00Z")),
            Closing::SinceStart,
            "reopened and closed again"
        );
    }

    #[test_log::test]
    fn a_runs_pull_request_counts_as_open_at_its_start() {
        let run = on_42_with_50();

        assert_eq!(run.closing(Number(50), Openness::Open), Closing::Open);
        assert_eq!(
            run.closing(Number(50), closed_at("2026-10-14T11:00:00Z")),
            Closing::SinceStart
        );
    }

    #[test_log::test(tokio::test)]
    async fn the_record_keeps_each_part_of_a_run_across_a_reopen() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let files = Files::from([
            ("pipeline.yaml".to_owned(), "on: []\n".to_owned()),
            ("prompts/design.md".to_owned(), "Design it.\n".to_owned()),
        ]);
        let kept = runs.keep_files(&files).await.unwrap();
        assert_eq!(runs.keep_files(&files).await.unwrap(), kept, "kept once");
        let run = runs
            .begin(&Begin {
                entry_key: None,
                started_by: labeled("ready-for-agent"),
                item: Some(StartedItem {
                    number: Number(42),
                    at_start: AtStart::Closed {
                        at: at("2026-10-14T11:00:00Z"),
                    },
                }),
                pull: None,
                branch: Some("linewright/42-gadgets".to_owned()),
                files: kept,
                operator_env: crate::testing::runs::operator_env(&["CARGO_*"], "old"),
                at: at("2026-10-14T12:00:00Z"),
            })
            .await
            .unwrap();
        let design = come_to(&runs, run, "design", at("2026-10-14T12:00:01Z"))
            .await
            .unwrap();
        let comment_key = WriteKey {
            run,
            visit: design,
            output: 0,
            write: 0,
        };
        runs.write_begun(
            &comment_key,
            &serde_json::json!({"assign": "linewright"}),
            at("2026-10-14T12:00:00Z"),
        )
        .await
        .unwrap();
        runs.write_done(
            &comment_key,
            &serde_json::json!({"assigned": true}),
            at("2026-10-14T12:00:01Z"),
        )
        .await
        .unwrap();
        let filing = |write| WriteKey {
            run,
            visit: design,
            output: 1,
            write,
        };
        let failed = End::Failed {
            error: linewright_core::outputs::OutputError::Store {
                error: "HTTP 502".into(),
            },
        };
        runs.output_ended(&comment_key.output(), &End::Done { warnings: vec![] })
            .await
            .unwrap();
        runs.output_ended(&filing(0).output(), &failed)
            .await
            .unwrap();
        for entry in 0..2 {
            runs.write_begun(
                &filing(entry),
                &serde_json::json!({"title": entry}),
                at("2026-10-14T12:10:00Z"),
            )
            .await
            .unwrap();
        }
        runs.write_done(
            &filing(0),
            &serde_json::json!({"issue": 43}),
            at("2026-10-14T12:10:01Z"),
        )
        .await
        .unwrap();
        runs.stage_ended(
            run,
            design,
            "cut",
            &[Output::Issue(43), Output::Issue(44)],
            Some(&figures()),
            at("2026-10-14T12:10:02Z"),
        )
        .await
        .unwrap();
        let in_loop = engine::Frame::first(&StageName::new("fix-checks").unwrap());
        let checks = runs
            .arrive(
                run,
                &Moved {
                    ends: 0,
                    enters: vec![in_loop.clone()],
                },
                &engine::Position {
                    stage: StageName::new("checks").unwrap(),
                    frames: engine::Frames::new(vec![in_loop]),
                },
                at("2026-10-14T12:20:00Z"),
            )
            .await
            .unwrap()
            .visit;
        runs.hold_pull(run, Number(50)).await.unwrap();
        runs.keep_clone(run, Some("stage-design-AbC123"))
            .await
            .unwrap();
        runs.took(run, &CommitId::from("0123abcd")).await.unwrap();
        let session = WorkerSession {
            worker: "designer".to_owned(),
            harness: "0b0e0f3c".to_owned(),
            record: work_dir.path().join("sessions/issue-42/designer"),
            counted: Duration::from_secs(600),
            ran: ran("opus", Some("claude-opus-5-5"), Some(Effort::High)),
            cost: SessionCost {
                time: Some(Duration::from_secs(600)),
                spend: Some(figures()),
            },
            origin: SessionOrigin::Fresh(None),
        };
        let mut later = kept_as_it_goes_on(&runs, run, design, &session).await;
        later.session.counted = Duration::from_mins(15);
        runs.keep_session(run, &later, Next::GoesOnInIt)
            .await
            .unwrap();
        let waiting = runs
            .wait_event(
                Some(Number(42)),
                at("2026-10-14T12:30:00Z"),
                &serde_json::json!({"event": "issue_commented"}),
            )
            .await
            .unwrap();
        runs.wait_event(
            None,
            at("2026-10-14T12:31:00Z"),
            &serde_json::json!({"event": "workflow_run_completed"}),
        )
        .await
        .unwrap();
        let weekly = ScheduleKey {
            entry: NonZeroU32::new(3).unwrap(),
            schedule: "0 6 * * 1".into(),
        };
        runs.schedule_ran(&weekly, at("2026-10-12T06:00:00Z"))
            .await
            .unwrap();
        runs.schedule_ran(&weekly, at("2026-10-19T06:00:00Z"))
            .await
            .unwrap();
        drop(runs);

        let reopened = runs_in(work_dir.path()).await;

        assert_eq!(reopened.files(kept).await.unwrap(), Some(files));
        let recorded = reopened.get(run).await.unwrap().unwrap();
        assert_eq!(
            (
                recorded.started_by.clone(),
                recorded.item,
                recorded.pull,
                recorded.branch.as_deref(),
                recorded.state.clone(),
            ),
            (
                labeled("ready-for-agent"),
                Some(StartedItem {
                    number: Number(42),
                    at_start: AtStart::Closed {
                        at: at("2026-10-14T11:00:00Z"),
                    },
                }),
                Some(Number(50)),
                Some("linewright/42-gadgets"),
                State::Working { session: None },
            )
        );
        assert_eq!(
            recorded.stages.top(),
            [
                StageVisit {
                    stage: "design".to_owned(),
                    round: NonZeroU32::MIN,
                    kind: VisitKind::Agent {
                        outputs: vec![Output::Issue(43), Output::Issue(44)],
                        cost: Some(figures()),
                    },
                    outcome: Some("cut".to_owned()),
                    started_at: at("2026-10-14T12:00:01Z"),
                    ended_at: Some(at("2026-10-14T12:10:02Z")),
                },
                StageVisit {
                    stage: "fix-checks".to_owned(),
                    round: NonZeroU32::MIN,
                    kind: VisitKind::Group {
                        stages: StageVisits::new(vec![StageVisit {
                            stage: "checks".to_owned(),
                            round: NonZeroU32::MIN,
                            kind: VisitKind::Agent {
                                outputs: vec![],
                                cost: None,
                            },
                            outcome: None,
                            started_at: at("2026-10-14T12:20:00Z"),
                            ended_at: None,
                        }]),
                    },
                    outcome: None,
                    started_at: at("2026-10-14T12:20:00Z"),
                    ended_at: None,
                },
            ]
        );
        assert_eq!(
            reopened.session(run, "designer").await.unwrap(),
            Some(later)
        );
        assert_eq!(reopened.session(run, "builder").await.unwrap(), None);
        assert_eq!(
            recorded.sessions.len(),
            1,
            "keeping a session again adds none"
        );
        assert_eq!(
            reopened.ends(run).await.unwrap(),
            BTreeMap::from([
                (comment_key.output(), End::Done { warnings: vec![] }),
                (filing(0).output(), failed.clone()),
            ])
        );
        reopened.clear_ends(run, design, &[1]).await.unwrap();
        assert_eq!(reopened.ends(run).await.unwrap().len(), 1);
        let writes: Vec<_> = reopened
            .writes(run)
            .await
            .unwrap()
            .into_iter()
            .map(|write| {
                (
                    write.key,
                    write.intent,
                    write.written.map(|(written, _)| written),
                )
            })
            .collect();
        assert_eq!(
            writes,
            [
                (
                    comment_key,
                    serde_json::json!({"assign": "linewright"}),
                    Some(serde_json::json!({"assigned": true}))
                ),
                (
                    filing(0),
                    serde_json::json!({"title": 0}),
                    Some(serde_json::json!({"issue": 43}))
                ),
                (filing(1), serde_json::json!({"title": 1}), None),
            ]
        );
        assert_eq!(
            reopened.in_flight().await.unwrap(),
            [InFlight {
                id: run,
                started_by: labeled("ready-for-agent"),
                item: Some(StartedItem {
                    number: Number(42),
                    at_start: AtStart::Closed {
                        at: at("2026-10-14T11:00:00Z"),
                    },
                }),
                pull: Some(Number(50)),
                branch: Some("linewright/42-gadgets".to_owned()),
                files: kept,
                operator_env: crate::testing::runs::operator_env(&["CARGO_*"], "old"),
                at: Some((
                    checks,
                    Position {
                        stage: "checks".to_owned(),
                        frames: engine::Frames::new(vec![engine::Frame::first(
                            &StageName::new("fix-checks").unwrap()
                        )]),
                    },
                )),
                stage_outcome: None,
                stage_cost: None,
                result: None,
                clone: Some("stage-design-AbC123".to_owned()),
                taken: Some(CommitId::from("0123abcd")),
            }]
        );
        let events: Vec<_> = reopened
            .waiting_events()
            .await
            .unwrap()
            .into_iter()
            .map(|event| (event.item, event.event["event"].clone()))
            .collect();
        assert_eq!(
            events,
            [
                (Some(Number(42)), serde_json::json!("issue_commented")),
                (None, serde_json::json!("workflow_run_completed")),
            ]
        );
        reopened.event_handled(waiting).await.unwrap();
        assert_eq!(reopened.waiting_events().await.unwrap().len(), 1);
        assert_eq!(
            reopened.schedules().await.unwrap(),
            BTreeMap::from([(weekly, at("2026-10-19T06:00:00Z"))])
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_failed_run_resumes_where_it_failed_until_it_is_discarded() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let run = begun(&runs, Some(7), "2026-10-14T12:00:00Z").await;
        come_to(&runs, run, "checks", at("2026-10-14T12:01:00Z"))
            .await
            .unwrap();
        runs.fail(run, &"it timed out after 30m", at("2026-10-14T18:01:00Z"))
            .await
            .unwrap();
        let failed = runs.get(run).await.unwrap().unwrap();
        assert_eq!(
            failed.state,
            State::Failed {
                at: at("2026-10-14T18:01:00Z"),
                reason: "it timed out after 30m".to_owned(),
                then: AfterFailing::Kept,
            }
        );
        assert_eq!(
            failed.stages.top()[0].ended_at,
            Some(at("2026-10-14T18:01:00Z")),
            "a run that ends ends its stage"
        );
        assert_eq!(
            runs.discard(RunId::new(99).unwrap()).await.unwrap(),
            Err(NotFailed::NoSuchRun)
        );

        assert_eq!(
            runs.resume(run).await.unwrap(),
            Err(NotResuming),
            "a run goes on only once a person asked to resume it"
        );
        assert_eq!(
            runs.ask_resume(run, at("2026-10-14T19:00:00Z"))
                .await
                .unwrap(),
            Ok(at("2026-10-14T19:00:00Z"))
        );
        assert_eq!(runs.resume(run).await.unwrap(), Ok(()));
        let resumed = runs.get(run).await.unwrap().unwrap();
        assert_eq!(resumed.state, State::Working { session: None });
        assert_eq!(runs.resume(run).await.unwrap(), Err(NotResuming));

        runs.fail(run, &"again", at("2026-10-15T12:00:00Z"))
            .await
            .unwrap();
        assert_eq!(runs.discard(run).await.unwrap(), Ok(()));
        drop(runs);
        let reopened = runs_in(work_dir.path()).await;
        let discarded = reopened.get(run).await.unwrap().unwrap();
        assert_eq!(
            discarded.state,
            State::Failed {
                at: at("2026-10-15T12:00:00Z"),
                reason: "again".to_owned(),
                then: AfterFailing::Discarded,
            }
        );
        assert_eq!(reopened.resume(run).await.unwrap(), Err(NotResuming));
        assert_eq!(
            reopened.discard(run).await.unwrap(),
            Err(NotFailed::Discarded)
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_failed_run_asked_to_resume_stays_resuming_since_it_was_first_asked_until_it_is_kept_or_discarded()
     {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let run = begun(&runs, Some(7), "2026-10-14T12:00:00Z").await;
        let kept = begun(&runs, Some(8), "2026-10-14T12:00:00Z").await;
        for failing in [run, kept] {
            runs.fail(failing, &"it timed out", at("2026-10-14T13:00:00Z"))
                .await
                .unwrap();
        }
        assert_eq!(
            runs.ask_resume(RunId::new(99).unwrap(), at("2026-10-14T14:00:00Z"))
                .await
                .unwrap(),
            Err(NotFailed::NoSuchRun)
        );

        for asked in ["2026-10-14T14:00:00Z", "2026-10-14T15:00:00Z"] {
            assert_eq!(
                runs.ask_resume(run, at(asked)).await.unwrap(),
                Ok(at("2026-10-14T14:00:00Z"))
            );
        }

        drop(runs);
        let reopened = runs_in(work_dir.path()).await;
        let resuming = State::Failed {
            at: at("2026-10-14T13:00:00Z"),
            reason: "it timed out".to_owned(),
            then: AfterFailing::Resuming {
                since: at("2026-10-14T14:00:00Z"),
            },
        };
        assert_eq!(
            reopened.get(run).await.unwrap().unwrap().state,
            resuming,
            "resuming it again changes nothing"
        );
        assert_eq!(
            reopened.resuming().await.unwrap(),
            [(run, at("2026-10-14T14:00:00Z"))]
        );

        reopened.keep_failed(run).await.unwrap();

        assert_eq!(
            reopened.get(run).await.unwrap().unwrap().state,
            State::Failed {
                at: at("2026-10-14T13:00:00Z"),
                reason: "it timed out".to_owned(),
                then: AfterFailing::Kept,
            },
            "a run kept failed can be resumed again"
        );
        assert_eq!(
            reopened
                .ask_resume(run, at("2026-10-14T15:30:00Z"))
                .await
                .unwrap(),
            Ok(at("2026-10-14T15:30:00Z"))
        );

        assert_eq!(reopened.discard(run).await.unwrap(), Ok(()));

        assert_eq!(
            reopened.get(run).await.unwrap().unwrap().state,
            State::Failed {
                at: at("2026-10-14T13:00:00Z"),
                reason: "it timed out".to_owned(),
                then: AfterFailing::Discarded,
            }
        );
        assert_eq!(reopened.resuming().await.unwrap(), []);
        assert_eq!(
            reopened
                .ask_resume(run, at("2026-10-14T16:00:00Z"))
                .await
                .unwrap(),
            Err(NotFailed::Discarded)
        );
    }

    /// Has run `run` come into the loop `fix-checks` at `implement`, at
    /// `at`, and end that stage there with `done`.
    async fn done_in_a_loop(runs: &Runs, run: RunId, at: Timestamp) {
        let in_loop = engine::Frame::first(&StageName::new("fix-checks").unwrap());
        let arrived = runs
            .arrive(
                run,
                &Moved {
                    ends: 0,
                    enters: vec![in_loop.clone()],
                },
                &engine::Position {
                    stage: StageName::new("implement").unwrap(),
                    frames: engine::Frames::new(vec![in_loop]),
                },
                at,
            )
            .await
            .unwrap();
        runs.stage_ended(run, arrived.visit, "done", &[], None, at)
            .await
            .unwrap();
    }

    /// The loop's visit of run `run`: its outcome and its end.
    async fn the_loop(runs: &Runs, run: RunId) -> (Option<String>, Option<Timestamp>) {
        let recorded = runs.get(run).await.unwrap().unwrap();
        let (_, visit) = recorded.stages.first("fix-checks").unwrap();
        (visit.outcome.clone(), visit.ended_at)
    }

    #[test_log::test(tokio::test)]
    async fn a_run_done_in_a_group_ends_it_with_its_last_outcome_and_one_cancelled_leaves_it_open()
    {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let done = begun(&runs, Some(7), "2026-10-14T12:00:00Z").await;
        let cancelled = begun(&runs, Some(8), "2026-10-14T12:00:00Z").await;
        for run in [done, cancelled] {
            done_in_a_loop(&runs, run, at("2026-10-14T12:01:00Z")).await;
        }

        runs.done(done, at("2026-10-14T12:02:00Z")).await.unwrap();
        runs.cancel(cancelled, at("2026-10-14T12:02:00Z"))
            .await
            .unwrap();

        assert_eq!(
            the_loop(&runs, done).await,
            (Some("done".to_owned()), Some(at("2026-10-14T12:02:00Z")))
        );
        assert_eq!(the_loop(&runs, cancelled).await, (None, None));
    }

    #[test_log::test(tokio::test)]
    async fn only_a_run_in_flight_moves_on_or_ends() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let done = begun(&runs, Some(1), "2026-10-14T12:00:00Z").await;
        let cancelled = begun(&runs, Some(2), "2026-10-14T12:00:00Z").await;
        runs.done(done, at("2026-10-14T12:05:00Z")).await.unwrap();
        runs.cancel(cancelled, at("2026-10-14T12:06:00Z"))
            .await
            .unwrap();

        assert!(runs.cancel(done, at("2026-10-14T12:07:00Z")).await.is_err());
        assert!(
            come_to(&runs, cancelled, "design", at("2026-10-14T12:07:00Z"))
                .await
                .is_err()
        );
        let outcomes: Vec<_> = runs
            .read()
            .await
            .unwrap()
            .into_iter()
            .map(|run| (run.id, run.state))
            .collect();
        assert_eq!(
            outcomes,
            [
                (
                    cancelled,
                    State::Cancelled {
                        at: at("2026-10-14T12:06:00Z")
                    }
                ),
                (
                    done,
                    State::Done {
                        at: at("2026-10-14T12:05:00Z")
                    }
                ),
            ]
        );
        assert_eq!(runs.in_flight().await.unwrap(), []);
    }

    #[test_log::test(tokio::test)]
    async fn a_query_keeps_the_runs_that_held_an_item_went_through_a_stage_and_started_since() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let mut ids = vec![];
        for (item, stages, start) in [
            (1, &["design", "implement"][..], "2026-10-14T08:00:00Z"),
            (2, &["triage"], "2026-10-14T09:00:00Z"),
            (1, &["rework"], "2026-10-14T10:00:00Z"),
            (3, &["implement"], "2026-10-14T11:00:00Z"),
        ] {
            let run = begun(&runs, Some(item), start).await;
            for stage in stages {
                come_to(&runs, run, stage, at(start)).await.unwrap();
            }
            ids.push(run);
        }
        runs.hold_pull(ids[3], Number(1)).await.unwrap();
        let listed = async |query: Query| -> (Vec<RunId>, usize) {
            let (runs, left_out) = runs.list(&query).await.unwrap();
            (runs.into_iter().map(|run| run.id).collect(), left_out)
        };

        assert_eq!(
            listed(Query::default()).await,
            (vec![ids[3], ids[2], ids[1], ids[0]], 0)
        );
        assert_eq!(
            listed(Query {
                item: Some(Number(1)),
                ..Query::default()
            })
            .await,
            (vec![ids[3], ids[2], ids[0]], 0)
        );
        assert_eq!(
            listed(Query {
                stage: Some("implement".to_owned()),
                ..Query::default()
            })
            .await,
            (vec![ids[3], ids[0]], 0)
        );
        assert_eq!(
            listed(Query {
                since: Some(at("2026-10-14T09:00:00Z")),
                ..Query::default()
            })
            .await,
            (vec![ids[3], ids[2], ids[1]], 0)
        );
        assert_eq!(
            listed(Query {
                limit: Some(1),
                ..Query::default()
            })
            .await,
            (vec![ids[3]], 3)
        );
        assert_eq!(
            runs.stages().await.unwrap(),
            ["design", "implement", "rework", "triage"]
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_pull_requests_merge_notice_is_the_last_recorded_for_it() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let notice = |head: &str, reasons: &[NoticeReason], comment: &str| MergeNotice {
            notice: Notice {
                head: CommitId::from(head),
                reasons: NoticeReasons::new(reasons.iter().copied()).unwrap(),
            },
            comment: CommentId(comment.into()),
        };
        let first = notice("c0ffee", &[NoticeReason::Draft], "IC_1");
        let second = notice(
            "decaf",
            &[NoticeReason::UnresolvedThreads, NoticeReason::NotPermitted],
            "IC_2",
        );

        assert_eq!(runs.merge_notice(Number(8)).await.unwrap(), None);
        runs.merge_noticed(Number(8), &first).await.unwrap();
        runs.merge_noticed(Number(9), &first).await.unwrap();
        runs.merge_noticed(Number(8), &second).await.unwrap();

        assert_eq!(runs.merge_notice(Number(8)).await.unwrap(), Some(second));
        assert_eq!(runs.merge_notice(Number(9)).await.unwrap(), Some(first));
    }
}

/// The back door that tests keep runs through writes what the record's front
/// door leaves, field for field.
#[cfg(test)]
mod back_door {
    use super::*;
    use crate::testing::keep_record;
    use crate::testing::runs::{begun, come_to, labeled};
    use linewright_core::cost::{Spend, Usd};
    use linewright_core::testing::at;

    #[test_log::test(tokio::test)]
    async fn a_run_kept_through_the_back_door_reads_as_one_the_record_kept() {
        let front = tempfile::tempdir().unwrap();
        let back = tempfile::tempdir().unwrap();
        let runs = Runs::new(
            Database::upgrade(front.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        );
        let run = begun(&runs, Some(7), "2026-10-14T12:00:00Z").await;
        let visit = come_to(&runs, run, "design", at("2026-10-14T12:00:01Z"))
            .await
            .unwrap();
        runs.stage_ended(
            run,
            visit,
            "cut",
            &[Output::Issue(8)],
            Some(&Figures(BTreeMap::from([(
                "claude-opus-5-5".to_owned(),
                Spend {
                    tokens: None,
                    usd: Usd::new(0.25),
                },
            )]))),
            at("2026-10-14T12:10:00Z"),
        )
        .await
        .unwrap();
        come_to(&runs, run, "design", at("2026-10-14T12:10:01Z"))
            .await
            .unwrap();
        runs.fail(run, &"it timed out after 30m", at("2026-10-14T12:40:00Z"))
            .await
            .unwrap();
        let back_runs = Runs::new(
            Database::upgrade(back.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        );
        keep_record(
            back.path(),
            &serde_json::json!({
                "id": 1,
                "started_by": labeled("ready-for-agent"),
                "item": 7,
                "item_at_start": {"state": "open"},
                "branch": "linewright/7",
                "started_at": "2026-10-14T12:00:00Z",
                "outcome": "failed",
                "reason": "it timed out after 30m",
                "ended_at": "2026-10-14T12:40:00Z",
                "stages": [
                    {
                        "stage": "design",
                        "outcome": "cut",
                        "outputs": [{"issue": 8}],
                        "cost": {"claude-opus-5-5": {"usd": 0.25}},
                        "started_at": "2026-10-14T12:00:01Z",
                        "ended_at": "2026-10-14T12:10:00Z",
                    },
                    {
                        "stage": "design",
                        "started_at": "2026-10-14T12:10:01Z",
                        "ended_at": "2026-10-14T12:40:00Z",
                    },
                ],
                "sessions": [],
            }),
        )
        .await;

        let through_the_front = runs.get(run).await.unwrap().unwrap();
        let through_the_back = back_runs.get(run).await.unwrap().unwrap();

        assert_eq!(through_the_back, through_the_front);
    }
}

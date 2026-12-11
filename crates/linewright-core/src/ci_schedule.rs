//! Which commits a poll reads the CI of.

use std::collections::{BTreeMap, BTreeSet};

use chrono::TimeDelta;

use crate::domain::Timestamp;
use crate::store::changes::CommitCi;

/// How long after a commit enters the sets its CI is read on every poll.
const READ_EVERY_POLL_FOR: TimeDelta = TimeDelta::minutes(10);

/// How long after a read that showed a commit's CI settled it is read
/// again.
const SETTLED_READ_AFTER: TimeDelta = TimeDelta::hours(1);

/// The CI reads of the commits that a poll can read the CI of, the sets:
/// the heads of the open pull requests and the commits pushed in the last
/// day. Kept in memory only, so that after a restart each of them is read
/// once again.
#[derive(Debug, Default)]
pub struct CiSchedule {
    commits: BTreeMap<String, Scheduled>,
    /// The commits that a workflow run attempt completed on since their
    /// last read.
    attempted: BTreeSet<String>,
}

#[derive(Debug)]
struct Scheduled {
    entered: Timestamp,
    reading: Reading,
}

#[derive(Debug, Clone, Copy)]
enum Reading {
    Unread,
    Read { at: Timestamp, running: bool },
}

impl CiSchedule {
    /// Keeps that a workflow run attempt completed on each of `commits`, so
    /// that each is due until its next read.
    pub fn attempted(&mut self, commits: impl IntoIterator<Item = String>) {
        self.attempted.extend(commits);
    }

    /// The commits of `candidates` whose CI is due for a read at `now`.
    ///
    /// `candidates` gives each commit in the sets with when it entered them,
    /// where that is known: a commit given more than once entered at the
    /// earliest time given, and one given with no time enters at the `now`
    /// of the first call that gives it.
    ///
    /// A commit is due when it is unread, its CI was running at its last
    /// read, it entered the sets less than 10 minutes ago, a workflow run
    /// attempt completed on it since its last read, or its last read was
    /// more than an hour ago. A commit that is no longer a candidate is
    /// forgotten.
    pub fn due(
        &mut self,
        candidates: impl IntoIterator<Item = (String, Option<Timestamp>)>,
        now: Timestamp,
    ) -> BTreeSet<String> {
        let mut entered: BTreeMap<String, Timestamp> = BTreeMap::new();
        for (commit, at) in candidates {
            let known = self.commits.get(&commit).map(|scheduled| scheduled.entered);
            let at = at.or(known).unwrap_or(now);
            let earliest = entered.entry(commit).or_insert(at);
            *earliest = (*earliest).min(at);
        }
        self.commits
            .retain(|commit, _| entered.contains_key(commit));
        self.attempted.retain(|commit| entered.contains_key(commit));
        for (commit, at) in entered {
            let scheduled = self.commits.entry(commit).or_insert(Scheduled {
                entered: at,
                reading: Reading::Unread,
            });
            scheduled.entered = scheduled.entered.min(at);
        }
        self.commits
            .iter()
            .filter(|(commit, scheduled)| self.attempted.contains(*commit) || scheduled.is_due(now))
            .map(|(commit, _)| commit.clone())
            .collect()
    }

    /// Keeps the CI reads of `read`, made at `now` for the commits of
    /// `asked`. A commit of `asked` that `read` lacks, as the store lacks
    /// it, is forgotten. A commit not among the candidates of the last
    /// [`CiSchedule::due`] is ignored.
    pub fn read(&mut self, asked: &BTreeSet<String>, read: &[CommitCi], now: Timestamp) {
        let read_commits: BTreeSet<&String> = read.iter().map(|ci| &ci.commit).collect();
        self.commits
            .retain(|commit, _| !asked.contains(commit) || read_commits.contains(commit));
        self.attempted.retain(|commit| !asked.contains(commit));
        for ci in read {
            if let Some(scheduled) = self.commits.get_mut(&ci.commit) {
                scheduled.reading = Reading::Read {
                    at: now,
                    running: ci.running,
                };
            }
        }
    }
}

impl Scheduled {
    fn is_due(&self, now: Timestamp) -> bool {
        let new = now - self.entered < READ_EVERY_POLL_FOR;
        new || match self.reading {
            Reading::Unread => true,
            Reading::Read { at, running } => running || now - at > SETTLED_READ_AFTER,
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    const A: &str = "aaaa";
    const B: &str = "bbbb";

    fn at(minutes: i64) -> Timestamp {
        chrono::Utc.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap() + TimeDelta::minutes(minutes)
    }

    fn candidates(of: &[(&str, Option<Timestamp>)]) -> Vec<(String, Option<Timestamp>)> {
        of.iter().map(|(c, t)| ((*c).to_string(), *t)).collect()
    }

    fn set(of: &[&str]) -> BTreeSet<String> {
        of.iter().map(|c| (*c).to_string()).collect()
    }

    /// Gives `schedule` the reads of `commits`, made at `now`, each with
    /// whether its CI was running.
    fn give_reads(schedule: &mut CiSchedule, commits: &[(&str, bool)], now: Timestamp) {
        let asked = commits.iter().map(|(c, _)| (*c).to_string()).collect();
        let read: Vec<CommitCi> = commits
            .iter()
            .map(|(commit, running)| CommitCi {
                commit: (*commit).into(),
                suites: vec![],
                statuses: vec![],
                running: *running,
            })
            .collect();
        schedule.read(&asked, &read, now);
    }

    /// The candidates `A` and `B`, both entered at 0.
    fn both() -> Vec<(String, Option<Timestamp>)> {
        candidates(&[(A, Some(at(0))), (B, Some(at(0)))])
    }

    /// A schedule that read `A` and `B` at 0, each with whether its CI was
    /// running.
    fn read_at_zero(a_running: bool, b_running: bool) -> CiSchedule {
        let mut schedule = CiSchedule::default();
        schedule.due(both(), at(0));
        give_reads(&mut schedule, &[(A, a_running), (B, b_running)], at(0));
        schedule
    }

    #[test_log::test]
    fn an_unread_commit_is_due_however_long_ago_it_entered() {
        let mut schedule = CiSchedule::default();

        let due = schedule.due(candidates(&[(A, Some(at(-600)))]), at(0));

        assert_eq!(due, set(&[A]));
    }

    #[test_log::test]
    fn a_running_commit_is_due_on_every_poll() {
        let mut schedule = read_at_zero(true, false);

        let first = schedule.due(both(), at(30));
        give_reads(&mut schedule, &[(A, true)], at(30));
        let second = schedule.due(both(), at(31));

        assert_eq!(first, set(&[A]), "{B} settled half an hour ago");
        assert_eq!(second, set(&[A]));
    }

    #[test_log::test]
    fn a_commit_in_the_sets_for_less_than_ten_minutes_is_due() {
        let mut schedule = read_at_zero(false, false);

        assert_eq!(schedule.due(both(), at(9)), set(&[A, B]));
        assert_eq!(schedule.due(both(), at(10)), set(&[]));
    }

    #[test_log::test]
    fn a_commit_first_seen_without_a_time_enters_then() {
        let mut schedule = CiSchedule::default();
        schedule.due(candidates(&[(A, None)]), at(30));
        give_reads(&mut schedule, &[(A, false)], at(30));

        assert_eq!(schedule.due(candidates(&[(A, None)]), at(39)), set(&[A]));
        assert_eq!(schedule.due(candidates(&[(A, None)]), at(40)), set(&[]));
    }

    #[test_log::test]
    fn a_commit_enters_at_the_earliest_time_it_is_given() {
        let mut schedule = CiSchedule::default();
        schedule.due(candidates(&[(A, None), (B, Some(at(0)))]), at(20));
        give_reads(&mut schedule, &[(A, false), (B, false)], at(20));

        let due = schedule.due(
            candidates(&[(A, Some(at(5))), (B, Some(at(25))), (B, None)]),
            at(25),
        );

        assert_eq!(due, set(&[]), "{A} entered at 5, and {B} still at 0");
    }

    #[test_log::test]
    fn a_commit_with_an_attempt_completed_since_its_last_read_is_due_until_read() {
        let mut schedule = read_at_zero(false, false);
        schedule.attempted([B.to_string()]);

        let unread = schedule.due(both(), at(20));
        let failed_poll = schedule.due(both(), at(21));
        give_reads(&mut schedule, &[(B, false)], at(21));
        let read = schedule.due(both(), at(22));

        assert_eq!(unread, set(&[B]));
        assert_eq!(failed_poll, set(&[B]), "no read of {B} was kept");
        assert_eq!(read, set(&[]));
    }

    #[test_log::test]
    fn a_settled_commit_is_due_once_its_read_is_more_than_an_hour_old() {
        let mut schedule = read_at_zero(false, false);

        assert_eq!(schedule.due(both(), at(60)), set(&[]));
        assert_eq!(schedule.due(both(), at(61)), set(&[A, B]));
    }

    #[test_log::test]
    fn a_settled_commit_read_again_waits_another_hour() {
        let mut schedule = read_at_zero(false, false);
        schedule.due(both(), at(61));
        give_reads(&mut schedule, &[(A, false), (B, false)], at(61));

        assert_eq!(schedule.due(both(), at(90)), set(&[]));
    }

    #[test_log::test]
    fn a_commit_in_none_of_the_cases_is_not_due() {
        let mut schedule = read_at_zero(false, false);

        let due = schedule.due(both(), at(30));

        assert_eq!(due, set(&[]));
    }

    #[test_log::test]
    fn a_commit_the_store_no_longer_has_is_forgotten() {
        let mut schedule = read_at_zero(false, false);
        schedule.read(&set(&[A]), &[], at(30));

        let due = schedule.due(both(), at(30));

        assert_eq!(due, set(&[A]), "{A} is unread again, as one first seen");
    }

    #[test_log::test]
    fn a_commit_that_leaves_the_sets_is_forgotten() {
        let mut schedule = read_at_zero(false, false);
        schedule.due(candidates(&[(B, Some(at(0)))]), at(30));

        let due = schedule.due(both(), at(31));

        assert_eq!(due, set(&[A]));
    }

    #[test_log::test]
    fn a_read_of_a_commit_not_scheduled_is_ignored() {
        let mut schedule = CiSchedule::default();
        give_reads(&mut schedule, &[(A, false)], at(0));

        let due = schedule.due(candidates(&[(A, Some(at(-600)))]), at(1));

        assert_eq!(due, set(&[A]), "{A} is still unread");
    }
}

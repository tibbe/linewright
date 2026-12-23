//! Every action a person can do, defined once with the access level it
//! needs, and the reads its screens are made of. Each takes a [`Permit`] of its
//! level, and each that changes something logs who did it, what it changed and
//! how it ended.

mod authorizations;
mod benchmark_run;
mod benchmark_screens;
mod benchmarks;
mod board;
mod capture;
mod dashboard;
mod failed_run;
mod item;
mod people;
mod run;
mod trial;
mod work;

pub use authorizations::*;
pub use benchmark_run::*;
pub use benchmark_screens::*;
pub use benchmarks::*;
pub use board::*;
pub use capture::*;
pub use dashboard::*;
pub use failed_run::*;
pub use item::*;
pub use people::*;
pub use run::*;
pub use trial::*;
pub use work::*;

use std::fmt::Display;

use tracing::{info, warn};

use crate::access::{Caller, Holder, LevelMarker, Logged, NeedsLevel, Permit, Person};
use linewright_core::domain::Number;

/// An action, with its title, its access level and its MCP tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    GetBoard,
    GetDashboard,
    GetItem,
    ListRuns,
    GetRun,
    ListBenchmarks,
    GetBenchmark,
    GetTask,
    GetBenchmarkRun,
    GetTrial,
    GetServer,
    ListPeople,
    ListAuthorizations,
    EndAuthorization,
    AddTask,
    ResumeRun,
    DiscardRun,
    CreateBenchmark,
    EditBenchmark,
    EditTask,
    RemoveTask,
    RunBenchmark,
    EditConfiguration,
    CancelBenchmarkRun,
    EditPerson,
    DisablePerson,
    EnablePerson,
}

impl Action {
    pub const ALL: [Action; 27] = [
        Action::GetBoard,
        Action::GetDashboard,
        Action::GetItem,
        Action::ListRuns,
        Action::GetRun,
        Action::ListBenchmarks,
        Action::GetBenchmark,
        Action::GetTask,
        Action::GetBenchmarkRun,
        Action::GetTrial,
        Action::GetServer,
        Action::ListPeople,
        Action::ListAuthorizations,
        Action::EndAuthorization,
        Action::AddTask,
        Action::ResumeRun,
        Action::DiscardRun,
        Action::CreateBenchmark,
        Action::EditBenchmark,
        Action::EditTask,
        Action::RemoveTask,
        Action::RunBenchmark,
        Action::EditConfiguration,
        Action::CancelBenchmarkRun,
        Action::EditPerson,
        Action::DisablePerson,
        Action::EnablePerson,
    ];

    /// The access level it needs.
    pub fn level(self) -> linewright_core::access::Level {
        use linewright_core::access::Level;
        match self {
            Action::GetBoard
            | Action::GetDashboard
            | Action::GetItem
            | Action::ListRuns
            | Action::GetRun
            | Action::ListBenchmarks
            | Action::GetBenchmark
            | Action::GetTask
            | Action::GetBenchmarkRun
            | Action::GetTrial
            | Action::GetServer
            | Action::ListPeople
            | Action::ListAuthorizations
            | Action::EndAuthorization => Level::Read,
            Action::AddTask
            | Action::ResumeRun
            | Action::DiscardRun
            | Action::CreateBenchmark
            | Action::EditBenchmark
            | Action::EditTask
            | Action::RemoveTask
            | Action::RunBenchmark
            | Action::EditConfiguration
            | Action::CancelBenchmarkRun => Level::Act,
            Action::EditPerson | Action::DisablePerson | Action::EnablePerson => Level::Manage,
        }
    }

    /// The name of its tool on the MCP server.
    pub fn tool_name(self) -> &'static str {
        match self {
            Action::GetBoard => "get_board",
            Action::GetDashboard => "get_dashboard",
            Action::GetItem => "get_item",
            Action::ListRuns => "list_runs",
            Action::GetRun => "get_run",
            Action::ListBenchmarks => "list_benchmarks",
            Action::GetBenchmark => "get_benchmark",
            Action::GetTask => "get_task",
            Action::GetBenchmarkRun => "get_benchmark_run",
            Action::GetTrial => "get_trial",
            Action::GetServer => "get_server",
            Action::ListPeople => "list_people",
            Action::ListAuthorizations => "list_authorizations",
            Action::EndAuthorization => "end_authorization",
            Action::AddTask => "add_task",
            Action::ResumeRun => "resume_run",
            Action::DiscardRun => "discard_run",
            Action::CreateBenchmark => "create_benchmark",
            Action::EditBenchmark => "edit_benchmark",
            Action::EditTask => "edit_task",
            Action::RemoveTask => "remove_task",
            Action::RunBenchmark => "run_benchmark",
            Action::EditConfiguration => "edit_configuration",
            Action::CancelBenchmarkRun => "cancel_benchmark_run",
            Action::EditPerson => "edit_person",
            Action::DisablePerson => "disable_person",
            Action::EnablePerson => "enable_person",
        }
    }

    /// The action, as a title, such as of its tool.
    pub fn title(self) -> &'static str {
        match self {
            Action::GetBoard => "See the board",
            Action::GetDashboard => "See the dashboard",
            Action::GetItem => "See an item",
            Action::ListRuns => "See the runs",
            Action::GetRun => "See a run",
            Action::ListBenchmarks => "See the benchmarks",
            Action::GetBenchmark => "See a benchmark",
            Action::GetTask => "See a task",
            Action::GetBenchmarkRun => "See a benchmark run",
            Action::GetTrial => "See a trial's transcripts",
            Action::GetServer => "See Linewright itself",
            Action::ListPeople => "See the people",
            Action::ListAuthorizations => "See one's own authorizations",
            Action::EndAuthorization => "End one of one's own authorizations",
            Action::AddTask => "Capture a run as a task",
            Action::ResumeRun => "Resume a failed run",
            Action::DiscardRun => "Discard a failed run",
            Action::CreateBenchmark => "Make a benchmark",
            Action::EditBenchmark => "Change a benchmark",
            Action::EditTask => "Change a task",
            Action::RemoveTask => "Remove a task",
            Action::RunBenchmark => "Launch a benchmark run",
            Action::EditConfiguration => "Change a configuration",
            Action::CancelBenchmarkRun => "Cancel a benchmark run",
            Action::EditPerson => "Change a person's role",
            Action::DisablePerson => "Disable a person",
            Action::EnablePerson => "Enable a person",
        }
    }

    /// Whether it only shows something, changing nothing.
    pub fn read_only(self) -> bool {
        match self {
            Action::GetBoard
            | Action::GetDashboard
            | Action::GetItem
            | Action::ListRuns
            | Action::GetRun
            | Action::ListBenchmarks
            | Action::GetBenchmark
            | Action::GetTask
            | Action::GetBenchmarkRun
            | Action::GetTrial
            | Action::GetServer
            | Action::ListPeople
            | Action::ListAuthorizations => true,
            Action::EndAuthorization
            | Action::AddTask
            | Action::ResumeRun
            | Action::DiscardRun
            | Action::CreateBenchmark
            | Action::EditBenchmark
            | Action::EditTask
            | Action::RemoveTask
            | Action::RunBenchmark
            | Action::EditConfiguration
            | Action::CancelBenchmarkRun
            | Action::EditPerson
            | Action::DisablePerson
            | Action::EnablePerson => false,
        }
    }

    /// `caller`'s permit of the level `L` for it, asked to change
    /// `changing`, or else the refusal, logged where it would have changed
    /// something.
    ///
    /// # Panics
    ///
    /// When `L` is not its level.
    pub fn permit<L: LevelMarker>(
        self,
        caller: &Caller,
        changing: &str,
    ) -> Result<Permit<L>, NeedsLevel> {
        assert_eq!(L::LEVEL, self.level(), "{self:?} needs its own level");
        caller.permit::<L>().inspect_err(|refused| {
            if !self.read_only() {
                logged(
                    &Person::of(caller.clone()),
                    self,
                    changing,
                    Ended::Refused(refused),
                );
            }
        })
    }
}

/// How an action that changes something ended.
#[derive(Clone, Copy)]
enum Ended<'a> {
    Done,
    Refused(&'a dyn Display),
    Failed(&'a dyn Display),
}

impl<'a> Ended<'a> {
    /// How an action that gave `result` ended.
    fn of<T, E: Ending>(result: &'a Result<T, E>) -> Ended<'a> {
        match result {
            Ok(_) => Ended::Done,
            Err(e) => match e.failure() {
                Some(failure) => Ended::Failed(failure),
                None => Ended::Refused(e),
            },
        }
    }
}

/// An error an action that changes something ends with: a refusal, or a
/// failure.
trait Ending: Display {
    /// What failed, `None` for a refusal.
    fn failure(&self) -> Option<&anyhow::Error>;
}

/// Logs that `holder` did `action`, which changed or would have changed
/// `changed`, and how it ended: a failure with all its causes.
fn logged(holder: &dyn Holder, action: Action, changed: &str, ended: Ended) {
    let (id, identity) = match holder.logged() {
        Logged::Person { id, identity } => (Some(id), identity),
        Logged::Operator => (None, "operator".to_string()),
    };
    let id = id.map(tracing::field::display);
    let (tool, title) = (action.tool_name(), action.title());
    match ended {
        Ended::Done => {
            info!(
                person = id,
                identity,
                action = tool,
                changed,
                "{title}: done"
            );
        }
        Ended::Refused(why) => {
            info!(person = id, identity, action = tool, changed, reason = %why, "{title}: refused");
        }
        Ended::Failed(why) => {
            let error = format!("{why:#}");
            warn!(
                person = id,
                identity,
                action = tool,
                changed,
                error,
                "{title}: failed"
            );
        }
    }
}

/// The refusal of a required field, or argument, that is empty or holds
/// only white space.
pub const REQUIRED: &str = "Required.";

/// What an action or a link named that does not exist, and the refusal
/// that names it. A thing is named as it was given, whether or not it parses.
#[derive(Clone, Debug)]
pub enum Missing {
    Item(Number),
    Run(String),
    Benchmark(String),
    Task(String),
    BenchmarkRun(String),
    /// A configuration of a benchmark run, which has no screen of its own.
    Configuration(String),
    /// A person, who has no screen of their own.
    Person(String),
    /// One of the reader's own authorizations.
    Authorization(String),
}

impl Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Missing::Item(number) => write!(f, "No such item {number}"),
            Missing::Run(id) => write!(f, "No such run {id}"),
            Missing::Benchmark(id) => write!(f, "No such benchmark {id}"),
            Missing::Task(id) => write!(f, "No such task {id}"),
            Missing::BenchmarkRun(id) => write!(f, "No such benchmark run {id}"),
            Missing::Configuration(id) => write!(f, "No such configuration {id}"),
            Missing::Person(id) => write!(f, "No such person {id}"),
            Missing::Authorization(id) => write!(f, "No such authorization {id}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::{Act, Operator};
    use crate::testing::{Log, sources_before_polling, work_dir_holding};
    use linewright_core::task::Target;

    /// A tool that only shows something is marked read-only.
    #[test_log::test]
    fn the_actions_that_only_show_something_are_read_only() {
        let read_only: Vec<&str> = Action::ALL
            .iter()
            .filter(|action| action.read_only())
            .map(|action| action.tool_name())
            .collect();

        assert_eq!(
            read_only,
            [
                "get_board",
                "get_dashboard",
                "get_item",
                "list_runs",
                "get_run",
                "list_benchmarks",
                "get_benchmark",
                "get_task",
                "get_benchmark_run",
                "get_trial",
                "get_server",
                "list_people",
                "list_authorizations",
            ]
        );
    }

    /// Who can open the socket can use the commands, and has no person.
    #[test_log::test(tokio::test)]
    async fn an_action_done_by_the_operator_logs_the_operator_with_no_person() {
        let (_dir, work_dir) = work_dir_holding(&[]);
        let sources = sources_before_polling(work_dir).await;
        let (log, _guard) = Log::capture();

        benchmarks::create_benchmark(
            &Permit::<Act, Operator>::operator(),
            &sources,
            &"gadgets".parse().unwrap(),
            &Target::Pipeline,
        )
        .await
        .unwrap();

        let logged = log.lines("INFO");
        let made: Vec<&String> = logged
            .iter()
            .filter(|line| line.contains("Make a benchmark: done"))
            .collect();
        assert_eq!(made.len(), 1, "{logged:?}");
        assert!(made[0].contains(r#" identity="operator" "#), "{logged:?}");
        assert!(!made[0].contains(" person="), "{logged:?}");
    }
}

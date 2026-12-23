//! The words of every line Linewright writes in a transcript, for each
//! reader: `logs` and Run. They hold no markup and no colour, each reader
//! laying out and styling them its own way.

use serde::{Deserialize, Serialize};

use super::{
    Account, CloneEnded, Course, INTERRUPTED, Lasted, MaintenanceEnded, SessionLasted, StartedFrom,
    Working, shown_command, whole_seconds,
};
use crate::domain::Timestamp;
use crate::phrase::Phrase;
use crate::runs::{Ran, RunId};

/// Whose view of a transcript its lines are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    /// `logs`.
    Logs,
    /// Run, which shows each prompt as its first line, nothing that the
    /// agent was told besides its prompts, and the duration of an entry that
    /// runs at its line's right edge rather than in its account.
    Run,
}

/// A line that Linewright writes, as the entry it is of gives it.
#[derive(Clone, Debug, PartialEq)]
pub enum Written<'a> {
    Thought(Span),
    /// The end of a turn.
    WorkedFor(Span),
    /// A wait for the usage limit that has ended, and how long it lasted,
    /// where that is known.
    Waited {
        seconds: Option<u64>,
    },
    /// Where a session started from.
    SessionStart(&'a StartedFrom),
    /// The making of a session's clone.
    Clone(Course<&'a CloneEnded>),
    Maintenance {
        command: &'a str,
        course: Course<&'a MaintenanceEnded>,
    },
    /// A stage's prompt, `stage` `None` for one that no stage sent, as
    /// `text`, the part of it its line shows.
    Prompt {
        stage: Option<&'a str>,
        text: &'a str,
    },
    /// A follow-up prompt, as `text`, the part of it its line shows.
    FollowUp {
        text: &'a str,
    },
    Call {
        tool: &'a str,
        argument: &'a str,
        account: Course<Accounted>,
    },
}

impl Written<'_> {
    /// What its line says to `reader`.
    pub fn said(&self, reader: Reader) -> Said {
        match self {
            Written::Thought(span) => Said::words(lasted("Thought", *span)),
            Written::WorkedFor(span) => Said::words(lasted("Worked", *span)),
            Written::Waited { seconds } => Said::words(waited(*seconds)),
            Written::SessionStart(from) => Said::words(started_from(from)),
            Written::Clone(course) => Said {
                head: Head::Words("Clone".into()),
                account: Some(course.map(|ended| clone_accounted(ended, reader))),
            },
            Written::Maintenance { command, course } => Said {
                head: Head::Words(format!("Maintenance: {}", shown_command(command)).into()),
                account: Some(course.map(|ended| Accounted {
                    said: match reader {
                        Reader::Logs => maintenance_said(ended),
                        Reader::Run => ended.account().said.into(),
                    },
                    failed: ended.status.failed(),
                })),
            },
            Written::Prompt { stage, text } => {
                let name = stage.map_or("Prompt".into(), capitalized);
                Said::words(format!("{name}: {text}").into())
            }
            Written::FollowUp { text } => Said::words(match reader {
                Reader::Logs => format!("Follow-up: {text}").into(),
                Reader::Run => (*text).into(),
            }),
            Written::Call {
                tool,
                argument,
                account,
            } => Said {
                head: Head::Call {
                    tool: (*tool).to_string(),
                    argument: (*argument).to_string(),
                },
                account: Some(account.clone()),
            },
        }
    }
}

/// How long a thought or a turn went on, where that is known, and whether
/// what it is of was cut short.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Span {
    pub duration_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
}

impl Span {
    /// How long something that has ended `lasted`, unless it runs still.
    pub fn of(lasted: Lasted) -> Option<Span> {
        let (duration_seconds, interrupted) = match lasted {
            Lasted::Running { .. } | Lasted::Paused { .. } => return None,
            Lasted::Took { seconds } => (seconds, false),
            Lasted::Interrupted { seconds } => (seconds, true),
        };
        Some(Span {
            duration_seconds,
            interrupted,
        })
    }
}

/// What a line says: its head, then, for an entry that runs, its account,
/// which the line gives after an arrow.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub head: Head,
    pub account: Option<Course<Accounted>>,
}

impl Said {
    fn words(words: Phrase) -> Said {
        Said {
            head: Head::Words(words),
            account: None,
        }
    }
}

/// What a line says before its account.
#[derive(Clone, Debug, PartialEq)]
pub enum Head {
    Words(Phrase),
    /// A tool call: the tool, and its argument, which the line gives in
    /// parentheses after it.
    Call {
        tool: String,
        argument: String,
    },
}

/// How an entry that runs ended, as its line says it, and whether what it
/// says is that the entry failed.
#[derive(Clone, Debug, PartialEq)]
pub struct Accounted {
    pub said: Phrase,
    pub failed: bool,
}

/// What `logs` starts a run's transcript with: the run, and whether it
/// started no session.
pub fn run_heading(run: RunId, started_no_session: bool) -> Phrase {
    let heading = Phrase::from(format!("Run {run}"));
    if started_no_session {
        heading.text(" (it started no session)")
    } else {
        heading
    }
}

/// What a session's transcript starts with: its number, from 1, and when it
/// started, where that is known.
pub fn session_heading(session: usize, started_at: Option<Timestamp>) -> Phrase {
    match started_at {
        Some(at) => Phrase::from(format!("Session {session}, started ")).time(at),
        None => Phrase::from(format!("Session {session}")),
    }
}

/// Run's line of what a session ran with: its `worker`, which a scorer has
/// none of, then the model and effort it `ran` with, where its model has
/// effort.
pub fn settings(worker: Option<&str>, ran: &Ran) -> Phrase {
    let (model, effort) = (ran.model_ran(), ran.effort_suffix());
    Phrase::from(match worker {
        Some(worker) => format!("Worker {worker}, model {model}{effort}"),
        None => format!("Model {model}{effort}"),
    })
}

/// Run's last step of a session that goes on, as `working` says it does:
/// working, for as long as the turn has gone on, a duration that runs while
/// the session does; or waiting for the usage limit until the reset time
/// stated last, if any.
pub fn working(working: Working) -> Phrase {
    match working {
        Working::Waiting { until: Some(until) } => {
            Phrase::from("Waiting for the usage limit until ").time(until)
        }
        Working::Waiting { until: None } => "Waiting for the usage limit".into(),
        Working::Working(SessionLasted::Going { since }) => {
            Phrase::from("Working for ").duration(0, Some(since))
        }
        Working::Working(SessionLasted::Held { seconds }) => {
            Phrase::from("Working for ").duration(whole_seconds(seconds), None)
        }
    }
}

/// A call's `account` as its line says it to `reader`: `logs` adds the
/// duration the agent reported, such as a finished sub-agent's.
pub fn call_account(account: &Account, reader: Reader) -> Phrase {
    timed(&account.said, account.reported_seconds, reader)
}

/// A prompt's first line, leaving out the whitespace around it.
pub fn first_line(text: &str) -> &str {
    let text = text.trim();
    text.split_once('\n')
        .map_or(text, |(first, _)| first.trim_end())
}

/// How a maintenance command or a build ended and how long it ran, as its
/// line in `logs` says them.
pub(crate) fn maintenance_account(ended: &MaintenanceEnded) -> String {
    maintenance_said(ended).to_string()
}

fn maintenance_said(ended: &MaintenanceEnded) -> Phrase {
    timed(
        &ended.account().said,
        Some(whole_seconds(ended.duration_seconds)),
        Reader::Logs,
    )
}

/// What a part of an entry that a line shows under it is labelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Label {
    /// A call's input.
    Input,
    /// What a call returned, as text.
    Result,
    /// What a call returned besides its text.
    Content,
    /// The details a call returned.
    Details,
    /// What the agent was told besides its prompts.
    Context,
    Event,
    /// A record that no other line shows.
    Other,
}

impl Label {
    /// As a line gives it, before what it labels.
    pub fn text(self) -> &'static str {
        match self {
            Label::Input => "Input: ",
            Label::Result => "Result: ",
            Label::Content => "Content: ",
            Label::Details => "Details: ",
            Label::Context => "Context: ",
            Label::Event => "Event: ",
            Label::Other => "Other: ",
        }
    }
}

/// `what` went on "for" as long as `span` says, where that is known, then
/// whether it was cut short.
fn lasted(what: &str, span: Span) -> Phrase {
    let said = match span.duration_seconds {
        Some(seconds) => {
            Phrase::from(format!("{what} for ")).duration(whole_seconds(seconds), None)
        }
        None => what.into(),
    };
    if span.interrupted {
        said.text(format!(", {INTERRUPTED}"))
    } else {
        said
    }
}

fn started_from(from: &StartedFrom) -> Phrase {
    match from {
        StartedFrom::Continued { continued_from_run } => {
            format!("Continued from run {continued_from_run}").into()
        }
        StartedFrom::Fresh { fresh_reason } => format!("Started fresh: {fresh_reason}").into(),
    }
}

fn waited(seconds: Option<u64>) -> Phrase {
    match seconds {
        Some(seconds) => Phrase::from("Waited ")
            .duration(seconds, None)
            .text(" for the usage limit"),
        None => "Waited for the usage limit".into(),
    }
}

/// `said`, then to `logs` how many `seconds` what it says of took, where
/// that is known.
fn timed(said: &str, seconds: Option<u64>, reader: Reader) -> Phrase {
    match (reader, seconds) {
        (Reader::Logs, Some(seconds)) => Phrase::from(format!("{said}, ")).duration(seconds, None),
        _ => said.into(),
    }
}

/// `text` with a capital first letter.
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// How the making of a clone ended, as its line says it to `reader`: `logs`
/// says how long it took, its error showing under it, and Run whether it
/// failed.
fn clone_accounted(ended: &CloneEnded, reader: Reader) -> Accounted {
    match reader {
        Reader::Logs => Accounted {
            said: Phrase::default().duration(whole_seconds(ended.duration_seconds), None),
            failed: false,
        },
        Reader::Run => {
            let failed = ended.error.is_some();
            Accounted {
                said: if failed { "failed" } else { "done" }.into(),
                failed,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::phrase::Segment;
    use crate::runs::Layers;
    use crate::transcript::{MaintenanceStatus, SessionLasted};
    use crate::work_settings::Effort;

    const READERS: [Reader; 2] = [Reader::Logs, Reader::Run];

    /// The words `written` says to each reader, `logs`'s first.
    fn texts(written: &Written) -> [String; 2] {
        READERS.map(|reader| match written.said(reader).head {
            Head::Words(words) => words.to_string(),
            Head::Call { .. } => panic!("a call says no words"),
        })
    }

    /// The account `written` gives each reader as text, where it has ended,
    /// `logs`'s first.
    fn accounts(written: &Written) -> [Option<String>; 2] {
        READERS.map(|reader| match written.said(reader).account {
            Some(Course::Ended(accounted)) => Some(accounted.said.to_string()),
            _ => None,
        })
    }

    /// How far `written` says to each reader that it ran, `logs`'s first.
    fn courses(written: &Written) -> [Option<Course<()>>; 2] {
        READERS.map(|reader| {
            written
                .said(reader)
                .account
                .map(|account| account.map(|_| ()))
        })
    }

    fn failed(said: &Said) -> Option<bool> {
        match &said.account {
            Some(Course::Ended(accounted)) => Some(accounted.failed),
            _ => None,
        }
    }

    fn span(duration_seconds: Option<f64>, interrupted: bool) -> Span {
        Span {
            duration_seconds,
            interrupted,
        }
    }

    fn at(time: &str) -> Timestamp {
        time.parse().unwrap()
    }

    #[test_log::test]
    fn a_thought_says_how_long_it_went_on() {
        let cases = [
            (span(Some(4.7), false), ["Thought for 4s", "Thought for 4s"]),
            (
                span(Some(4.0), true),
                ["Thought for 4s, interrupted", "Thought for 4s, interrupted"],
            ),
            (
                span(None, true),
                ["Thought, interrupted", "Thought, interrupted"],
            ),
            (span(None, false), ["Thought", "Thought"]),
        ];

        for (span, expected) in cases {
            assert_eq!(texts(&Written::Thought(span)), expected, "{span:?}");
        }
    }

    #[test_log::test]
    fn a_turn_says_it_worked_and_for_how_long() {
        let cases = [
            (
                span(Some(125.0), false),
                ["Worked for 2m 5s", "Worked for 2m 5s"],
            ),
            (
                span(Some(3.0), true),
                ["Worked for 3s, interrupted", "Worked for 3s, interrupted"],
            ),
            (
                span(None, true),
                ["Worked, interrupted", "Worked, interrupted"],
            ),
            (span(None, false), ["Worked", "Worked"]),
        ];

        for (span, expected) in cases {
            assert_eq!(texts(&Written::WorkedFor(span)), expected, "{span:?}");
        }
    }

    #[test_log::test]
    fn a_wait_says_how_long_it_lasted() {
        assert_eq!(
            texts(&Written::Waited { seconds: Some(90) }),
            [
                "Waited 1m 30s for the usage limit",
                "Waited 1m 30s for the usage limit"
            ]
        );
        assert_eq!(
            texts(&Written::Waited { seconds: None }),
            ["Waited for the usage limit", "Waited for the usage limit"]
        );
    }

    #[test_log::test]
    fn a_clone_says_how_long_it_took_to_logs_and_whether_it_failed_to_run() {
        let made = CloneEnded {
            duration_seconds: 6.2,
            error: None,
        };
        let not_made = CloneEnded {
            duration_seconds: 3.0,
            error: Some("fatal: could not read from remote".into()),
        };

        let clone = Written::Clone;

        assert_eq!(texts(&clone(Course::Running)), ["Clone", "Clone"]);
        assert_eq!(
            accounts(&clone(Course::Ended(&made))),
            [Some("6s".into()), Some("done".into())]
        );
        assert_eq!(
            accounts(&clone(Course::Ended(&not_made))),
            [Some("3s".into()), Some("failed".into())]
        );
        assert_eq!(
            READERS.map(|reader| failed(&clone(Course::Ended(&not_made)).said(reader))),
            [Some(false), Some(true)]
        );
        assert_eq!(
            courses(&clone(Course::Running)),
            [Some(Course::Running), Some(Course::Running)]
        );
        assert_eq!(
            courses(&clone(Course::Interrupted)),
            [Some(Course::Interrupted), Some(Course::Interrupted)]
        );
    }

    #[test_log::test]
    fn a_maintenance_command_says_how_it_ended_and_to_logs_how_long_it_ran() {
        let ended = MaintenanceEnded {
            status: MaintenanceStatus::Exited(0),
            duration_seconds: 12.5,
            output: String::new(),
        };
        let failed_with = MaintenanceEnded {
            status: MaintenanceStatus::Exited(2),
            duration_seconds: 4.0,
            output: String::new(),
        };
        let maintenance = |course| Written::Maintenance {
            command: "npm ci\n  && npm test",
            course,
        };

        assert_eq!(
            texts(&maintenance(Course::Running)),
            ["Maintenance: npm ci…", "Maintenance: npm ci…"]
        );
        assert_eq!(
            accounts(&maintenance(Course::Ended(&ended))),
            [Some("exit 0, 12s".into()), Some("exit 0".into())]
        );
        assert_eq!(
            READERS.map(|reader| failed(&maintenance(Course::Ended(&ended)).said(reader))),
            [Some(false), Some(false)]
        );
        assert_eq!(
            accounts(&maintenance(Course::Ended(&failed_with))),
            [Some("exit 2, 4s".into()), Some("exit 2".into())]
        );
        assert_eq!(
            READERS.map(|reader| failed(&maintenance(Course::Ended(&failed_with)).said(reader))),
            [Some(true), Some(true)]
        );
        assert_eq!(
            courses(&maintenance(Course::Running)),
            [Some(Course::Running), Some(Course::Running)]
        );
        assert_eq!(
            courses(&maintenance(Course::Interrupted)),
            [Some(Course::Interrupted), Some(Course::Interrupted)]
        );
        assert_eq!(maintenance_account(&failed_with), "exit 2, 4s");
    }

    #[test_log::test]
    fn a_prompt_is_named_by_its_stage_with_a_capital_or_else_as_a_prompt() {
        assert_eq!(
            texts(&Written::Prompt {
                stage: Some("implement"),
                text: "Implement the ticket",
            }),
            [
                "Implement: Implement the ticket",
                "Implement: Implement the ticket"
            ]
        );
        assert_eq!(
            texts(&Written::Prompt {
                stage: None,
                text: "Score the run",
            }),
            ["Prompt: Score the run", "Prompt: Score the run"]
        );
    }

    #[test_log::test]
    fn a_follow_up_is_labelled_to_logs_alone() {
        assert_eq!(
            texts(&Written::FollowUp {
                text: "Fix the build",
            }),
            ["Follow-up: Fix the build", "Fix the build"]
        );
    }

    #[test_log::test]
    fn a_call_says_its_tool_and_its_argument_then_how_far_it_ran() {
        let call = |account| Written::Call {
            tool: "Bash",
            argument: "cargo test",
            account,
        };
        let ended = call(Course::Ended(Accounted {
            said: "exit 101".into(),
            failed: true,
        }));

        for reader in READERS {
            assert_eq!(
                ended.said(reader).head,
                Head::Call {
                    tool: "Bash".into(),
                    argument: "cargo test".into(),
                },
                "{reader:?}"
            );
        }
        assert_eq!(
            accounts(&ended),
            [Some("exit 101".into()), Some("exit 101".into())]
        );
        assert_eq!(
            READERS.map(|reader| failed(&ended.said(reader))),
            [Some(true), Some(true)]
        );
        assert_eq!(
            courses(&call(Course::Running)),
            [Some(Course::Running), Some(Course::Running)]
        );
        assert_eq!(
            courses(&call(Course::Interrupted)),
            [Some(Course::Interrupted), Some(Course::Interrupted)]
        );
    }

    #[test_log::test]
    fn a_calls_account_gives_the_reported_duration_to_logs_alone() {
        let sub_agent = Account {
            said: "done, 3 tool uses".into(),
            reported_seconds: Some(42),
        };
        let read = Account {
            said: "12 lines".into(),
            reported_seconds: None,
        };

        assert_eq!(
            READERS.map(|reader| call_account(&sub_agent, reader).to_string()),
            ["done, 3 tool uses, 42s", "done, 3 tool uses"]
        );
        assert_eq!(
            READERS.map(|reader| call_account(&read, reader).to_string()),
            ["12 lines", "12 lines"]
        );
    }

    #[test_log::test]
    fn the_run_heading_says_when_the_run_started_no_session() {
        let run = RunId::new(105).unwrap();

        assert_eq!(run_heading(run, false).to_string(), "Run 105");
        assert_eq!(
            run_heading(run, true).to_string(),
            "Run 105 (it started no session)"
        );
    }

    #[test_log::test]
    fn a_session_heading_says_when_it_started_where_that_is_known() {
        assert_eq!(
            session_heading(2, Some(at("2026-10-13T10:08:50Z"))).to_string(),
            "Session 2, started 2026-10-13 10:08:50 UTC"
        );
        assert_eq!(session_heading(2, None).to_string(), "Session 2");
    }

    #[test_log::test]
    fn the_settings_line_names_the_worker_where_there_is_one() {
        let ran = Ran {
            model: "opus".into(),
            reported_model: Some("claude-opus-4-1".into()),
            effort: Some(Effort::High),
            layers: Layers {
                settings: BTreeMap::new(),
                briefs: BTreeMap::new(),
            },
        };

        assert_eq!(
            settings(Some("w1"), &ran).to_string(),
            "Worker w1, model claude-opus-4-1, effort high"
        );
        assert_eq!(
            settings(None, &ran).to_string(),
            "Model claude-opus-4-1, effort high"
        );
    }

    #[test_log::test]
    fn the_settings_line_leaves_out_the_effort_of_a_model_without_one() {
        let ran = Ran {
            model: "orchestrator".into(),
            reported_model: None,
            effort: None,
            layers: Layers {
                settings: BTreeMap::new(),
                briefs: BTreeMap::new(),
            },
        };

        assert_eq!(
            settings(Some("w1"), &ran).to_string(),
            "Worker w1, model orchestrator"
        );
        assert_eq!(settings(None, &ran).to_string(), "Model orchestrator");
    }

    #[test_log::test]
    fn the_working_step_says_whether_the_session_works_or_waits() {
        assert_eq!(
            working(Working::Working(SessionLasted::Held { seconds: 5.0 })).to_string(),
            "Working for 5s"
        );
        let since = at("2026-10-13T14:00:00Z");
        assert_eq!(
            working(Working::Working(SessionLasted::Going { since })).segments(),
            [
                Segment::Text("Working for ".into()),
                Segment::Duration {
                    seconds: 0,
                    since: Some(since)
                },
            ],
            "the duration runs from the turn's start"
        );
        assert_eq!(
            working(Working::Waiting {
                until: Some(at("2026-10-13T15:00:00Z"))
            })
            .to_string(),
            "Waiting for the usage limit until 2026-10-13 15:00:00 UTC"
        );
        assert_eq!(
            working(Working::Waiting { until: None }).to_string(),
            "Waiting for the usage limit"
        );
    }

    #[test_log::test]
    fn a_prompts_first_line_leaves_out_the_rest_and_the_whitespace_around_it() {
        assert_eq!(
            first_line("  Implement it  \n\nThen test it\n"),
            "Implement it"
        );
        assert_eq!(first_line("\n Implement it \n"), "Implement it");
    }

    #[test_log::test]
    fn each_label_starts_with_a_capital_and_ends_in_a_colon_and_a_space() {
        let labels = [
            Label::Input,
            Label::Result,
            Label::Content,
            Label::Details,
            Label::Context,
            Label::Event,
            Label::Other,
        ];

        assert_eq!(
            labels.map(Label::text),
            [
                "Input: ",
                "Result: ",
                "Content: ",
                "Details: ",
                "Context: ",
                "Event: ",
                "Other: ",
            ]
        );
    }
}

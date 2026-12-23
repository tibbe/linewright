//! The run page: a run's transcripts (Transcripts), as the agent's own default
//! or verbose view shows them, each entry on a line that opens to what it
//! leaves out, and followed while the run is in flight.

use std::collections::HashMap;
use std::convert::Infallible;
use std::fmt::Write as _;

use askama::Template;
use askama_web::WebTemplate;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::sse::Event;
use axum::response::{IntoResponse, Response};
use futures_util::future::BoxFuture;
use serde::Deserialize;
use tracing::error;

use linewright_core::access::{Permit, Read};
use linewright_core::domain::Timestamp;
use linewright_core::phrase::Status;
use linewright_core::runs::{Output, Ran, RunId, Visit};
use linewright_core::transcript::said::{self, Accounted, Head, Said, Span, Written};
use linewright_core::transcript::{
    self, Call, Change, Changed, CloneEnded, Course, EntryAt, Feed, INTERRUPTED, Lasted, Layout,
    Maintenance, MaintenanceEnded, Numbering, Place, Prompt, RUNNING, Session, SessionRecord,
    StartedFrom, Thought, Upto, WaitPlace, WaitsShown, What, Working, whole_seconds,
};
use linewright_shell::actions;
use linewright_shell::actions::{Action, RunHeading, RunOutline, StageOutcome, StageScreen};
use linewright_shell::api::{EventId, FailedRunAct, Sources};
use linewright_shell::factory::NotDone;
use linewright_shell::logs::{KeptRuns, LogsError, RunRecords, Which};

use super::buttons::{ScreenButton, Verb};
use super::caller::Asking;
use super::caller::{Reader, Signed};
use super::capture::{self, Offer};
use super::components::{EntryStatus, StatusBadge};
use super::confirmation::{Confirmation, TurnDown};
use super::html::{self, Html};
use super::icons::{CardIcon, Icon, IconSize};
use super::names;
use super::shell::{self, Frame, Heading, Navigation};
use super::table::TableRows;
use super::write::{Refused, Write, alert};
use super::{
    ErrorPage, NothingThereRegion, Page, Samples, Sent, nothing_there, render, run_path,
    unanswered, with_query,
};

/// A change to the page's transcript that a change to the run's makes.
enum Patch {
    /// `html` added at the end of the element `into`.
    Append { into: String, html: String },
    /// `html` added just before the element `id`.
    Before { id: String, html: String },
    /// `html` in place of the element `id`.
    Replace { id: String, html: String },
}

impl Patch {
    /// As a partial that the page's script swaps in.
    fn partial(&self) -> String {
        match self {
            Patch::Append { into, html } => {
                format!(
                    r##"<hx-partial hx-target="#{into}" hx-swap="beforeend">{html}</hx-partial>"##
                )
            }
            Patch::Before { id, html } => {
                format!(
                    r##"<hx-partial hx-target="#{id}" hx-swap="beforebegin">{html}</hx-partial>"##
                )
            }
            Patch::Replace { id, html } => {
                format!(
                    r##"<hx-partial hx-target="#{id}" hx-swap="outerHTML">{html}</hx-partial>"##
                )
            }
        }
    }
}

/// A run's transcript as the page shows it, built up from its changes.
struct RunView {
    verbose: bool,
    sessions: Vec<SessionView>,
}

struct SessionView {
    number: usize,
    started_at: Option<Timestamp>,
    /// `None` for a trial's scorer, which no worker runs.
    worker: Option<String>,
    /// `None` for a trial's scorer until it keeps its score.
    ran: Option<Ran>,
    /// In the order they were added: the `k`th's ID is `s{number}-e{k}`.
    entries: Vec<EntryView>,
    /// The session's own entries, as against its sub-agents'.
    own: Vec<usize>,
    /// Its entry of where it started from, once it has been added.
    start: Option<usize>,
    /// Its clone's entry, once it has been added.
    clone: Option<usize>,
    /// Its maintenance command's entry, once it has been added.
    maintenance: Option<usize>,
    /// The entries of its turns, by where each is.
    at: HashMap<EntryAt, usize>,
    verbose: bool,
    /// Its working step as the page shows it: the list that holds it, empty
    /// of any step while it shows none.
    working: String,
    /// Its waits for the usage limit shown so far.
    waits: WaitsShown,
}

struct EntryView {
    of: Of,
    /// A sub-agent's entries, for the call that started it.
    children: Vec<usize>,
}

/// What of a session's transcript an entry shows.
enum Of {
    /// Where the session started from.
    Start,
    Clone,
    Maintenance,
    /// The prompt or follow-up that started its `n`th turn.
    Prompt(usize),
    Entry(EntryAt),
    /// How long its `n`th turn took, once it has ended.
    WorkedFor(usize),
    /// Its `k`th wait for the usage limit, once it has ended.
    Wait(usize),
}

impl Of {
    /// Where the entry is, for one that may run.
    fn place(&self) -> Option<Place> {
        match self {
            Of::Clone => Some(Place::Clone),
            Of::Maintenance => Some(Place::Maintenance),
            Of::Start | Of::Prompt(_) | Of::WorkedFor(_) | Of::Wait(_) => None,
            Of::Entry(at) => Some(Place::Entry(at.clone())),
        }
    }
}

/// What an entry the page shows is, as its session's transcript holds it
/// now: what the agent's own views show, and never what it was told
/// besides its prompts, events or blocks Linewright does not know.
enum Kind<'a> {
    Start(&'a StartedFrom),
    Clone(Course<&'a CloneEnded>),
    Maintenance(&'a Maintenance),
    /// A stage's prompt, `stage` `None` for one that no stage sent.
    Prompt {
        stage: Option<&'a str>,
        text: &'a str,
    },
    FollowUp(Option<&'a str>),
    Message(&'a str),
    Thought(&'a Thought),
    Tool(&'a Call),
    /// The end of its `n`th turn.
    WorkedFor(usize),
    /// Its session's `k`th wait for the usage limit, from 0, which has
    /// ended.
    Waited(usize),
}

impl RunView {
    fn new(verbose: bool) -> RunView {
        RunView {
            verbose,
            sessions: vec![],
        }
    }

    /// Takes the next change to the transcript, of a session whose
    /// transcript the line it was read from left as `model`, and whose
    /// record is `record`, giving what it changes on the page.
    fn apply(
        &mut self,
        changed: Changed,
        model: &Session,
        record: Option<&SessionRecord>,
    ) -> Vec<Patch> {
        let Changed { read, change } = changed;
        if change == Change::Opened {
            let at = self
                .sessions
                .partition_point(|shown| shown.number < read.session);
            if self
                .sessions
                .get(at)
                .is_some_and(|shown| shown.number == read.session)
            {
                return vec![];
            }
            let next = self.sessions.get(at).map(|shown| shown.number);
            self.sessions.insert(
                at,
                SessionView {
                    number: read.session,
                    started_at: model.started_at,
                    worker: record.and_then(|record| record.worker.clone()),
                    ran: record.and_then(|record| record.ran.clone()),
                    entries: vec![],
                    own: vec![],
                    start: None,
                    clone: None,
                    maintenance: None,
                    at: HashMap::new(),
                    verbose: self.verbose,
                    working: working_html(read.session, model),
                    waits: WaitsShown::default(),
                },
            );
            let html = self.sessions[at].html(model);
            return vec![match next {
                Some(next) => Patch::Before {
                    id: format!("s{next}"),
                    html,
                },
                None => Patch::Append {
                    into: "sessions".into(),
                    html,
                },
            }];
        }
        let Some(session) = self
            .sessions
            .iter_mut()
            .find(|shown| shown.number == read.session)
        else {
            return vec![];
        };
        session.change(change, model)
    }

    /// The transcript as the page shows it whole, its sessions as `feed`
    /// has read them.
    fn html(&self, feed: &Feed) -> String {
        let sessions: String = self
            .sessions
            .iter()
            .map(|session| {
                let model = feed
                    .session(session.number)
                    .expect("a session shown has opened");
                session.html(model)
            })
            .collect();
        format!(r#"<div id="sessions">{sessions}</div>"#)
    }
}

impl SessionView {
    /// The session as the page shows it, its transcript as `model` holds it.
    fn html(&self, model: &Session) -> String {
        let n = self.number;
        let heading = self.heading_html(model);
        let working = working_html(n, model);
        let drawn = self.drawn(model);
        let entries: String = self
            .own
            .iter()
            .filter_map(|&i| drawn.entry_html(i))
            .collect();
        let settings = settings_html(self.worker.as_deref(), self.ran.as_ref(), self.verbose);
        format!(
            r#"<section class="session" id="s{n}">{heading}{settings}<ol class="entries font-mono text-sm" id="s{n}-entries">{entries}</ol>{working}</section>"#
        )
    }

    /// Its number and when it started, with how long it has run at the
    /// right.
    fn heading_html(&self, model: &Session) -> String {
        let n = self.number;
        let heading = html::unnamed(&said::session_heading(n, self.started_at));
        if self.started_at.is_none() {
            return format!(
                r#"<h2 class="mt-4 mb-1 in-[.session:first-child]:mt-0 font-semibold" id="s{n}-heading"><span class="text">{heading}</span></h2>"#
            );
        }
        let lasted = duration_html(model.lasted_so_far().map(Lasted::from));
        format!(
            r#"<h2 class="mt-4 mb-1 in-[.session:first-child]:mt-0 flex items-baseline font-semibold" id="s{n}-heading"><span class="text grow">{heading}</span>{lasted}</h2>"#
        )
    }

    /// Takes the next change to its transcript, which the line it was read
    /// from left as `model`, giving what it changes on the page: the
    /// entries it changes, then its heading and its working step where
    /// those change.
    fn change(&mut self, change: Change, model: &Session) -> Vec<Patch> {
        let wait_changes = matches!(change, Change::WaitBegan(_) | Change::WaitEnded(_));
        let heading_changes = wait_changes || change == Change::SessionEnded;
        let before = self.waits.before(&change, model);
        let mut patches = self.show_waits(before, model);
        let after = change.clone();
        patches.extend(self.entries_change(change, model));
        let after = self.waits.after(&after, model);
        patches.extend(self.show_waits(after, model));
        if wait_changes {
            patches.extend(self.running_redrawn(model));
        }
        if heading_changes {
            patches.push(Patch::Replace {
                id: format!("s{}-heading", self.number),
                html: self.heading_html(model),
            });
        }
        let working = working_html(self.number, model);
        if working != self.working {
            patches.push(Patch::Replace {
                id: format!("s{}-working", self.number),
                html: working.clone(),
            });
            self.working = working;
        }
        patches
    }

    /// What a change to its transcript, which the line it was read from left
    /// as `model`, changes of its entries.
    fn entries_change(&mut self, change: Change, model: &Session) -> Vec<Patch> {
        match change {
            Change::Opened
            | Change::WaitBegan(_)
            | Change::WaitRestated(_)
            | Change::WaitEnded(_)
            | Change::SessionEnded => vec![],
            Change::Turn(turn) => {
                if matches!(model.turns[turn].prompt, Prompt::Stage { text: None, .. }) {
                    return vec![];
                }
                self.add(Of::Prompt(turn), None, model)
            }
            Change::TurnEnded(turn) => self.add(Of::WorkedFor(turn), None, model),
            Change::Started => {
                self.start = Some(self.entries.len());
                self.add(Of::Start, None, model)
            }
            Change::StartRestated(_) => self.again(self.start, model),
            Change::Added(Place::Clone) => {
                self.clone = Some(self.entries.len());
                self.add(Of::Clone, None, model)
            }
            Change::Added(Place::Maintenance) => {
                self.maintenance = Some(self.entries.len());
                self.add(Of::Maintenance, None, model)
            }
            Change::Added(Place::Entry(at)) => {
                let parent = at.parent().and_then(|parent| self.at.get(&parent).copied());
                self.at.insert(at.clone(), self.entries.len());
                self.add(Of::Entry(at), parent, model)
            }
            Change::Ended(Place::Clone, _) => self.again(self.clone, model),
            Change::Ended(Place::Maintenance, _) => self.again(self.maintenance, model),
            Change::Ended(Place::Entry(at), _) => {
                let Some(&i) = self.at.get(&at) else {
                    return vec![];
                };
                let What::Tool(call) = &model.entry(&at).what else {
                    return vec![];
                };
                self.drawn(model).account_patches(i, call)
            }
        }
    }

    /// Adds an entry for each of its waits `waits`, by their number from 0,
    /// at its place, giving what it changes on the page.
    fn show_waits(&mut self, waits: Vec<usize>, model: &Session) -> Vec<Patch> {
        let mut patches = vec![];
        for k in waits {
            let (parent, next) = match &model.waits[k].place {
                WaitPlace::Before(at) => (
                    at.parent().and_then(|parent| self.at.get(&parent).copied()),
                    self.at.get(at).copied(),
                ),
                WaitPlace::InTurn(_) | WaitPlace::AfterTurn(_) => (None, None),
            };
            match next {
                None => patches.extend(self.add(Of::Wait(k), parent, model)),
                Some(next) => patches.extend(self.insert_before(Of::Wait(k), next, parent, model)),
            }
        }
        patches
    }

    /// Adds an entry that shows `of` just before the entry `next`, which
    /// the page shows under the call `parent`, if any, giving what it
    /// changes on the page.
    fn insert_before(
        &mut self,
        of: Of,
        next: usize,
        parent: Option<usize>,
        model: &Session,
    ) -> Vec<Patch> {
        let i = self.entries.len();
        self.entries.push(EntryView {
            of,
            children: vec![],
        });
        let list = match parent {
            Some(parent) => &mut self.entries[parent].children,
            None => &mut self.own,
        };
        let position = list
            .iter()
            .position(|&j| j == next)
            .expect("an entry shown is in its list");
        list.insert(position, i);
        let drawn = self.drawn(model);
        let Some(html) = drawn.entry_html(i) else {
            return vec![];
        };
        let mut patches = vec![Patch::Before {
            id: drawn.entry_id(next),
            html,
        }];
        if let Some(parent) = parent
            && let Some(Kind::Tool(call)) = drawn.kind(parent)
        {
            patches.push(Patch::Replace {
                id: format!("{}-line", drawn.entry_id(parent)),
                html: drawn.call_line_html(parent, call),
            });
        }
        patches
    }

    /// The patches that draw each entry that runs again, with how long it
    /// has run.
    fn running_redrawn(&self, model: &Session) -> Vec<Patch> {
        let drawn = self.drawn(model);
        (0..self.entries.len())
            .filter_map(|i| match drawn.kind(i)? {
                Kind::Tool(call) if call.end == Course::Running => Some(Patch::Replace {
                    id: format!("{}-line", drawn.entry_id(i)),
                    html: drawn.call_line_html(i, call),
                }),
                Kind::Clone(Course::Running) => self.again(Some(i), model).pop(),
                Kind::Maintenance(maintenance) if maintenance.course == Course::Running => {
                    self.again(Some(i), model).pop()
                }
                Kind::Tool(_)
                | Kind::Start(_)
                | Kind::Clone(_)
                | Kind::Maintenance(_)
                | Kind::Prompt { .. }
                | Kind::FollowUp(_)
                | Kind::Message(_)
                | Kind::Thought(_)
                | Kind::WorkedFor(_)
                | Kind::Waited(_) => None,
            })
            .collect()
    }

    /// Its entries, drawn from its transcript as `model` holds it.
    fn drawn<'a>(&'a self, model: &'a Session) -> Drawn<'a> {
        Drawn {
            session: self,
            model,
            verbose: self.verbose,
        }
    }

    /// Adds an entry that shows `of`, under the call `parent` if it is of a
    /// sub-agent's work, giving what it changes on the page.
    fn add(&mut self, of: Of, parent: Option<usize>, model: &Session) -> Vec<Patch> {
        let i = self.entries.len();
        self.entries.push(EntryView {
            of,
            children: vec![],
        });
        match parent {
            Some(parent) => self.entries[parent].children.push(i),
            None => self.own.push(i),
        }
        let drawn = self.drawn(model);
        let Some(html) = drawn.entry_html(i) else {
            return vec![];
        };
        let Some(parent) = parent else {
            return vec![Patch::Append {
                into: format!("s{}-entries", self.number),
                html,
            }];
        };
        let id = drawn.entry_id(parent);
        let Kind::Tool(call) = drawn.kind(parent).expect("a call is shown") else {
            unreachable!("a sub-agent's work is under a call")
        };
        let line = Patch::Replace {
            id: format!("{id}-line"),
            html: drawn.call_line_html(parent, call),
        };
        if drawn.shown_children(parent).count() == 1 {
            vec![
                line,
                Patch::Append {
                    into: format!("{id}-body"),
                    html: drawn.sub_agent_html(parent),
                },
            ]
        } else {
            vec![
                Patch::Append {
                    into: format!("{id}-entries"),
                    html,
                },
                line,
            ]
        }
    }

    /// The patch that shows the entry `entry` that runs again once it has
    /// ended.
    fn again(&self, entry: Option<usize>, model: &Session) -> Vec<Patch> {
        let Some(i) = entry else {
            return vec![];
        };
        let drawn = self.drawn(model);
        drawn
            .entry_html(i)
            .map(|html| Patch::Replace {
                id: drawn.entry_id(i),
                html,
            })
            .into_iter()
            .collect()
    }
}

/// The session `n`'s working step, as `model` holds its transcript, while
/// it goes on: while it waits for the usage limit, in a turn or between
/// turns, a step that says so and until the reset time stated last, if any;
/// or else while a turn goes on with no entry running, one that says
/// "Working for" how long the turn has gone on so far. The waiting step
/// shows no duration.
fn working_html(n: usize, model: &Session) -> String {
    let step = model.working().map(|working| {
        let said = html::unnamed(&said::working(working));
        let (text, lasted) = match working {
            Working::Waiting { .. } => (said.to_string(), None),
            Working::Working(lasted) => (
                format!(
                    r#"<span class="text-base-content/60"><span class="loading loading-dots loading-xs mr-1 align-middle"></span>{said}</span>"#
                ),
                Some(lasted.into()),
            ),
        };
        let row = entry_row(&Row {
            id: Some(&format!("s{n}-step")),
            text,
            lasted,
            fold: None,
        });
        format!(r#"<li class="entry working py-px" id="s{n}-step">{row}</li>"#)
    });
    format!(
        r#"<ol class="entries font-mono text-sm" id="s{n}-working">{}</ol>"#,
        step.unwrap_or_default()
    )
}

fn maintenance(model: &Session) -> &Maintenance {
    model
        .maintenance
        .as_ref()
        .expect("a changed maintenance command is there")
}

/// A session's worker, model and effort, opening to where each of its
/// settings came from; open from the start with `verbose`. A trial's
/// scorer has no worker, and nothing of what it runs with until it keeps
/// its score: then there is no line.
fn settings_html(worker: Option<&str>, ran: Option<&Ran>, verbose: bool) -> String {
    let Some(ran) = ran else {
        return String::new();
    };
    let said = format!(
        r#"<span class="ran text-base-content/60">{}</span>"#,
        html::unnamed(&said::settings(worker, ran))
    );
    let fold = {
        let settings: String = ran
            .layers
            .settings
            .iter()
            .map(|(setting, source)| {
                format!(
                    r#"<li class="setting">{}: {}</li>"#,
                    html::escape(setting.name()),
                    source.whose()
                )
            })
            .collect();
        Fold {
            open: verbose,
            body: format!(r#"<div class="layers text-base-content/60"><ul>{settings}</ul></div>"#),
        }
    };
    let row = entry_row(&Row {
        id: None,
        text: said,
        lasted: None,
        fold: Some(fold),
    });
    format!(r#"<div class="settings mb-1 text-sm">{row}</div>"#)
}

/// An entry's line, and what it opens to, if anything.
pub(super) struct Row<'a> {
    /// The start of the IDs of its line, `{id}-line`, of what holds it and
    /// what it opens to, `{id}-fold`, and of what it opens to,
    /// `{id}-body`.
    pub(super) id: Option<&'a str>,
    /// Its text, as markup.
    pub(super) text: String,
    /// How long it ran, for an entry that runs.
    pub(super) lasted: Option<Lasted>,
    pub(super) fold: Option<Fold>,
}

/// What an entry's line opens to.
pub(super) struct Fold {
    /// Whether it starts open.
    pub(super) open: bool,
    /// As markup.
    pub(super) body: String,
}

/// `row` as markup: its line starts with a column for a chevron, which a
/// row that opens fills, then its text, then its duration at the right
/// edge. What it opens to starts where its text does.
pub(super) fn entry_row(row: &Row) -> String {
    let Some(fold) = &row.fold else {
        return line_html(row);
    };
    let id = |suffix: &str| {
        row.id
            .map_or(String::new(), |id| format!(r#" id="{id}-{suffix}""#))
    };
    let open = if fold.open { " open" } else { "" };
    format!(
        r#"<details{fold_id}{open}>{line}<div class="ml-6"{body_id}>{body}</div></details>"#,
        fold_id = id("fold"),
        line = line_html(row),
        body_id = id("body"),
        body = fold.body,
    )
}

/// A row's line: the summary of its fold, if it opens, in
/// `bg-base-content/10` on hover and on keyboard focus. The chevron of a fold
/// points right while it is closed and down while it is open.
fn line_html(row: &Row) -> String {
    let (tag, chevron) = if row.fold.is_some() {
        (
            "summary",
            Icon::ChevronRight
                .svg(IconSize::Chevron)
                .then(&Icon::ChevronDown.svg(IconSize::Chevron)),
        )
    } else {
        ("div", Html::default())
    };
    let id = row
        .id
        .map_or(String::new(), |id| format!(r#" id="{id}-line""#));
    format!(
        r#"<{tag} class="line grid grid-cols-[1.5rem_minmax(0,1fr)_auto] items-baseline rounded-sm hover:bg-base-content/10 focus-visible:bg-base-content/10"{id}><span class="chevron flex h-lh items-center justify-center self-start text-base-content/60" aria-hidden="true">{chevron}</span><span class="text whitespace-pre-wrap wrap-anywhere">{text}</span>{duration}</{tag}>"#,
        text = row.text,
        duration = duration_html(row.lasted),
    )
}

/// The class of a block an entry opens to.
const OPENS_TO: &str = "max-h-[30rem] overflow-auto rounded-box bg-base-200 px-3 py-2 whitespace-pre-wrap wrap-anywhere";

/// The class of a duration at the right of its line.
const DURATION: &str =
    "duration pl-4 text-right whitespace-nowrap text-base-content/60 font-normal";

/// How long an entry that runs ran, ticking while it runs, and nothing
/// where that is not known.
fn duration_html(lasted: Option<Lasted>) -> String {
    let Some(lasted) = lasted else {
        return String::new();
    };
    let (seconds, since) = match lasted {
        Lasted::Running { since: Some(since) } => (0, Some(since)),
        Lasted::Took {
            seconds: Some(seconds),
        }
        | Lasted::Interrupted {
            seconds: Some(seconds),
        }
        | Lasted::Paused { seconds } => (whole_seconds(seconds), None),
        Lasted::Running { since: None }
        | Lasted::Took { seconds: None }
        | Lasted::Interrupted { seconds: None } => return String::new(),
    };
    html::duration(Some(DURATION), seconds, since).to_string()
}

/// A command's text on its line, such as a build's, labeled
/// `label`, with `account`, as markup, after its arrow.
pub(super) fn command_text(label: &str, command: &str, account: &str) -> String {
    format!(
        "{label}: {} → {account}",
        html::escape(&transcript::shown_command(command))
    )
}

/// A command's row, such as a build's, labeled `label`, as
/// far as it ran by `course`, and how long it `lasted`. It opens to its
/// output, open from the start when it failed, and with `verbose`.
pub(super) fn command_row(
    id: Option<&str>,
    label: &str,
    command: &str,
    course: Course<&MaintenanceEnded>,
    lasted: Option<Lasted>,
    verbose: bool,
) -> String {
    let account = account_html(course.map(|ended| Accounted {
        said: ended.account().said.into(),
        failed: ended.status.failed(),
    }));
    entry_row(&Row {
        id,
        text: command_text(label, command, &account),
        lasted,
        fold: output_fold(course, verbose),
    })
}

/// What a command's row opens to: its output, once it has ended with any,
/// open from the start when it failed, and with `verbose`.
fn output_fold(course: Course<&MaintenanceEnded>, verbose: bool) -> Option<Fold> {
    course.ended().and_then(|ended| {
        let output = output_html(&ended.output);
        (!output.is_empty()).then(|| Fold {
            open: ended.output_shown(verbose),
            body: output,
        })
    })
}

/// `said` as markup: a call's tool in bold, and its account after an
/// arrow, as [`account_html`] gives it.
fn said_html(said: &Said) -> String {
    let head = match &said.head {
        Head::Words(words) => html::unnamed(words).to_string(),
        Head::Call { tool, argument } => {
            format!("<b>{}</b>({})", html::escape(tool), html::escape(argument))
        }
    };
    match &said.account {
        None => head,
        Some(account) => format!("{head} → {}", account_html(account.clone())),
    }
}

/// The account of an entry that runs as far as `course` says, as markup:
/// `running` and `interrupted` as their status's icon and word, and how it
/// ended when it failed as its status's badge.
fn account_html(course: Course<Accounted>) -> String {
    match course {
        Course::Running => render(&EntryStatus {
            status: Status::InFlight,
            word: RUNNING,
        }),
        Course::Interrupted => render(&EntryStatus {
            status: Status::Cancelled,
            word: INTERRUPTED,
        }),
        Course::Ended(Accounted { said, failed: true }) => {
            status_html(Status::Failed, &said.to_string())
        }
        Course::Ended(Accounted {
            said,
            failed: false,
        }) => html::unnamed(&said).to_string(),
    }
}

/// A command's output where its row opens to it; nothing for an empty one.
pub(super) fn output_html(output: &str) -> String {
    if output.trim().is_empty() {
        return String::new();
    }
    format!(
        r#"<pre class="output my-1 {OPENS_TO}">{}</pre>"#,
        html::escape(output.trim_end())
    )
}

/// A session's entries, drawn from its transcript as `model` holds it.
struct Drawn<'a> {
    session: &'a SessionView,
    model: &'a Session,
    verbose: bool,
}

impl Drawn<'_> {
    /// What the entry `i` is, if the page shows it: as the agent's default
    /// view does, or with `verbose` as its verbose view does.
    fn kind(&self, i: usize) -> Option<Kind<'_>> {
        let kind = match &self.session.entries[i].of {
            Of::Start => Kind::Start(
                &self
                    .model
                    .start
                    .as_ref()
                    .expect("an added start is there")
                    .from,
            ),
            Of::Clone => Kind::Clone(
                self.model
                    .clone
                    .as_ref()
                    .expect("an added clone is there")
                    .course
                    .as_ref(),
            ),
            Of::Maintenance => Kind::Maintenance(maintenance(self.model)),
            Of::Prompt(turn) => match &self.model.turns[*turn].prompt {
                Prompt::Stage { stage, text } => Kind::Prompt {
                    stage: stage.as_deref(),
                    text: text.as_deref().unwrap_or_default(),
                },
                Prompt::FollowUp(text) => Kind::FollowUp(text.as_deref()),
            },
            Of::Entry(at) => match &self.model.entry(at).what {
                What::Message(text) => Kind::Message(text),
                What::Thought(thought) => Kind::Thought(thought),
                What::Tool(call) => Kind::Tool(call),
                What::Context(_) | What::Event(_) | What::Other(_) => {
                    return None;
                }
            },
            Of::WorkedFor(turn) => Kind::WorkedFor(*turn),
            Of::Wait(k) => Kind::Waited(*k),
        };
        Some(kind)
    }

    /// How long the entry `i` ran, for one that runs, a thought or a turn's
    /// end.
    fn lasted(&self, i: usize) -> Option<Lasted> {
        match &self.session.entries[i].of {
            Of::WorkedFor(turn) => self.model.worked_for(*turn),
            Of::Wait(k) => Some(Lasted::Took {
                seconds: self.model.waits[*k].seconds(),
            }),
            of @ (Of::Start | Of::Clone | Of::Maintenance | Of::Prompt(_) | Of::Entry(_)) => {
                of.place().and_then(|place| self.model.lasted(&place))
            }
        }
    }

    /// What a call's account changes: its line and its result, leaving its
    /// fold as the reader left it, unless it failed, which opens it.
    fn account_patches(&self, i: usize, call: &Call) -> Vec<Patch> {
        let id = self.entry_id(i);
        if call.failed() {
            return vec![Patch::Replace {
                id: format!("{id}-fold"),
                html: self.call_html(i, call),
            }];
        }
        vec![
            Patch::Replace {
                id: format!("{id}-line"),
                html: self.call_line_html(i, call),
            },
            Patch::Replace {
                id: format!("{id}-io"),
                html: io_html(&id, call),
            },
        ]
    }

    fn shown_children(&self, call: usize) -> impl Iterator<Item = usize> + '_ {
        self.session.entries[call]
            .children
            .iter()
            .copied()
            .filter(move |&i| self.kind(i).is_some())
    }

    /// The entry's ID: its number in the order entries were added to its
    /// session.
    fn entry_id(&self, i: usize) -> String {
        format!("s{}-e{}", self.session.number, i + 1)
    }

    /// The entry `i`, if the page shows it.
    fn entry_html(&self, i: usize) -> Option<String> {
        let id = self.entry_id(i);
        let row = |text: String, fold: Option<Fold>| {
            entry_row(&Row {
                id: Some(&id),
                text,
                lasted: self.lasted(i),
                fold,
            })
        };
        let says = |written: Written| said_html(&written.said(said::Reader::Run));
        let (kind, body) = match self.kind(i)? {
            Kind::Tool(call) => ("tool", self.call_html(i, call)),
            Kind::Start(from) => (
                "session-start",
                row(says(Written::SessionStart(from)), None),
            ),
            Kind::Clone(course) => (
                "clone",
                row(says(Written::Clone(course)), clone_fold(course)),
            ),
            Kind::Maintenance(maintenance) => {
                let course = maintenance.course.as_ref();
                let written = Written::Maintenance {
                    command: &maintenance.command,
                    course,
                };
                (
                    "maintenance",
                    row(says(written), output_fold(course, self.verbose)),
                )
            }
            Kind::Message(text) => (
                "message",
                row(html::escape(text.trim_end()).to_string(), None),
            ),
            Kind::Thought(thought) => {
                let text = thought.text().trim();
                let fold = (!text.is_empty()).then(|| Fold {
                    open: self.verbose,
                    body: format!(
                        r#"<div class="thinking my-1 {OPENS_TO}">{}</div>"#,
                        html::escape(text)
                    ),
                });
                let span = self.span(i, thought.cut_short());
                (
                    "thought text-base-content/60",
                    row(says(Written::Thought(span)), fold),
                )
            }
            Kind::WorkedFor(turn) => {
                let span = self.span(i, self.model.turns[turn].end == Course::Interrupted);
                ("worked-for", row(says(Written::WorkedFor(span)), None))
            }
            Kind::Waited(k) => {
                let seconds = self.model.waits[k].seconds().map(whole_seconds);
                ("waited", row(says(Written::Waited { seconds }), None))
            }
            Kind::Prompt { stage, text } => {
                let first = said::first_line(text);
                (
                    "stage-prompt",
                    self.prompt_row(&id, &says(Written::Prompt { stage, text: first }), text),
                )
            }
            Kind::FollowUp(text) => {
                let text = text.unwrap_or_default();
                let first = said::first_line(text);
                (
                    "follow-up",
                    self.prompt_row(&id, &says(Written::FollowUp { text: first }), text),
                )
            }
        };
        Some(format!(
            r#"<li class="entry {kind} py-px" id="{id}">{body}</li>"#
        ))
    }

    /// How long the entry `i` went on, where it has ended and that is
    /// known, and whether it was `interrupted`.
    fn span(&self, i: usize, interrupted: bool) -> Span {
        Span {
            duration_seconds: self
                .lasted(i)
                .and_then(Span::of)
                .and_then(|span| span.duration_seconds),
            interrupted,
        }
    }

    /// A prompt or a follow-up whose line says `said`, as markup, opening
    /// to its full `text` where that holds more than its first line, and
    /// open with `verbose`.
    fn prompt_row(&self, id: &str, said: &str, text: &str) -> String {
        let text = text.trim();
        let fold = text.contains('\n').then(|| Fold {
            open: self.verbose,
            body: format!(
                r#"<div class="prompt my-1 {OPENS_TO}">{}</div>"#,
                html::escape(text)
            ),
        });
        entry_row(&Row {
            id: Some(id),
            text: said.to_string(),
            lasted: None,
            fold,
        })
    }

    /// A call's row, opening to its full input and result and to the work
    /// of the sub-agent it started; open from the start when it failed, and
    /// with `verbose`.
    fn call_html(&self, i: usize, call: &Call) -> String {
        let id = self.entry_id(i);
        entry_row(&self.call_row(&id, i, call))
    }

    /// A call's line, as the summary of its row.
    fn call_line_html(&self, i: usize, call: &Call) -> String {
        let id = self.entry_id(i);
        line_html(&self.call_row(&id, i, call))
    }

    /// The row of the call `i`, whose ID is `id`.
    fn call_row<'a>(&self, id: &'a str, i: usize, call: &Call) -> Row<'a> {
        let entries = if self.shown_children(i).next().is_some() {
            self.sub_agent_html(i)
        } else {
            String::new()
        };
        Row {
            id: Some(id),
            text: self.call_text(i, call),
            lasted: self.lasted(i),
            fold: Some(Fold {
                open: call.failed() || self.verbose,
                body: format!("{}{entries}", io_html(id, call)),
            }),
        }
    }

    /// A call's text on its line: the tool, its main argument and its
    /// account, leaving out how long it ran, with the count of its
    /// sub-agent's entries.
    fn call_text(&self, i: usize, call: &Call) -> String {
        let account = match (call.end, &call.result) {
            (Course::Interrupted, _) => Course::Interrupted,
            (_, None) => Course::Running,
            (_, Some(_)) => Course::Ended(Accounted {
                said: said::call_account(&call.account(), said::Reader::Run),
                failed: call.failed(),
            }),
        };
        let written = Written::Call {
            tool: &call.tool,
            argument: &call.shown_argument(self.model.dir.as_deref()),
            account,
        };
        format!(
            "{}{}",
            said_html(&written.said(said::Reader::Run)),
            self.count_html(i)
        )
    }

    /// The work of the sub-agent a call started.
    fn sub_agent_html(&self, call: usize) -> String {
        let entries: String = self
            .shown_children(call)
            .filter_map(|i| self.entry_html(i))
            .collect();
        format!(
            r#"<ol class="entries border-s-2 border-base-content/10" id="{}-entries">{entries}</ol>"#,
            self.entry_id(call)
        )
    }

    /// The count of the entries of the sub-agent a call started, if any.
    fn count_html(&self, call: usize) -> String {
        let n = self.shown_children(call).count();
        if n == 0 {
            return String::new();
        }
        let entries = if n == 1 { "entry" } else { "entries" };
        format!(r#" <span class="count badge badge-sm ml-2">{n} {entries}</span>"#)
    }
}

/// What the clone opens to: its error, once it has ended with one, open
/// from the start.
fn clone_fold(course: Course<&CloneEnded>) -> Option<Fold> {
    let error = course.ended()?.error.as_ref()?;
    Some(Fold {
        open: true,
        body: output_html(error),
    })
}

/// A call's full input and result, as a transcript in full shows them.
fn io_html(id: &str, call: &Call) -> String {
    let mut io = String::new();
    for (label, text) in call.parts() {
        let _ = writeln!(
            io,
            r#"<div>{}<pre class="mt-0.5 mb-1.5 {OPENS_TO}">{}</pre></div>"#,
            label.text(),
            html::escape(text.trim_end())
        );
    }
    format!(r#"<div class="io my-1" id="{id}-io">{io}</div>"#)
}

pub(super) fn status_html(status: Status, word: &str) -> String {
    render(&StatusBadge::of(&status, word))
}

/// Where the page's stream follows a run in flight from.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
enum Follow {
    /// Its first line: the page showed none.
    Start,
    /// The line after the last the page showed.
    After(EventId),
}

const START: &str = "start";

impl TryFrom<String> for Follow {
    type Error = String;

    fn try_from(follow: String) -> Result<Follow, String> {
        match follow.as_str() {
            START => Ok(Follow::Start),
            id => id.parse().map(Follow::After),
        }
    }
}

impl std::fmt::Display for Follow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Follow::Start => f.write_str(START),
            Follow::After(id) => id.fmt(f),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct RunQuery {
    /// Set for the page: the transcripts in full, everything open.
    verbose: Option<String>,
    /// For the page's stream, while the run is in flight.
    follow: Option<Follow>,
    /// For the page's stream: set where the page draws the capture's dialog.
    capture: Option<String>,
}

impl RunQuery {
    pub(super) fn verbose(&self) -> bool {
        self.verbose.is_some()
    }

    /// Whether the stream's page draws the capture's dialog.
    fn captures(&self) -> bool {
        self.capture.is_some()
    }
}

#[derive(Template, WebTemplate)]
#[template(path = "run.html")]
struct RunPage {
    page: Page,
    frame: Frame,
    verbose: bool,
    /// The page with the switch the other way.
    switched: String,
    /// The dialog of the capture, which "Add task" opens, empty for a run
    /// that cannot be captured.
    capture: Html,
    /// The confirmation that "Discard" opens, on a run's own page.
    discard: Option<Confirmation>,
    /// Why the run failed and its stages, empty for a transcript of no run
    /// of its own.
    outline: String,
    transcript: String,
}

/// A run whose transcript a page shows: where it is kept and which it is.
#[derive(Clone)]
pub(super) struct Transcribed {
    pub(super) kept: KeptRuns,
    pub(super) which: Which,
    /// Whether its run is its page's own, so that the page is No such
    /// thing where the run does not exist.
    pub(super) own: bool,
}

impl Transcribed {
    /// Run `id` of `serve`'s runs.
    fn run(permit: &Permit<Read>, sources: &Sources, id: RunId) -> Transcribed {
        Transcribed {
            kept: actions::run_transcripts(permit, sources),
            which: Which::Run { id, item: None },
            own: true,
        }
    }
}

/// Why a run cannot be shown.
enum RunError {
    /// There is no such run, as the error says.
    NoSuchRun(String),
    /// Any other reason, and the status the page answers with.
    Other { status: StatusCode, error: String },
}

impl RunError {
    /// The status the page answers with, and what it says.
    fn answer(self) -> (StatusCode, String) {
        match self {
            RunError::NoSuchRun(error) => (StatusCode::NOT_FOUND, error),
            RunError::Other { status, error } => (status, error),
        }
    }
}

impl From<LogsError> for RunError {
    fn from(e: LogsError) -> RunError {
        match e {
            LogsError::NoSuchRun(no_such) => RunError::NoSuchRun(no_such.to_string()),
            e @ LogsError::Other(_) => {
                let (status, error) = unanswered(e);
                RunError::Other { status, error }
            }
        }
    }
}

impl IntoResponse for RunError {
    fn into_response(self) -> Response {
        self.answer().into_response()
    }
}

/// A run's transcript followed for its page.
struct FollowedRun {
    records: RunRecords,
    page: PageFollower,
}

/// What the page makes of a run's records as they grow.
struct PageFollower {
    feed: Feed,
    view: RunView,
    numbering: Numbering,
}

impl FollowedRun {
    /// Following the run `transcribed` names from its start, giving what
    /// comes after the change made at `after`, if one is given.
    async fn start(
        transcribed: &Transcribed,
        verbose: bool,
        after: Upto,
    ) -> Result<FollowedRun, LogsError> {
        let records = RunRecords::start(transcribed.kept.clone(), &transcribed.which).await?;
        let view = RunView::new(verbose);
        Ok(FollowedRun {
            records,
            page: PageFollower {
                feed: Feed::default(),
                view,
                numbering: Numbering::new(after),
            },
        })
    }

    /// One event per change the page has yet to show that changes it, once
    /// there are changes or the run has ended, each with its change's event
    /// ID, so that a reader resumes after the last it took; `None` once the
    /// run has ended and every change has been given.
    async fn next(&mut self) -> anyhow::Result<Option<Vec<Event>>> {
        let FollowedRun { records, page } = self;
        let made = records.next(|records| page.made(records)).await?;
        Ok(made.map(|made| events(*records.run(), made)))
    }
}

impl PageFollower {
    /// What the page has yet to show of `records` as last read: each
    /// change's patches, with what had been given once it was.
    fn made(&mut self, records: &RunRecords) -> Vec<(Upto, Vec<Patch>)> {
        let mut layout = PageLayout {
            view: &mut self.view,
            numbering: &mut self.numbering,
            records,
            made: vec![],
        };
        self.feed
            .read(records.sessions(), records.live(), &mut layout);
        layout.made
    }
}

/// The patches a [`PageFollower`] makes of one read.
struct PageLayout<'a> {
    view: &'a mut RunView,
    numbering: &'a mut Numbering,
    records: &'a RunRecords,
    made: Vec<(Upto, Vec<Patch>)>,
}

impl Layout for PageLayout<'_> {
    fn began(&mut self, _sessions: usize) {
        if let Some(given) = self.numbering.next(transcript::START) {
            self.made.push((given, vec![]));
        }
    }

    fn changed(&mut self, changed: Changed, session: &Session) {
        let read = changed.read;
        let record = self.records.sessions().get(read.session - 1);
        let patches = self.view.apply(changed, session, record);
        if let Some(given) = self.numbering.next(read) {
            self.made.push((given, patches));
        }
    }
}

/// An event of `run`'s for each change made that changes the page.
fn events(run: RunId, made: Vec<(Upto, Vec<Patch>)>) -> Vec<Event> {
    made.into_iter()
        .filter(|(_, patches)| !patches.is_empty())
        .map(|(given, patches)| {
            let id = EventId { run, given };
            let data: String = patches.iter().map(Patch::partial).collect();
            Event::default().id(id.to_string()).data(data)
        })
        .collect()
}

/// A run's heading, as `heading` says: "Run" and its ID, then "(it started
/// no session)" for a run that ended without a session, with its item, or
/// what started a run without one, under them.
fn run_heading(sources: &Sources, heading: &RunHeading) -> Heading {
    let title = format!("Run {}", heading.id);
    let none = if heading.started_no_session {
        " (it started no session)"
    } else {
        ""
    };
    Heading {
        name: html::escape(&format!("{title}{none}")),
        title,
        icon: Some(CardIcon::CommandLine),
        state: Some((heading.outcome.status(), heading.outcome.name())),
        line: item_line(sources, heading),
    }
}

/// The region of Run above its transcripts: why the run failed, then its
/// stages.
#[derive(Template)]
#[template(path = "run_outline.html")]
struct OutlineRegion {
    /// The reason of a failed run.
    failed: Option<String>,
    stages: TableRows<StageRow>,
}

/// A row of Stages.
struct StageRow {
    /// Its id, by its visit.
    id: String,
    /// The row of the group it is in; `None` outside every group.
    under: Option<Under>,
    /// How many groups it is in.
    depth: usize,
    /// For a group's row, its button.
    group: Option<GroupButton>,
    stage: String,
    outcome: StageCell,
    /// Each an item name.
    outputs: Vec<Html>,
    started: Html,
    duration: Html,
}

/// The row of the group a row of Stages is in.
struct Under {
    /// That row's id.
    id: String,
    /// Whether the row starts hidden: that row, or one it is in, starts
    /// closed.
    hidden: bool,
}

/// The button of a group's row, which opens and closes it.
struct GroupButton {
    /// Whether the row starts open.
    open: bool,
    /// The ids of the rows of its own stages.
    controls: Vec<String>,
}

/// A stage's Outcome cell.
enum StageCell {
    /// Its outcome's name in the pipeline; empty where there is none.
    Named(String),
    /// A status text, for the stage that the run is at or ended at.
    Status(Status, &'static str),
}

impl OutlineRegion {
    fn of(sources: &Sources, outline: &RunOutline) -> OutlineRegion {
        let repo = &sources.work_dir.repo;
        OutlineRegion {
            failed: outline.heading.reason.clone(),
            stages: TableRows::of(StageRow::all(repo, &outline.stages, None, 0), "stages"),
        }
    }
}

impl StageRow {
    /// The rows of `stages`, which are under `under`, each group's followed
    /// by those of its own stages.
    fn all(
        repo: &str,
        stages: &[StageScreen],
        under: Option<&Under>,
        depth: usize,
    ) -> Vec<StageRow> {
        let mut rows = vec![];
        for stage in stages {
            let row = StageRow::of(repo, stage, under, depth);
            let own = stage.stages.as_deref().map(|own| {
                let under = Under {
                    hidden: under.is_some_and(|under| under.hidden) || !stage.starts_open(),
                    id: row.id.clone(),
                };
                StageRow::all(repo, own, Some(&under), depth + 1)
            });
            rows.push(row);
            rows.extend(own.into_iter().flatten());
        }
        rows
    }

    /// `stage`'s row, under `under`, in `depth` groups.
    fn of(repo: &str, stage: &StageScreen, under: Option<&Under>, depth: usize) -> StageRow {
        let outcome = match &stage.outcome {
            StageOutcome::Named(name) => StageCell::Named(name.clone().unwrap_or_default()),
            StageOutcome::Run(outcome) => StageCell::Status(outcome.status(), outcome.name()),
        };
        let since = stage.current().then_some(stage.started_at);
        StageRow {
            id: stage_row_id(stage.visit),
            under: under.map(|under| Under {
                id: under.id.clone(),
                hidden: under.hidden,
            }),
            depth,
            group: stage.stages.as_ref().map(|own| GroupButton {
                open: stage.starts_open(),
                controls: own.iter().map(|own| stage_row_id(own.visit)).collect(),
            }),
            stage: stage.stage.clone(),
            outcome,
            outputs: stage
                .outputs
                .iter()
                .map(|output| names::titled_item(repo, Output::number(*output)))
                .collect(),
            started: html::time(stage.started_at),
            duration: html::duration(
                Some("duration"),
                u64::try_from(stage.duration_seconds).unwrap_or_default(),
                since,
            ),
        }
    }
}

/// The id of the row of Stages of `visit`.
fn stage_row_id(visit: Visit) -> String {
    format!("stage-{}", visit.get())
}

/// The id of the region of a transcript's page that No such thing stands
/// in for: all of the page's own.
pub(super) const RUN_REGION: &str = "run";

/// What run `run`'s page shows of it, as its record reads now.
enum RunShown {
    /// Its heading, the region above its transcripts, and what can be done
    /// with it as a failed run.
    Found(Heading, String, FailedRun),
    /// There is no such run: the page is No such thing.
    NoSuch,
    /// Its record does not read.
    Unread,
}

async fn run_shown(permit: &Permit<Read>, sources: &Sources, run: &RunId) -> RunShown {
    match actions::run_outline(permit, sources, run).await {
        Ok(Some(outline)) => RunShown::Found(
            run_heading(sources, &outline.heading),
            render(&OutlineRegion::of(sources, &outline)),
            FailedRun::of(&outline),
        ),
        Ok(None) => RunShown::NoSuch,
        Err(_) => RunShown::Unread,
    }
}

/// What a person can do with a run as a failed run.
#[derive(Clone, Copy, Debug, Default)]
pub(super) enum FailedRun {
    /// Nothing: it did not fail, or was discarded.
    #[default]
    Neither,
    /// Discard it: another run holds what it held.
    Discard,
    /// Resume it or discard it.
    Either(RunId),
}

impl FailedRun {
    fn of(outline: &RunOutline) -> FailedRun {
        let id = outline.heading.id;
        match (outline.resumable(), outline.discardable()) {
            (true, _) => FailedRun::Either(id),
            (false, true) => FailedRun::Discard,
            (false, false) => FailedRun::Neither,
        }
    }

    /// Its buttons among the screen's, in their order.
    fn buttons(self) -> Vec<ScreenButton> {
        let resume = |run| ScreenButton::Post {
            verb: Verb::Resume,
            path: format!("{}/{}", run_path(run), FailedRunAct::Resume.verb()),
            action: Action::ResumeRun,
        };
        let discard = ScreenButton::Act {
            verb: Verb::Discard,
            dialog: DISCARD_DIALOG.into(),
            action: Action::DiscardRun,
        };
        match self {
            FailedRun::Neither => vec![],
            FailedRun::Discard => vec![discard],
            FailedRun::Either(run) => vec![resume(run), discard],
        }
    }
}

/// The id of the dialog that "Discard" opens.
const DISCARD_DIALOG: &str = "discard-run";

/// The confirmation that "Discard" opens on run `run`'s page.
fn discard_confirmation(run: RunId) -> Confirmation {
    Confirmation {
        id: DISCARD_DIALOG.into(),
        verb: Verb::Discard,
        question: format!("Discard run {run}? This removes its unpushed work."),
        turn_down: TurnDown::Cancel,
        action: format!("{}/{}", run_path(run), FailedRunAct::Discard.verb()),
        fields: vec![],
    }
}

/// The page at `place`, its stream at `events`, with "Resume" and
/// "Discard" among the screen's buttons as `failed` says, then "Add task"
/// where it draws the capture's dialog.
fn transcript_page_at(
    place: shell::Place,
    events: String,
    failed: FailedRun,
    captures: bool,
    navigation: Navigation,
) -> Page {
    let mut buttons = failed.buttons();
    buttons.extend(captures.then(|| ScreenButton::Act {
        verb: Verb::AddTask,
        dialog: capture::DIALOG.into(),
        action: Action::AddTask,
    }));
    Page::new(place, events, navigation).buttons(buttons)
}

/// Has `serve` resume run `id`, and answers with what the page says of it.
/// Refused, resuming nothing, unless the browser shows the request came
/// from the web UI's own pages.
pub(super) async fn resume(
    State(sources): State<Sources>,
    asking: Asking,
    Path(id): Path<String>,
    uri: Uri,
) -> Result<Response, Refused> {
    failed_run_write(&sources, &asking, &id, &uri, FailedRunAct::Resume).await
}

/// Has `serve` discard run `id`, and answers with what the page says of
/// it, as [`resume`] does.
pub(super) async fn discard(
    State(sources): State<Sources>,
    asking: Asking,
    Path(id): Path<String>,
    uri: Uri,
) -> Result<Response, Refused> {
    failed_run_write(&sources, &asking, &id, &uri, FailedRunAct::Discard).await
}

async fn failed_run_write(
    sources: &Sources,
    asking: &Asking,
    id: &str,
    uri: &Uri,
    act: FailedRunAct,
) -> Result<Response, Refused> {
    let write = match act {
        FailedRunAct::Resume => Write::Resume,
        FailedRunAct::Discard => Write::Discard,
    };
    let permit = write.permit(act.action(), asking, uri)?;
    let run: RunId = id
        .parse()
        .map_err(|_| write.refused(StatusCode::NOT_FOUND, &format!("No such run {id}.")))?;
    let Err(not) = actions::act_on_failed_run(&permit, sources, run, act).await else {
        return Ok((StatusCode::OK, alert("alert-success", &act.done(run))).into_response());
    };
    let status = match &not {
        NotDone::NoSuchRun(_) => StatusCode::NOT_FOUND,
        NotDone::Error(_) => StatusCode::INTERNAL_SERVER_ERROR,
        NotDone::NotFailed(_) | NotDone::Discarded(_) | NotDone::Held { .. } | NotDone::Exiting => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
    };
    Err(write.refused(status, &format!("{not:#}")))
}

/// The run's item, under its heading, or for a run without one, what started
/// it: "schedule" for `cron_fired`, "workflow run" for
/// `workflow_run_completed`, "check suite" for `check_suite_completed`,
/// "commit status" for `commit_status` and "push" for `push`. A trial's
/// scorer, which no event started, has no line.
fn item_line(sources: &Sources, heading: &RunHeading) -> Option<Html> {
    match (heading.item, heading.event.as_deref()) {
        (Some(item), _) => Some(names::titled_item(&sources.work_dir.repo, item)),
        (None, Some("cron_fired")) => Some(html::escape("schedule")),
        (None, Some("workflow_run_completed")) => Some(html::escape("workflow run")),
        (None, Some("check_suite_completed")) => Some(html::escape("check suite")),
        (None, Some("commit_status")) => Some(html::escape("commit status")),
        (None, Some("push")) => Some(html::escape("push")),
        (None, _) => None,
    }
}

/// The transcript as its records hold it now, and while the run is in
/// flight where its page's stream follows it from.
async fn read(
    transcribed: &Transcribed,
    verbose: bool,
) -> Result<(String, Option<Follow>), RunError> {
    let FollowedRun {
        mut records,
        mut page,
    } = FollowedRun::start(transcribed, verbose, Upto::default()).await?;
    records.read().await.map_err(LogsError::Other)?;
    let made = page.made(&records);
    let follow = (!records.ended()).then(|| match made.last() {
        Some((last, _)) => Follow::After(EventId {
            run: *records.run(),
            given: last.clone(),
        }),
        None => Follow::Start,
    });
    Ok((page.view.html(&page.feed), follow))
}

/// The page at `path`, its stream's with `prefix`, in the view `verbose`
/// says, following from `follow` if given, and for a stream, with
/// `captures` whether the page draws the capture's dialog.
fn page_path(
    path: &str,
    prefix: &str,
    verbose: bool,
    follow: Option<&Follow>,
    captures: bool,
) -> String {
    let mut query = form_urlencoded::Serializer::new(String::new());
    if verbose {
        query.append_pair("verbose", "");
    }
    if let Some(follow) = follow {
        query.append_pair("follow", &follow.to_string());
    }
    if captures {
        query.append_pair("capture", "");
    }
    with_query(&format!("{prefix}{path}"), &query.finish())
}

/// What a run's own page adds to its transcript: none for a trial's.
#[derive(Default)]
pub(super) struct RunOwn {
    /// The dialog that its "Add task" opens, where it offers one.
    pub(super) capture: Option<Html>,
    /// What can be done with it as a failed run.
    pub(super) failed: FailedRun,
    /// The run whose page draws the dialog that "Discard" opens: a run's
    /// own page draws it whatever the run's outcome, so that its stream can
    /// offer "Discard" once the run fails.
    pub(super) discards: Option<RunId>,
    /// Why the run failed and its stages, above the transcript.
    pub(super) outline: String,
}

/// The page of the transcript `transcribed` names, at `path` and `place`,
/// in the shell's `frame`, with what `own` adds for a run's own page; or,
/// where it cannot be shown, why, standing in for it.
pub(super) async fn transcript_page(
    frame: Frame,
    path: &str,
    place: shell::Place,
    transcribed: Result<Transcribed, (StatusCode, String)>,
    verbose: bool,
    own: RunOwn,
    navigation: Navigation,
) -> Response {
    let RunOwn {
        capture,
        failed,
        discards,
        outline,
    } = own;
    let shown = match transcribed {
        Ok(transcribed) => match (read(&transcribed, verbose).await, transcribed.own) {
            (Err(RunError::NoSuchRun(_)), true) => {
                let events = format!("/events{path}");
                return nothing_there(events, navigation, frame, RUN_REGION);
            }
            (shown, _) => shown,
        },
        Err((status, error)) => Err(RunError::Other { status, error }),
    };
    match shown {
        Ok((transcript, follow)) => {
            let captures = capture.is_some();
            let events = page_path(path, "/events", verbose, follow.as_ref(), captures);
            RunPage {
                page: transcript_page_at(place, events, failed, captures, navigation),
                frame,
                verbose,
                switched: page_path(path, "", !verbose, None, false),
                capture: capture.unwrap_or_default(),
                discard: discards.map(discard_confirmation),
                outline,
                transcript,
            }
            .into_response()
        }
        Err(e) => {
            let (status, error) = e.answer();
            let page = ErrorPage {
                page: Page::new(place, format!("/events{path}"), navigation),
                frame,
                region: "transcript",
                error,
            };
            (status, page).into_response()
        }
    }
}

pub(super) async fn run_page(
    Reader { permit, sources }: Reader,
    Path(id): Path<String>,
    Query(query): Query<RunQuery>,
    navigation: Navigation,
) -> Response {
    let events = format!("/events{}", super::run_path(&id));
    let shown = match id.parse::<RunId>() {
        Ok(run) => match run_shown(&permit, &sources, &run).await {
            RunShown::Found(heading, outline, failed) => Some((run, heading, outline, failed)),
            RunShown::Unread => Some((
                run,
                Heading {
                    icon: Some(CardIcon::CommandLine),
                    ..Heading::named(id)
                },
                format!(r#"<div id="{OUTLINE_REGION}"></div>"#),
                FailedRun::default(),
            )),
            RunShown::NoSuch => None,
        },
        Err(_) => None,
    };
    let Some((run, heading, outline, failed)) = shown else {
        let frame = Frame::of(&permit, &sources).await;
        return nothing_there(events, navigation, frame, RUN_REGION);
    };
    let capture = Offer::of(&permit, &sources, &run).await.map(Offer::html);
    transcript_page(
        Frame::of(&permit, &sources).await,
        &run_path(run),
        shell::Place::Alone(heading),
        Ok(Transcribed::run(&permit, &sources, run)),
        query.verbose(),
        RunOwn {
            capture,
            failed,
            discards: Some(run),
            outline,
        },
        navigation,
    )
    .await
}

const LAST_EVENT_ID: &str = "last-event-id";

/// The run page's regions: the shell's, with "Add task" where the page
/// draws the capture's dialog, and while the run is in flight, the
/// transcript's lines after those the page showed, or after the
/// `Last-Event-ID` a reconnecting reader gives. A run missing as the stream
/// starts stays so, as its page shows it.
pub(super) async fn run_events(
    Reader { permit, sources }: Reader,
    watch: super::caller::Watch,
    Path(id): Path<String>,
    Query(query): Query<RunQuery>,
    headers: HeaderMap,
    navigation: Navigation,
) -> Response {
    let run = id.parse::<RunId>().ok();
    let transcribed = run
        .as_ref()
        .map(|run| Transcribed::run(&permit, &sources, *run));
    let found = match &run {
        Some(run) => !matches!(run_shown(&permit, &sources, run).await, RunShown::NoSuch),
        None => false,
    };
    let captures = query.captures();
    let page: PageOf = {
        let (permit, sources) = (permit.clone(), sources.clone());
        Box::new(move || {
            let (permit, sources) = (permit.clone(), sources.clone());
            let (run, id) = (run, id.clone());
            let events = format!("/events{}", super::run_path(&id));
            Box::pin(async move {
                let (place, own, failed) = match &run {
                    Some(run) if found => match run_shown(&permit, &sources, run).await {
                        RunShown::Found(heading, outline, failed) => (
                            shell::Place::Alone(heading),
                            vec![(OUTLINE_REGION, outline)],
                            failed,
                        ),
                        RunShown::NoSuch => (shell::Place::NotFound, vec![], FailedRun::default()),
                        RunShown::Unread => return None,
                    },
                    _ => (shell::Place::NotFound, vec![], FailedRun::default()),
                };
                Some((
                    transcript_page_at(place, events, failed, captures, navigation),
                    own,
                ))
            })
        })
    };
    transcript_events(
        permit,
        sources,
        watch,
        transcribed.as_ref(),
        &query,
        &headers,
        page,
    )
    .await
}

/// The page of a transcript's stream, with the regions of its own besides
/// the shell's and the transcript, made again each time the stream looks
/// for what changed; `None` where what it shows did not read, which leaves
/// the shell as the stream last sent it.
pub(super) type PageOf =
    Box<dyn Fn() -> BoxFuture<'static, Option<(Page, Vec<(&'static str, String)>)>> + Send + Sync>;

/// The id of the region of Run above its transcripts.
const OUTLINE_REGION: &str = "outline";

/// The regions of the page of the transcript `transcribed` names: the
/// shell's of the page `page` makes, and while the run is in flight the
/// transcript's lines after those the page showed, or after the
/// `Last-Event-ID` a reconnecting reader gives. The page's own run, once
/// gone, is followed no more.
pub(super) async fn transcript_events(
    permit: Permit<Read>,
    sources: Sources,
    watch: super::caller::Watch,
    transcribed: Option<&Transcribed>,
    query: &RunQuery,
    headers: &HeaderMap,
    page: PageOf,
) -> Response {
    let resumed = headers
        .get(LAST_EVENT_ID)
        .and_then(|last| last.to_str().ok())
        .and_then(|last| Follow::try_from(last.to_string()).ok());
    let follow = query
        .follow
        .as_ref()
        .map(|follow| resumed.unwrap_or_else(|| follow.clone()));
    let transcript = match (transcribed, follow) {
        (Some(transcribed), Some(follow)) => {
            let after = match &follow {
                Follow::Start => Upto::default(),
                Follow::After(last) => last.given.clone(),
            };
            match FollowedRun::start(transcribed, query.verbose(), after).await {
                Ok(followed) => match follow {
                    Follow::After(last) if &last.run != followed.records.run() => {
                        return RunError::Other {
                            status: StatusCode::BAD_REQUEST,
                            error: format!("{last} is not an event of {}", followed.records.run()),
                        }
                        .into_response();
                    }
                    Follow::Start | Follow::After(_) => Some(followed),
                },
                Err(LogsError::NoSuchRun(_)) if transcribed.own => None,
                Err(e) => {
                    let (status, error) = RunError::from(e).answer();
                    error!(error, "following a transcript for its page failed");
                    return (status, error).into_response();
                }
            }
        }
        _ => None,
    };
    let clock = sources.clock.clone();
    let stream = RunStream {
        sent: Sent::default(),
        samples: Samples::of(&watch),
        transcript,
        page,
        permit,
        sources,
        watch,
        signed_out: false,
    };
    let events = futures_util::stream::unfold(stream, |mut stream| async move {
        let events = stream.next().await?.into_iter().map(Ok::<_, Infallible>);
        Some((futures_util::stream::iter(events), stream))
    });
    linewright_shell::event_stream::respond(clock, futures_util::StreamExt::flatten(events))
}

struct RunStream {
    sent: Sent,
    samples: Samples,
    /// `None` once the run has ended, or with the page not following it.
    transcript: Option<FollowedRun>,
    page: PageOf,
    permit: Permit<Read>,
    sources: Sources,
    watch: super::caller::Watch,
    /// Whether it said that the reader's browser no longer signs anyone in.
    signed_out: bool,
}

/// What a stream woke for.
enum Wake {
    Transcript(anyhow::Result<Option<Vec<Event>>>),
    Sample,
}

impl RunStream {
    /// The next events to send, once there are some; `None` once `serve`
    /// stops, once it said that the reader's browser no longer signs anyone
    /// in, or once that browser's sign-in does not read.
    async fn next(&mut self) -> Option<Vec<Event>> {
        if self.signed_out {
            return None;
        }
        loop {
            let wake = tokio::select! {
                () = self.watch.stopping().cancelled() => return None,
                events = next_events(self.transcript.as_mut()) => Wake::Transcript(events),
                () = self.samples.tick() => Wake::Sample,
            };
            let events = match wake {
                Wake::Transcript(Ok(Some(events))) => events,
                Wake::Transcript(Ok(None)) => {
                    self.transcript = None;
                    vec![]
                }
                Wake::Transcript(Err(e)) => {
                    error!(error = format!("{e:#}"), "following a transcript failed");
                    self.transcript = None;
                    vec![]
                }
                Wake::Sample => {
                    match self.watch.signed().await {
                        Signed::In => {}
                        Signed::Out => {
                            self.signed_out = true;
                            return Some(vec![super::caller::signed_out()]);
                        }
                        Signed::Unread => return None,
                    }
                    let frame = Frame::of(&self.permit, &self.sources).await;
                    let regions = match (self.page)().await {
                        Some((page, own)) => {
                            let mut regions = shell::regions(&frame, &page);
                            regions.extend(own);
                            if let shell::Place::NotFound = page.place {
                                self.transcript = None;
                                let region = NothingThereRegion { region: RUN_REGION };
                                regions.push((RUN_REGION, render(&region)));
                            }
                            regions
                        }
                        None => vec![shell::holds(&frame)],
                    };
                    let changed = self.sent.changed(regions);
                    changed
                        .map(|message| Event::default().data(message))
                        .into_iter()
                        .collect()
                }
            };
            if !events.is_empty() {
                return Some(events);
            }
        }
    }
}

/// The next events of the transcript being followed; never, with none.
async fn next_events(transcript: Option<&mut FollowedRun>) -> anyhow::Result<Option<Vec<Event>>> {
    match transcript {
        Some(transcript) => transcript.next().await,
        None => std::future::pending().await,
    }
}

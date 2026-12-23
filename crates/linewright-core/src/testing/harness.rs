use std::collections::HashMap;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;

use crate::cost::TurnSpend;
use crate::domain::Timestamp;
pub use crate::fake_claude::scenario::{LoggedTurn, Scenario, Step};

/// The variables of the scripted harness's program.
pub const VARIABLES: Variables = Variables {
    pass: &["CLAUDE_SCRIPTED_*"],
    credentials: &["CLAUDE_SCRIPTED_TOKEN"],
    headers: &["CLAUDE_SCRIPTED_HEADERS"],
    settings: &["CLAUDE_SCRIPTED_SHELL"],
};
use crate::harness::{
    GhReach, Harness, Harnesses, Program, Programs, Purpose, Reported, SessionError, SessionRef,
    SessionSpec, Turn, UsageLimit, Variables,
};
use crate::session_env::Given;
use crate::work_settings::{Effort, ModelName};

/// The scripted harness's program.
pub const PROGRAM: Program = Program {
    name: "scripted",
    variables: VARIABLES,
    translator: || Box::new(crate::transcript::Records),
};

/// The scripted harness's program, as every harness's.
pub fn programs() -> Programs {
    Programs::new(|_| PROGRAM)
}

/// `harness`, running the sessions of every harness.
pub fn every_harness(harness: &Arc<ScriptedHarness>) -> Harnesses {
    Harnesses::new(|_| harness.clone())
}

pub struct Call<'a> {
    pub spec: &'a SessionSpec,
    pub session: &'a str,
    pub followup: Option<&'a str>,
}

/// How a scripted turn ends: with its last message.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub message: String,
}

impl From<Value> for Answer {
    /// The last message that is `result` as JSON text, alone.
    fn from(result: Value) -> Answer {
        Answer {
            message: result.to_string(),
        }
    }
}

type Script = Arc<dyn Fn(&Call) -> Result<Answer, SessionError> + Send + Sync>;

/// What a scripted turn was given.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptedTurn {
    pub purpose: Purpose,
    /// The session the turn went on in, as the harness was given it, or
    /// `None` for a session's first turn.
    pub from: Option<SessionRef>,
    pub prompt: String,
    /// The effort its program was given.
    pub effort: Option<Effort>,
}

#[derive(Default)]
pub struct ScriptedHarness {
    scripts: Mutex<HashMap<Purpose, Script>>,
    turns: Mutex<Vec<ScriptedTurn>>,
    copies: Mutex<Vec<String>>,
    held: Mutex<Option<Holding>>,
    /// The model each turn reports it runs, as the turn starts; `None`
    /// reports none.
    model: Mutex<Option<String>>,
    /// What each turn reports it spent, as it ends.
    spend: Mutex<Option<TurnSpend>>,
    /// The wait for the usage limit the next turn begins with, if any.
    wait: Mutex<Option<ScriptedWait>>,
    /// The effort levels of each model named, where a model not named has
    /// every level.
    levels: Mutex<HashMap<String, Vec<Effort>>>,
}

/// A wait for the usage limit a turn begins with.
struct ScriptedWait {
    at: Timestamp,
    stated: Option<Timestamp>,
    lifted: tokio::sync::oneshot::Receiver<Timestamp>,
}

/// The usage limit a turn waits for in its turn: the wait ends, and the turn
/// carries on, once it lifts.
pub struct InTurnLimit(tokio::sync::oneshot::Sender<Timestamp>);

impl InTurnLimit {
    /// Lifts the limit `at`.
    pub fn lifts(self, at: Timestamp) {
        let _ = self.0.send(at);
    }
}

/// The agent of a turn held open: it writes output each time it is told
/// to, and ends its turn when dropped.
pub struct HeldTurn {
    says: tokio::sync::mpsc::UnboundedSender<String>,
    written: tokio::sync::watch::Receiver<String>,
}

/// What the harness holds of a held turn: what it is told to write, and
/// what it has written.
struct Holding {
    said: tokio::sync::mpsc::UnboundedReceiver<String>,
    written: tokio::sync::watch::Sender<String>,
}

impl HeldTurn {
    pub fn writes(&self, output: &str) {
        self.says.send(output.to_string()).unwrap();
    }

    /// Returns once the turn has written `text` to its session's output.
    pub async fn written(&self, text: &str) {
        self.written
            .clone()
            .wait_for(|written| written.contains(text))
            .await
            .expect("the harness keeps what the turn wrote");
    }
}

impl ScriptedHarness {
    pub fn on_scorer(
        &self,
        script: impl Fn(&Call) -> Result<Answer, SessionError> + Send + Sync + 'static,
    ) {
        self.script(&Purpose::Scorer, script);
    }

    /// Has each turn of the agent stage `stage` run `script`.
    pub fn on_stage(
        &self,
        stage: &str,
        script: impl Fn(&Call) -> Result<Answer, SessionError> + Send + Sync + 'static,
    ) {
        self.script(&Purpose::Stage(stage.to_string()), script);
    }

    fn script(
        &self,
        purpose: &Purpose,
        script: impl Fn(&Call) -> Result<Answer, SessionError> + Send + Sync + 'static,
    ) {
        let script: Script = Arc::new(script);
        self.scripts.lock().unwrap().insert(purpose.clone(), script);
    }

    /// Each turn from now on reports it runs `model`.
    pub fn reports_model(&self, model: &str) {
        *self.model.lock().unwrap() = Some(model.to_string());
    }

    /// The model `model`, as its harness's program names it, has only the
    /// effort levels `levels`: none is a model without effort.
    pub fn supports_effort(&self, model: &str, levels: &[Effort]) {
        self.levels
            .lock()
            .unwrap()
            .insert(model.to_string(), levels.to_vec());
    }

    /// Each turn from now on reports it spent `spend`, where until then it
    /// reports no figures.
    pub fn reports_spend(&self, spend: TurnSpend) {
        *self.spend.lock().unwrap() = Some(spend);
    }

    /// Holds the next turn open, its agent producing output as the turn
    /// returned tells it to, over time, until that is dropped.
    pub fn hold(&self) -> HeldTurn {
        let (says, said) = tokio::sync::mpsc::unbounded_channel();
        let (written, watched) = tokio::sync::watch::channel(String::new());
        *self.held.lock().unwrap() = Some(Holding { said, written });
        HeldTurn {
            says,
            written: watched,
        }
    }

    /// Has the next turn wait for the usage limit in its turn from `at`, as
    /// a harness does that can wait, the reset time `stated` if any, until
    /// the limit returned lifts. The turn then carries on.
    pub fn waits_in_turn(&self, at: Timestamp, stated: Option<Timestamp>) -> InTurnLimit {
        let (lifts, lifted) = tokio::sync::oneshot::channel();
        *self.wait.lock().unwrap() = Some(ScriptedWait { at, stated, lifted });
        InTurnLimit(lifts)
    }

    pub fn scorer_prompts(&self) -> Vec<String> {
        self.turns()
            .into_iter()
            .filter(|turn| turn.purpose == Purpose::Scorer)
            .map(|turn| turn.prompt)
            .collect()
    }

    /// What each turn was given, in the order the turns ran.
    pub fn turns(&self) -> Vec<ScriptedTurn> {
        self.turns.lock().unwrap().clone()
    }

    /// The text of each copy of a session that a turn went on in, as the
    /// turn found it, in the order the turns ran, though the copy is gone.
    pub fn copies(&self) -> Vec<String> {
        self.copies.lock().unwrap().clone()
    }

    /// A turn, its start and its end reported, unless it is dropped first.
    async fn turn(
        &self,
        spec: &SessionSpec,
        from: Option<&SessionRef>,
        followup: Option<&str>,
    ) -> Result<Turn, SessionError> {
        spec.report.report(Reported::TurnStarted);
        let turn = self.unreported_turn(spec, from, followup).await;
        let spend = self.spend.lock().unwrap().clone();
        spec.report
            .report(Reported::TurnEnded(spend.unwrap_or(TurnSpend::None)));
        turn
    }

    async fn unreported_turn(
        &self,
        spec: &SessionSpec,
        from: Option<&SessionRef>,
        followup: Option<&str>,
    ) -> Result<Turn, SessionError> {
        let session = match from {
            Some(SessionRef::Id(session)) => session.clone(),
            None | Some(SessionRef::Record(_)) => spec.session.clone(),
        };
        let model = self.model.lock().unwrap().clone();
        if let Some(model) = model {
            spec.report.report(Reported::Model(model));
        }
        let wait = self.wait.lock().unwrap().take();
        if let Some(wait) = wait {
            let (waiting, line) = spec.waits.begin(wait.at, wait.stated);
            append_output(spec, &format!("{line}\n"));
            if let Ok(at) = wait.lifted.await {
                append_output(spec, &format!("{}\n", waiting.end(at)));
            }
        }
        let held = self.held.lock().unwrap().take();
        if let Some(Holding { mut said, written }) = held {
            while let Some(output) = said.recv().await {
                append_output(spec, &output);
                written.send_modify(|written| written.push_str(&output));
            }
        }
        if let Some(SessionRef::Record(copy)) = from {
            let text = std::fs::read_to_string(copy)
                .unwrap_or_else(|e| panic!("reading the copy {}: {e}", copy.display()));
            self.copies.lock().unwrap().push(text);
        }
        self.turns.lock().unwrap().push(ScriptedTurn {
            purpose: spec.purpose.clone(),
            from: from.cloned(),
            prompt: followup.unwrap_or(&spec.prompt).to_string(),
            effort: spec.effort,
        });
        std::fs::write(
            spec.record.join("transcript.jsonl"),
            "{\"type\":\"scripted\"}\n",
        )
        .unwrap();
        let script = self.scripts.lock().unwrap().get(&spec.purpose).cloned();
        let script = script.ok_or_else(|| SessionError::NoResult {
            why: format!("no script for {:?}", spec.purpose),
            log_tail: String::new(),
        })?;
        let call = Call {
            spec,
            session: &session,
            followup,
        };
        // A blocking script would stall the tasks queued on its worker
        // (<https://docs.rs/tokio/latest/tokio/task/fn.block_in_place.html>).
        let flavor = tokio::runtime::Handle::current().runtime_flavor();
        let answer = if flavor == tokio::runtime::RuntimeFlavor::MultiThread {
            tokio::task::block_in_place(|| script(&call))
        } else {
            script(&call)
        }?;
        Ok(Turn {
            session,
            message: answer.message,
            log_tail: String::new(),
        })
    }
}

/// Appends `output` to the output of `spec`'s session.
fn append_output(spec: &SessionSpec, output: &str) {
    let path = spec.record.join(crate::transcript::OUTPUT);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    std::io::Write::write_all(&mut file, output.as_bytes()).unwrap();
}

/// The environment a fake harness's session starts from: `given`, then
/// `scratch` as its temporary directory and, when `gh` goes through a gate,
/// the gate's configuration as `GH_CONFIG_DIR`.
pub fn fake_environment(given: &Given, scratch: &Path, gh: &GhReach) -> Vec<(OsString, OsString)> {
    let gh_config = gh
        .config_dir()
        .map(|config| ("GH_CONFIG_DIR".into(), config.into()));
    given
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .chain([("TMPDIR".into(), scratch.into())])
        .chain(gh_config)
        .collect()
}

#[async_trait]
impl Harness for ScriptedHarness {
    fn environment(
        &self,
        given: &Given,
        scratch: &Path,
        _: Option<Effort>,
        gh: &GhReach,
    ) -> Vec<(OsString, OsString)> {
        fake_environment(given, scratch, gh)
    }

    fn effort(&self, model: &ModelName, resolved: Effort) -> Option<Effort> {
        match self.levels.lock().unwrap().get(model.as_str()) {
            Some(levels) => resolved.nearest(levels),
            None => Some(resolved),
        }
    }

    fn translator(&self) -> Box<dyn crate::transcript::Translator> {
        Box::new(crate::transcript::Records)
    }

    async fn start(&self, spec: &SessionSpec) -> Result<Turn, SessionError> {
        self.turn(spec, None, None).await
    }

    async fn resume(
        &self,
        spec: &SessionSpec,
        from: &SessionRef,
        prompt: &str,
    ) -> Result<Turn, SessionError> {
        self.turn(spec, Some(from), Some(prompt)).await
    }
}

pub fn usage_limit_resets_at() -> Timestamp {
    "2026-10-13T07:50:00Z".parse().unwrap()
}

/// The end of `call`, refused for the usage limit.
pub fn refused_for_the_usage_limit(call: &Call) -> Result<Answer, SessionError> {
    refused_until(usage_limit_resets_at(), call)
}

/// A session that stopped without a result, as `why` says.
pub fn failed_session(why: &str) -> Result<Answer, SessionError> {
    Err(SessionError::NoResult {
        why: why.into(),
        log_tail: String::new(),
    })
}

/// The end of `call`, refused for the usage limit that resets at
/// `resets_at`.
pub fn refused_until(resets_at: Timestamp, call: &Call) -> Result<Answer, SessionError> {
    Err(SessionError::UsageLimit {
        limit: UsageLimit { resets_at },
        session: call.session.to_string(),
    })
}

/// Asserts that `group`, a process group as `ps -o pgid=` prints it, is not
/// the tests' own.
pub fn assert_in_a_process_group_of_its_own(group: &str) {
    let output = Command::new("ps")
        .args(["-o", "pgid=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    let own = String::from_utf8(output.stdout).unwrap();
    assert_ne!(group.trim(), "");
    assert_ne!(group.trim(), own.trim());
}

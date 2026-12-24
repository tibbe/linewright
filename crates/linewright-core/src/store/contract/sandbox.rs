use std::fmt::Write as _;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use futures_util::future::BoxFuture;
use tempfile::TempDir;

use crate::domain::label::Label;
use crate::domain::{
    CloseAs, Login, MergeMethod, Number, PullState, Repo, Timestamp, UndoneCloses, Windows,
};
use crate::git;
use crate::store::changes::Happened;
use crate::store::{NewIssue, NewPull, PushMode, Store};

/// One promise of the `Store` trait, checked through the trait in a [`Sandbox`].
pub type Contract = fn(Sandbox) -> BoxFuture<'static, Result<()>>;

/// What starts the name of everything a contract makes.
pub const MARK: &str = "contract-";

/// Held by a contract while it merges into the default branch.
static MERGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Store-specific setup hooks required by the shared contract suite.
#[async_trait]
pub trait Backend: Send + Sync {
    fn store(&self) -> &dyn Store;
    fn lag(&self) -> Duration;
    fn skew(&self) -> chrono::TimeDelta;
    async fn tick(&self);
    async fn reopen_pull(&self, pr: Number) -> Result<()>;
    async fn start_thread(&self, pr: Number, path: &str, body: &str) -> Result<String>;
    async fn after_failing_workflow_pushed(
        &self,
        pr: Number,
        head: &str,
        name: &str,
        line: &str,
    ) -> Result<()>;
    fn reading_token(&self) -> String;
    fn unreadable_token(&self) -> String;
    async fn create_milestone(&self, title: &str) -> Result<Number>;
    async fn delete_milestone(&self, number: Number) -> Result<()>;
}

/// What a contract runs against: a store backend and shared scratch state.
pub struct Sandbox {
    backend: Arc<dyn Backend>,
    repo: Repo,
    run: String,
    scratch: Arc<TempDir>,
    clones: AtomicUsize,
    made: Arc<Mutex<Vec<Thing>>>,
}

/// A branch a contract pushed, and the commit it pushed it to.
pub struct Pushed {
    pub name: String,
    pub head: String,
}

/// A pull request a contract opened, and the branch it opened it from.
pub struct Opened {
    pub branch: Pushed,
    pub pr: Number,
}

/// A commit to make: its message and its files.
pub struct NewCommit<'a> {
    pub message: &'a str,
    pub files: &'a [(&'a str, &'a [u8])],
}

/// The start of a PNG, which holds NUL bytes.
pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

#[derive(Debug)]
enum Thing {
    Branch(String),
    Issue(Number),
    Pull(Number),
    Milestone(Number),
}

/// What a contract made, to close or delete once it ends.
pub struct Made {
    backend: Arc<dyn Backend>,
    things: Arc<Mutex<Vec<Thing>>>,
    _scratch: Arc<TempDir>,
}

impl Sandbox {
    pub fn new(backend: Arc<dyn Backend>, repo: Repo, scratch: TempDir) -> Sandbox {
        let run = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
        Sandbox {
            backend,
            repo,
            run,
            scratch: Arc::new(scratch),
            clones: AtomicUsize::new(0),
            made: Arc::default(),
        }
    }

    pub fn made(&self) -> Made {
        Made {
            backend: self.backend.clone(),
            things: self.made.clone(),
            _scratch: self.scratch.clone(),
        }
    }

    pub fn store(&self) -> &dyn Store {
        self.backend.store()
    }

    pub fn reviewer(&self) -> Login {
        Login::new(self.repo.owner())
    }

    pub fn repo(&self) -> &Repo {
        &self.repo
    }

    pub fn unique(&self, name: &str) -> String {
        format!("{MARK}{name}-{}", self.run)
    }

    pub async fn eventually<T, F, Fut>(&self, check: F) -> Result<T>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        within(self.backend.lag(), Duration::from_secs(1), check).await
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "GitHub's own lag, which only the real time waits out"
    )]
    pub async fn throughout<F, Fut>(&self, mut check: F) -> Result<()>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let until = Instant::now() + self.backend.lag();
        loop {
            check().await?;
            if Instant::now() >= until {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    pub async fn updated_at(&self, number: Number) -> Result<Timestamp> {
        self.store()
            .item(number)
            .await?
            .map(|item| item.updated_at())
            .with_context(|| format!("the store has no {number}"))
    }

    pub async fn tick(&self) {
        self.backend.tick().await;
    }

    pub fn stamped_between(
        &self,
        what: &str,
        at: Timestamp,
        before: Timestamp,
        after: Timestamp,
    ) -> Result<()> {
        let slack = self.backend.skew();
        let (from, to) = (before - slack, after + slack);
        ensure!(
            from <= at && at <= to,
            "{what} is stamped {at}, not between {from} and {to}"
        );
        Ok(())
    }

    pub async fn new_label(&self, what: &str, description: &'static str) -> Result<String> {
        let name = self.unique(what);
        self.store()
            .create_label(&label(&name, description))
            .await?;
        Ok(name)
    }

    pub async fn clone(&self, branch: &str) -> Result<PathBuf> {
        let identity = self.store().identity().await?;
        let clone = self.clone_dir();
        self.store()
            .clone_repo(
                &clone,
                branch,
                &[
                    ("user.name", &identity.name),
                    ("user.email", &identity.email),
                ],
            )
            .await?;
        Ok(clone)
    }

    pub fn clone_dir(&self) -> PathBuf {
        let n = self.clones.fetch_add(1, Ordering::Relaxed);
        self.scratch().join(format!("clone-{n}"))
    }

    pub fn scratch(&self) -> &Path {
        self.scratch.path()
    }

    pub async fn default_branch(&self) -> Result<String> {
        Ok(self.store().settings().await?.default_branch)
    }

    pub async fn merge_method(&self) -> Result<MergeMethod> {
        let settings = self.store().settings().await?;
        MergeMethod::ALL
            .into_iter()
            .filter(|&method| settings.allowed_merge_methods.contains(method))
            .find(|&method| !(settings.linear_history && method == MergeMethod::Merge))
            .context("the sandbox allows no merge method")
    }

    pub async fn clone_default_branch(&self) -> Result<PathBuf> {
        self.clone(&self.default_branch().await?).await
    }

    pub async fn push_branch(&self, what: &str, commits: &[NewCommit<'_>]) -> Result<Pushed> {
        self.push_named(self.unique(what), commits).await
    }

    pub async fn push_named(&self, name: String, commits: &[NewCommit<'_>]) -> Result<Pushed> {
        let clone = self.clone_default_branch().await?;
        let head = commit(&clone, commits).await?;
        self.made_branch(&name);
        self.push(&clone, &name, PushMode::Replace).await?;
        Ok(Pushed { name, head })
    }

    pub async fn push(&self, clone: &Path, branch: &str, mode: PushMode) -> Result<()> {
        let head = git::head(clone).await?;
        self.eventually(async || {
            Ok(self
                .store()
                .push(clone, &head, branch, mode.clone())
                .await?)
        })
        .await
    }

    pub async fn merging(&self) -> tokio::sync::MutexGuard<'static, ()> {
        MERGING.lock().await
    }

    pub async fn open_pull(&self, branch: Pushed, what: &str) -> Result<Opened> {
        self.open_pull_with(branch, what, "Opened by a contract.")
            .await
    }

    pub async fn open_pull_with(&self, branch: Pushed, what: &str, body: &str) -> Result<Opened> {
        let pr = self
            .store()
            .open_pull(NewPull {
                head: branch.name.clone(),
                title: self.unique(what),
                body: body.into(),
            })
            .await?;
        self.made_pull(pr);
        Ok(Opened { branch, pr })
    }

    pub async fn open_pull_closing_an_issue(&self, what: &str) -> Result<(Number, Opened)> {
        let issue = self
            .store()
            .create_issue(NewIssue {
                title: self.unique(&format!("{what}-issue")),
                body: "Opened for a pull request to close.".into(),
                labels: vec![],
            })
            .await?;
        self.made_issue(issue);
        let path = format!("{}.txt", self.unique(what));
        let branch = self
            .push_branch(
                what,
                &[NewCommit {
                    message: "Add a file",
                    files: &[(&path, b"added\n")],
                }],
            )
            .await?;
        let opened = self
            .open_pull_with(branch, what, &format!("Closes {issue}."))
            .await?;
        Ok((issue, opened))
    }

    pub async fn linked(&self, pr: Number, issue: Number) -> Result<()> {
        self.eventually(async || {
            let pull = self.store().pull(pr).await?;
            super::check::equal("the issues it closes", &pull.closes, &vec![issue])
        })
        .await
    }

    pub async fn reopen_pull(&self, pr: Number) -> Result<()> {
        self.backend.reopen_pull(pr).await
    }

    pub async fn start_thread(&self, pr: Number, path: &str, body: &str) -> Result<String> {
        self.backend.start_thread(pr, path, body).await?;
        self.eventually(async || {
            let threads = self.store().pull(pr).await?.threads;
            threads
                .into_iter()
                .find(|thread| {
                    thread.path == path
                        && thread
                            .comments
                            .first()
                            .is_some_and(|first| first.body == body)
                })
                .map(|thread| thread.id)
                .with_context(|| format!("{pr} lists no thread on {path} saying {body:?}"))
        })
        .await
    }

    /// Pushes to `opened`'s branch a workflow whose one job, named `name`,
    /// prints `line` and fails, and returns the commit pushed.
    ///
    /// # Panics
    ///
    /// When the workflow cannot print `line` so that it shows whole only as
    /// output, as `failing_workflow` states.
    pub async fn fail_check(&self, opened: &Opened, name: &str, line: &str) -> Result<String> {
        let branch = &opened.branch.name;
        let clone = self.clone(branch).await?;
        let expected = git::head(&clone).await?.to_string();
        let path = format!(".github/workflows/{}.yml", self.unique("failing"));
        let head = commit(
            &clone,
            &[NewCommit {
                message: "Add a failing check",
                files: &[(&path, failing_workflow(name, line).as_bytes())],
            }],
        )
        .await?;
        self.push(&clone, branch, PushMode::Lease { expected })
            .await?;
        self.backend
            .after_failing_workflow_pushed(opened.pr, &head, name, line)
            .await?;
        Ok(head)
    }

    pub fn reading_token(&self) -> String {
        self.backend.reading_token()
    }

    pub fn unreadable_token(&self) -> String {
        self.backend.unreadable_token()
    }

    pub fn made_issue(&self, issue: Number) {
        self.made
            .lock()
            .expect("not poisoned")
            .push(Thing::Issue(issue));
    }

    pub fn made_pull(&self, pr: Number) {
        self.made
            .lock()
            .expect("not poisoned")
            .push(Thing::Pull(pr));
    }

    pub async fn new_milestone(&self, what: &str) -> Result<(Number, String)> {
        let title = self.unique(what);
        let number = self.backend.create_milestone(&title).await?;
        self.made
            .lock()
            .expect("not poisoned")
            .push(Thing::Milestone(number));
        Ok((number, title))
    }

    pub fn made_branch(&self, branch: &str) {
        self.made
            .lock()
            .expect("not poisoned")
            .push(Thing::Branch(branch.to_string()));
    }
}

/// The text of a GitHub Actions workflow that runs on push, whose one job is
/// named `name`, prints `line` and fails. The line is split across two step
/// `env` values, so neither the text nor `name` holds it whole.
///
/// # Panics
///
/// When `line` has fewer than two characters, which no split keeps out of
/// both halves; when `line` or `name` holds `${{`, which GitHub evaluates in
/// an `env` value or a job's name
/// (<https://docs.github.com/en/actions/reference/workflows-and-actions/expressions>);
/// when `line` holds NUL, which a bash variable cannot hold; when one of its
/// lines starts with `::` after any leading whitespace, or holds `##[`, which
/// the runner reads as a workflow command
/// (<https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-commands>);
/// or when the rest of the text or `name` holds `line` whole.
fn failing_workflow(name: &str, line: &str) -> String {
    assert!(
        line.chars().nth(1).is_some(),
        "a failing workflow prints a line of at least two characters, not {line:?}"
    );
    assert!(
        !line.contains("${{") && !name.contains("${{"),
        "a failing workflow cannot be named {name:?} and print {line:?}: GitHub evaluates `${{{{`"
    );
    assert!(
        !line.contains('\0'),
        "a failing workflow cannot print {line:?}: a bash variable cannot hold NUL"
    );
    assert!(
        !line
            .split(['\n', '\r'])
            .any(|piece| piece.trim_start().starts_with("::") || piece.contains("##[")),
        "a failing workflow cannot print {line:?}: the runner reads it as a workflow command"
    );
    let (middle, _) = line
        .char_indices()
        .nth(line.chars().count() / 2)
        .expect("a line of two or more characters has a middle one");
    let (head, tail) = line.split_at(middle);
    let (quoted_name, head, tail) = (yaml_quoted(name), yaml_quoted(head), yaml_quoted(tail));
    let text = format!(
        r#"on: push
jobs:
  failing:
    name: {quoted_name}
    runs-on: ubuntu-latest
    steps:
      - env:
          HEAD: {head}
          TAIL: {tail}
        run: |
          printf '%s\n' "$HEAD$TAIL"
          exit 1
"#
    );
    assert!(
        !text.contains(line) && !name.contains(line),
        "a failing workflow named {name:?} cannot print {line:?}: its text holds the line whole\n{text}"
    );
    text
}

/// `value` as a YAML double-quoted scalar that reads back as `value`. JSON
/// strings are YAML double-quoted scalars, but YAML forbids DEL, C1 controls,
/// U+FFFE and U+FFFF raw (<https://yaml.org/spec/1.2.2/#51-character-set>),
/// and YAML 1.1 parsers, GitHub's among them, read NEL, LS and PS as line
/// breaks (<https://yaml.org/spec/1.2.2/#54-line-break-characters>).
fn yaml_quoted(value: &str) -> String {
    let json = serde_json::to_string(value).expect("a string serializes");
    let mut quoted = String::with_capacity(json.len());
    for c in json.chars() {
        if matches!(
            c,
            '\u{7f}'..='\u{9f}' | '\u{2028}' | '\u{2029}' | '\u{fffe}' | '\u{ffff}'
        ) {
            write!(quoted, "\\u{:04x}", u32::from(c)).expect("a String takes any write");
        } else {
            quoted.push(c);
        }
    }
    quoted
}

#[expect(
    clippy::disallowed_methods,
    reason = "GitHub's own lag, which only the real time waits out"
)]
pub async fn within<T, F, Fut>(wait: Duration, every: Duration, mut check: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let until = Instant::now() + wait;
    loop {
        match check().await {
            Ok(answer) => return Ok(answer),
            Err(error) if Instant::now() >= until => return Err(error),
            Err(_) => tokio::time::sleep(every).await,
        }
    }
}

/// Makes `commits` in `clone`, each writing its files, and returns the last.
pub async fn commit(clone: &Path, commits: &[NewCommit<'_>]) -> Result<String> {
    for NewCommit { message, files } in commits {
        for (path, contents) in *files {
            let file = clone.join(path);
            if let Some(dir) = file.parent() {
                tokio::fs::create_dir_all(dir).await?;
            }
            tokio::fs::write(&file, contents).await?;
        }
        git::git(clone, &["add", "--all"]).await?;
        git::git(clone, &["commit", "--quiet", "--message", message]).await?;
    }
    Ok(git::head(clone).await?.into())
}

impl Made {
    pub async fn clean_up(self) -> Result<()> {
        let store = self.backend.store();
        let mut things = std::mem::take(&mut *self.things.lock().expect("not poisoned"));
        things.sort_by_key(|thing| matches!(thing, Thing::Branch(_) | Thing::Milestone(_)));
        for thing in things {
            match thing {
                Thing::Pull(pr) => {
                    let pull = store.pull(pr).await?;
                    if matches!(pull.state, PullState::Open { .. }) {
                        store.close_pull(pr).await?;
                    }
                }
                Thing::Issue(issue) => {
                    store.close_issue(issue, CloseAs::NotPlanned).await?;
                }
                Thing::Branch(branch) => store.delete_branch(&branch).await?,
                Thing::Milestone(number) => self.backend.delete_milestone(number).await?,
            }
        }
        Ok(())
    }
}

pub fn label(name: &str, description: &'static str) -> Label {
    Label {
        name: name.to_string().leak(),
        description,
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "GitHub's own lag, which only the real time waits out"
)]
pub fn recent() -> Windows {
    let hour = chrono::TimeDelta::hours(1);
    Windows::at(chrono::Utc::now(), hour, hour)
}

pub fn undoes_the_close_before_its_one_reopening(
    undone: &UndoneCloses,
    timeline: &[Happened],
) -> Result<()> {
    let reopenings: Vec<usize> = timeline
        .iter()
        .enumerate()
        .filter(|(_, happened)| matches!(happened, Happened::Reopened { .. }))
        .map(|(index, _)| index)
        .collect();
    let &[reopening] = &reopenings[..] else {
        bail!("the timeline shows no one reopening: {timeline:?}");
    };
    let closes = |range: &[Happened]| -> Vec<Timestamp> {
        range
            .iter()
            .filter_map(|happened| {
                if let Happened::Closed { at, .. } = happened {
                    Some(*at)
                } else {
                    None
                }
            })
            .collect()
    };
    let before = closes(&timeline[..reopening]);
    let undone_close = before.last().with_context(|| {
        format!("the timeline shows no close before its reopening: {timeline:?}")
    })?;
    ensure!(
        undone.spans(*undone_close),
        "the close at {undone_close} is not undone"
    );
    let reopened_at = timeline[reopening].at();
    ensure!(
        !undone.spans(reopened_at),
        "the reopening at {reopened_at} is undone"
    );
    for at in closes(&timeline[reopening + 1..]) {
        ensure!(
            !undone.spans(at),
            "the close at {at}, after the reopening, is undone"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use serde_json::Value;

    use super::failing_workflow;

    #[test_log::test]
    fn a_failing_workflow_is_one_job_named_for_the_check_that_prints_the_line_and_fails() {
        assert_eq!(
            failing_workflow("contract-failing-0000abcd", "Failed."),
            r#"on: push
jobs:
  failing:
    name: "contract-failing-0000abcd"
    runs-on: ubuntu-latest
    steps:
      - env:
          HEAD: "Fai"
          TAIL: "led."
        run: |
          printf '%s\n' "$HEAD$TAIL"
          exit 1
"#
        );
    }

    #[test_log::test]
    fn a_failing_workflow_reads_back_any_name_and_line_and_prints_the_line_unchanged() {
        let name = "contract-\"failing\": #1\nnäme\u{7f}\u{2028}end";
        for line in [
            "Fäiled: \"it\" # broke\nhere\u{7f}\u{85}\u{2028}\u{fffe}.",
            "-neE",
        ] {
            let text = failing_workflow(name, line);
            let workflow: Value = serde_saphyr::from_str(&text).expect("the workflow parses");
            let jobs = workflow["jobs"].as_object().expect("jobs is a map");
            assert_eq!(jobs.len(), 1, "{text}");
            let job = jobs.values().next().expect("one job");
            assert_eq!(job["name"], name);
            assert_eq!(job["runs-on"], "ubuntu-latest");
            let steps = job["steps"].as_array().expect("steps is a list");
            assert_eq!(steps.len(), 1, "{text}");
            let env = &steps[0]["env"];
            let (head, tail) = (
                env["HEAD"].as_str().expect("HEAD is a string"),
                env["TAIL"].as_str().expect("TAIL is a string"),
            );
            assert_eq!(format!("{head}{tail}"), line);
            assert_ne!(head, line);
            assert_ne!(tail, line);
            assert!(!text.contains(line), "{text}");
            assert!(
                !text.contains(['\u{85}', '\u{2028}', '\u{2029}']),
                "a YAML 1.1 parser reads a line break in {text:?}"
            );
            let run = steps[0]["run"].as_str().expect("run is a string");
            // A step with no `shell` runs as `bash -e {0}`:
            // https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#jobsjob_idstepsshell
            let ran = Command::new("bash")
                .args(["-e", "-c", run])
                .env_clear()
                .env("HEAD", head)
                .env("TAIL", tail)
                .output()
                .expect("bash runs");
            assert_eq!(ran.status.code(), Some(1), "{line:?}: {ran:?}");
            assert_eq!(
                String::from_utf8(ran.stdout).expect("the output is UTF-8"),
                format!("{line}\n"),
                "{line:?}"
            );
        }
    }

    #[test_log::test]
    #[should_panic(expected = "two characters")]
    fn a_failing_workflow_rejects_a_one_character_line() {
        failing_workflow("contract-failing", "x");
    }

    #[test_log::test]
    #[should_panic(expected = "${{")]
    fn a_failing_workflow_rejects_a_line_holding_an_expression() {
        failing_workflow("contract-failing", "the ${{ github.sha }}");
    }

    #[test_log::test]
    #[should_panic(expected = "workflow command")]
    fn a_failing_workflow_rejects_a_line_the_runner_reads_as_a_workflow_command() {
        failing_workflow("contract-failing", "::error::Failed.");
    }

    #[test_log::test]
    #[should_panic(expected = "workflow command")]
    fn a_failing_workflow_rejects_a_line_with_a_later_line_the_runner_reads_as_a_command() {
        failing_workflow("contract-failing", "Failed.\n  ##[group]here");
    }

    #[test_log::test]
    #[should_panic(expected = "NUL")]
    fn a_failing_workflow_rejects_a_line_holding_nul() {
        failing_workflow("contract-failing", "Fai\0led.");
    }

    #[test_log::test]
    #[should_panic(expected = "GitHub evaluates")]
    fn a_failing_workflow_rejects_a_name_holding_an_expression() {
        failing_workflow("contract-${{ github.sha }}", "Failed.");
    }

    #[test_log::test]
    #[should_panic(expected = "holds the line whole")]
    fn a_failing_workflow_rejects_a_line_its_text_holds_whole() {
        failing_workflow("contract-failing", "exit 1");
    }

    #[test_log::test]
    #[should_panic(expected = "holds the line whole")]
    fn a_failing_workflow_rejects_a_line_its_name_holds_whole() {
        failing_workflow("contract-failing-printed", "printed");
    }
}

#![allow(
    clippy::items_after_statements,
    reason = "`test_log::test` puts its setup before each test's body, so a `use` at the top of a test comes after a statement the test never wrote"
)]

mod benchmark_runs;
mod benchmarks;
mod board;
mod capture;
mod environment;
mod frame;
mod item;
mod look;
mod mcp;
mod oauth;
mod people;
mod run;
mod runs;
mod script;
mod serving;
mod shell;
mod sign_in;
mod task;
mod theme;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use http_body_util::BodyExt as _;
use linewright_core::access::Role;
use linewright_core::api::Sources;
use linewright_core::clock::Clock;
use linewright_core::testing::*;
use linewright_core::webhook::{Listener, Pending};
use scraper::{ElementRef, Html, Selector};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt as _;

/// `serve` polling hourly, so its view holds still but for deliveries, and
/// its router driven in-process.
struct Web {
    serving: Serving,
    clock: std::sync::Arc<FakeClock>,
    /// A manager's browser.
    cookie: String,
    listener: Listener,
    router: Router,
    stopping: CancellationToken,
    store: std::sync::Arc<linewright_core::store::local::LocalStore>,
    _dir: tempfile::TempDir,
}

/// The work directory of `REPO` under `dir`, where its runs keep their
/// records.
fn work_dir(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("work").join(REPO)
}

/// What `serve` answers from, over `served` and `polling`, with webhooks
/// off, and the runs of the database of the work directory, which it makes.
async fn sources(
    dir: &tempfile::TempDir,
    clock: &std::sync::Arc<FakeClock>,
    since: linewright_core::domain::Timestamp,
    served: tokio::sync::watch::Receiver<Option<linewright_core::api::Served>>,
    polling: tokio::sync::watch::Receiver<Option<linewright_core::status::Polling>>,
) -> Sources {
    let runs = runs_in(&work_dir(dir)).await;
    let (clock, base) = (clock.clone(), dir.path().join("work"));
    Sources {
        serving: linewright_core::status::Serving { since, max_runs: 4 },
        served,
        polling,
        deliveries: None,
        clock,
        work_dir: linewright_core::runs::RepoWorkDir {
            base,
            repo: REPO.parse().unwrap(),
        },
        runs,
        ends: linewright_core::ending::Ends::new(),
        environment: linewright_core::api::EnvironmentLink::default(),
        benchmark_runs: linewright_core::api::BenchmarkRunsLink::default(),
        failed_runs: linewright_core::api::FailedRunsLink::default(),
        exiting: linewright_core::winding_up::WindingUp::new(std::sync::Arc::new(FakeClock::new()))
            .exiting(),
    }
}

impl Web {
    /// `serve` polling every `poll_interval`, without waiting for its first
    /// poll.
    async fn polling(world: World, poll_interval: Duration) -> Web {
        let World {
            clock,
            factory,
            dir,
            store,
            ..
        } = world;
        let since = clock.now();
        let pending = Pending::default();
        let listener = Listener::bind(&webhooks("127.0.0.1:0"), pending.clone(), clock.clone())
            .await
            .unwrap();
        let serving = Serving::start(factory, poll_interval, pending);
        let stopping = CancellationToken::new();
        let sources = Sources {
            deliveries: Some(listener.tally()),
            environment: serving.environment.clone(),
            failed_runs: serving.failed_runs.clone(),
            ..sources(
                &dir,
                &clock,
                since,
                serving.served.clone(),
                serving.polling.clone(),
            )
            .await
        };
        let cookie = signed_in_as(&sources, Role::Manager, MANAGER).await;
        let router = linewright_web::router(sources, &ui(), stopping.clone());
        Web {
            clock,
            serving,
            cookie,
            listener,
            router,
            stopping,
            store,
            _dir: dir,
        }
    }

    async fn stop(self) {
        self.stopping.cancel();
        self.serving.stop().await;
        self.listener.stop().await;
    }

    /// The page at `path` once it is `shown`, looked at again each time its
    /// stream of events sends a change.
    async fn eventually_page(&self, path: &str, shown: impl Fn(&Html) -> bool) -> Html {
        let mut events = stream(self, &format!("/events{path}")).await;
        loop {
            let html = self.page(path).await;
            if shown(&html) {
                return html;
            }
            events.recv().await.expect("the page's events go on");
        }
    }
}

impl Routed for Web {
    fn router(&self) -> &Router {
        &self.router
    }

    fn clock(&self) -> &std::sync::Arc<FakeClock> {
        &self.clock
    }

    fn cookie(&self) -> &str {
        &self.cookie
    }
}

/// The web UI's router driven in-process over a view built by hand over a
/// local store, with no factory and no poll.
struct Pages {
    router: Router,
    clock: std::sync::Arc<FakeClock>,
    /// A manager's browser.
    cookie: String,
    sources: Sources,
    served: tokio::sync::watch::Sender<Option<linewright_core::api::Served>>,
    /// Set by [`Pages::with_deliveries`].
    listener: Option<Listener>,
    store: std::sync::Arc<linewright_core::store::local::LocalStore>,
    stopping: CancellationToken,
    dir: tempfile::TempDir,
}

/// The files of the pipeline that [`Pages::with_pipeline`] holds, by their
/// paths under `.linewright/`: the agent stages `triage`, then `implement`,
/// of one worker.
const PIPELINE_FILES: [(&str, &str); 5] = [
    (
        "pipeline.yaml",
        "workers:
  agent: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: triage
stages:
  triage:
    worker: agent
    prompt: prompts/triage.md
    result: results/triage.schema.json
    next:
      triaged:
        then: implement
  implement:
    worker: agent
    prompt: prompts/implement.md
    result: results/implement.schema.json
    next:
      done:
        then: end
",
    ),
    ("prompts/triage.md", "Triage the issue.\n\n{{item}}\n"),
    ("prompts/implement.md", "Implement the issue.\n\n{{item}}\n"),
    (
        "results/triage.schema.json",
        r#"{"$schema": "http://json-schema.org/draft-07/schema#", "type": "object", "properties": {"outcome": {"const": "triaged"}}, "required": ["outcome"]}"#,
    ),
    (
        "results/implement.schema.json",
        r#"{"$schema": "http://json-schema.org/draft-07/schema#", "type": "object", "properties": {"outcome": {"const": "done"}}, "required": ["outcome"]}"#,
    ),
];

/// The session settings of the whole pipeline in [`Pages`]: the model
/// `claude-sonnet-5-5`, effort medium, and a session timeout of 6 hours.
fn pipeline_settings() -> linewright_core::work_settings::Partial {
    linewright_core::work_settings::Partial {
        model: Some(model("claude-sonnet-5-5")),
        effort: Some(linewright_core::work_settings::Effort::Medium),
        session_timeout: Some(std::time::Duration::from_hours(6)),
    }
}

impl Pages {
    /// The pages of `view`, as `serve` shows them once a poll has made it.
    async fn of(view: linewright_core::status::View) -> Pages {
        Pages::over(view, false).await
    }

    /// [`Pages::of`]'s, with webhooks on: a bare webhook listener, that
    /// nothing takes the deliveries of, tallies them for the pages.
    async fn with_deliveries(view: linewright_core::status::View) -> Pages {
        Pages::over(view, true).await
    }

    async fn over(view: linewright_core::status::View, deliveries: bool) -> Pages {
        let dir = tempfile::tempdir().unwrap();
        let clock = std::sync::Arc::new(FakeClock::new());
        let store = std::sync::Arc::new(
            local_store(
                &dir.path().join("store"),
                &Repository::default(),
                clock.clone(),
            )
            .await,
        );
        let listener = if deliveries {
            let listener =
                Listener::bind(&webhooks("127.0.0.1:0"), Pending::default(), clock.clone())
                    .await
                    .unwrap();
            Some(listener)
        } else {
            None
        };
        let polling = linewright_core::status::Polling {
            next: view.polls.next,
            failed: None,
        };
        let served = Some(linewright_core::api::Served::new(
            view,
            store.clone(),
            linewright_core::redaction::Redaction::default(),
            pipeline_settings(),
        ));
        let (served, served_receiver) = tokio::sync::watch::channel(served);
        let (_, polling) = tokio::sync::watch::channel(Some(polling));
        let since = clock.now();
        let sources = Sources {
            deliveries: listener.as_ref().map(Listener::tally),
            ..sources(&dir, &clock, since, served_receiver, polling).await
        };
        let stopping = CancellationToken::new();
        let router = linewright_web::router(sources.clone(), &ui(), stopping.clone());
        let cookie = signed_in_as(&sources, Role::Manager, MANAGER).await;
        Pages {
            router,
            clock,
            cookie,
            sources,
            served,
            listener,
            store,
            stopping,
            dir,
        }
    }

    /// These pages, their store holding a new issue titled `title`, opened by
    /// the maintainer.
    fn holding(self, title: &str) -> Pages {
        self.store
            .open_issue("maintainer", title, "Please.", &["ready-for-human"]);
        self
    }

    /// The webhook listener of [`Pages::with_deliveries`].
    fn deliveries(&self) -> &Listener {
        self.listener.as_ref().expect("webhooks on")
    }

    /// Publishes `view` as the next one `serve` shows, as a poll would.
    fn publish(&self, view: linewright_core::status::View) {
        self.publish_with_settings(view, pipeline_settings());
    }

    /// Publishes `view` as [`Pages::publish`] does, the whole pipeline's
    /// session settings being `settings`.
    fn publish_with_settings(
        &self,
        view: linewright_core::status::View,
        settings: linewright_core::work_settings::Partial,
    ) {
        let files = self
            .served
            .borrow()
            .as_ref()
            .and_then(|served| served.files().cloned());
        let served = linewright_core::api::Served::new(
            view,
            self.store.clone(),
            linewright_core::redaction::Redaction::default(),
            settings,
        )
        .with_files(files);
        self.served.send_replace(Some(served));
    }

    /// These pages, their store holding [`PIPELINE_FILES`] on its default
    /// branch, which `serve` last could use.
    async fn with_pipeline(self) -> Pages {
        self.with_pipeline_files(&PIPELINE_FILES).await
    }

    /// These pages, their store holding `pipeline_files`, by their paths
    /// under `.linewright/`, on its default branch, which `serve` last could
    /// use.
    async fn with_pipeline_files(self, pipeline_files: &[(&str, &str)]) -> Pages {
        let files: Vec<(String, &str)> = pipeline_files
            .iter()
            .map(|(path, text)| (format!(".linewright/{path}"), *text))
            .collect();
        let committed: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, text)| (path.as_str(), *text))
            .collect();
        self.store
            .commit("maintainer", "main", &committed, "Add the pipeline")
            .await
            .unwrap();
        let read = linewright_core::pipeline::FilesRead::new(
            pipeline_files
                .iter()
                .map(|(path, text)| (path.to_string(), text.as_bytes().to_vec())),
        );
        let checked = linewright_core::pipeline::check(&read, None)
            .unwrap_or_else(|problems| panic!("the pipeline: {problems:?}"));
        self.served.send_modify(|served| {
            *served = served
                .take()
                .map(|served| served.with_files(Some(std::sync::Arc::new(checked))));
        });
        self
    }

    /// The web UI listening on a port of its own, at [`public_url`].
    async fn listen(&self) -> linewright_core::serving::UiListener {
        linewright_core::serving::UiListener::bind(
            &ui_on("127.0.0.1:0"),
            self.sources.clone(),
            linewright_web::router,
        )
        .await
        .unwrap()
    }

    /// The pages' router, at the public URL `url`.
    fn at(&self, url: &str) -> Router {
        let ui = linewright_core::config::Ui {
            public_url: linewright_core::host::PublicUrl::parse(url).unwrap(),
            ..ui()
        };
        linewright_web::router(self.sources.clone(), &ui, self.stopping.clone())
    }

    /// The pages' router where the `manager` setting names `manager`, asked
    /// from the manager's browser.
    fn with_manager(&self, manager: &str) -> Asked {
        let ui = ui();
        let manager = linewright_core::access::people::ManagerName::parse(manager, &ui.providers)
            .unwrap_or_else(|e| panic!("{manager}: {e:?}"));
        let ui = linewright_core::config::Ui {
            manager: Some(manager),
            ..ui
        };
        Asked {
            router: linewright_web::router(self.sources.clone(), &ui, self.stopping.clone()),
            clock: self.clock.clone(),
            cookie: self.cookie.clone(),
        }
    }

    /// The pages' router, asked from the manager's browser, over a `serve`
    /// that answers each request to resume or discard a failed run as
    /// `answer` says.
    fn with_serve_answering(
        &self,
        answer: impl Fn(
            linewright_core::runs::RunId,
            linewright_core::api::FailedRunAct,
        ) -> Result<(), linewright_core::factory::NotDone>
        + Send
        + 'static,
    ) -> Asked {
        let (publish, links) = linewright_core::api::Publish::new();
        tokio::spawn(async move {
            let mut asked = publish.failed_runs.asked.lock().await;
            while let Some(request) = asked.recv().await {
                let _ = request.reply.send(answer(request.run, request.act));
            }
        });
        let sources = Sources {
            failed_runs: links.failed_runs,
            ..self.sources.clone()
        };
        Asked {
            router: linewright_web::router(sources, &ui(), self.stopping.clone()),
            clock: self.clock.clone(),
            cookie: self.cookie.clone(),
        }
    }

    /// Keeps the run `record`, in the form of a run's record file, as its
    /// run would have kept it.
    async fn record(&self, record: &serde_json::Value) {
        keep_record(&work_dir(&self.dir), record).await;
    }

    /// Keeps `input` as the input the run `id` recorded at its start and
    /// as its first stage started, with [`labeled_event`] as its event where
    /// it gives none.
    async fn input(&self, id: &str, input: &serde_json::Value) {
        let mut input = input.clone();
        if let Some(fields) = input.as_object_mut() {
            fields
                .entry("event")
                .or_insert_with(linewright_core::testing::labeled_event);
        }
        keep_input(&work_dir(&self.dir), id, &input).await;
        keep_stage_input(&work_dir(&self.dir), id, 1, &input).await;
    }

    /// Writes each of `files`, a path under the work directory and what it
    /// holds, as runs leave them there.
    fn write(&self, files: &[(&str, &str)]) {
        write_files(&work_dir(&self.dir), files);
    }

    /// Adds `text` to the end of `path` under the work directory, as a
    /// session adds to its output while it runs.
    fn append(&self, path: &str, text: &str) {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(self.path(path))
            .unwrap();
        std::io::Write::write_all(&mut file, text.as_bytes()).unwrap();
    }

    /// The work directory's path of `path`.
    fn path(&self, path: &str) -> std::path::PathBuf {
        work_dir(&self.dir).join(path)
    }
}

impl Routed for Pages {
    fn router(&self) -> &Router {
        &self.router
    }

    fn clock(&self) -> &std::sync::Arc<FakeClock> {
        &self.clock
    }

    fn cookie(&self) -> &str {
        &self.cookie
    }
}

impl Pages {
    /// The pages as a browser signed in as a viewer sees them.
    async fn as_viewer(&self) -> AsRole<'_> {
        self.as_role(Role::Viewer, "Vera Viewer").await
    }

    /// The pages as a browser signed in as a contributor sees them.
    async fn as_contributor(&self) -> AsRole<'_> {
        self.as_role(Role::Contributor, "Carl Contributor").await
    }

    async fn as_role(&self, role: Role, name: &str) -> AsRole<'_> {
        AsRole {
            router: &self.router,
            clock: &self.clock,
            cookie: signed_in_as(&self.sources, role, name).await,
        }
    }
}

/// The name of the manager whose browser the tests ask from, but where they
/// say otherwise.
const MANAGER: &str = "Ada Lovelace";

/// A router asked by a browser of its own.
struct AsRole<'a> {
    router: &'a Router,
    clock: &'a std::sync::Arc<FakeClock>,
    cookie: String,
}

impl Routed for AsRole<'_> {
    fn router(&self) -> &Router {
        self.router
    }

    fn clock(&self) -> &std::sync::Arc<FakeClock> {
        self.clock
    }

    fn cookie(&self) -> &str {
        &self.cookie
    }
}

/// A router of its own, asked by a browser.
struct Asked {
    router: Router,
    clock: std::sync::Arc<FakeClock>,
    cookie: String,
}

impl Routed for Asked {
    fn router(&self) -> &Router {
        &self.router
    }

    fn clock(&self) -> &std::sync::Arc<FakeClock> {
        &self.clock
    }

    fn cookie(&self) -> &str {
        &self.cookie
    }
}

impl Drop for Pages {
    /// Ends the event streams.
    fn drop(&mut self) {
        self.stopping.cancel();
    }
}

/// What answers the web UI's requests in-process.
trait Routed {
    fn router(&self) -> &Router;

    /// The clock the router's pages keep time by.
    fn clock(&self) -> &std::sync::Arc<FakeClock>;

    /// The `Cookie` of the browser that asks: signed in.
    fn cookie(&self) -> &str;

    async fn response(&self, path: &str) -> axum::response::Response {
        routed_with_cookie(
            self.router(),
            hyper::Method::GET,
            Some(UI_HOST),
            path,
            self.cookie(),
        )
        .await
    }

    async fn get(&self, path: &str) -> (u16, String) {
        status_and_body(self.response(path).await).await
    }

    async fn page(&self, path: &str) -> Html {
        let (status, body) = self.get(path).await;
        assert_eq!(status, 200, "{body}");
        Html::parse_document(&body)
    }
}

/// The page at `path` of `web` as a browser holding the cookies `cookie`
/// asks for it, whatever its status.
async fn page_with_cookie<W: Routed>(web: &W, path: &str, cookie: &str) -> Html {
    answer_with_cookie(web, path, cookie).await.2
}

/// As [`page_with_cookie`], with the status and the headers of the answer
/// too.
async fn answer_with_cookie<W: Routed>(
    web: &W,
    path: &str,
    cookie: &str,
) -> (u16, axum::http::HeaderMap, Html) {
    let request = axum::http::Request::builder()
        .uri(path)
        .header("Host", UI_HOST)
        .header("Cookie", format!("{}; {cookie}", web.cookie()))
        .body(Body::empty())
        .unwrap_or_else(|e| panic!("building the request: {e}"));
    let router = web.router().clone();
    let Ok(response) = router.oneshot(request).await;
    let answered = response.headers().clone();
    let (status, body) = status_and_body(response).await;
    (status, answered, Html::parse_document(&body))
}

/// A web UI's own page's request.
const SAME_ORIGIN: (&str, &str) = ("sec-fetch-site", "same-origin");

/// Another site's request.
const CROSS_SITE: (&str, &str) = ("sec-fetch-site", "cross-site");

/// Posts the form `fields` to `path` with `headers` besides its `Host`, as
/// a browser does: the status and the fragment it answers with.
async fn post<W: Routed>(
    web: &W,
    path: &str,
    headers: &[(&str, &str)],
    fields: &[(&str, &str)],
) -> (u16, Html) {
    let (status, _, html) = post_answer(web, path, headers, fields).await;
    (status, html)
}

/// As [`post`], with the headers of the answer too.
async fn post_answer<W: Routed>(
    web: &W,
    path: &str,
    headers: &[(&str, &str)],
    fields: &[(&str, &str)],
) -> (u16, axum::http::HeaderMap, Html) {
    let mut form = form_urlencoded::Serializer::new(String::new());
    for (name, value) in fields {
        form.append_pair(name, value);
    }
    let mut request = axum::http::Request::builder()
        .method(hyper::Method::POST)
        .uri(path)
        .header("Host", format!("{UI_HOST}:8080"))
        .header("Cookie", web.cookie())
        .header("Content-Type", "application/x-www-form-urlencoded");
    for (header, value) in headers {
        request = request.header(*header, *value);
    }
    let request = request
        .body(Body::from(form.finish()))
        .unwrap_or_else(|e| panic!("building the request: {e}"));
    let router = web.router().clone();
    let Ok(response) = router.oneshot(request).await;
    let answered = response.headers().clone();
    let (status, body) = status_and_body(response).await;
    (status, answered, Html::parse_fragment(&body))
}

/// What a fragment says, as a reader reads it.
fn said(html: &Html) -> String {
    let alerts = select(html, ".alert");
    assert_eq!(alerts.len(), 1, "not one thing said");
    text(alerts[0])
}

/// The tasks under `pages`' work directory, by name.
fn tasks(pages: &Pages) -> Vec<String> {
    match std::fs::read_dir(pages.path("tasks")) {
        Ok(entries) => {
            let mut names: Vec<String> = entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => panic!("reading the tasks: {e}"),
    }
}

/// The rows of the table `table` on `html`, each its cells' text.
fn rows(html: &Html, table: &str) -> Vec<Vec<String>> {
    select(html, &format!("{table} tbody tr"))
        .into_iter()
        .map(|row| select_in(row, "th, td").into_iter().map(text).collect())
        .collect()
}

fn select<'a>(html: &'a Html, selector: &str) -> Vec<ElementRef<'a>> {
    html.select(&Selector::parse(selector).unwrap()).collect()
}

/// What `selector` selects in `element`.
fn select_in<'a>(element: ElementRef<'a>, selector: &str) -> Vec<ElementRef<'a>> {
    element
        .select(&Selector::parse(selector).unwrap())
        .collect()
}

/// A confirmation as a reader meets it: the label of the button that asks, the
/// question, the label of the button that turns it down, and where going ahead
/// posts and what.
#[derive(Debug, PartialEq, Eq)]
struct Confirmation {
    asking: String,
    question: String,
    turn_down: String,
    action: String,
    fields: Vec<(String, String)>,
}

/// Each confirmation on the page, by the button that asks, but for the
/// buttons that open a "New" dialog or the capture's; checking that the button opens its dialog
/// as a modal with no request, that the dialog is named by its question,
/// that focus starts on turning it down, that going ahead says what came of
/// it in the shell's feedback slot, and that the button that goes ahead has
/// the asking button's label.
fn confirmations(html: &Html) -> Vec<Confirmation> {
    let mut confirmations = vec![];
    for asking in select(html, "button[command=show-modal]") {
        assert_eq!(asking.attr("type"), Some("button"), "{}", asking.html());
        let id = asking.attr("commandfor").expect("the dialog it opens");
        let dialogs = select(html, &format!("[id='{id}']"));
        assert_eq!(dialogs.len(), 1, "one element {id}");
        let dialog = dialogs[0];
        if !select_in(dialog, "form[data-new], form.capture").is_empty() {
            continue;
        }
        assert_eq!(dialog.value().name(), "dialog", "{}", dialog.html());
        assert!(has_classes(dialog, &["modal"]), "{}", dialog.html());
        let question = dialog.attr("aria-labelledby").expect("its question");
        let questions = select(html, &format!("[id='{question}']"));
        assert_eq!(questions.len(), 1, "one element {question}");
        let turn_down = select_in(dialog, "form[method=dialog] button");
        assert_eq!(turn_down.len(), 1, "{}", dialog.html());
        assert!(turn_down[0].attr("autofocus").is_some());
        let ahead = select_in(dialog, "form[hx-post]");
        assert_eq!(ahead.len(), 1, "{}", dialog.html());
        let action = ahead[0].attr("hx-post").unwrap().to_string();
        assert_eq!(ahead[0].attr("action"), Some(action.as_str()));
        assert_eq!(ahead[0].attr("hx-target"), Some("#made"), "{action}");
        assert_eq!(ahead[0].attr("hx-swap"), Some("innerHTML"), "{action}");
        let submit = select_in(ahead[0], "button[type=submit]");
        assert_eq!(submit.len(), 1, "{}", dialog.html());
        let asking = text(asking);
        assert_eq!(text(submit[0]), asking);
        let mut fields = vec![];
        for input in select_in(ahead[0], "input[type=hidden]") {
            fields.push((
                input.attr("name").unwrap().to_string(),
                input.attr("value").unwrap().to_string(),
            ));
        }
        confirmations.push(Confirmation {
            asking,
            question: text(questions[0]),
            turn_down: text(turn_down[0]),
            action,
            fields,
        });
    }
    confirmations
}

/// The facts in the `stats` of `section` on `html`, each its `stat-title` and
/// its `stat-value`.
fn stats(html: &Html, section: &str) -> Vec<(String, String)> {
    select(html, &format!("{section} .stats > .stat"))
        .into_iter()
        .map(|stat| {
            (
                text(select_in(stat, ".stat-title")[0]),
                text(select_in(stat, ".stat-value")[0]),
            )
        })
        .collect()
}

/// Where each of `links` goes.
fn hrefs(links: Vec<ElementRef>) -> Vec<String> {
    links
        .into_iter()
        .filter_map(|a| a.attr("href"))
        .map(str::to_string)
        .collect()
}

/// Whether `element` has every one of `classes`.
fn has_classes(element: ElementRef, classes: &[&str]) -> bool {
    classes.iter().all(|class| {
        element
            .value()
            .has_class(class, scraper::CaseSensitivity::CaseSensitive)
    })
}

/// Asserts that `selector` selects something in `html`, all of it in
/// secondary text, `text-base-content/60`, and in no other translucent text
/// colour.
fn assert_in_secondary_text(html: &Html, selector: &str) {
    let selected = select(html, selector);
    assert!(!selected.is_empty(), "{selector}");
    for element in selected {
        assert!(
            has_classes(element, &["text-base-content/60"])
                && element
                    .value()
                    .classes()
                    .filter(|class| class.starts_with("text-") && class.contains('/'))
                    .count()
                    == 1,
            "{}",
            element.html()
        );
    }
}

/// The classes of `element` that start with any of `prefixes`, sorted.
fn classes_starting_with<'a>(element: ElementRef<'a>, prefixes: &[&str]) -> Vec<&'a str> {
    let mut classes: Vec<&str> = element
        .value()
        .classes()
        .filter(|class| prefixes.iter().any(|prefix| class.starts_with(prefix)))
        .collect();
    classes.sort_unstable();
    classes
}

/// Asserts that every part of the transcript on `html` that it shows is
/// drawn in its classes: a session's heading, its settings, its entries and
/// their lines, what an entry opens to, a sub-agent's work and its count, and
/// thinking.
fn assert_transcript_drawn_as_the_spec_says(html: &Html) {
    let headings = select(html, "#transcript .session > h2");
    assert_ne!(headings.len(), 0, "{}", html.html());
    for heading in headings {
        assert!(
            has_classes(
                heading,
                &["font-semibold", "mt-4", "in-[.session:first-child]:mt-0"]
            ),
            "{}",
            heading.html()
        );
    }
    for settings in select(html, "#transcript .session > .settings") {
        assert!(has_classes(settings, &["text-sm"]), "{}", settings.html());
    }
    for entries in select(html, "#transcript .session > ol.entries") {
        assert!(
            has_classes(entries, &["font-mono", "text-sm"]),
            "{}",
            entries.html()
        );
    }
    for line in select(html, "#transcript .line") {
        assert_eq!(
            classes_starting_with(line, &["hover:", "focus-visible:"]),
            [
                "focus-visible:bg-base-content/10",
                "hover:bg-base-content/10"
            ],
            "{}",
            line.html()
        );
    }
    for block in select(
        html,
        "#transcript pre, #transcript .prompt, #transcript .thinking",
    ) {
        assert!(
            has_classes(
                block,
                &[
                    "bg-base-200",
                    "rounded-box",
                    "px-3",
                    "py-2",
                    "max-h-[30rem]",
                    "overflow-auto",
                    "whitespace-pre-wrap",
                ]
            ),
            "{}",
            block.html()
        );
    }
    for work in select(html, "#transcript .entry ol.entries") {
        assert!(
            has_classes(work, &["border-s-2", "border-base-content/10"]),
            "{}",
            work.html()
        );
    }
    for count in select(html, "#transcript .count") {
        assert_eq!(
            classes_starting_with(count, &["badge"]),
            ["badge", "badge-sm"],
            "{}",
            count.html()
        );
    }
}

/// The links of `holder`, in order, each as its text and where it leads:
/// for an item, its title to its Item, then its number to GitHub.
fn links_in(holder: ElementRef) -> Vec<(String, String)> {
    select_in(holder, "a")
        .into_iter()
        .map(|a| (text(a), a.attr("href").unwrap_or_default().to_string()))
        .collect()
}

/// Whether `element` has none of `classes`.
fn lacks_classes(element: ElementRef, classes: &[&str]) -> bool {
    !classes.iter().any(|class| has_classes(element, &[class]))
}

/// The path of the event stream the page connects to.
fn events_path(html: &Html) -> Option<&str> {
    select(html, "#stream")[0].attr("hx-sse:connect")
}

/// The text a reader sees, with its spacing, and its code in backticks, as
/// the commands print them.
fn text(element: ElementRef) -> String {
    fn gather(element: ElementRef, into: &mut String) {
        for child in element.children() {
            if let Some(text) = child.value().as_text() {
                into.push_str(text);
            } else if let Some(child) = ElementRef::wrap(child) {
                let code = child.value().name() == "code";
                if code {
                    into.push('`');
                }
                gather(child, into);
                if code {
                    into.push('`');
                }
            }
        }
    }
    let mut text = String::new();
    gather(element, &mut text);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The view `serve` holds after a poll, with nothing in it but the time.
fn a_ticket() -> linewright_core::status::View {
    view()
}

/// A world holding #1, "Do the thing".
async fn with_ticket() -> World {
    let world = World::new().await;
    world.store.open_issue(
        "maintainer",
        "Do the thing",
        "Please.",
        &["ready-for-human"],
    );
    world
}

/// An icon of a status.
const STATUS_ICON: &str = "svg:is([data-icon=check-circle], [data-icon=x-circle], [data-icon=hand-raised], [data-icon=arrow-path], [data-icon=pause-circle], [data-icon=no-symbol])";

/// A status as a status text shows it, by its icon alone: the icon's colour,
/// such as `error`, and the status it reads as, such as `failed`.
#[derive(Debug, PartialEq, Eq)]
struct StatusShown {
    tone: String,
    reads_as: String,
}

/// The status that the status text `status_text` shows, read from its icon.
/// It draws one icon and no dot.
fn status_shown(status_text: ElementRef) -> StatusShown {
    assert_eq!(
        select_in(status_text, ".status").len(),
        0,
        "a status text draws no dot: {}",
        status_text.html()
    );
    let icons = select_in(status_text, &format!(":scope > {STATUS_ICON}"));
    assert_eq!(icons.len(), 1, "{}", status_text.html());
    let icon = icons[0];
    StatusShown {
        tone: icon
            .value()
            .classes()
            .find_map(|class| class.strip_prefix("text-"))
            .unwrap_or_else(|| panic!("an icon with no colour: {}", icon.html()))
            .to_string(),
        reads_as: icon
            .attr("aria-label")
            .unwrap_or_else(|| panic!("an icon with no name: {}", icon.html()))
            .to_string(),
    }
}

/// Each status's icon beside the words it stands for, in its parent.
fn assert_no_status_by_colour_alone(html: &Html) {
    for icon in select(html, STATUS_ICON) {
        let parent = ElementRef::wrap(icon.parent().unwrap()).unwrap();
        assert!(
            !text(parent).is_empty(),
            "an icon without words: {}",
            icon.html()
        );
    }
}

/// A badge within `within` holds no reason or detail, here no words at all.
fn assert_badges_hold_no_words(html: &Html, within: &str) {
    for badge in select(html, &format!("{within} .badge")) {
        assert_eq!(text(badge), "", "{}", badge.html());
    }
}

/// The events of a page's stream, read as its reader would, its clock
/// moving on while the stream waits to look for what changed.
struct Events {
    received: tokio::sync::mpsc::UnboundedReceiver<String>,
    clock: std::sync::Arc<FakeClock>,
}

impl Events {
    /// The data of the next event the stream sends, or `None` once it has
    /// ended. While it waits, each time a sleep on the clock begins that ends
    /// a second or less on, as the stream's sleep until its next look does,
    /// the clock moves on to its end; a longer sleep it leaves, so a stream
    /// that sleeps longer than a second waits for ever.
    async fn recv(&mut self) -> Option<String> {
        loop {
            tokio::select! {
                biased;
                event = self.received.recv() => return event,
                ends = self.clock.next_wait() => {
                    let left = ends.saturating_sub(self.clock.advanced());
                    if !left.is_zero() && left <= Duration::from_secs(1) {
                        self.clock.advance(chrono::TimeDelta::from_std(left).unwrap());
                    }
                }
            }
        }
    }
}

/// The data of each event the stream at `path` sends.
async fn stream(web: &impl Routed, path: &str) -> Events {
    let response = web.response(path).await;
    assert_eq!(response.status(), 200);
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let mut body = response.into_body();
    tokio::spawn(async move {
        let mut unread = String::new();
        while let Some(Ok(frame)) = body.frame().await {
            let Some(bytes) = frame.data_ref() else {
                continue;
            };
            unread.push_str(std::str::from_utf8(bytes).unwrap());
            while let Some(end) = unread.find("\n\n") {
                let block: String = unread.drain(..end + 2).collect();
                let data: Vec<&str> = block
                    .lines()
                    .filter_map(|line| line.strip_prefix("data: "))
                    .collect();
                if !data.is_empty() && sender.send(data.join("\n")).is_err() {
                    return;
                }
            }
        }
    });
    Events {
        received: receiver,
        clock: web.clock().clone(),
    }
}

/// The regions an event replaces, by id.
fn regions(event: &str) -> Vec<(String, Html)> {
    let html = Html::parse_fragment(event);
    select(&html, "hx-partial")
        .into_iter()
        .map(|partial| {
            (
                partial.attr("id").unwrap().to_string(),
                Html::parse_fragment(&partial.inner_html()),
            )
        })
        .collect()
}

/// The region `id` of `regions`.
fn region_of<'a>(regions: &'a [(String, Html)], id: &str) -> &'a Html {
    regions
        .iter()
        .find(|(region, _)| region == id)
        .map(|(_, html)| html)
        .unwrap_or_else(|| panic!("no {id}: {regions:?}"))
}

/// The column heads of the table of runs, as a reader reads them.
fn runs_heads(html: &Html) -> Vec<String> {
    select(html, "#runs thead th")
        .into_iter()
        .map(text)
        .collect()
}

/// Each row of the table of runs, cell by cell, as a reader reads them.
fn runs_shown(html: &Html) -> Vec<Vec<String>> {
    select(html, "#runs tbody tr")
        .into_iter()
        .map(|row| {
            row.select(&Selector::parse("td, th").unwrap())
                .map(text)
                .collect()
        })
        .collect()
}

/// The filters' names and values, a select's the value of its chosen
/// option.
fn filters(html: &Html) -> Vec<(&str, String)> {
    field_values(select(html, "form[data-filters] :is(input, select)"))
}

/// The names and values of `fields`, a select's the value of its chosen
/// option and a textarea's its text.
fn field_values(fields: Vec<ElementRef<'_>>) -> Vec<(&str, String)> {
    fields
        .into_iter()
        .map(|field| {
            let value = match field.value().name() {
                "select" => select_in(field, "option[selected]")
                    .into_iter()
                    .filter_map(|option| option.attr("value"))
                    .collect(),
                "textarea" => field.text().collect(),
                _ => field.attr("value").unwrap_or_default().to_string(),
            };
            (field.attr("name").expect("a field's name"), value)
        })
        .collect()
}

/// A making dialog's form as a reader meets it.
#[derive(Debug, PartialEq, Eq)]
struct MakingShown<'a> {
    /// The name and value of each field, as [`field_values`] gives them.
    values: Vec<(&'a str, String)>,
    /// The name of each field Linewright refused, with the reason under it.
    refused: Vec<(&'a str, String)>,
    /// The reason of a refusal of no field, above the buttons.
    whole: Option<String>,
}

/// What `form`, a making dialog's, shows. Each field is a `validator` in a
/// wrapper of its own with its `validator-hint`, a refused one marked
/// `aria-invalid` and described by its hint, and another's hint saying what
/// it says again once the reader edits a refused one; a refusal of no field
/// is the one `alert` before the buttons.
fn making_shown(form: &Html) -> MakingShown<'_> {
    let controls = select(
        form,
        "input[name]:not([type=hidden]), select[name], textarea[name]",
    );
    let mut refused = vec![];
    for control in &controls {
        let name = control.attr("name").unwrap();
        assert!(has_classes(*control, &["validator"]), "{}", control.html());
        let wrapper = ElementRef::wrap(control.parent().unwrap()).unwrap();
        assert_eq!(
            select_in(wrapper, ".validator").len(),
            1,
            "{}",
            wrapper.html()
        );
        let hints = select_in(wrapper, ".validator-hint");
        assert_eq!(hints.len(), 1, "{}", wrapper.html());
        let hint = hints[0];
        assert!(
            hint.prev_siblings().any(|sibling| sibling == **control),
            "the hint follows its field: {}",
            wrapper.html()
        );
        match control.attr("aria-invalid") {
            Some("true") => {
                assert_eq!(control.attr("aria-describedby"), hint.attr("id"));
                refused.push((name, text(hint)));
            }
            None => {
                assert_eq!(control.attr("aria-describedby"), None);
                assert_eq!(
                    Some(text(hint).as_str()),
                    hint.attr("data-unrefused-hint"),
                    "{}",
                    wrapper.html()
                );
            }
            Some(other) => panic!("aria-invalid={other:?} on {name}"),
        }
    }
    let alerts = select(form, ".alert");
    assert!(alerts.len() <= 1, "{}", form.html());
    let buttons = select(form, ".modal-action");
    if let (Some(alert), Some(buttons)) = (alerts.first(), buttons.first()) {
        assert!(
            alert.next_siblings().any(|sibling| sibling == **buttons),
            "the refusal of no field is above the buttons: {}",
            form.html()
        );
    }
    MakingShown {
        values: field_values(controls),
        refused,
        whole: alerts.first().map(|alert| text(*alert)),
    }
}

/// The fields of `form`, a making dialog's, that Linewright refused, by
/// name, each with the reason under it, and the reason above its buttons, if
/// any.
fn placed(form: &Html) -> (Vec<(&str, String)>, Option<String>) {
    let shown = making_shown(form);
    (shown.refused, shown.whole)
}

/// A table card as a reader reads it: the name at the left of its top, if it
/// shows one, the labels of the buttons at the right of its top, and the names
/// of the filters in the row under the top, each in order.
#[derive(Debug, PartialEq, Eq)]
struct TableCard {
    name: Option<String>,
    buttons: Vec<String>,
    filters: Vec<String>,
}

/// The table cards on `html`. A card's top, where it has one, comes first,
/// then its filters' row, if it has filters, then the rest.
fn table_cards(html: &Html) -> Vec<TableCard> {
    select(html, ".table-card")
        .into_iter()
        .map(|card| {
            let parts: Vec<&str> = card
                .children()
                .filter_map(ElementRef::wrap)
                .map(|part| {
                    let classes: Vec<&str> = part.value().classes().collect();
                    ["table-top", "table-filters"]
                        .into_iter()
                        .find(|kind| classes.contains(kind))
                        .unwrap_or("rest")
                })
                .collect();
            let mut ordered = parts.clone();
            ordered.sort_by_key(|part| match *part {
                "table-top" => 0,
                "table-filters" => 1,
                _ => 2,
            });
            assert_eq!(parts, ordered, "{}", card.html());
            let titles: Vec<String> = select_in(card, ":scope > .table-top > .card-title")
                .into_iter()
                .map(text)
                .collect();
            assert!(titles.len() <= 1, "{titles:?}");
            TableCard {
                name: titles.into_iter().next(),
                buttons: select_in(card, ":scope > .table-top button")
                    .into_iter()
                    .map(text)
                    .collect(),
                filters: select_in(card, ":scope > .table-filters [name]")
                    .into_iter()
                    .map(|field| field.attr("name").unwrap().to_string())
                    .collect(),
            }
        })
        .collect()
}

/// A table card showing `name`, with no buttons and the filters `filters`.
fn named_card(name: &str, filters: &[&str]) -> TableCard {
    TableCard {
        name: Some(name.to_string()),
        buttons: vec![],
        filters: filters.iter().map(ToString::to_string).collect(),
    }
}

/// A table card showing no name, with the buttons `buttons` and the filters
/// `filters`.
fn unnamed_card(buttons: &[&str], filters: &[&str]) -> TableCard {
    TableCard {
        name: None,
        buttons: buttons.iter().map(ToString::to_string).collect(),
        filters: filters.iter().map(ToString::to_string).collect(),
    }
}

/// The links at the ends of the rows of the table `table` on `html`, each as a
/// reader meets it: its text, its accessible name and where it goes.
fn views(html: &Html, table: &str) -> Vec<(String, String, String)> {
    select(
        html,
        &format!("{table} tbody tr > :last-child > a.row-view"),
    )
    .into_iter()
    .map(|link| {
        assert!(
            has_classes(link, &["btn", "btn-ghost", "btn-xs"]),
            "{}",
            link.html()
        );
        (
            text(link),
            link.attr("aria-label").unwrap_or_default().to_string(),
            link.attr("href").unwrap().to_string(),
        )
    })
    .collect()
}

/// How each cell of the table `table` on `html` aligns, its head row
/// first, "start" or "end" as its class says, and "none" for a cell that
/// says neither.
fn alignments(html: &Html, table: &str) -> Vec<Vec<&'static str>> {
    select(html, &format!("{table} tr"))
        .into_iter()
        .map(|row| {
            select_in(row, "th, td")
                .into_iter()
                .map(|cell| {
                    let classes: Vec<&str> = cell.value().classes().collect();
                    match (
                        classes.contains(&"text-left"),
                        classes.contains(&"text-right"),
                    ) {
                        (true, false) => "start",
                        (false, true) => "end",
                        _ => "none",
                    }
                })
                .collect()
        })
        .collect()
}

/// Whether `rows` holds the run `id` with the outcome `outcome`.
fn has_run(rows: &[Vec<String>], outcome: &str, id: &str) -> bool {
    rows.iter()
        .any(|row| row.len() > 1 && row[0] == outcome && row[1] == id)
}

/// The classes of the elements `selector` matches.
fn classes<'a>(html: &'a Html, selector: &str) -> Vec<Vec<&'a str>> {
    select(html, selector)
        .into_iter()
        .map(|element| element.value().classes().collect())
        .collect()
}

/// Records the run `id`, #`item`'s triage, as started at `started_at` and
/// cancelled a minute later, before it started a session.
async fn record_cancelled(pages: &Pages, id: u64, item: u64, started_at: &str) {
    let ended_at = started_at
        .parse::<linewright_core::domain::Timestamp>()
        .unwrap()
        + chrono::TimeDelta::minutes(1);
    let record = serde_json::json!({
        "item": item,
        "stage": "triage",
        "id": id,
        "started_at": started_at,
        "outcome": "cancelled",
        "ended_at": ended_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "sessions": [],
    });
    pages.record(&record).await;
}

/// The pages under a table, as a reader meets them.
#[derive(Debug, PartialEq)]
struct PagesNav {
    label: String,
    /// Which rows show, of how many.
    showing: String,
    /// "Previous", the numbers, "…" and "Next" in order, the current page's
    /// number marked "*".
    items: Vec<PageLink>,
}

#[derive(Debug, PartialEq)]
struct PageLink {
    text: String,
    /// The page's address and its stream's, `None` where it is no link.
    to: Option<(String, String)>,
}

/// The page link or item `text` leading to `page` and its stream at `stream`.
fn page_link(text: &str, page: &str, stream: &str) -> PageLink {
    PageLink {
        text: text.into(),
        to: Some((page.into(), stream.into())),
    }
}

/// The page item `text` that is no link: a disabled end, or "…".
fn no_link(text: &str) -> PageLink {
    PageLink {
        text: text.into(),
        to: None,
    }
}

/// The pages under the table in `within` on `html`, if it has any. Each item
/// is a small button in a daisyUI `join`, and which rows show is in secondary
/// text.
fn pages_nav(html: &Html, within: &str) -> Option<PagesNav> {
    let navs = select(html, &format!("{within} nav.pages"));
    assert!(navs.len() <= 1, "{}", html.html());
    let nav = *navs.first()?;
    assert_in_secondary_text(html, &format!("{within} nav.pages .pages-showing"));
    let showing = select_in(nav, ".pages-showing");
    let items = select_in(nav, ".join > *")
        .into_iter()
        .map(|item| {
            assert!(
                has_classes(item, &["join-item", "btn", "btn-sm"]),
                "{}",
                item.html()
            );
            let current = item.attr("aria-current") == Some("page");
            PageLink {
                text: format!("{}{}", text(item), if current { "*" } else { "" }),
                to: (item.value().name() == "a").then(|| {
                    (
                        item.attr("href").unwrap().to_string(),
                        item.attr("data-stream").unwrap().to_string(),
                    )
                }),
            }
        })
        .collect();
    Some(PagesNav {
        label: nav.attr("aria-label").unwrap_or_default().to_string(),
        showing: text(showing[0]),
        items,
    })
}

/// The parts `holder` holds, its element children in order, each named
/// by what it is: an icon by its name, an item's title or number by its
/// link, the rest of a lane's head, or else its tag and its classes,
/// sorted.
fn parts(holder: ElementRef) -> Vec<String> {
    holder
        .children()
        .filter_map(ElementRef::wrap)
        .map(part_name)
        .collect()
}

/// What `part` is, as [`parts`] names it.
fn part_name(part: ElementRef) -> String {
    let element = part.value();
    let href = part.attr("href").unwrap_or_default();
    match element.name() {
        "svg" => format!("icon {}", part.attr("data-icon").unwrap_or_default()),
        "a" if href.starts_with("/items/") => "title".to_string(),
        "a" if href.starts_with("https://github.com/") => "number".to_string(),
        _ if has_classes(part, &["tail"]) => "rest".to_string(),
        name => {
            let mut classes: Vec<&str> = element.classes().collect();
            classes.sort_unstable();
            format!("{name}.{}", classes.join("."))
        }
    }
}

/// Asserts that no flex container in `html` holds words of its own beside
/// an element: a flex container makes them a flex item, which loses the
/// spaces at their edges, so words beside an icon or a link keep an
/// element of their own. `within` selects where to look.
fn assert_no_words_loose_in_a_flex(html: &Html, within: &str) {
    let holders: Vec<String> = within
        .split(',')
        .map(|scope| format!("{scope}:is(.flex, .inline-flex, .card-title), {scope} :is(.flex, .inline-flex, .card-title)"))
        .collect();
    for holder in select(html, &holders.join(", ")) {
        if holder.children().all(|child| child.value().is_text()) {
            continue;
        }
        for child in holder.children() {
            if let Some(words) = child.value().as_text() {
                assert!(
                    words.trim().is_empty(),
                    "{words:?} is loose in {}",
                    holder.html()
                );
            }
        }
    }
}

/// Asserts that `holder` names a read item by its title, then a space, then
/// its number, as one text that wraps between words: the two links and the
/// space between them in one element that is not flex, the number in
/// secondary text. Returns the element that holds them.
fn assert_title_then_number_as_one_text(holder: ElementRef) -> ElementRef {
    let shown = holder.html();
    let name = select_in(holder, ":has(> a[href^='/items/'])");
    assert_eq!(name.len(), 1, "{shown}");
    let name = name[0];
    assert!(
        lacks_classes(name, &["flex", "inline-flex", "card-title"]),
        "{shown}"
    );
    let children: Vec<String> = name
        .children()
        .map(|child| match ElementRef::wrap(child) {
            Some(element) => part_name(element),
            None => format!(
                "text {:?}",
                child.value().as_text().map_or("", |text| &**text)
            ),
        })
        .collect();
    assert_eq!(children, ["title", "text \" \"", "number"], "{shown}");
    let number = select_in(name, ":scope > a")[1];
    assert!(has_classes(number, &["text-base-content/60"]), "{shown}");
    name
}

/// Asserts that `holder` names a read item by its title, then its number,
/// `gap-1` apart, the number in secondary text and in the weight of the
/// text around it.
fn assert_title_then_number_gap_1_apart(holder: ElementRef) {
    let shown = holder.html();
    let name = select_in(holder, ":is(.flex, .inline-flex):has(> a[href^='/items/'])");
    assert_eq!(name.len(), 1, "{shown}");
    assert!(
        has_classes(name[0], &["gap-1", "items-baseline"]),
        "{shown}"
    );
    assert_eq!(parts(name[0]), ["title", "number"], "{shown}");
    let number = select_in(name[0], ":scope > a")[1];
    assert!(
        has_classes(number, &["text-base-content/60"]) && lacks_classes(number, &["font-normal"]),
        "{shown}"
    );
}

/// Pages over Linewright's work at noon on 2026-10-01: #1 "Invoices", the
/// maintainer's, which a run designed and cut into its sub-issues #2 "Bill
/// a customer", which a run implements, and #3 "Send an invoice", whose run
/// failed; and #4 "Export fails", alice's, closed as completed after its
/// run. With `require_label`, Linewright requires it.
async fn with_work(require_label: Option<&str>) -> Pages {
    use linewright_core::runs::Output;
    let pages = Pages::of(view()).await;
    let store = &pages.store;
    let invoices = store.open_issue("maintainer", "Invoices", "", &[]);
    let bill = store.open_issue(LINEWRIGHT, "Bill a customer", "", &[]);
    let send = store.open_issue(LINEWRIGHT, "Send an invoice", "", &[]);
    let export = store.open_issue("alice", "Export fails", "", &[]);
    store.add_sub_issue_as(LINEWRIGHT, invoices, bill).unwrap();
    store.add_sub_issue_as(LINEWRIGHT, invoices, send).unwrap();
    store.close_issue_as_completed(export).unwrap();
    let runs = &pages.sources.runs;
    let now = pages.clock.now();
    let start = "2026-10-01T11:00:00Z";
    let design = linewright_core::testing::runs::begun(runs, Some(1), start).await;
    let visit = linewright_core::testing::runs::come_to(runs, design, "design", at(start))
        .await
        .unwrap();
    runs.stage_ended(
        design,
        visit,
        "cut",
        &[Output::Issue(2), Output::Issue(3)],
        None,
        at("2026-10-01T11:10:00Z"),
    )
    .await
    .unwrap();
    runs.done(design, at("2026-10-01T11:10:00Z")).await.unwrap();
    let implement = linewright_core::testing::runs::begun(runs, Some(2), start).await;
    linewright_core::testing::runs::come_to(
        runs,
        implement,
        "implement",
        at("2026-10-01T11:48:00Z"),
    )
    .await
    .unwrap();
    let failing = linewright_core::testing::runs::begun(runs, Some(3), start).await;
    runs.fail(
        failing,
        &"it timed out after 30m",
        at("2026-10-01T11:30:00Z"),
    )
    .await
    .unwrap();
    let exporting = linewright_core::testing::runs::begun(runs, Some(4), start).await;
    runs.done(exporting, now).await.unwrap();
    let mut items = std::collections::BTreeMap::new();
    for number in [invoices, bill, send, export] {
        let read = linewright_core::store::Store::any_item(&**store, number)
            .await
            .unwrap()
            .unwrap();
        items.insert(number, linewright_core::board::ItemSeen::of(&read));
    }
    pages.publish(linewright_core::status::View {
        work: linewright_core::board::Work {
            items,
            require_label: require_label.map(str::to_string),
            ..work()
        },
        ..view()
    });
    pages
}

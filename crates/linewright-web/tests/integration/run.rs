use linewright_core::transcript::{
    MaintenanceStatus, StartedBy, StartedFrom, clone_ended, clone_started, maintenance_ended,
    maintenance_started, session_ended, session_started, turn_ended_marker, turn_marker,
    usage_limit_waited, usage_limit_waiting,
};
use serde_json::json;

use super::*;

/// Where #1's implementing session keeps its record.
const SESSION: &str = "sessions/issue-1/20261013T100908Z-implement";

/// How a session that ran with the operator's model, Linewright's own
/// effort and the operator's implementing prompt is kept in its run's
/// record, its own record in `dir`, a session of the worker `builder`.
fn ran(dir: &str) -> serde_json::Value {
    json!({
        "dir": dir,
        "worker": "builder",
        "model": "claude-opus-5-5",
        "effort": "medium",
        "layers": {
            "settings": {
                "model": "operator",
                "effort": "linewright",
                "session-timeout": "operator",
                "maintenance": "linewright",
                "session-env": "linewright",
                "session-pass-env": "linewright",
            },
            "briefs": {
                "prompts/follow-ups/result-error.md": "linewright",
                "prompts/implement.md": "operator",
            },
        },
    })
}

/// The output of a session whose maintenance command `command` started at
/// `start` and ended `seconds` later as `status`.
fn setting_up(start: &str, command: &str, status: MaintenanceStatus, seconds: f64) -> String {
    let start = at(start);
    let end =
        start + chrono::TimeDelta::from_std(std::time::Duration::from_secs_f64(seconds)).unwrap();
    format!(
        "{}\n{}\n",
        maintenance_started(start, command),
        maintenance_ended(end, status, seconds)
    )
}

/// #1, `Ship gh`, implemented in run 1 of one session, whose
/// transcript is the one recorded, with a sub-agent's work and a call that
/// failed.
pub(super) async fn implemented_as_recorded() -> Pages {
    implemented_after("", None).await
}

/// [`implemented_as_recorded`]'s, its session's output after `maintenance`, and
/// its maintenance command's output `maintenance_log`.
async fn implemented_after(maintenance: &str, maintenance_log: Option<&str>) -> Pages {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let mut session = ran(SESSION);
    session["worker"] = json!("implement");
    let record = json!({
        "item": 1,
        "stage": "implement",
        "id": 1,
        "started_at": "2026-10-13T10:09:00Z",
        "ended_at": "2026-10-13T10:13:00Z", "outcome": "done",
        "sessions": [session],
    });
    let output = [
        maintenance,
        linewright_core::testing::TURN_1,
        linewright_core::testing::TURN_2,
    ]
    .concat();
    let mut files = vec![
        (format!("{SESSION}/output.jsonl"), output),
        (
            format!("{SESSION}/brief.md"),
            "# Your task\n\nImplement the ticket below.\n".to_string(),
        ),
        (
            format!("{SESSION}/followup-1.md"),
            "The test's own follow-up, long enough that the run page cuts it short at the width \
             of one of its lines.\n"
                .to_string(),
        ),
    ];
    if let Some(log) = maintenance_log {
        files.push((format!("{SESSION}/setup.log"), log.to_string()));
    }
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    pages.write(&files);
    linewright_core::transcript::record_prompt_stage(
        &pages.path(SESSION),
        linewright_core::transcript::BRIEF,
        "implement",
    )
    .unwrap();
    pages.record(&record).await;
    pages
}

/// The run page's headers and entries in order, each entry as its line
/// with its text cut to `chars` characters, and with `io` its fold's input
/// and result too, as a reader reads them.
fn transcript_shown(html: &Html, chars: usize, io: bool) -> Vec<String> {
    select(html, "#heading h1, #transcript h2, #transcript .entry")
        .into_iter()
        .map(|shown| {
            if shown.value().name() == "h2" {
                return read_line(shown, usize::MAX);
            }
            if !shown.value().classes().any(|class| class == "entry") {
                return text(shown);
            }
            let line = line_of(shown, chars);
            if !io {
                return line;
            }
            let parts: Vec<String> = select_in(shown, ".io")
                .into_iter()
                .filter(|part| entry_of(*part) == Some(shown))
                .map(text)
                .collect();
            [vec![line], parts].concat().join(" ")
        })
        .collect()
}

/// The entry `element` is part of.
fn entry_of(element: ElementRef) -> Option<ElementRef> {
    element
        .ancestors()
        .filter_map(ElementRef::wrap)
        .find(|ancestor| ancestor.value().classes().any(|class| class == "entry"))
}

/// Each of `shown`, cut to its first `chars` characters.
fn cut(shown: &[String], chars: usize) -> Vec<String> {
    shown
        .iter()
        .map(|line| line.chars().take(chars).collect())
        .collect()
}

/// The own line of `entry`, as a reader reads it: its text cut to `chars`
/// characters, then, where it shows one, ` | ` and its duration, which
/// reads `since` its start while it ticks.
fn line_of(entry: ElementRef, chars: usize) -> String {
    let line = select_in(entry, ".line")
        .into_iter()
        .find(|line| entry_of(*line) == Some(entry))
        .expect("an entry has a line");
    read_line(line, chars)
}

/// `line` as [`line_of`] reads an entry's.
fn read_line(line: ElementRef, chars: usize) -> String {
    let said: String = text(select_in(line, ".text")[0])
        .chars()
        .take(chars)
        .collect();
    let durations = select_in(line, "time.duration");
    match durations.first() {
        None => said,
        Some(duration) => match duration.attr("data-since") {
            Some(since) => format!("{said} | since {since}"),
            None => format!("{said} | {}", text(*duration)),
        },
    }
}

/// The session's settings, as their line and the lines they open to, and
/// whether they start open.
fn settings_shown(html: &Html) -> (String, Vec<String>, bool) {
    let settings = select(html, "#s1 .settings > details");
    assert_eq!(settings.len(), 1, "one settings fold");
    let line = text(select_in(settings[0], "summary .ran")[0]);
    let layers = select_in(settings[0], ".layers li")
        .into_iter()
        .map(text)
        .collect();
    (line, layers, settings[0].attr("open").is_some())
}

#[test_log::test(tokio::test)]
async fn the_run_pages_session_settings_open_on_click_to_where_they_came_from_and_verbose_opens_them()
 {
    let pages = implemented_as_recorded().await;

    let html = pages.page("/runs/1").await;
    let verbose = pages.page("/runs/1?verbose=").await;

    let layers: Vec<String> = [
        "model: the operator's",
        "effort: Linewright's own",
        "session-timeout: the operator's",
        "session-env: Linewright's own",
        "session-pass-env: Linewright's own",
        "maintenance: Linewright's own",
    ]
    .map(String::from)
    .to_vec();
    let line = "Worker implement, model claude-opus-5-5, effort medium".to_string();
    assert_eq!(settings_shown(&html), (line.clone(), layers.clone(), false));
    assert_eq!(settings_shown(&verbose), (line, layers, true));
    let chevron = select(&html, "#s1 .settings > details > summary > .chevron");
    assert_eq!(chevron.len(), 1);
    let svgs = select_in(chevron[0], "svg");
    for svg in &svgs {
        assert!(has_classes(*svg, &["size-4"]), "{}", svg.html());
    }
    let icons: Vec<Option<&str>> = svgs.iter().map(|icon| icon.attr("data-icon")).collect();
    assert_eq!(icons, [Some("chevron-right"), Some("chevron-down")]);
}

#[test_log::test(tokio::test)]
async fn the_run_pages_session_settings_leave_out_the_effort_of_a_model_without_one() {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let mut session = ran(SESSION);
    session["worker"] = json!("implement");
    session["model"] = json!("orchestrator");
    session.as_object_mut().unwrap().remove("effort");
    pages.write(&[(
        &format!("{SESSION}/output.jsonl"),
        linewright_core::testing::TURN_1,
    )]);
    pages
        .record(&json!({
            "item": 1,
            "stage": "implement",
            "id": 1,
            "started_at": "2026-10-13T10:09:00Z",
            "ended_at": "2026-10-13T10:13:00Z", "outcome": "done",
            "sessions": [session],
        }))
        .await;

    let html = pages.page("/runs/1").await;

    let (line, _, _) = settings_shown(&html);
    assert_eq!(line, "Worker implement, model orchestrator");
}

/// Secondary text is in `text-base-content/60`.
#[test_log::test(tokio::test)]
async fn the_run_page_shows_a_sessions_settings_and_each_entrys_duration_in_secondary_text() {
    let pages = implemented_as_recorded().await;

    let html = pages.page("/runs/1").await;

    for selector in ["#s1 .ran", "#s1 .layers", "#transcript time.duration"] {
        assert_in_secondary_text(&html, selector);
    }
}

#[test_log::test(tokio::test)]
async fn the_run_page_shows_the_agents_default_view_with_each_tool_call_folded_to_its_line() {
    let pages = implemented_as_recorded().await;

    let html = pages.page("/runs/1").await;

    assert_eq!(
        transcript_shown(&html, 95, false),
        [
            "Run 1",
            "Session 1, started 2026-10-13 10:09:08 UTC | 3m 28s",
            "Implement: # Your task",
            "Bash(ls; cat Dockerfile; ls deploy; cat deploy/Dockerfile 2>/dev/null; grep -n -i \"im…) → exit  | 0s",
            "Thought for 1s | 1s",
            "Bash(which podman buildah nerdctl hadolint; ls /var/run/docker.sock 2>&1) → exit 2 | 0s",
            "Skill(linewright:tdd) → loaded | 0s",
            "Can't build images here (no Docker), and the repo has no test seam for the Dockerfile, so I'll ",
            "Read(Dockerfile) → 16 lines | 0s",
            "Edit(Dockerfile) → edited | 0s",
            "Agent(Standards review) → done, 2 tool uses 1 entry | 16s",
            "Bash(git diff origin/main...HEAD --stat && git diff origin/main...HEAD && git log -1…) → exit 0 | 0s",
            "Both reviews came back clean. One optional fix: the README and the image label use the serial c",
            "{\"outcome\":\"done\",\"pr_title\":\"Ship gh and python3 in the base image\",\"pr_body\":\"## Summary\\n\\nT",
            "Worked for 2m 59s | 2m 59s",
            "The test's own follow-up, long enough that the run page cuts it short at the width of one of it",
            "Bash(git commit -qam \"Ship gh and python3 in the base image…) → exit 0, 1 line | 0s",
            "{\"outcome\":\"done\",\"pr_title\":\"Ship gh and python3 in the base image\",\"pr_body\":\"## Summary\\n\\nT",
            "Worked for 6s | 6s",
        ]
    );
    let thought = select(&html, "#transcript .entry.thought > details");
    assert_eq!(thought.len(), 1);
    assert_eq!(thought[0].attr("open"), None, "a thought starts folded");
    let calls = select(&html, "#transcript .entry.tool > details");
    assert_eq!(calls.len(), 8);
    for call in &calls {
        let line = text(select_in(*call, "summary.line .text")[0]);
        let failed = line.ends_with("→ exit 2");
        assert_eq!(call.attr("open").is_some(), failed, "{line}");
        let io: Vec<String> = select_in(*call, ".io > *")
            .into_iter()
            .map(|part| text(part))
            .collect();
        assert!(
            io.first()
                .is_some_and(|input| input.starts_with("Input: {")),
            "{line}: {io:?}"
        );
        assert!(
            io.get(1)
                .is_some_and(|result| result.starts_with("Result: ")),
            "{line}: {io:?}"
        );
    }
    let counted = select(&html, "#transcript summary.line .count");
    assert_eq!(counted.len(), 1);
    let agent_call = counted[0]
        .ancestors()
        .filter_map(ElementRef::wrap)
        .find(|ancestor| ancestor.value().name() == "details")
        .unwrap();
    assert_eq!(agent_call.attr("open"), None);
    let work: Vec<String> = select_in(agent_call, ".entry")
        .into_iter()
        .map(|entry| line_of(entry, 30))
        .collect();
    assert_eq!(work, ["Bash(git diff origin/main...HE | 0s"]);
    let prompt = select(&html, "#transcript .entry.stage-prompt > details");
    assert_eq!(prompt.len(), 1);
    assert_eq!(prompt[0].attr("open"), None);
    assert_eq!(
        text(select_in(prompt[0], ".prompt")[0]),
        "# Your task Implement the ticket below."
    );
    assert_no_status_by_colour_alone(&html);
}

#[test_log::test(tokio::test)]
async fn every_entrys_line_starts_with_a_chevron_column_that_only_an_entry_that_opens_fills() {
    let pages = implemented_as_recorded().await;

    for path in ["/runs/1", "/runs/1?verbose="] {
        let html = pages.page(path).await;

        let entries = select(&html, "#transcript .entry");
        assert_ne!(entries.len(), 0);
        for entry in entries {
            let line = select_in(entry, ".line")
                .into_iter()
                .find(|line| entry_of(*line) == Some(entry))
                .unwrap();
            let first = line.children().find_map(ElementRef::wrap).unwrap();
            assert!(
                first.value().classes().any(|class| class == "chevron"),
                "{}",
                line.html()
            );
            let opens = line.value().name() == "summary";
            let folds = select_in(entry, "details")
                .into_iter()
                .any(|fold| entry_of(fold) == Some(entry));
            assert_eq!(opens, folds, "{}", entry.html());
        }
    }
}

/// The run page draws each part of its transcript in the spec's classes,
/// thinking in secondary text.
#[test_log::test(tokio::test)]
async fn the_run_pages_transcript_is_drawn_in_the_specs_classes() {
    let pages = implemented_as_recorded().await;

    let html = pages.page("/runs/1?verbose=").await;

    for part in [
        "#transcript .settings",
        "#transcript .io pre",
        "#transcript .prompt",
        "#transcript .thinking",
        "#transcript .entry ol.entries",
        "#transcript .count",
    ] {
        assert_ne!(select(&html, part).len(), 0, "{part}");
    }
    assert_transcript_drawn_as_the_spec_says(&html);
    assert_in_secondary_text(&html, "#transcript .entry.thought");
}

/// A link of its own to each transcript entry.
#[test_log::test(tokio::test)]
async fn no_entry_on_the_run_page_has_a_link_of_its_own() {
    let pages = implemented_as_recorded().await;

    let html = pages.page("/runs/1?verbose=").await;

    assert_eq!(select(&html, "#transcript .entry a").len(), 0);
    assert_eq!(select(&html, "a[href^='#']").len(), 0);
}

#[test_log::test(tokio::test)]
async fn the_run_pages_verbose_switch_shows_the_agents_verbose_view_with_everything_open() {
    let pages = implemented_as_recorded().await;
    let html = pages.page("/runs/1").await;
    let switch = select(&html, "[role=switch]");
    assert_eq!(switch[0].attr("aria-checked"), Some("false"));
    let verbose_path = switch[0].attr("href").unwrap().to_string();
    assert_eq!(verbose_path, "/runs/1?verbose=");

    let verbose = pages.page(&verbose_path).await;

    assert_eq!(
        cut(&transcript_shown(&verbose, usize::MAX, true), 40),
        [
            "Run 1",
            "Session 1, started 2026-10-13 10:09:08 U",
            "Implement: # Your task",
            "Bash(ls; cat Dockerfile; ls deploy; cat ",
            "Thought for 1s | 1s",
            "Bash(which podman buildah nerdctl hadoli",
            "Skill(linewright:tdd) → loaded | 0s Inpu",
            "Can't build images here (no Docker), and",
            "Read(Dockerfile) → 16 lines | 0s Input: ",
            "Edit(Dockerfile) → edited | 0s Input: { ",
            "Agent(Standards review) → done, 2 tool u",
            "Bash(git diff origin/main...HEAD --stat ",
            "Both reviews came back clean. One option",
            "{\"outcome\":\"done\",\"pr_title\":\"Ship gh an",
            "Worked for 2m 59s | 2m 59s",
            "The test's own follow-up, long enough th",
            "Bash(git commit -qam \"Ship gh and python",
            "{\"outcome\":\"done\",\"pr_title\":\"Ship gh an",
            "Worked for 6s | 6s",
        ]
    );
    let shown = transcript_shown(&verbose, 200, true);
    assert!(
        shown[3].contains(
            r#"→ exit 0, 19 lines | 0s Input: { "command": "ls; cat Dockerfile; ls deploy; cat deploy/Dockerfile 2>/dev/null; grep -n -i \"image\\|git\\b\" README.md | head -50; cat CODING_STANDARDS.md | head -80" } Result: AGENTS.md CODING_STANDARDS.md"#
        ),
        "{}",
        shown[3]
    );
    let thinking = select(
        &verbose,
        "#transcript .entry.thought > details[open] .thinking",
    );
    assert_eq!(
        thinking
            .iter()
            .map(|thought| text(*thought))
            .collect::<Vec<_>>(),
        ["The listing has a Dockerfile. I'll check what the image ships."]
    );
    let folds = select(&verbose, "#transcript details");
    assert_eq!(folds.len(), 11);
    assert!(folds.iter().all(|fold| fold.attr("open").is_some()));
    let count = select(&verbose, "#transcript summary.line .count");
    assert_eq!(text(count[0]), "1 entry");
    let back = select(&verbose, "[role=switch]");
    assert_eq!(back[0].attr("aria-checked"), Some("true"));
    assert_eq!(back[0].attr("href"), Some("/runs/1"));
}

/// Each event the stream at `path` sends, as its ID, if it has one, and
/// its data, resuming after the event `last_id` if one is given.
async fn stream_with_ids(
    web: &impl Routed,
    path: &str,
    last_id: Option<&str>,
) -> tokio::sync::mpsc::UnboundedReceiver<(Option<String>, String)> {
    let mut request = axum::http::Request::get(path)
        .header("Host", UI_HOST)
        .header("Cookie", web.cookie());
    if let Some(last_id) = last_id {
        request = request.header("Last-Event-ID", last_id);
    }
    let response = web
        .router()
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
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
                let id = block
                    .lines()
                    .find_map(|line| line.strip_prefix("id: "))
                    .map(str::to_string);
                let data: Vec<&str> = block
                    .lines()
                    .filter_map(|line| line.strip_prefix("data: "))
                    .collect();
                if !data.is_empty() && sender.send((id, data.join("\n"))).is_err() {
                    return;
                }
            }
        }
    });
    receiver
}

/// The transcript's events, those with an ID, until `until` holds of them.
async fn transcript_events(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<(Option<String>, String)>,
    until: impl Fn(&[(String, String)]) -> bool,
) -> Vec<(String, String)> {
    let mut read = vec![];
    while !until(&read) {
        let (id, data) = events.recv().await.unwrap();
        if let Some(id) = id {
            read.push((id, data));
        }
    }
    read
}

/// Each change an event makes to the page: where, how, and the markup.
fn patches(event: &str) -> Vec<(String, String, Html)> {
    let html = Html::parse_fragment(event);
    select(&html, "hx-partial")
        .into_iter()
        .map(|partial| {
            (
                partial.attr("hx-target").unwrap().to_string(),
                partial.attr("hx-swap").unwrap().to_string(),
                Html::parse_fragment(&partial.inner_html()),
            )
        })
        .collect()
}

/// Each entry's line, as [`line_of`] reads it, by its ID.
fn entry_lines(html: &Html) -> Vec<(String, String)> {
    select(html, ".entry")
        .into_iter()
        .map(|entry| {
            (
                entry.attr("id").unwrap().to_string(),
                line_of(entry, usize::MAX),
            )
        })
        .collect()
}

/// The run's heading, then each session's, as [`read_line`] reads an
/// entry's line.
fn heading(html: &Html) -> Vec<String> {
    select(html, "#heading h1, #transcript h2")
        .into_iter()
        .map(|heading| match heading.value().name() {
            "h2" => read_line(heading, usize::MAX),
            _ => text(heading),
        })
        .collect()
}

/// The line under the run page's heading that names the run's item, and
/// where its links go.
fn item_line(html: &Html) -> (String, Vec<String>) {
    let line = select(html, "#heading .line");
    assert_eq!(line.len(), 1, "one item line");
    (text(line[0]), hrefs(select_in(line[0], "a")))
}

/// Where the links in the run page's heading itself go.
fn heading_links(html: &Html) -> Vec<String> {
    hrefs(select(html, "#heading h1 a"))
}

#[test_log::test(tokio::test)]
async fn the_run_page_heads_an_items_run_with_its_whole_id_and_names_its_item_under_it_as_the_runs_page_does()
 {
    let pages = implemented_as_recorded().await;

    let html = pages.page("/runs/1").await;
    let runs = pages.page("/runs").await;

    let row = runs_shown(&runs)
        .into_iter()
        .find(|row| row[1] == "1")
        .unwrap();
    let cell_links = hrefs(select(&runs, "#runs tbody td:nth-child(3) a"));
    assert_eq!(heading(&html)[0], "Run 1");
    assert!(
        heading_links(&html).is_empty(),
        "{:?}",
        heading_links(&html)
    );
    let links = vec![format!("https://github.com/{REPO}/issues/1")];
    assert_eq!((row[2].as_str(), &cell_links), ("#1", &links));
    assert_eq!(item_line(&html), ("#1".to_string(), links));
    let line = select(&html, "#heading .line")[0];
    assert_eq!(parts(line), ["number"], "{}", line.html());
    assert_no_words_loose_in_a_flex(&html, "#heading .line");
}

/// An item that Linewright has not read is its number alone, in secondary text.
#[test_log::test(tokio::test)]
async fn the_run_page_names_an_item_linewright_does_not_hold_by_its_number_alone() {
    let pages = Pages::of(a_ticket()).await;
    record_cancelled(&pages, 9, 9, "2026-10-01T11:00:00Z").await;

    let html = pages.page("/runs/9").await;

    assert_eq!(
        item_line(&html),
        (
            "#9".to_string(),
            vec![format!("https://github.com/{REPO}/issues/9")]
        )
    );
    let line = select(&html, "#heading .line")[0];
    assert_eq!(parts(line), ["number"], "{}", line.html());
    assert_in_secondary_text(&html, "#heading .line > a");
}

#[test_log::test(tokio::test)]
async fn the_page_of_a_run_without_an_item_names_what_started_it_under_its_heading() {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let by = |event: &str| json!({"event": {"event": event}, "entry": 1});
    for (id, started_by) in [
        (1, by("cron_fired")),
        (2, by("workflow_run_completed")),
        (3, by("check_suite_completed")),
        (4, by("commit_status")),
        (5, by("push")),
    ] {
        pages
            .record(&json!({
                "id": id,
                "started_by": started_by,
                "started_at": "2026-10-14T12:00:00Z",
                "ended_at": "2026-10-14T12:01:00Z",
                "outcome": "done",
                "sessions": [],
            }))
            .await;
    }

    let mut lines: Vec<(Vec<String>, Vec<String>)> = vec![];
    for id in [1, 2, 3, 4, 5] {
        let html = pages.page(&format!("/runs/{id}")).await;
        let line = select(&html, "#heading .line")
            .into_iter()
            .map(text)
            .collect();
        lines.push((heading(&html), line));
    }

    assert_eq!(
        lines,
        [
            (
                vec!["Run 1 (it started no session)".to_string()],
                vec!["schedule".to_string()]
            ),
            (
                vec!["Run 2 (it started no session)".to_string()],
                vec!["workflow run".to_string()]
            ),
            (
                vec!["Run 3 (it started no session)".to_string()],
                vec!["check suite".to_string()]
            ),
            (
                vec!["Run 4 (it started no session)".to_string()],
                vec!["commit status".to_string()]
            ),
            (
                vec!["Run 5 (it started no session)".to_string()],
                vec!["push".to_string()]
            ),
        ]
    );
    let html = pages.page("/runs/1").await;
    assert_eq!(text(select(&html, "#stages")[0]), "No stages");
}

#[test_log::test(tokio::test)]
async fn the_page_of_no_run_is_no_such_thing() {
    let pages = Pages::of(view()).await.holding("Ship gh");

    for address in ["/runs/9", "/runs/nothing"] {
        let (status, body) = pages.get(address).await;
        super::shell::assert_not_found(status, &body, address);
    }
}

/// Each session's maintenance command, as its line, the output it opens to, and
/// whether it starts open.
fn maintenances_shown(html: &Html) -> Vec<(String, String, bool)> {
    select(html, ".entry.maintenance")
        .into_iter()
        .map(|maintenance| {
            let line = read_line(select_in(maintenance, ".line")[0], usize::MAX);
            let output = select_in(maintenance, ".output")
                .into_iter()
                .map(text)
                .collect::<String>();
            let open = select_in(maintenance, "details")
                .first()
                .is_some_and(|details| details.attr("open").is_some());
            (line, output, open)
        })
        .collect()
}

#[test_log::test(tokio::test)]
async fn the_run_page_shows_a_maintenance_command_as_its_sessions_first_entry_folded_to_its_line() {
    let pages = implemented_after(
        &setting_up(
            "2026-10-13T10:09:08Z",
            "echo 'added 3 packages'",
            MaintenanceStatus::Exited(0),
            0.2,
        ),
        Some("added 3 packages\n"),
    )
    .await;

    let html = pages.page("/runs/1").await;
    let verbose = pages.page("/runs/1?verbose=").await;

    let line = "Maintenance: echo 'added 3 packages' → exit 0 | 0s".to_string();
    assert_eq!(
        maintenances_shown(&html),
        [(line.clone(), "added 3 packages".to_string(), false)]
    );
    assert_eq!(
        maintenances_shown(&verbose),
        [(line, "added 3 packages".to_string(), true)]
    );
    let entries = select(&html, "#s1-entries > .entry");
    assert_eq!(entries[0].attr("id"), Some("s1-e1"));
    assert!(
        entries[0]
            .value()
            .classes()
            .any(|class| class == "maintenance")
    );
}

#[test_log::test(tokio::test)]
async fn the_page_of_a_run_whose_maintenance_command_failed_shows_it_open_under_each_session() {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let sessions = [
        (
            "sessions/issue-1/20261014T120000Z-triage",
            "2026-10-14T12:00:00Z",
        ),
        (
            "sessions/issue-1/20261014T120010Z-triage",
            "2026-10-14T12:00:10Z",
        ),
    ];
    for (dir, start) in sessions {
        let output = setting_up(
            start,
            "echo 'npm ERR! missing lockfile'; exit 3",
            MaintenanceStatus::Exited(3),
            0.1,
        );
        pages.write(&[
            (&format!("{dir}/output.jsonl"), &output),
            (&format!("{dir}/setup.log"), "npm ERR! missing lockfile\n"),
        ]);
    }
    pages
        .record(&json!({
            "item": 1,
            "stage": "triage",
            "id": 1,
            "started_at": "2026-10-14T12:00:00Z",
            "ended_at": "2026-10-14T12:00:20Z", "outcome": "failed",
            "sessions": sessions.map(|(dir, _)| ran(dir)),
        }))
        .await;

    let html = pages.page("/runs/1").await;

    assert_eq!(
        heading(&html),
        [
            "Run 1",
            "Session 1, started 2026-10-14 12:00:00 UTC | 0s",
            "Session 2, started 2026-10-14 12:00:10 UTC | 0s",
        ]
    );
    let failed = (
        "Maintenance: echo 'npm ERR! missing lockfile'; exit 3 → exit 3 | 0s".to_string(),
        "npm ERR! missing lockfile".to_string(),
        true,
    );
    assert_eq!(maintenances_shown(&html), [failed.clone(), failed]);
    assert_no_status_by_colour_alone(&html);
}

#[test_log::test(tokio::test)]
async fn the_run_page_shows_a_maintenance_command_running_and_patches_its_line_once_it_ends() {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let dir = "sessions/issue-1/20261014T120000Z-triage";
    let start = at("2026-10-14T12:00:00Z");
    pages.write(&[(
        &format!("{dir}/output.jsonl"),
        &format!("{}\n", maintenance_started(start, "npm ci")),
    )]);
    pages
        .record(&json!({
            "item": 1,
            "stage": "triage",
            "id": 1,
            "started_at": "2026-10-14T12:00:00Z",
            "outcome": "working",
            "sessions": [ran(dir)],
        }))
        .await;

    let read = pages.page("/runs/1").await;
    let events_path = events_path(&read).unwrap().to_string();
    let mut events = stream_with_ids(&pages, &events_path, None).await;
    pages.write(&[(&format!("{dir}/setup.log"), "installing\n")]);
    let line = maintenance_ended(
        start + chrono::TimeDelta::seconds(12),
        MaintenanceStatus::Exited(0),
        12.4,
    );
    pages.append(&format!("{dir}/output.jsonl"), &format!("{line}\n"));
    let ended = transcript_events(&mut events, |sent| {
        sent.iter().any(|(_, data)| data.contains("exit 0"))
    })
    .await;

    assert_eq!(
        maintenances_shown(&read),
        [(
            "Maintenance: npm ci → running | since 2026-10-14T12:00:00Z".to_string(),
            String::new(),
            false
        )]
    );
    let [(target, swap, html)] = &patches(&ended.last().unwrap().1)[..] else {
        panic!("{ended:?}: no turn goes on yet, so no step shows")
    };
    assert_eq!((target.as_str(), swap.as_str()), ("#s1-e1", "outerHTML"));
    assert_eq!(
        maintenances_shown(html),
        [(
            "Maintenance: npm ci → exit 0 | 12s".to_string(),
            "installing".to_string(),
            false
        )]
    );
}

/// The output of a session whose clone started being made at `start` and
/// ended `seconds` later with `error`.
fn cloning(start: &str, seconds: f64, error: Option<&str>) -> String {
    let start = at(start);
    let end =
        start + chrono::TimeDelta::from_std(std::time::Duration::from_secs_f64(seconds)).unwrap();
    format!(
        "{}\n{}\n",
        clone_started(start),
        clone_ended(end, seconds, error)
    )
}

/// Each session's clone, as its line, the error it opens to, and whether it
/// starts open.
fn clones_shown(html: &Html) -> Vec<(String, String, bool)> {
    select(html, ".entry.clone")
        .into_iter()
        .map(|clone| {
            let line = read_line(select_in(clone, ".line")[0], usize::MAX);
            let error = select_in(clone, ".output")
                .into_iter()
                .map(text)
                .collect::<String>();
            let open = select_in(clone, "details")
                .first()
                .is_some_and(|details| details.attr("open").is_some());
            (line, error, open)
        })
        .collect()
}

#[test_log::test(tokio::test)]
async fn the_run_page_shows_the_clone_as_its_sessions_first_entry_before_the_maintenance_command() {
    let pages = implemented_after(
        &[
            cloning("2026-10-13T10:09:02Z", 6.2, None),
            setting_up(
                "2026-10-13T10:09:08Z",
                "echo 'added 3 packages'",
                MaintenanceStatus::Exited(0),
                0.2,
            ),
        ]
        .concat(),
        Some("added 3 packages\n"),
    )
    .await;

    let html = pages.page("/runs/1").await;

    assert_eq!(
        clones_shown(&html),
        [("Clone → done | 6s".to_string(), String::new(), false)]
    );
    let entries = select(&html, "#s1-entries > .entry");
    assert_eq!(entries[0].attr("id"), Some("s1-e1"));
    assert!(entries[0].value().classes().any(|class| class == "clone"));
    assert!(
        entries[1]
            .value()
            .classes()
            .any(|class| class == "maintenance")
    );
    assert_eq!(
        heading(&html)[1],
        "Session 1, started 2026-10-13 10:09:02 UTC | 3m 34s"
    );
}

/// Each session's entry of where it started from, as its line.
fn starts_shown(html: &Html) -> Vec<String> {
    select(html, ".entry.session-start")
        .into_iter()
        .map(|start| read_line(select_in(start, ".line")[0], usize::MAX))
        .collect()
}

/// The record of run 8, of two sessions, each saying it started from what
/// `starts` gives, or nothing.
async fn started(starts: [Option<StartedFrom>; 2]) -> Pages {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let dirs = [
        "sessions/issue-1/20261014T120000Z-triage",
        "sessions/issue-1/20261014T121000Z-implement",
    ];
    let start = at("2026-10-14T12:00:00Z");
    for (dir, from) in dirs.iter().zip(starts) {
        let said = from.map_or(String::new(), |from| {
            format!("{}\n", session_started(start, from))
        });
        pages.write(&[(
            &format!("{dir}/output.jsonl"),
            &format!("{said}{}", cloning("2026-10-14T12:00:00Z", 2.0, None)),
        )]);
    }
    pages
        .record(&json!({
            "item": 1,
            "stage": "implement",
            "id": 8,
            "started_at": "2026-10-14T12:00:00Z",
            "ended_at": "2026-10-14T12:20:00Z", "outcome": "done",
            "sessions": [ran(dirs[0]), ran(dirs[1])],
        }))
        .await;
    pages
}

#[test_log::test(tokio::test)]
async fn the_run_page_begins_a_session_with_the_run_it_continues_or_why_it_started_fresh() {
    let pages = started([
        Some(StartedFrom::Continued {
            continued_from_run: linewright_core::runs::RunId::new(7).unwrap(),
        }),
        Some(StartedFrom::Fresh {
            fresh_reason: "the session of run 7 last worked more than 14 days ago".into(),
        }),
    ])
    .await;

    let html = pages.page("/runs/8").await;

    assert_eq!(
        starts_shown(&html),
        [
            "Continued from run 7",
            "Started fresh: the session of run 7 last worked more than 14 days ago",
        ]
    );
    let entries = select(&html, "#s1-entries > .entry");
    assert!(
        entries[0]
            .value()
            .classes()
            .any(|class| class == "session-start")
    );
    assert!(entries[1].value().classes().any(|class| class == "clone"));
}

#[test_log::test(tokio::test)]
async fn the_run_page_shows_no_start_for_a_session_fresh_for_no_reason() {
    let pages = started([None, None]).await;

    let html = pages.page("/runs/8").await;

    assert_eq!(starts_shown(&html), Vec::<String>::new());
}

#[test_log::test(tokio::test)]
async fn the_run_page_patches_a_sessions_start_once_it_starts_fresh_after_all() {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let dir = "sessions/issue-1/20261014T120000Z-implement";
    let start = at("2026-10-14T12:00:00Z");
    let continued = StartedFrom::Continued {
        continued_from_run: linewright_core::runs::RunId::new(7).unwrap(),
    };
    pages.write(&[(
        &format!("{dir}/output.jsonl"),
        &format!("{}\n", session_started(start, continued)),
    )]);
    pages
        .record(&json!({
            "item": 1,
            "stage": "implement",
            "id": 8,
            "started_at": "2026-10-14T12:00:00Z",
            "outcome": "working",
            "sessions": [ran(dir)],
        }))
        .await;

    let read = pages.page("/runs/8").await;
    let events_path = events_path(&read).unwrap().to_string();
    let mut events = stream_with_ids(&pages, &events_path, None).await;
    let fresh = StartedFrom::Fresh {
        fresh_reason: "the session of run 7 could not be continued: No conversation found".into(),
    };
    let line = session_started(start + chrono::TimeDelta::seconds(5), fresh);
    pages.append(&format!("{dir}/output.jsonl"), &format!("{line}\n"));
    let restated = transcript_events(&mut events, |sent| {
        sent.iter().any(|(_, data)| data.contains("Started fresh"))
    })
    .await;

    assert_eq!(starts_shown(&read), ["Continued from run 7"]);
    let [(target, swap, html)] = &patches(&restated.last().unwrap().1)[..] else {
        panic!("{restated:?}: the start alone changes")
    };
    assert_eq!((target.as_str(), swap.as_str()), ("#s1-e1", "outerHTML"));
    assert_eq!(
        starts_shown(html),
        ["Started fresh: the session of run 7 could not be continued: No conversation found"]
    );
}

#[test_log::test(tokio::test)]
async fn the_page_of_a_run_whose_clone_could_not_be_made_shows_its_error_open() {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let dir = "sessions/issue-1/20261014T120000Z-triage";
    pages.write(&[(
        &format!("{dir}/output.jsonl"),
        &cloning(
            "2026-10-14T12:00:00Z",
            3.0,
            Some("fetching origin: fatal: could not read from remote"),
        ),
    )]);
    pages
        .record(&json!({
            "item": 1,
            "stage": "triage",
            "id": 1,
            "started_at": "2026-10-14T12:00:00Z",
            "ended_at": "2026-10-14T12:00:20Z", "outcome": "failed",
            "sessions": [ran(dir)],
        }))
        .await;

    let html = pages.page("/runs/1").await;

    assert_eq!(
        clones_shown(&html),
        [(
            "Clone → failed | 3s".to_string(),
            "fetching origin: fatal: could not read from remote".to_string(),
            true
        )]
    );
    assert_no_status_by_colour_alone(&html);
}

#[test_log::test(tokio::test)]
async fn the_run_page_shows_the_clone_running_and_patches_its_line_once_it_is_made() {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let dir = "sessions/issue-1/20261014T120000Z-triage";
    let start = at("2026-10-14T12:00:00Z");
    pages.write(&[(
        &format!("{dir}/output.jsonl"),
        &format!("{}\n", clone_started(start)),
    )]);
    pages
        .record(&json!({
            "item": 1,
            "stage": "triage",
            "id": 1,
            "started_at": "2026-10-14T12:00:00Z",
            "outcome": "working",
            "sessions": [ran(dir)],
        }))
        .await;

    let read = pages.page("/runs/1").await;
    let events_path = events_path(&read).unwrap().to_string();
    let mut events = stream_with_ids(&pages, &events_path, None).await;
    let line = clone_ended(start + chrono::TimeDelta::seconds(12), 12.4, None);
    pages.append(&format!("{dir}/output.jsonl"), &format!("{line}\n"));
    let ended = transcript_events(&mut events, |sent| {
        sent.iter().any(|(_, data)| data.contains("12s"))
    })
    .await;

    assert_eq!(
        clones_shown(&read),
        [(
            "Clone → running | since 2026-10-14T12:00:00Z".to_string(),
            String::new(),
            false
        )]
    );
    let [(target, swap, html)] = &patches(&ended.last().unwrap().1)[..] else {
        panic!("{ended:?}: no turn goes on yet, so no step shows")
    };
    assert_eq!((target.as_str(), swap.as_str()), ("#s1-e1", "outerHTML"));
    assert_eq!(
        clones_shown(html),
        [("Clone → done | 12s".to_string(), String::new(), false)]
    );
}

#[test_log::test(tokio::test)]
async fn the_run_page_shows_an_entry_its_session_ends_first_as_interrupted() {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let dir = "sessions/issue-1/20261014T120000Z-triage";
    let start = at("2026-10-14T12:00:00Z");
    let call = json!({"type": "call", "at": "2026-10-14T12:00:20Z", "id": "t1", "tool": "Bash", "argument": "cargo test", "input": {"command": "cargo test"}});
    pages.write(&[(
        &format!("{dir}/output.jsonl"),
        &format!(
            "{}\n{}\n{}\n{call}\n",
            clone_started(start),
            clone_ended(start + chrono::TimeDelta::seconds(2), 2.0, None),
            turn_marker(start + chrono::TimeDelta::seconds(3), StartedBy::Brief),
        ),
    )]);
    pages
        .record(&json!({
            "item": 1,
            "stage": "triage",
            "id": 1,
            "started_at": "2026-10-14T12:00:00Z",
            "outcome": "working",
            "sessions": [ran(dir)],
        }))
        .await;

    let read = pages.page("/runs/1").await;
    let events_path = events_path(&read).unwrap().to_string();
    let mut events = stream_with_ids(&pages, &events_path, None).await;
    let end = session_ended(start + chrono::TimeDelta::seconds(30));
    pages.append(&format!("{dir}/output.jsonl"), &format!("{end}\n"));
    let ended = transcript_events(&mut events, |sent| {
        sent.iter().any(|(_, data)| data.contains("interrupted"))
    })
    .await;

    assert!(
        entry_lines(&read)[1].1 == "Bash(cargo test) → running | since 2026-10-14T12:00:20Z",
        "{:?}",
        entry_lines(&read)
    );
    assert_eq!(
        entry_statuses(&read),
        [(
            "arrow-path".to_string(),
            "text-info".to_string(),
            "running".to_string()
        )]
    );
    let lines: Vec<String> = patches(&ended.last().unwrap().1)
        .iter()
        .filter_map(|(_, _, html)| {
            select(html, ".line")
                .first()
                .map(|line| read_line(*line, usize::MAX))
        })
        .collect();
    assert_eq!(lines, ["Bash(cargo test) → interrupted | 10s"]);
}

#[test_log::test(tokio::test)]
async fn the_run_page_shows_how_long_the_agent_thought_and_worked_and_what_its_session_cut_short() {
    let thought = json!({"type": "thought", "at": "2026-10-14T12:00:04Z", "held": {"text": ""}});
    let thinking = json!({"type": "thinking"});
    let output = format!(
        "{}\n{thought}\n{thinking}\n{}\n",
        turn_marker(at("2026-10-14T12:00:00Z"), StartedBy::Brief),
        session_ended(at("2026-10-14T12:00:10Z")),
    );
    let pages = triaged(
        &output,
        json!({"at": "2026-10-14T12:05:00Z", "ending": "handed-back"}),
    )
    .await;

    let html = pages.page("/runs/1?verbose=").await;

    let lines: Vec<String> = entry_lines(&html)
        .into_iter()
        .map(|(_, line)| line)
        .collect();
    assert_eq!(
        lines,
        [
            "Thought for 4s | 4s",
            "Thought for 6s, interrupted | 6s",
            "Worked for 10s, interrupted | 10s"
        ]
    );
    assert_eq!(
        select(&html, "#transcript .entry.thought details").len(),
        0,
        "a thought with no text does not open"
    );
}

#[test_log::test(tokio::test)]
async fn the_run_page_shows_no_duration_for_an_entry_interrupted_where_its_sessions_end_is_not_known()
 {
    let pages = Pages::of(view()).await;
    let dir = "sessions/issue-1/20261014T120000Z-triage";
    let call = json!({"type": "call", "at": "2026-10-14T12:00:20Z", "id": "t1", "tool": "Bash", "argument": "cargo test", "input": {"command": "cargo test"}});
    let marker = turn_marker(at("2026-10-14T12:00:00Z"), StartedBy::Brief);
    pages.write(&[(
        &format!("{dir}/output.jsonl"),
        &format!("{marker}\n{call}\n"),
    )]);
    pages
        .record(&json!({
            "item": 1,
            "stage": "triage",
            "id": 1,
            "started_at": "2026-10-14T12:00:00Z",
            "ended_at": "2026-10-14T12:05:00Z", "outcome": "failed",
            "sessions": [ran(dir)],
        }))
        .await;

    let html = pages.page("/runs/1").await;

    let lines: Vec<String> = entry_lines(&html)
        .into_iter()
        .map(|(_, line)| line)
        .collect();
    assert_eq!(
        lines,
        ["Bash(cargo test) → interrupted", "Worked, interrupted"]
    );
    assert_eq!(
        entry_statuses(&html),
        [(
            "no-symbol".to_string(),
            "text-neutral".to_string(),
            "interrupted".to_string()
        )],
        "only the call is a status: a turn cut short is words alone (Cut short)"
    );
    assert!(
        select(&html, "#transcript .badge").is_empty(),
        "{}",
        html.html()
    );
}

/// The statuses that `html`'s transcript's entries show, each as its icon, its
/// icon's colour and its word.
fn entry_statuses(html: &Html) -> Vec<(String, String, String)> {
    select(html, "#transcript .inline-flex:has(> svg.icon)")
        .into_iter()
        .map(|status| {
            let icon = select_in(status, ":scope > svg")[0];
            let colour = icon
                .value()
                .classes()
                .find(|class| class.starts_with("text-"))
                .unwrap_or_default();
            (
                icon.attr("data-icon").unwrap_or_default().to_string(),
                colour.to_string(),
                text(select_in(status, ":scope > span")[0]),
            )
        })
        .collect()
}

/// A Bash call `id` of `command` made `at`.
fn bash_call(at: &str, id: &str, command: &str) -> serde_json::Value {
    json!({
        "type": "call", "at": at, "id": id, "tool": "Bash", "argument": command,
        "input": {"command": command},
    })
}

/// The call `id`'s return `at`.
fn bash_returned(at: &str, id: &str) -> serde_json::Value {
    json!({"type": "returned", "at": at, "id": id, "text": "ok", "outcome": {"exited": {"lines": 1}}})
}

/// Where #1's triaging session keeps its record.
const TRIAGING: &str = "sessions/issue-1/20261014T120000Z-triage";

/// #1 triaged in run 1, started at 12:00:00, of one session whose
/// output is `output`, and which ended as `end`, `at` and `ending`, says, or
/// works still where it is null.
async fn triaged(output: &str, end: serde_json::Value) -> Pages {
    let pages = Pages::of(view()).await;
    pages.write(&[(&format!("{TRIAGING}/output.jsonl"), output)]);
    let outcome = match end["ending"].as_str() {
        None => "working",
        Some("done") => "done",
        Some("cancelled") => "cancelled",
        Some(_) => "failed",
    };
    pages
        .record(&json!({
            "item": 1,
            "stage": "triage",
            "id": 1,
            "started_at": "2026-10-14T12:00:00Z",
            "ended_at": end["at"],
            "outcome": outcome,
            "sessions": [ran(TRIAGING)],
        }))
        .await;
    pages
}

/// The output of a session whose clone took 2s from 12:00:00, then whose
/// turn started at 12:00:02 and whose call `t1` ran from 12:00:20 to
/// 12:00:25.
fn cloned_and_called() -> String {
    format!(
        "{}{}\n{}\n{}\n",
        cloning("2026-10-14T12:00:00Z", 2.0, None),
        turn_marker(at("2026-10-14T12:00:02Z"), StartedBy::Brief),
        bash_call("2026-10-14T12:00:20Z", "t1", "cargo test"),
        bash_returned("2026-10-14T12:00:25Z", "t1"),
    )
}

/// The heading of session 1, as [`read_line`] reads an entry's line.
fn session_heading(html: &Html) -> String {
    let headings = select(html, "#s1-heading");
    assert_eq!(headings.len(), 1, "one heading");
    read_line(headings[0], usize::MAX)
}

/// Session 1's working step, as [`read_line`] reads an entry's line, with
/// the time it names, if any.
fn working_step(html: &Html) -> Option<String> {
    let steps = select(html, "#s1-working .entry");
    assert!(steps.len() <= 1, "at most one step");
    steps.first().map(|step| {
        let line = line_of(*step, usize::MAX);
        match select_in(*step, ".text time[datetime]").first() {
            Some(until) => format!("{line} @ {}", until.attr("datetime").unwrap()),
            None => line,
        }
    })
}

#[test_log::test(tokio::test)]
async fn a_followed_sessions_heading_ticks_and_it_ends_with_the_agents_working_step_while_no_entry_runs()
 {
    let pages = triaged(&cloned_and_called(), serde_json::Value::Null).await;

    let read = pages.page("/runs/1").await;
    let events_path = events_path(&read).unwrap().to_string();
    let mut events = stream_with_ids(&pages, &events_path, None).await;
    let output = format!("{TRIAGING}/output.jsonl");
    let mut next = async |line: String, last: &str| {
        pages.append(&output, &format!("{line}\n"));
        let sent = transcript_events(&mut events, |sent| {
            sent.iter().any(|(_, data)| data.contains(last))
        })
        .await;
        let patched: Vec<(String, Html)> = sent
            .iter()
            .flat_map(|(_, data)| patches(data))
            .filter(|(_, swap, _)| swap == "outerHTML")
            .map(|(target, _, html)| (target, html))
            .collect();
        patched
    };
    let refused = next(turn_ended_marker(at("2026-10-14T12:00:28Z")), "#s1-working").await;
    let waiting = next(
        usage_limit_waiting(at("2026-10-14T12:00:30Z"), Some(at("2026-10-14T14:30:00Z"))),
        "#s1-working",
    )
    .await;
    let waited = next(
        usage_limit_waited(at("2026-10-14T12:10:30Z")),
        "#s1-working",
    )
    .await;
    let resumed = next(
        turn_marker(at("2026-10-14T12:10:30Z"), StartedBy::FollowUp),
        "#s1-working",
    )
    .await;
    let called = next(
        bash_call("2026-10-14T12:10:40Z", "t2", "cargo build").to_string(),
        "#s1-working",
    )
    .await;
    let ended = next(session_ended(at("2026-10-14T12:10:50Z")), "#s1-heading").await;

    assert_eq!(
        session_heading(&read),
        "Session 1, started 2026-10-14 12:00:00 UTC | since 2026-10-14T12:00:00Z"
    );
    assert_eq!(
        working_step(&read).as_deref(),
        Some("Working for 0s | since 2026-10-14T12:00:02Z"),
        "the step counts from the turn's start"
    );
    let shown = |patched: &[(String, Html)]| -> Vec<(String, Option<String>)> {
        patched
            .iter()
            .map(|(target, html)| {
                let shown = match target.as_str() {
                    "#s1-heading" => Some(session_heading(html)),
                    "#s1-working" => working_step(html),
                    _ => Some(text(html.root_element())),
                };
                (target.clone(), shown)
            })
            .collect()
    };
    let heading = |duration: &str| {
        (
            "#s1-heading".to_string(),
            Some(format!(
                "Session 1, started 2026-10-14 12:00:00 UTC | {duration}"
            )),
        )
    };
    let step = |step: Option<&str>| ("#s1-working".to_string(), step.map(String::from));
    assert_eq!(shown(&refused), [step(None)], "no turn goes on");
    assert_eq!(
        shown(&waiting),
        [
            heading("30s"),
            step(Some(
                "Waiting for the usage limit until 2026-10-14 14:30:00 UTC @ 2026-10-14T14:30:00Z"
            ))
        ]
    );
    assert_eq!(
        shown(&waited),
        [heading("since 2026-10-14T12:10:00Z"), step(None)],
        "the heading moves on by the 10m waited"
    );
    assert_eq!(
        shown(&resumed),
        [step(Some("Working for 0s | since 2026-10-14T12:10:30Z"))]
    );
    let called_step: Vec<_> = shown(&called)
        .into_iter()
        .filter(|(target, _)| target == "#s1-working")
        .collect();
    assert_eq!(called_step, [step(None)], "an entry runs");
    let ended_heading: Vec<_> = shown(&ended)
        .into_iter()
        .filter(|(target, _)| target == "#s1-heading" || target == "#s1-working")
        .collect();
    assert_eq!(ended_heading, [heading("50s")]);
}

/// "Working for DURATION" is in secondary text, after a daisyUI `loading` in the
/// `loading-dots` style, `loading-xs`.
#[test_log::test(tokio::test)]
async fn the_working_step_says_working_in_secondary_text_after_small_loading_dots() {
    let pages = triaged(&cloned_and_called(), serde_json::Value::Null).await;

    let html = pages.page("/runs/1").await;

    let said = select(&html, "#s1-working .line .text > *");
    assert_eq!(said.len(), 1, "{}", html.html());
    assert_eq!(text(said[0]), "Working for 0s");
    assert_eq!(
        select_in(said[0], "time[data-since]").len(),
        1,
        "the duration in its words runs, as the page's script ticks it"
    );
    assert_in_secondary_text(&html, "#s1-working .line .text > *");
    let first = said[0].children().find_map(ElementRef::wrap);
    assert!(
        first.is_some_and(|loading| {
            has_classes(loading, &["loading", "loading-dots", "loading-xs"])
        }),
        "{}",
        said[0].html()
    );
}

#[test_log::test(tokio::test)]
async fn the_working_step_goes_once_the_run_ends() {
    let pages = triaged(&cloned_and_called(), serde_json::Value::Null).await;

    let read = pages.page("/runs/1").await;
    let events_path = events_path(&read).unwrap().to_string();
    let mut events = stream_with_ids(&pages, &events_path, None).await;
    pages
        .record(&json!({
            "item": 1,
            "stage": "triage",
            "id": 1,
            "started_at": "2026-10-14T12:00:00Z",
            "ended_at": "2026-10-14T12:05:00Z", "outcome": "failed",
            "sessions": [ran(TRIAGING)],
        }))
        .await;
    let ended = transcript_events(&mut events, |sent| {
        sent.iter().any(|(_, data)| data.contains("s1-working"))
    })
    .await;

    assert_eq!(
        working_step(&read).as_deref(),
        Some("Working for 0s | since 2026-10-14T12:00:02Z"),
        "the step counts from the turn's start"
    );
    let step: Vec<Option<String>> = patches(&ended.last().unwrap().1)
        .into_iter()
        .filter(|(target, _, _)| target == "#s1-working")
        .map(|(_, _, html)| working_step(&html))
        .collect();
    assert_eq!(step, [None]);
}

/// The agent's thought, with no text, that ends `at`.
fn thought_at(at: &str) -> serde_json::Value {
    json!({"type": "thought", "at": at, "held": {"text": ""}})
}

#[test_log::test(tokio::test)]
async fn a_followed_session_that_waits_in_its_turn_says_so_until_the_reset_stated_last_then_shows_the_wait()
 {
    let pages = triaged(&cloned_and_called(), serde_json::Value::Null).await;
    let read = pages.page("/runs/1").await;
    let events_path = events_path(&read).unwrap().to_string();
    let mut events = stream_with_ids(&pages, &events_path, None).await;
    let output = format!("{TRIAGING}/output.jsonl");
    let mut next = async |line: String, last: &str| {
        pages.append(&output, &format!("{line}\n"));
        let sent = transcript_events(&mut events, |sent| {
            sent.iter().any(|(_, data)| data.contains(last))
        })
        .await;
        sent.iter()
            .flat_map(|(_, data)| patches(data))
            .map(|(target, swap, html)| match target.as_str() {
                "#s1-working" => (target, working_step(&html)),
                "#s1-heading" => (target, Some(session_heading(&html))),
                _ => (
                    format!("{target} {swap}"),
                    Some(entry_lines(&html)[0].1.clone()),
                ),
            })
            .collect::<Vec<_>>()
    };
    let step = |step: &str| ("#s1-working".to_string(), Some(step.to_string()));
    let heading = |duration: &str| {
        (
            "#s1-heading".to_string(),
            Some(format!(
                "Session 1, started 2026-10-14 12:00:00 UTC | {duration}"
            )),
        )
    };

    let waiting = next(
        usage_limit_waiting(at("2026-10-14T12:00:30Z"), Some(at("2026-10-14T14:30:00Z"))),
        "#s1-working",
    )
    .await;
    let restated = next(
        usage_limit_waiting(at("2026-10-14T12:05:00Z"), Some(at("2026-10-14T15:00:00Z"))),
        "#s1-working",
    )
    .await;
    let waited = next(
        usage_limit_waited(at("2026-10-14T12:10:30Z")),
        "#s1-working",
    )
    .await;
    let thought = next(thought_at("2026-10-14T12:10:34Z").to_string(), "thought").await;
    let waiting_with_no_reset = next(
        usage_limit_waiting(at("2026-10-14T12:10:40Z"), None),
        "#s1-working",
    )
    .await;

    assert_eq!(
        waiting,
        [
            heading("30s"),
            step(
                "Waiting for the usage limit until 2026-10-14 14:30:00 UTC @ 2026-10-14T14:30:00Z"
            )
        ]
    );
    assert_eq!(
        restated,
        [step(
            "Waiting for the usage limit until 2026-10-14 15:00:00 UTC @ 2026-10-14T15:00:00Z"
        )],
        "the reset time stated last"
    );
    assert_eq!(
        waited,
        [
            heading("since 2026-10-14T12:10:00Z"),
            step("Working for 0s | since 2026-10-14T12:10:02Z")
        ],
        "the turn's time moves on by the 10m waited"
    );
    assert_eq!(
        thought,
        [
            (
                "#s1-entries beforeend".to_string(),
                Some("Waited 10m for the usage limit | 10m".to_string())
            ),
            (
                "#s1-entries beforeend".to_string(),
                Some("Thought for 9s | 9s".to_string())
            ),
        ],
        "12:00:25 to 12:10:34, but for the 10m waited"
    );
    assert_eq!(
        waiting_with_no_reset,
        [heading("40s"), step("Waiting for the usage limit")]
    );
}

#[test_log::test(tokio::test)]
async fn a_followed_calls_time_holds_still_while_its_session_waits_and_moves_on_by_the_wait() {
    let calling = format!(
        "{}{}\n{}\n",
        cloning("2026-10-14T12:00:00Z", 2.0, None),
        turn_marker(at("2026-10-14T12:00:02Z"), StartedBy::Brief),
        bash_call("2026-10-14T12:00:20Z", "t1", "cargo test"),
    );
    let pages = triaged(&calling, serde_json::Value::Null).await;
    let read = pages.page("/runs/1").await;
    let events_path = events_path(&read).unwrap().to_string();
    let mut events = stream_with_ids(&pages, &events_path, None).await;
    let output = format!("{TRIAGING}/output.jsonl");
    let mut call_line = async |line: String| {
        pages.append(&output, &format!("{line}\n"));
        let sent = transcript_events(&mut events, |sent| {
            sent.iter().any(|(_, data)| data.contains("s1-e2-line"))
        })
        .await;
        sent.iter()
            .flat_map(|(_, data)| patches(data))
            .filter(|(target, _, _)| target == "#s1-e2-line")
            .map(|(_, _, html)| read_line(select(&html, ".line")[0], usize::MAX))
            .collect::<Vec<_>>()
    };

    let waiting = call_line(usage_limit_waiting(at("2026-10-14T12:00:30Z"), None)).await;
    let waited = call_line(usage_limit_waited(at("2026-10-14T12:10:30Z"))).await;

    assert_eq!(waiting, ["Bash(cargo test) → running | 10s"]);
    assert_eq!(
        waited,
        ["Bash(cargo test) → running | since 2026-10-14T12:10:20Z"]
    );
}

/// Run 1 on #1, `Ship gh`: designed, with #5 and #6 filed, then through a
/// passed wait for checks, then at `implement` in its second round with
/// the outcome `outcome`, ended at 12:30 where it ended, failed for
/// "the harness stopped without a result" where it failed.
async fn through_the_pipeline(outcome: &str) -> Pages {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let ended = !matches!(outcome, "working" | "waiting");
    let last = match outcome {
        "waiting" => json!({
            "stage": "checks-again", "wait": true,
            "started_at": "2026-10-14T12:20:00Z",
        }),
        "done" => json!({
            "stage": "implement", "round": 2, "outcome": "done",
            "started_at": "2026-10-14T12:20:00Z", "ended_at": "2026-10-14T12:30:00Z",
            "outputs": [{"pull_request": 7}],
        }),
        _ => json!({
            "stage": "implement", "round": 2,
            "started_at": "2026-10-14T12:20:00Z",
        }),
    };
    pages
        .record(&json!({
            "item": 1,
            "id": 1,
            "started_at": "2026-10-14T12:00:00Z",
            "ended_at": ended.then_some("2026-10-14T12:30:00Z"),
            "outcome": outcome,
            "reason": (outcome == "failed").then_some("the harness stopped without a result"),
            "started_by": {
                "event": { "event": "issue_labeled", "label": "ready-for-agent", "actor": "alice" },
                "entry": 1,
            },
            "files": { "pipeline.yaml": "workers: {}\non: []\nstages: {}\n" },
            "stages": [
                {
                    "stage": "design", "outcome": "designed",
                    "started_at": "2026-10-14T12:00:00Z", "ended_at": "2026-10-14T12:05:00Z",
                    "outputs": [{"issue": 5}, {"issue": 6}],
                },
                {
                    "stage": "checks", "wait": true, "outcome": "passed",
                    "started_at": "2026-10-14T12:05:00Z", "ended_at": "2026-10-14T12:20:00Z",
                },
                last,
            ],
            "sessions": [],
        }))
        .await;
    pages
}

/// The Stages table's rows, each cell as a reader reads it, Outputs' items
/// joined by "; ".
fn stages_shown(html: &Html) -> Vec<Vec<String>> {
    select(html, "#stages tbody tr")
        .into_iter()
        .map(|row| {
            select_in(row, "th, td")
                .into_iter()
                .map(|cell| {
                    let items = select_in(cell, ".output");
                    if let Some(&name) = select_in(cell, ".stage-name").first() {
                        text(name)
                    } else if items.is_empty() {
                        text(cell)
                    } else {
                        items.into_iter().map(text).collect::<Vec<_>>().join("; ")
                    }
                })
                .collect()
        })
        .collect()
}

/// The run page's heading's badge, as its word and its classes.
fn heading_badge(html: &Html) -> (String, Vec<&str>) {
    let badges = select(html, "#heading .badge");
    assert_eq!(badges.len(), 1, "one badge in the heading");
    (text(badges[0]), badges[0].value().classes().collect())
}

#[test_log::test(tokio::test)]
async fn a_failed_runs_page_shows_its_badge_why_it_failed_and_each_stage_it_came_to() {
    let pages = through_the_pipeline("failed").await;

    let html = pages.page("/runs/1").await;

    let (word, classes) = heading_badge(&html);
    assert_eq!(word, "failed");
    assert!(classes.contains(&"badge-error"), "{classes:?}");
    let notices = select(&html, "#run-failed");
    assert_eq!(notices.len(), 1, "one notice");
    assert_eq!(
        text(notices[0]),
        "Run failed: the harness stopped without a result"
    );
    assert!(has_classes(notices[0], &["alert", "alert-error"]));
    assert_eq!(
        select(&html, "#stages thead th")
            .into_iter()
            .map(text)
            .collect::<Vec<_>>(),
        ["Stage", "Outcome", "Outputs", "Started", "Duration"]
    );
    assert_eq!(
        stages_shown(&html),
        [
            [
                "design",
                "designed",
                "#5; #6",
                "2026-10-14 12:00:00 UTC",
                "5m"
            ],
            ["checks", "passed", "", "2026-10-14 12:05:00 UTC", "15m"],
            ["implement", "failed", "", "2026-10-14 12:20:00 UTC", "10m"],
        ]
    );
    assert_eq!(
        hrefs(select(&html, "#stages .output a")),
        [
            format!("https://github.com/{REPO}/issues/5"),
            format!("https://github.com/{REPO}/issues/6"),
        ]
    );
    assert_eq!(
        select(&html, "#stages tbody th").len(),
        3,
        "a stage heads its row"
    );
    let failed = select(
        &html,
        "#stages tbody tr:last-child td:nth-child(2) .status-text",
    );
    assert_eq!(failed.len(), 1, "failed is a status text");
    assert_eq!(
        status_shown(failed[0]),
        StatusShown {
            tone: "error".into(),
            reads_as: "failed".into(),
        }
    );
    assert_eq!(
        alignments(&html, "#stages")[1],
        ["start", "start", "start", "start", "end"]
    );
    let order: Vec<String> = select(&html, "#run-failed, #stages, #transcript")
        .into_iter()
        .map(|part| part.attr("id").unwrap().to_string())
        .collect();
    assert_eq!(order, ["run-failed", "stages", "transcript"]);
}

#[test_log::test(tokio::test)]
async fn a_cancelled_runs_page_shows_its_last_stage_cancelled() {
    let pages = through_the_pipeline("cancelled").await;

    let html = pages.page("/runs/1").await;

    assert_eq!(heading_badge(&html).0, "cancelled");
    assert_eq!(select(&html, "#run-failed").len(), 0);
    assert_eq!(
        stages_shown(&html)[2],
        [
            "implement",
            "cancelled",
            "",
            "2026-10-14 12:20:00 UTC",
            "10m"
        ]
    );
    let words: Vec<String> = select(&html, "#stages .status-text")
        .into_iter()
        .map(text)
        .collect();
    assert_eq!(words, ["cancelled"]);
    assert_eq!(
        status_shown(select(&html, "#stages .status-text")[0]),
        StatusShown {
            tone: "neutral".into(),
            reads_as: "cancelled".into(),
        }
    );
}

#[test_log::test(tokio::test)]
async fn a_runs_page_shows_the_stage_it_is_at_working_or_waiting_for_as_long_as_so_far() {
    for (outcome, stage, word, tone, reads_as) in [
        ("working", "implement", "working", "info", "in flight"),
        (
            "waiting",
            "checks-again",
            "waiting",
            "base-content/60",
            "paused",
        ),
    ] {
        let pages = through_the_pipeline(outcome).await;

        let html = pages.page("/runs/1").await;

        assert_eq!(heading_badge(&html).0, outcome);
        let rows = stages_shown(&html);
        assert_eq!(rows[2][..3], [stage, word, ""], "{outcome}");
        let at = select(&html, "#stages tbody tr:last-child");
        let shown = select_in(at[0], ".status-text");
        assert_eq!(shown.len(), 1, "{outcome}");
        assert_eq!(
            status_shown(shown[0]),
            StatusShown {
                tone: tone.into(),
                reads_as: reads_as.into()
            },
            "{outcome}"
        );
        let ticking = select_in(at[0], "time.duration[data-since]");
        assert_eq!(
            ticking.first().and_then(|time| time.attr("data-since")),
            Some("2026-10-14T12:20:00Z"),
            "{outcome}"
        );
    }
}

#[test_log::test(tokio::test)]
async fn the_run_pages_stream_sends_its_stages_and_why_it_failed() {
    let pages = through_the_pipeline("failed").await;
    let mut events = stream(&pages, "/events/runs/1").await;

    let first = events.recv().await.unwrap();

    let first = regions(&first);
    let outline = region_of(&first, "outline");
    assert_eq!(stages_shown(outline).len(), 3);
    assert_eq!(
        text(select(outline, "#run-failed")[0]),
        "Run failed: the harness stopped without a result"
    );
    let (_, heading) = first.iter().find(|(id, _)| id == "heading").unwrap();
    assert_eq!(heading_badge(heading).0, "failed");
}

/// Run 1 on #1, `Ship gh`: designed, then through the loop `fix-checks`:
/// its checks failed, `fix-ci` made #7, then, where `outcome` is `done`,
/// its checks passed and the run left the loop for `review`, done at
/// 12:30; otherwise the run is at `fix-ci`, standing as `outcome`, ended at
/// 12:30 where it ended.
async fn through_a_loop(outcome: &str) -> Pages {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let ended = !matches!(outcome, "working" | "waiting");
    let checks_failed = json!({
        "stage": "checks", "wait": true, "outcome": "failed",
        "started_at": "2026-10-14T12:05:00Z", "ended_at": "2026-10-14T12:10:00Z",
    });
    let (fix_checks, then) = if outcome == "done" {
        (
            json!({
                "stage": "fix-checks", "outcome": "passed",
                "started_at": "2026-10-14T12:05:00Z", "ended_at": "2026-10-14T12:20:00Z",
                "stages": [
                    checks_failed,
                    {
                        "stage": "fix-ci", "outcome": "fixed",
                        "started_at": "2026-10-14T12:10:00Z", "ended_at": "2026-10-14T12:15:00Z",
                        "outputs": [{"pull_request": 7}],
                    },
                    {
                        "stage": "checks", "wait": true, "round": 2, "outcome": "passed",
                        "started_at": "2026-10-14T12:15:00Z", "ended_at": "2026-10-14T12:20:00Z",
                    },
                ],
            }),
            vec![json!({
                "stage": "review", "outcome": "approved",
                "started_at": "2026-10-14T12:20:00Z", "ended_at": "2026-10-14T12:30:00Z",
            })],
        )
    } else {
        (
            json!({
                "stage": "fix-checks",
                "started_at": "2026-10-14T12:05:00Z",
                "stages": [
                    checks_failed,
                    {
                        "stage": "fix-ci",
                        "started_at": "2026-10-14T12:10:00Z",
                        "outputs": [{"pull_request": 7}],
                    },
                ],
            }),
            vec![],
        )
    };
    let mut stages = vec![
        json!({
            "stage": "design", "outcome": "designed",
            "started_at": "2026-10-14T12:00:00Z", "ended_at": "2026-10-14T12:05:00Z",
        }),
        fix_checks,
    ];
    stages.extend(then);
    pages
        .record(&json!({
            "item": 1,
            "id": 1,
            "started_at": "2026-10-14T12:00:00Z",
            "ended_at": ended.then_some("2026-10-14T12:30:00Z"),
            "outcome": outcome,
            "reason": (outcome == "failed").then_some("the harness stopped without a result"),
            "started_by": {
                "event": { "event": "issue_labeled", "label": "ready-for-agent", "actor": "alice" },
                "entry": 1,
            },
            "files": { "pipeline.yaml": "workers: {}\non: []\nstages: {}\n" },
            "stages": stages,
            "sessions": [],
        }))
        .await;
    pages
}

/// Each row of the Stages table: its id, the row it is under, whether it
/// is hidden, and the number of spacers before its stage's name.
fn stage_rows(html: &Html) -> Vec<(String, Option<String>, bool, usize)> {
    select(html, "#stages tbody tr")
        .into_iter()
        .map(|row| {
            (
                row.attr("id").unwrap_or_default().to_string(),
                row.attr("data-fold-of").map(str::to_owned),
                row.attr("hidden").is_some(),
                select_in(row, "th .spacer.w-6.shrink-0").len(),
            )
        })
        .collect()
}

/// The group's button on the row `id`: whether it is expanded, what it
/// controls, and its accessible name while closed and while open.
fn group_button(html: &Html, id: &str) -> (String, String, Vec<String>) {
    let buttons = select(html, &format!("#{id} th button"));
    assert_eq!(buttons.len(), 1, "one button on {id}");
    let button = buttons[0];
    assert!(
        has_classes(button, &["btn", "btn-ghost", "btn-xs", "btn-square"]),
        "{id}"
    );
    (
        button.attr("aria-expanded").unwrap_or_default().to_string(),
        button.attr("aria-controls").unwrap_or_default().to_string(),
        select_in(button, ".sr-only")
            .into_iter()
            .map(text)
            .collect(),
    )
}

#[test_log::test(tokio::test)]
async fn a_loop_the_run_left_has_a_row_that_starts_closed_over_its_rounds() {
    let pages = through_a_loop("done").await;

    let html = pages.page("/runs/1").await;

    assert_eq!(
        stages_shown(&html),
        [
            ["design", "designed", "", "2026-10-14 12:00:00 UTC", "5m"],
            [
                "fix-checks",
                "passed",
                "#7",
                "2026-10-14 12:05:00 UTC",
                "15m"
            ],
            ["checks", "failed", "", "2026-10-14 12:05:00 UTC", "5m"],
            ["fix-ci", "fixed", "#7", "2026-10-14 12:10:00 UTC", "5m"],
            ["checks", "passed", "", "2026-10-14 12:15:00 UTC", "5m"],
            ["review", "approved", "", "2026-10-14 12:20:00 UTC", "10m"],
        ]
    );
    let row = |id: &str, of: Option<&str>, hidden: bool, depth: usize| {
        (id.to_string(), of.map(str::to_owned), hidden, depth)
    };
    assert_eq!(
        stage_rows(&html),
        [
            row("stage-1", None, false, 0),
            row("stage-2", None, false, 0),
            row("stage-3", Some("stage-2"), true, 1),
            row("stage-4", Some("stage-2"), true, 1),
            row("stage-5", Some("stage-2"), true, 1),
            row("stage-6", None, false, 0),
        ]
    );
    assert_eq!(
        group_button(&html, "stage-2"),
        (
            "false".into(),
            "stage-3 stage-4 stage-5".into(),
            vec![
                "Show the stages of fix-checks".into(),
                "Hide the stages of fix-checks".into()
            ]
        )
    );
    let named_by: Vec<&str> = select(&html, "#stage-2 th")
        .into_iter()
        .filter_map(|th| th.attr("aria-labelledby"))
        .collect();
    assert_eq!(
        named_by,
        ["stage-2-name"],
        "the row's header reads its name alone"
    );
    assert_eq!(text(select(&html, "#stage-2-name")[0]), "fix-checks");
    assert_eq!(
        select(&html, "#stage-1 th button").len(),
        0,
        "a stage that is no group has no button"
    );
    assert_eq!(
        select(&html, "#stage-1 th .chevron-slot.size-6").len(),
        1,
        "but an empty box in its place"
    );
}

/// A loop's row that starts open shows the run's status as a status text,
/// and its rounds, and while the run is in flight, its duration goes on.
#[test_log::test(tokio::test)]
async fn a_loop_the_run_is_in_or_failed_in_shows_the_runs_status_on_its_open_row() {
    for (outcome, ticks) in [("failed", false), ("working", true)] {
        let pages = through_a_loop(outcome).await;

        let html = pages.page("/runs/1").await;

        let status = select(&html, "#stage-2 td:nth-child(2) .status-text");
        assert_eq!(
            status.len(),
            1,
            "{outcome} is a status text on the loop's row"
        );
        assert_eq!(text(status[0]), outcome);
        assert_eq!(group_button(&html, "stage-2").0, "true", "{outcome}");
        assert!(
            stage_rows(&html).iter().all(|(_, _, hidden, _)| !hidden),
            "the loop's rounds show while {outcome}"
        );
        let since = select(&html, "#stage-2 time.duration[data-since]")
            .first()
            .and_then(|time| time.attr("data-since"));
        assert_eq!(since, ticks.then_some("2026-10-14T12:05:00Z"), "{outcome}");
    }
}

/// The labels of the screen's buttons, in order.
fn screen_buttons(html: &Html) -> Vec<String> {
    select(html, "#buttons button")
        .into_iter()
        .map(text)
        .collect()
}

#[test_log::test(tokio::test)]
async fn a_failed_runs_page_offers_resume_first_then_discard_which_asks_first() {
    let pages = through_the_pipeline("failed").await;

    let html = pages.page("/runs/1").await;

    assert_eq!(screen_buttons(&html)[..2], ["Resume", "Discard"]);
    let resume = select(
        &html,
        "#buttons form[hx-post='/runs/1/resume'] button[type=submit]",
    );
    assert_eq!(resume.len(), 1, "Resume posts at once");
    assert_eq!(
        select_in(resume[0], "svg")
            .first()
            .and_then(|svg| svg.attr("data-icon")),
        Some("play")
    );
    assert!(
        confirmations(&html).contains(&Confirmation {
            asking: "Discard".into(),
            question: "Discard run 1? This removes its unpushed work.".into(),
            turn_down: "Cancel".into(),
            action: "/runs/1/discard".into(),
            fields: vec![],
        }),
        "{:?}",
        confirmations(&html)
    );
}

#[test_log::test(tokio::test)]
async fn a_run_that_did_not_fail_or_was_discarded_offers_neither_resume_nor_discard() {
    for outcome in ["done", "working", "waiting", "cancelled"] {
        let pages = through_the_pipeline(outcome).await;

        let html = pages.page("/runs/1").await;

        let buttons = screen_buttons(&html);
        assert!(
            !buttons.iter().any(|b| b == "Resume" || b == "Discard"),
            "{outcome}: {buttons:?}"
        );
    }
    let pages = Pages::of(view()).await;
    pages
        .record(&json!({
            "id": 1, "item": 1, "outcome": "failed", "discarded": true,
            "started_at": "2026-10-14T12:00:00Z", "ended_at": "2026-10-14T12:30:00Z",
            "reason": "it timed out after 30m", "sessions": [],
        }))
        .await;

    let discarded = pages.page("/runs/1").await;

    assert!(
        !screen_buttons(&discarded)
            .iter()
            .any(|b| b == "Resume" || b == "Discard")
    );
}

#[test_log::test(tokio::test)]
async fn a_failed_run_whose_item_another_run_holds_offers_discard_and_not_resume() {
    let pages = through_the_pipeline("failed").await;
    pages
        .record(&json!({
            "id": 2, "item": 1, "outcome": "working",
            "started_at": "2026-10-14T13:00:00Z", "sessions": [],
        }))
        .await;

    let html = pages.page("/runs/1").await;

    let buttons = screen_buttons(&html);
    assert!(buttons.contains(&"Discard".to_string()), "{buttons:?}");
    assert!(!buttons.contains(&"Resume".to_string()), "{buttons:?}");
}

#[test_log::test(tokio::test)]
async fn resume_and_discard_say_what_serve_did_under_the_screens_buttons() {
    let pages = through_the_pipeline("failed").await;
    let web = pages.with_serve_answering(|_, _| Ok(()));

    let (resumed_status, resumed) = post(&web, "/runs/1/resume", &[SAME_ORIGIN], &[]).await;
    let (discarded_status, discarded) = post(&web, "/runs/1/discard", &[SAME_ORIGIN], &[]).await;
    let (other_site, _) = post(&web, "/runs/1/resume", &[CROSS_SITE], &[]).await;

    assert_eq!(resumed_status, 200);
    assert_eq!(said(&resumed), "Resumed run 1.");
    assert!(has_classes(
        select(&resumed, ".alert")[0],
        &["alert-success"]
    ));
    assert_eq!(discarded_status, 200);
    assert_eq!(said(&discarded), "Discarded run 1.");
    assert_eq!(other_site, 403);
    let html = pages.page("/runs/1").await;
    let targets: Vec<&str> = select(
        &html,
        "form[hx-post='/runs/1/resume'], form[hx-post='/runs/1/discard']",
    )
    .into_iter()
    .filter_map(|form| form.attr("hx-target"))
    .collect();
    assert_eq!(targets, ["#made", "#made"]);
}

#[test_log::test(tokio::test)]
async fn each_refusal_to_resume_or_discard_shows_as_a_failed_notice_with_its_message() {
    use linewright_core::api::FailedRunAct;
    use linewright_core::factory::NotDone;
    use linewright_core::runs::RunId;
    let pages = through_the_pipeline("failed").await;
    let run = |n| RunId::new(n).unwrap();
    for (refusal, message) in [
        (NotDone::NoSuchRun(run(1)), "No such run 1."),
        (NotDone::NotFailed(run(1)), "Run 1 is not failed."),
        (NotDone::Discarded(run(1)), "Run 1 was discarded."),
        (
            NotDone::Held {
                other: run(2),
                item: linewright_core::domain::Number(1),
            },
            "Run 2 holds #1.",
        ),
        (NotDone::Exiting, "`serve` took no request: it is exiting"),
    ] {
        let refused = std::sync::Mutex::new(Some(refusal));
        let web = pages.with_serve_answering(move |_, act| match act {
            FailedRunAct::Resume | FailedRunAct::Discard => {
                Err(match refused.lock().unwrap().take() {
                    Some(scripted) => scripted,
                    None => NotDone::Exiting,
                })
            }
        });

        let (_, answer) = post(&web, "/runs/1/resume", &[SAME_ORIGIN], &[]).await;

        assert_eq!(said(&answer), format!("Not resumed: {message}"));
        assert!(has_classes(select(&answer, ".alert")[0], &["alert-error"]));
    }
    let (_, unlinked) = post(&pages, "/runs/1/discard", &[SAME_ORIGIN], &[]).await;
    assert_eq!(
        said(&unlinked),
        "Not discarded: `serve` took no request: it is exiting"
    );
}

#[test_log::test(tokio::test)]
async fn the_run_page_follows_a_session_that_goes_on_after_a_later_one_with_its_calls_running() {
    let pages = Pages::of(view()).await.holding("Ship gh");
    let implementing = "sessions/issue-1/20261014T120000Z-implement";
    let reviewing = "sessions/issue-1/20261014T120100Z-review";
    let started = |time: &str, by| turn_marker(at(time), by);
    pages.write(&[
        (
            &format!("{implementing}/output.jsonl"),
            &format!(
                "{}\n{}\n{}\n{}\n",
                started("2026-10-14T12:00:00Z", StartedBy::Brief),
                bash_call("2026-10-14T12:00:20Z", "t1", "cargo build"),
                session_ended(at("2026-10-14T12:00:50Z")),
                started("2026-10-14T12:02:00Z", StartedBy::FollowUp),
            ),
        ),
        (
            &format!("{reviewing}/output.jsonl"),
            &format!(
                "{}\n{}\n",
                started("2026-10-14T12:01:00Z", StartedBy::Brief),
                session_ended(at("2026-10-14T12:01:50Z")),
            ),
        ),
    ]);
    pages
        .record(&json!({
            "item": 1,
            "id": 1,
            "started_at": "2026-10-14T12:00:00Z",
            "outcome": "working",
            "stages": [
                {"stage": "implement", "ended_at": "2026-10-14T12:00:50Z"},
                {"stage": "review", "ended_at": "2026-10-14T12:01:50Z"},
                {"stage": "rework", "started_at": "2026-10-14T12:02:00Z", "session": 1},
            ],
            "sessions": [ran(implementing), ran(reviewing)],
        }))
        .await;

    let read = pages.page("/runs/1").await;
    let events_path = events_path(&read).unwrap().to_string();
    let mut events = stream_with_ids(&pages, &events_path, None).await;
    let call = bash_call("2026-10-14T12:02:10Z", "t2", "cargo test");
    pages.append(
        &format!("{implementing}/output.jsonl"),
        &format!("{call}\n"),
    );
    let followed = transcript_events(&mut events, |sent| {
        sent.iter().any(|(_, data)| data.contains("cargo test"))
    })
    .await;

    assert!(
        entry_lines(&read)
            .iter()
            .any(|(_, line)| line == "Bash(cargo build) → interrupted | 30s"),
        "the call that its first stage cut short: {:?}",
        entry_lines(&read)
    );
    let added: Vec<String> = followed
        .iter()
        .flat_map(|(_, data)| patches(data))
        .filter_map(|(_, _, html)| {
            select(&html, ".line")
                .first()
                .map(|line| read_line(*line, usize::MAX))
        })
        .filter(|line| line.contains("cargo test"))
        .collect();
    assert_eq!(
        added,
        ["Bash(cargo test) → running | since 2026-10-14T12:02:10Z"],
        "the call its session makes now"
    );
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

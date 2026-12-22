//! The tools that show the work: each returns what its screen shows.

use super::*;

#[test_log::test(tokio::test)]
async fn get_board_returns_the_board_its_screen_shows() {
    let pages = Pages::of(a_ticket()).await;
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;
    let mcp = Mcp::new(&pages, &token);

    let board = mcp.shown("get_board", json!({})).await;

    assert_eq!(
        board,
        json!({
            "needing_a_person": 0,
            "people": [],
            "columns": ["needs-a-person", "ready", "working", "in-review", "done"],
            "lanes": [],
        })
    );
}

/// The board narrowed to the cards a person matches, and the people to choose
/// from, whoever is chosen among them.
#[test_log::test(tokio::test)]
async fn get_board_narrows_the_board_to_a_person() {
    let pages = Pages::of(a_ticket()).await;
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;
    let mcp = Mcp::new(&pages, &token);

    let narrowed = mcp.shown("get_board", json!({ "person": "bob" })).await;

    assert_eq!(narrowed["person"], "bob");
    assert_eq!(narrowed["people"], json!(["bob"]));
}

/// A run whose `implement` cost $1.50 on the fake clock's day, 2026-10-01,
/// and $1.00 on 2026-09-20, before the last 7 days.
async fn with_costs(pages: &Pages) {
    pages
        .record(&json!({
            "id": 1, "item": 1, "started_at": "2026-09-20T09:00:00Z",
            "ended_at": "2026-10-01T10:00:00Z", "sessions": [],
            "stages": [
                {"stage": "implement", "outcome": "done", "cost": {"opus": {"usd": 1.0}},
                    "started_at": "2026-09-20T09:00:00Z", "ended_at": "2026-09-20T10:00:00Z"},
                {"stage": "implement", "outcome": "done", "cost": {"opus": {"usd": 1.5}},
                    "started_at": "2026-10-01T09:00:00Z", "ended_at": "2026-10-01T10:00:00Z"},
            ],
        }))
        .await;
}

/// Without a window, the last 7 days, a bucket for each.
#[test_log::test(tokio::test)]
async fn get_dashboard_returns_the_cost_by_stage_of_the_last_7_days() {
    let pages = Pages::of(a_ticket()).await;
    with_costs(&pages).await;
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;
    let mcp = Mcp::new(&pages, &token);

    let dashboard = mcp.shown("get_dashboard", json!({})).await;

    let days = [
        "2026-09-25",
        "2026-09-26",
        "2026-09-27",
        "2026-09-28",
        "2026-09-29",
        "2026-09-30",
        "2026-10-01",
    ];
    assert_eq!(
        dashboard,
        json!({
            "cost_by_stage": {
                "window": "7d",
                "total": 1.5,
                "without_cost": 0,
                "buckets": days.map(|day| json!({ "first": day, "last": day })),
                "series": [
                    { "name": "implement", "costs": [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.5] },
                ],
            },
        })
    );
}

#[test_log::test(tokio::test)]
async fn get_dashboard_returns_the_window_it_is_given() {
    let pages = Pages::of(a_ticket()).await;
    with_costs(&pages).await;
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;
    let mcp = Mcp::new(&pages, &token);

    let dashboard = mcp.shown("get_dashboard", json!({ "window": "90d" })).await;

    let figures = &dashboard["cost_by_stage"];
    assert_eq!(figures["window"], "90d");
    assert_eq!(figures["total"], 2.5);
    assert_eq!(
        figures["buckets"][0],
        json!({ "first": "2026-07-04", "last": "2026-07-05" })
    );
}

#[test_log::test(tokio::test)]
async fn get_dashboard_refuses_a_window_it_does_not_have() {
    let pages = Pages::of(a_ticket()).await;
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;
    let mcp = Mcp::new(&pages, &token);

    for window in [json!("14d"), json!("7D"), json!(""), json!(7)] {
        let refused = mcp.call("get_dashboard", json!({ "window": window })).await;

        assert_eq!(
            refusal(&refused),
            "The argument window is not valid.",
            "{window}"
        );
    }
}

/// Its heading, its facts and its runs.
#[test_log::test(tokio::test)]
async fn get_item_returns_the_item_its_screen_shows() {
    let pages = Pages::of(a_ticket()).await.holding("Do the thing");
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;
    let mcp = Mcp::new(&pages, &token);

    let mut item = mcp.shown("get_item", json!({ "number": 1 })).await;

    assert!(
        item.as_object_mut()
            .unwrap()
            .remove("last_read")
            .is_some_and(|read| read.is_string())
    );
    assert_eq!(
        item,
        json!({
            "number": 1,
            "title": "Do the thing",
            "pull_request": false,
            "status": { "form": "left-alone" },
            "runs": [],
            "left_out": 0,
        })
    );
    assert_eq!(
        refusal(&mcp.call("get_item", json!({ "number": 9 })).await),
        "No such item #9"
    );
}

/// The Status stat, the parent and the waits, as the item's screen shows
/// them: the status with its card status and its card's line, the parent by
/// its number, and a row for each thing waited for.
#[test_log::test(tokio::test)]
async fn get_item_returns_the_status_the_parent_and_the_waits_its_screen_shows() {
    let pages = with_work(None).await;
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;
    let mcp = Mcp::new(&pages, &token);

    let bill = mcp.shown("get_item", json!({ "number": 2 })).await;

    let status = &bill["status"];
    assert_eq!(
        (&status["form"], &status["status"], &status["card_status"]),
        (&json!("status"), &json!("working"), &json!("in-flight")),
        "{bill}"
    );
    assert!(
        status["description"]
            .as_str()
            .is_some_and(|line| line.starts_with("implement · 12m")),
        "{bill}"
    );
    assert_eq!(
        (&bill["parent_issue"], &bill["filed_by"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(bill.get("waiting_for"), None);

    let waits = super::super::item::with_waits(linewright_core::engine::Hold::UsageLimit {
        harness: linewright_core::harness::HarnessKind::Claude,
        resets_at: None,
    })
    .await;
    let waits_token = token_of(&waits, Role::Viewer, "Vera Viewer").await;
    let waiting = Mcp::new(&waits, &waits_token)
        .shown("get_item", json!({ "number": 1 }))
        .await;

    assert_eq!(
        waiting["waiting_for"],
        json!([
            { "thing": { "kind": "run", "run_id": 7 }, "until": "the run ends or comes to a wait" },
            {
                "thing": { "kind": "issue", "number": 2, "title": "Fix the build" },
                "until": "the issue is closed"
            },
            { "thing": { "kind": "issue", "number": 3 }, "until": "the issue is closed" },
            { "thing": { "kind": "named", "name": "The drain" }, "until": "`serve` restarts" },
            {
                "thing": { "kind": "named", "name": "The claude usage limit" },
                "until": "no session waits for the claude usage limit"
            },
            {
                "thing": { "kind": "named", "name": "The environment" },
                "until": "the environment is built"
            },
            {
                "thing": { "kind": "named", "name": "The repository's files" },
                "until": "the default branch has files that Linewright can use"
            },
            {
                "thing": { "kind": "named", "name": "A place among the working runs" },
                "until": "fewer than `max-runs` runs work"
            },
        ])
    );
    assert_eq!(waiting["status"]["form"], "status", "{waiting}");

    let reset = super::super::item::with_waits(linewright_core::engine::Hold::UsageLimit {
        harness: linewright_core::harness::HarnessKind::Claude,
        resets_at: Some(at("2026-10-01T13:00:00Z")),
    })
    .await;
    let reset_token = token_of(&reset, Role::Viewer, "Vera Viewer").await;
    let with_a_reset = Mcp::new(&reset, &reset_token)
        .shown("get_item", json!({ "number": 1 }))
        .await;

    assert_eq!(
        with_a_reset["waiting_for"][4],
        json!({
            "thing": { "kind": "named", "name": "The claude usage limit" },
            "until": "2026-10-01 13:00:00 UTC"
        })
    );
}

/// The related items, as the item's screen shows them: the sub-issues in
/// GitHub's order, one that `serve` holds no copy of read with the item, and
/// the pull requests and the issues closed, each with its Status, as its own
/// Item shows it.
#[test_log::test(tokio::test)]
async fn get_item_returns_the_related_items_with_their_status() {
    let pages = super::super::item::with_a_pull_request().await;
    let unread = pages
        .store
        .open_issue("alice", "Someone else's work", "", &[]);
    pages
        .store
        .add_sub_issue_as("alice", linewright_core::domain::Number(1), unread)
        .unwrap();
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;
    let mcp = Mcp::new(&pages, &token);

    let invoices = mcp.shown("get_item", json!({ "number": 1 })).await;
    let bill = mcp.shown("get_item", json!({ "number": 2 })).await;
    let pull = mcp.shown("get_item", json!({ "number": 5 })).await;
    let own = mcp.shown("get_item", json!({ "number": 3 })).await;

    let sub_issues = &invoices["sub_issues"];
    assert_eq!(
        (&sub_issues["closed"], &sub_issues["total"]),
        (&json!(0), &json!(3)),
        "{invoices}"
    );
    let items = sub_issues["items"].as_array().unwrap();
    assert_eq!(
        items
            .iter()
            .map(|item| (&item["kind"], &item["number"], &item["title"]))
            .collect::<Vec<_>>(),
        [
            (&json!("read"), &json!(2), &json!("Bill a customer")),
            (&json!("read"), &json!(3), &json!("Send an invoice")),
            (&json!("read"), &json!(6), &json!("Someone else's work")),
        ]
    );
    assert_eq!(items[1]["status"], own["status"]);
    assert_eq!(items[2]["status"], json!({ "form": "left-alone" }));
    assert_eq!(
        (
            &items[0]["status"]["form"],
            &items[0]["status"]["card_status"]
        ),
        (&json!("status"), &json!("in-flight"))
    );
    let mut pull_requests = bill["pull_requests"].clone();
    let description = pull_requests[0]["status"]
        .as_object_mut()
        .unwrap()
        .remove("description");
    assert!(
        description.is_some_and(|line| line.as_str().unwrap().starts_with("review · ")),
        "{bill}"
    );
    assert_eq!(
        pull_requests,
        json!([{
            "kind": "read",
            "number": 5,
            "title": "Bill by mail",
            "status": { "form": "status", "status": "working", "card_status": "in-flight" },
        }])
    );
    assert_eq!(pull["status"]["card_status"], "in-flight");
    assert_eq!(
        pull["closes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| (&item["number"], &item["status"]["status"]))
            .collect::<Vec<_>>(),
        [
            (&json!(1), &invoices["status"]["status"]),
            (&json!(2), &bill["status"]["status"])
        ]
    );
    assert_eq!(pull["closes"][0]["status"], invoices["status"]);
}

/// The runs newest first, narrowed by the screen's filters.
#[test_log::test(tokio::test)]
async fn list_runs_lists_the_runs_newest_first_narrowed_and_100_or_limit_at_a_time() {
    let pages = super::super::runs::two_issues_triaged().await;
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;
    let mcp = Mcp::new(&pages, &token);

    let first = mcp.shown("list_runs", json!({ "limit": 1 })).await;
    let next = mcp
        .shown("list_runs", json!({ "limit": 1, "after": first["after"] }))
        .await;
    let narrowed = mcp
        .shown(
            "list_runs",
            json!({ "item": 1, "stage": "triage", "since": "2026-10-01" }),
        )
        .await;
    let past_one_left_out = mcp
        .shown("list_runs", json!({ "item": 1, "after": "2" }))
        .await;

    let [run] = first["runs"].as_array().unwrap().as_slice() else {
        panic!("one run: {first}");
    };
    assert_eq!(
        (
            &run["id"],
            &run["item"],
            &run["stage"],
            &run["started_at"],
            &run["duration_seconds"],
            &run["outcome"]
        ),
        (
            &json!(2),
            &json!(2),
            &json!("triage"),
            &json!("2026-10-01T12:05:00Z"),
            &json!(150),
            &json!("done")
        )
    );
    assert_eq!(
        (&first["left_out"], &first["after"]),
        (&json!(1), &json!("2"))
    );
    assert_eq!(next["runs"][0]["id"], 1);
    assert_eq!(
        (&next["left_out"], &next["after"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(narrowed["runs"].as_array().unwrap().len(), 1);
    assert_eq!(narrowed["runs"][0]["id"], 1);
    assert_eq!(past_one_left_out, narrowed);
    assert_eq!(
        refusal(&mcp.call("list_runs", json!({ "since": "lately" })).await),
        r#"since: "lately" is not a time (2026-10-14T12:00:00Z), a date (2026-10-14) or a duration (2h)"#
    );
}

/// The facts about Linewright that `status` shows, when it shows them, and the
/// environment's builds.
#[test_log::test(tokio::test)]
async fn get_server_returns_the_facts_about_linewright_its_screen_shows() {
    let pages = Pages::of(a_ticket()).await;
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;

    let server = Mcp::new(&pages, &token)
        .shown("get_server", json!({}))
        .await;

    assert_eq!(server["builds"], json!([]));
    assert_eq!(server["linewright"]["working_runs"], 0);
    assert_eq!(
        server["linewright"]["polls"],
        json!({ "last": "2026-10-01T12:00:00Z", "next": "2026-10-01T12:01:00Z" })
    );
    assert_eq!(server["linewright"]["drain"], Value::Null);
}

/// Its heading, its sessions' settings and its transcripts: the latest 100
/// entries, or the latest `limit`, with how many were left out and the `before`
/// that gives the ones before them, in full with `verbose`.
#[test_log::test(tokio::test)]
async fn get_run_returns_the_run_and_its_latest_entries_and_the_earlier_ones_before_them() {
    let pages = super::super::run::implemented_as_recorded().await;
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;
    let mcp = Mcp::new(&pages, &token);

    let all = mcp.shown("get_run", json!({ "run_id": "1" })).await;
    let latest = mcp
        .shown("get_run", json!({ "run_id": "1", "limit": 2 }))
        .await;
    let before = mcp
        .shown(
            "get_run",
            json!({ "run_id": "1", "limit": 2, "before": latest["before"] }),
        )
        .await;
    let verbose = mcp
        .shown("get_run", json!({ "run_id": "1", "verbose": true }))
        .await;

    assert_eq!(all["id"], 1);
    assert_eq!(all["item"], 1);
    assert_eq!(all["stage"], "implement");
    assert_eq!(all["outcome"], "done");
    assert_eq!(all["duration_seconds"], 240);
    assert_eq!(all["sessions"][0]["session"], 1);
    assert_eq!(all["sessions"][0]["model"], "claude-opus-5-5");
    assert_eq!(all["sessions"][0]["effort"], "medium");
    let entries = all["entries"].as_array().unwrap();
    let n = entries.len();
    assert!(n > 4, "{all}");
    assert_eq!(
        (&all["left_out"], &all["before"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(latest["entries"].as_array().unwrap(), &entries[n - 2..]);
    assert_eq!(latest["left_out"], n - 2);
    assert_eq!(
        before["entries"].as_array().unwrap(),
        &entries[n - 4..n - 2]
    );
    assert_eq!(before["left_out"], n - 4);
    let has_input = |shown: &Value| {
        shown["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry.get("input").is_some())
    };
    assert!(!has_input(&all), "{all}");
    assert!(has_input(&verbose), "{verbose}");
    let prompt = |shown: &Value| {
        let mut prompt = shown["entries"][0].clone();
        let prompt = prompt.as_object_mut().unwrap();
        ["type", "stage", "summary", "text"].map(|key| prompt.remove(key).unwrap_or_default())
    };
    assert_eq!(
        prompt(&all),
        [
            json!("prompt"),
            json!("implement"),
            json!("# Your task"),
            Value::Null
        ]
    );
    assert_eq!(
        prompt(&verbose),
        [
            json!("prompt"),
            json!("implement"),
            json!("# Your task"),
            json!("# Your task\n\nImplement the ticket below.\n")
        ]
    );
    assert_eq!(
        refusal(&mcp.call("get_run", json!({ "run_id": "9" })).await),
        "No such run 9"
    );
    assert_eq!(
        refusal(
            &mcp.call("get_run", json!({ "run_id": "43/implement-1" }))
                .await
        ),
        "\"43/implement-1\" is not a run ID"
    );
}

/// What the local API answers at `path`, as a monitoring command's `--json`
/// prints it.
async fn answered(pages: &Pages, path: &str) -> Value {
    let router = linewright_core::api::router(pages.sources.clone(), CancellationToken::new());
    let path = format!("/api{path}");
    let (status, body) =
        status_and_body(routed(&router, hyper::Method::GET, Some("localhost"), &path).await).await;
    assert_eq!(status, 200, "{path}: {body}");
    serde_json::from_str(&body).unwrap_or_else(|e| panic!("{path}: {e}: {body}"))
}

/// A fact that `status`, `runs`, `explain` and `logs` also give in `--json` has
/// the name it has there, here with the same value on the same world. The
/// status is the exception: `explain` gives it by its name alone, and the
/// tool with its card.
#[test_log::test(tokio::test)]
async fn the_facts_a_monitoring_commands_json_also_gives_have_its_names() {
    let pages = super::super::run::implemented_as_recorded().await;
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;
    let mcp = Mcp::new(&pages, &token);

    let server = mcp.shown("get_server", json!({})).await;
    let item = mcp.shown("get_item", json!({ "number": 1 })).await;
    let runs = mcp.shown("list_runs", json!({ "item": 1 })).await;
    let run = mcp.shown("get_run", json!({ "run_id": "1" })).await;
    let verbose = mcp
        .shown("get_run", json!({ "run_id": "1", "verbose": true }))
        .await;
    let status = answered(&pages, "/status").await;
    let mut explained = answered(&pages, "/items/1").await;
    let listed = answered(&pages, "/runs?item=1").await;
    let transcript: linewright_core::transcript::Transcript =
        serde_json::from_value(answered(&pages, "/logs?run=1").await).unwrap();

    assert_eq!(server["linewright"], status["linewright"]);
    explained.as_object_mut().unwrap().remove("last_read");
    let explained_status = explained.as_object_mut().unwrap().remove("status").unwrap();
    assert_eq!(explained_status, item["status"]["status"]);
    let mut item = item.clone();
    item.as_object_mut().unwrap().remove("last_read");
    assert_eq!(
        shared(&item, &explained),
        ["number", "pull_request", "title"]
    );
    assert_eq!(runs["runs"], listed["runs"]);
    let listed_run = &listed["runs"][0];
    let mut heading = run.clone();
    heading.as_object_mut().unwrap().remove("sessions");
    assert_eq!(
        shared(&heading, listed_run),
        [
            "discarded",
            "duration_seconds",
            "id",
            "item",
            "outcome",
            "pull",
            "stage",
            "started_at"
        ]
    );
    for (session, listed_session) in run["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .zip(listed_run["sessions"].as_array().unwrap())
    {
        assert_eq!(
            shared(session, listed_session),
            ["effort", "layers", "model"]
        );
    }
    for (shown, verbosity) in [
        (&run, linewright_core::transcript::lines::Verbosity::Compact),
        (
            &verbose,
            linewright_core::transcript::lines::Verbosity::Full,
        ),
    ] {
        let logged: Vec<Value> =
            linewright_core::transcript::lines::json_lines(&transcript, verbosity)
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
        let headers = |kind: &str| -> Vec<Value> {
            logged
                .iter()
                .filter(|line| line["type"] == kind)
                .cloned()
                .collect()
        };
        assert_eq!(
            headers("session")
                .iter()
                .map(|session| (session["session"].clone(), session["started_at"].clone()))
                .collect::<Vec<_>>(),
            shown["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|session| (session["session"].clone(), session["started_at"].clone()))
                .collect::<Vec<_>>()
        );
        let of_type = |lines: &[Value], kind: &str| -> Vec<Value> {
            lines
                .iter()
                .filter(|line| line["type"] == kind)
                .map(|line| {
                    let mut line = line.clone();
                    line.as_object_mut().unwrap().remove("id");
                    line
                })
                .collect()
        };
        let shown = shown["entries"].as_array().unwrap();
        for kind in ["message", "tool", "clone", "maintenance", "follow-up"] {
            assert_eq!(
                of_type(shown, kind),
                of_type(&logged, kind),
                "{kind}, {verbosity:?}"
            );
        }
        let texts = |lines: Vec<Value>| -> Vec<Value> {
            lines
                .into_iter()
                .map(|line| line["text"].clone())
                .filter(|text| !text.is_null())
                .collect()
        };
        assert_eq!(
            texts(of_type(shown, "thought")),
            texts(of_type(&logged, "thinking")),
            "{verbosity:?}"
        );
        if verbosity == linewright_core::transcript::lines::Verbosity::Full {
            assert_eq!(
                texts(of_type(shown, "prompt")),
                texts(of_type(&logged, "prompt"))
            );
        }
        assert_ne!(of_type(shown, "tool"), [] as [Value; 0]);
    }
}

/// An item, by the names `explain --json` gives its facts, but for its status,
/// which `explain` gives by its name alone.
#[test_log::test(tokio::test)]
async fn get_items_facts_have_the_names_explain_gives_them() {
    let pages = Pages::of(view()).await;
    let unlabeled = pages
        .store
        .open_issue("maintainer", "Old idea", "Maybe.", &[]);
    let token = token_of(&pages, Role::Viewer, "Vera Viewer").await;

    let item = Mcp::new(&pages, &token)
        .shown("get_item", json!({ "number": unlabeled.0 }))
        .await;
    let mut explained = answered(&pages, &format!("/items/{}", unlabeled.0)).await;

    let read_again = explained
        .as_object_mut()
        .unwrap()
        .remove("last_read")
        .unwrap();
    assert!(item["last_read"].is_string() && read_again.is_string());
    let status = explained.as_object_mut().unwrap().remove("status").unwrap();
    assert_eq!(
        (status, &item["status"]["form"]),
        (serde_json::Value::Null, &json!("left-alone"))
    );
    assert_eq!(
        shared(&item, &explained),
        ["number", "pull_request", "title"]
    );
}

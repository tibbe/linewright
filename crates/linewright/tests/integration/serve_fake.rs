//! `serve-fake`, through the system: what an agent serves the web UI with to
//! drive it in a browser, over the seed's fake GitHub and fake agent.

use std::process::Stdio;
use std::time::Duration;

use scraper::{Html, Selector};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

/// A running `serve-fake`, the address it said it serves the web UI on, the
/// command it said gives the browser its time, and the `Cookie` of a
/// browser it signed in.
struct Served {
    child: Child,
    url: String,
    browser_clock: String,
    cookie: String,
}

impl Served {
    /// Starts `serve-fake`, failing unless it says its two lines within a
    /// minute.
    #[expect(clippy::disallowed_methods, reason = "waits on the real clock")]
    async fn start() -> Served {
        let mut child = Command::new(env!("CARGO_BIN_EXE_serve-fake"))
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap_or_else(|e| panic!("starting serve-fake: {e}"));
        let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
        let said = tokio::time::timeout(Duration::from_secs(60), async {
            let url = lines.next_line().await.ok().flatten();
            let browser_clock = lines.next_line().await.ok().flatten();
            url.zip(browser_clock)
        })
        .await;
        let (url, browser_clock) = said
            .unwrap_or_else(|_| panic!("serve-fake said nothing in time"))
            .unwrap_or_else(|| panic!("serve-fake said too little"));
        let cookie = signed_in(&url)
            .await
            .unwrap_or_else(|e| panic!("signing in to serve-fake: {e:#}"));
        Served {
            child,
            url,
            browser_clock,
            cookie,
        }
    }

    /// A GET of `url` from the signed-in browser.
    fn get(&self, url: &str) -> reqwest::RequestBuilder {
        browser()
            .build()
            .expect("a browser")
            .get(url)
            .header("Cookie", &self.cookie)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.url.trim_end_matches('/'))
    }

    /// The page at `path`, failing unless it is there.
    async fn page(&self, path: &str) -> Html {
        let url = self.url(path);
        let response = self
            .get(&url)
            .send()
            .await
            .unwrap_or_else(|e| panic!("reading {url}: {e}"));
        assert_eq!(response.status(), 200, "{url}");
        let text = response
            .text()
            .await
            .unwrap_or_else(|e| panic!("reading {url}: {e}"));
        Html::parse_document(&text)
    }

    /// The page at `path` once `shows` holds of it, failing after a minute.
    #[expect(clippy::disallowed_methods, reason = "waits on the real clock")]
    async fn eventually_page(&self, path: &str, shows: impl Fn(&Html) -> bool) -> Html {
        let waited = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let html = self.page(path).await;
                if shows(&html) {
                    return html;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await;
        waited.unwrap_or_else(|_| panic!("{path} never showed it"))
    }

    /// Stops `serve-fake` as `SIGQUIT` does, failing unless it exits 0
    /// within 30 seconds.
    #[expect(clippy::disallowed_methods, reason = "waits on the real clock")]
    async fn stop(mut self) {
        let pid = self.child.id().expect("serve-fake is running");
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid.try_into().expect("a PID")).expect("a PID"),
            rustix::process::Signal::QUIT,
        )
        .unwrap_or_else(|e| panic!("stopping serve-fake: {e}"));
        let status = tokio::time::timeout(Duration::from_secs(30), self.child.wait())
            .await
            .unwrap_or_else(|_| panic!("serve-fake did not stop in time"))
            .unwrap_or_else(|e| panic!("waiting for serve-fake: {e}"));
        assert!(status.success(), "{status}");
    }
}

/// A browser as the `verify-web-ui` skill opens it: one that takes
/// `serve-fake`'s self-signed certificate.
fn browser() -> reqwest::ClientBuilder {
    reqwest::Client::builder().tls_danger_accept_invalid_certs(true)
}

/// Signs a browser in to the web UI at `url` as the first account of
/// `serve-fake`'s fake Google, as a browser does, following each redirect
/// by hand: the `Cookie` it then sends.
async fn signed_in(url: &str) -> anyhow::Result<String> {
    use anyhow::Context as _;
    let client = browser()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let location = |response: &reqwest::Response| -> anyhow::Result<String> {
        Ok(response
            .headers()
            .get("location")
            .context("no Location")?
            .to_str()?
            .to_string())
    };
    let cookie = |response: &reqwest::Response| -> anyhow::Result<String> {
        let set = response
            .headers()
            .get("set-cookie")
            .context("no Set-Cookie")?
            .to_str()?;
        Ok(set.split(';').next().unwrap_or_default().to_string())
    };
    let origin = url.trim_end_matches('/');
    let begun = client
        .post(format!("{origin}/auth/google"))
        .header("Origin", origin)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body("return=%2F")
        .send()
        .await?;
    let sign_in = cookie(&begun)?;
    let authorize = reqwest::Url::parse(&location(&begun)?)?;
    let choosing = Html::parse_document(&client.get(authorize.clone()).send().await?.text().await?);
    let first = attributes(&choosing, "li a", "href")
        .into_iter()
        .next()
        .context("the fake Google offers no account")?;
    let chosen = client.get(authorize.join(&first)?).send().await?;
    let back = client
        .get(location(&chosen)?)
        .header("Cookie", sign_in)
        .send()
        .await?;
    anyhow::ensure!(back.status() == 303, "signing in: {}", back.status());
    cookie(&back)
}

fn attributes(html: &Html, selector: &str, attribute: &str) -> Vec<String> {
    html.select(&Selector::parse(selector).unwrap())
        .filter_map(|element| element.attr(attribute))
        .map(str::to_string)
        .collect()
}

fn text(html: &Html) -> String {
    html.select(&Selector::parse("body").unwrap())
        .flat_map(|body| body.text())
        .collect()
}

/// The links `html` has to a run.
fn runs(html: &Html) -> Vec<String> {
    attributes(html, "a[href^='/runs/']", "href")
}

/// When each duration `html` shows still running started, which the
/// browser counts from.
fn running_since(html: &Html) -> Vec<String> {
    attributes(html, "time[data-since]", "data-since")
}

/// Each time `html` shows: the instants its `time` elements say, leaving out
/// the settled durations, which ISO 8601 starts with `P`, and when each
/// running duration started.
fn times(html: &Html) -> Vec<String> {
    let mut times: Vec<String> = attributes(html, "time[datetime]", "datetime")
        .into_iter()
        .filter(|time| !time.starts_with('P'))
        .collect();
    times.extend(running_since(html));
    times
}

#[test_log::test(tokio::test)]
async fn serve_fake_serves_the_board_and_the_earlier_runs_over_https() {
    let served = Served::start().await;
    assert!(
        served.url.starts_with("https://127.0.0.1:") && served.url.ends_with('/'),
        "{}",
        served.url
    );

    let board = served
        .eventually_page("/", |html| text(html).contains("Needs a person"))
        .await;
    let listed = served
        .eventually_page("/runs", |html| !runs(html).is_empty())
        .await;

    assert_eq!(
        board
            .select(&Selector::parse("h2.column").unwrap())
            .map(|column| column.text().collect::<String>())
            .collect::<Vec<_>>(),
        ["Needs a person", "Ready", "Working", "In review", "Done"]
    );
    let run = runs(&listed).into_iter().next().expect("a run");
    served.page(&run).await;

    served.stop().await;
}

#[test_log::test(tokio::test)]
async fn serve_fake_runs_its_seeded_pipeline_on_its_labeled_issue_through_the_record() {
    let served = Served::start().await;

    let listed = served
        .eventually_page("/runs?item=1&stage=split", |html| {
            text(html).contains("done")
        })
        .await;

    let [run] = &runs(&listed)[..] else {
        panic!("one run on #1 went through `split`: {:?}", runs(&listed));
    };
    served.page(run).await;
    served.stop().await;
}

#[test_log::test(tokio::test)]
#[expect(clippy::disallowed_methods, reason = "waits on the real clock")]
async fn serve_fake_and_the_browser_clock_it_names_tell_the_time_from_the_seeds_start() {
    let served = Served::start().await;

    let page = served
        .eventually_page("/server", |html| !times(html).is_empty())
        .await;

    let times = times(&page);
    assert!(
        times.iter().all(|time| time.starts_with("2026-03-02T09:0")),
        "{times:?}"
    );
    let shift: i64 = served
        .browser_clock
        .strip_prefix(
            "playwright-cli run-code \"async page => { await page.clock.setSystemTime(Date.now() + (",
        )
        .and_then(|rest| rest.strip_suffix(")); }\""))
        .unwrap_or_else(|| panic!("{}", served.browser_clock))
        .parse()
        .unwrap();
    let browser = chrono::Utc::now() + chrono::TimeDelta::milliseconds(shift);
    assert!(
        browser.to_rfc3339().starts_with("2026-03-02T09:0"),
        "{browser}"
    );

    served.stop().await;
}

#[test_log::test(tokio::test)]
async fn serve_fake_seeds_an_ended_benchmark_run_with_leaks_and_trials_without_a_score_and_a_cancelled_one_with_no_score()
 {
    let served = Served::start().await;

    let page = served.page("/benchmark-runs/1").await;

    let shown = text(&page);
    for said in [
        "8 of 8",
        "1 leak",
        "No score. Linewright cannot run the task: it has no event",
        "No score. The scorer gave up",
        "No score. The build of its environment failed.",
        "gh pr view 4 --comments",
    ] {
        assert!(shown.contains(said), "{said:?} is not in {shown}");
    }
    assert_eq!(
        attributes(&page, r#"nav[aria-label="Breadcrumb"] a"#, "href"),
        ["/benchmarks", "/benchmarks/1"]
    );
    let opened = attributes(&page, "#configurations tr[id$=_details] a", "href");
    assert_eq!(opened.len(), 2, "{opened:?}");
    for transcript in opened {
        let read = text(&served.page(&transcript).await);
        assert!(
            read.contains("The board's columns now carry their names.")
                || read.contains("The trial passes, and it read nothing it should not."),
            "{transcript}: {read}"
        );
    }
    let cancelled = served.page("/benchmark-runs/2").await;
    assert!(
        attributes(&cancelled, "#chart button.point", "id").is_empty()
            && text(&cancelled).contains("No results"),
        "{}",
        cancelled.html()
    );
    let trials: Vec<String> = cancelled
        .select(
            &Selector::parse("#configurations tr[id*=_trial-]:not([id$=_details]) > th + td")
                .unwrap(),
        )
        .map(|cell| cell.text().collect::<String>().trim().to_string())
        .collect();
    assert_eq!(trials, ["cancelled", "cancelled", "cancelled", "cancelled"]);
    let facts = text(&cancelled);
    assert!(
        facts.contains("2 of 4") && facts.contains("$0.43"),
        "the run the cancel stopped has ended and counts in the cost: {facts}"
    );
    let stopped: Vec<String> = attributes(&cancelled, "#configurations tr[id$=_details] a", "href");
    assert_eq!(stopped.len(), 1, "{stopped:?}");
    let read = text(&served.page(&stopped[0]).await);
    assert!(
        read.contains("The board's columns are half named when the run stops."),
        "{}: {read}",
        stopped[0]
    );

    served.stop().await;
}

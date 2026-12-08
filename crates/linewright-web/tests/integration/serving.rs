use super::*;

/// The pages of #1.
async fn pages() -> Pages {
    Pages::of(a_ticket()).await.holding("Do the thing")
}

#[test_log::test(tokio::test)]
async fn pages_run_only_linewrights_own_scripts_and_assets_are_kept_for_good() {
    let pages = pages().await;

    let page = pages.response("/items/1").await;
    let html = pages.page("/items/1").await;
    let scripts: Vec<String> = select(&html, "script[src]")
        .into_iter()
        .map(|script| script.attr("src").unwrap().to_string())
        .collect();
    let stale = pages.response("/assets/htmx-0000000000000000.min.js").await;

    assert_eq!(
        page.headers()["content-security-policy"],
        "default-src 'self'; img-src 'self' data: https://github.com https://avatars.githubusercontent.com https://*.googleusercontent.com; frame-ancestors 'none'"
    );
    assert_eq!(select(&html, "script:not([src])").len(), 0);
    let named: Vec<(&str, &str)> = scripts
        .iter()
        .map(|script| {
            let name = script.strip_prefix("/assets/").unwrap();
            let (hashed, extension) = name.split_once('.').unwrap();
            let (stem, _hash) = hashed.rsplit_once('-').unwrap();
            (stem, extension)
        })
        .collect();
    assert_eq!(
        named,
        [("htmx", "min.js"), ("hx-sse", "js"), ("linewright", "js")]
    );
    for script in &scripts {
        let asset = pages.response(script).await;
        assert_eq!(asset.status(), 200, "{script}");
        assert_eq!(
            asset.headers()["content-type"],
            "text/javascript; charset=utf-8"
        );
        assert!(
            asset.headers()["cache-control"]
                .to_str()
                .unwrap()
                .contains("immutable")
        );
    }
    assert_eq!(stale.status(), 404);
}

/// The status of `router`'s answer to a GET of `path` with `host` as its
/// `Host`, or none, from a browser holding the cookies `cookie`.
async fn status_at(router: &Router, host: Option<&str>, path: &str, cookie: &str) -> u16 {
    routed_with_cookie(router, hyper::Method::GET, host, path, cookie)
        .await
        .status()
        .as_u16()
}

/// A page, its event stream and an asset of it.
async fn a_page_its_stream_and_an_asset(pages: &Pages) -> [String; 3] {
    let html = pages.page("/items/1").await;
    let script = select(&html, "script[src]")[0]
        .attr("src")
        .unwrap()
        .to_string();
    ["/items/1".into(), "/events/items/1".into(), script]
}

#[test_log::test(tokio::test)]
async fn the_ui_answers_the_public_urls_host() {
    let pages = pages().await;
    let ui = pages.at("https://Linewright.Example.com");

    for path in a_page_its_stream_and_an_asset(&pages).await {
        assert_eq!(
            status_at(
                &ui,
                Some("LINEWRIGHT.example.com:8081"),
                &path,
                pages.cookie()
            )
            .await,
            200,
            "{path}"
        );
    }
}

#[test_log::test(tokio::test)]
async fn the_ui_refuses_any_other_host_or_none_as_misdirected_and_logs_it() {
    let pages = pages().await;
    let ui = pages.at("https://linewright.example.com");
    let paths = a_page_its_stream_and_an_asset(&pages).await;

    for path in paths {
        for (host, reason) in [(Some("evil.example"), "public-url"), (None, "no Host")] {
            let (log, _guard) = Log::capture();

            let status = status_at(&ui, host, &path, pages.cookie()).await;

            assert_eq!(status, 421, "{host:?} {path}");
            let refused = log.lines("WARN");
            assert_eq!(refused.len(), 1, "{host:?} {path}: {refused:?}");
            assert!(
                refused[0].contains(&format!("host={}", host.unwrap_or("none"))),
                "{}",
                refused[0]
            );
            assert!(refused[0].contains(reason), "{}", refused[0]);
        }
    }
}

#[test_log::test(tokio::test)]
async fn a_pages_stream_passes_through_a_proxy_unbuffered_unchanged_and_uncached() {
    let pages = pages().await;

    let response = pages.response("/events/items/1").await;

    assert_eq!(response.status(), 200);
    assert_passes_through_a_proxy(response.headers());
}

/// A `serve` restarted after a drain serves the web UI on the address the
/// one before it had, though a page's stream was still open as it stopped.
#[test_log::test(tokio::test)]
#[expect(clippy::disallowed_methods, reason = "waits on the real clock")]
async fn a_web_ui_stopped_with_a_stream_open_frees_its_address() {
    let pages = pages().await;
    let ui = pages.listen().await;
    let address = ui.local_address();
    let connection = tokio::net::TcpStream::connect(address).await.unwrap();
    let stream = send_over(
        connection,
        hyper::Method::GET,
        Some(UI_HOST),
        "/events/",
        &[("Cookie", pages.cookie())],
    )
    .await;
    assert_eq!(stream.status(), 200);

    tokio::time::timeout(Duration::from_secs(10), ui.stop())
        .await
        .expect("the web UI stops");

    std::net::TcpListener::bind(address).expect("the web UI's address is free");
    drop(stream);
}

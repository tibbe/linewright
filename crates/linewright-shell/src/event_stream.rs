//! The response of every event stream, so that each passes through a reverse
//! proxy in front unbuffered, unchanged and uncached.

#![allow(
    clippy::disallowed_types,
    reason = "every event stream's response is built here, from `Sse`"
)]

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderName, HeaderValue, header};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::{Stream, StreamExt as _};

use linewright_core::clock::Clock;

/// The longest a stream goes without sending anything: "at least every 15
/// seconds".
const KEEP_ALIVE: Duration = Duration::from_secs(15);

/// Asks nginx to pass each event on as it is sent
/// (<https://nginx.org/en/docs/http/ngx_http_proxy_module.html#proxy_buffering>).
const X_ACCEL_BUFFERING: HeaderName = HeaderName::from_static("x-accel-buffering");

/// Asks every cache to keep no copy and leave the stream unchanged (RFC 9111,
/// section 5.2.2).
const NO_STORE_NO_TRANSFORM: HeaderValue = HeaderValue::from_static("no-store, no-transform");

/// An event stream's response, sending `events` and, after each quiet
/// `KEEP_ALIVE` by `clock`, a comment line.
pub fn respond<S>(clock: Arc<dyn Clock>, events: S) -> Response
where
    S: Stream<Item = Result<Event, Infallible>> + Send + 'static,
{
    let mut response = Sse::new(kept_alive(clock, events)).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, NO_STORE_NO_TRANSFORM);
    headers.insert(X_ACCEL_BUFFERING, HeaderValue::from_static("no"));
    response
}

/// `events`, and a comment line after each quiet `KEEP_ALIVE` by `clock`:
/// <https://html.spec.whatwg.org/multipage/server-sent-events.html#authoring-notes>.
fn kept_alive<S>(
    clock: Arc<dyn Clock>,
    events: S,
) -> impl Stream<Item = Result<Event, Infallible>> + Send + 'static
where
    S: Stream<Item = Result<Event, Infallible>> + Send + 'static,
{
    futures_util::stream::unfold(
        (Box::pin(events), clock),
        |(mut events, clock)| async move {
            let quiet_until = clock.instant() + KEEP_ALIVE;
            let sent = tokio::select! {
                event = events.next() => event?,
                () = clock.sleep_until_instant(quiet_until) => Ok(Event::default().comment("")),
            };
            Some((sent, (events, clock)))
        },
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::body::Body;
    use futures_util::FutureExt as _;
    use http_body_util::BodyExt as _;

    use super::*;
    use linewright_core::testing::FakeClock;

    /// What the stream has sent once all it can send now is read.
    fn sent_now(body: &mut Body) -> String {
        let mut sent = String::new();
        while let Some(Some(Ok(frame))) = body.frame().now_or_never() {
            sent.push_str(std::str::from_utf8(frame.data_ref().unwrap()).unwrap());
        }
        sent
    }

    #[test_log::test]
    fn a_quiet_stream_sends_a_comment_15_seconds_after_its_last_event_and_none_before() {
        let clock = Arc::new(FakeClock::new());
        let events = futures_util::stream::once(std::future::ready(Ok(Event::default().data("a"))))
            .chain(futures_util::stream::pending());
        let mut body = respond(clock.clone(), events).into_body();
        let just_short = chrono::TimeDelta::seconds(15) - chrono::TimeDelta::milliseconds(1);
        let last = chrono::TimeDelta::milliseconds(1);

        let mut sent = vec![sent_now(&mut body)];
        for step in [just_short, last, just_short, last] {
            clock.advance(step);
            sent.push(sent_now(&mut body));
        }

        assert_eq!(sent, ["data: a\n\n", "", ": \n\n", "", ": \n\n"]);
    }
}

//! <https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api#exceeding-the-rate-limit>,
//! <https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api#exceeding-the-rate-limit>

use std::time::{Duration, SystemTime};

use reqwest::StatusCode;
use reqwest::header::HeaderMap;
use serde::Deserialize;

/// The wait GitHub asks for when it gives no time
/// (<https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api#exceeding-the-rate-limit>).
const NO_TIME_GIVEN: Duration = Duration::from_mins(1);

/// How long to wait, from `now`, before trying a request again, if its
/// response says it was rate limited: for `retry-after`; failing that, until
/// `x-ratelimit-reset` where `x-ratelimit-remaining` is 0; failing both, a
/// minute.
pub fn wait(
    status: StatusCode,
    headers: &HeaderMap,
    body: &str,
    now: SystemTime,
) -> Option<Duration> {
    let seconds = |name: &str| -> Option<u64> { headers.get(name)?.to_str().ok()?.parse().ok() };
    let spent = seconds("x-ratelimit-remaining") == Some(0);
    let limited = match status {
        StatusCode::TOO_MANY_REQUESTS => true,
        StatusCode::FORBIDDEN => {
            spent || headers.contains_key("retry-after") || says_rate_limit(body)
        }
        StatusCode::OK => graphql_rate_limited(body),
        _ => false,
    };
    if !limited {
        return None;
    }
    if let Some(after) = seconds("retry-after") {
        return Some(Duration::from_secs(after));
    }
    if spent && let Some(reset) = seconds("x-ratelimit-reset") {
        let until = SystemTime::UNIX_EPOCH + Duration::from_secs(reset);
        return Some(until.duration_since(now).unwrap_or_default());
    }
    Some(NO_TIME_GIVEN)
}

fn says_rate_limit(body: &str) -> bool {
    #[derive(Deserialize)]
    struct Error {
        message: String,
    }
    serde_json::from_str::<Error>(body)
        .is_ok_and(|e| e.message.to_lowercase().contains("rate limit"))
}

fn graphql_rate_limited(body: &str) -> bool {
    #[derive(Deserialize)]
    struct Response {
        #[serde(default)]
        errors: Vec<Error>,
    }
    #[derive(Deserialize)]
    struct Error {
        #[serde(rename = "type")]
        kind: Option<String>,
    }
    serde_json::from_str::<Response>(body).is_ok_and(|r| {
        r.errors
            .iter()
            .any(|e| e.kind.as_deref() == Some("RATE_LIMITED"))
    })
}

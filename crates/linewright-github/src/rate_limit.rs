//! <https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api#exceeding-the-rate-limit>,
//! <https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api#exceeding-the-rate-limit>

use std::time::{Duration, SystemTime};

use reqwest::StatusCode;
use reqwest::header::HeaderMap;
use serde::Deserialize;

/// The wait GitHub asks for when it gives no time
/// (<https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api#exceeding-the-rate-limit>).
const NO_TIME_GIVEN: Duration = Duration::from_mins(1);

/// A response's sign that GitHub's rate limit is reached, with how long
/// from then every request waits for the limit to lift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// GitHub refused the request for the limit.
    Refused(Duration),
    /// GitHub answered the request, and the limit holds the requests after
    /// it.
    Answered(Duration),
}

impl Limit {
    /// How long from the response the limit lasts.
    pub fn lasts(self) -> Duration {
        match self {
            Limit::Refused(lasts) | Limit::Answered(lasts) => lasts,
        }
    }
}

/// Whether the response with `status`, `headers` and `body` shows that the
/// rate limit is reached, and if so how long from `now` it lasts: for
/// `retry-after`; failing that, until `x-ratelimit-reset` where
/// `x-ratelimit-remaining` is 0, which is no time where that time has
/// passed; failing both, a minute. A spent limit refuses a 403 as it does a
/// 429, whatever its message.
pub fn wait(status: StatusCode, headers: &HeaderMap, body: &str, now: SystemTime) -> Option<Limit> {
    let seconds = |name: &str| -> Option<u64> { headers.get(name)?.to_str().ok()?.parse().ok() };
    let spent = seconds("x-ratelimit-remaining") == Some(0);
    let refused = match status {
        StatusCode::TOO_MANY_REQUESTS => true,
        StatusCode::FORBIDDEN => {
            spent || headers.contains_key("retry-after") || says_rate_limit(body)
        }
        _ => false,
    } || graphql_rate_limited(body);
    if !refused && !spent {
        return None;
    }
    let lasts = if let Some(after) = seconds("retry-after") {
        Duration::from_secs(after)
    } else if spent && let Some(reset) = seconds("x-ratelimit-reset") {
        let until = SystemTime::UNIX_EPOCH + Duration::from_secs(reset);
        until.duration_since(now).unwrap_or_default()
    } else {
        NO_TIME_GIVEN
    };
    Some(if refused {
        Limit::Refused(lasts)
    } else {
        Limit::Answered(lasts)
    })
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
            .any(|e| matches!(e.kind.as_deref(), Some("RATE_LIMIT" | "RATE_LIMITED")))
    })
}

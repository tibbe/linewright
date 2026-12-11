use std::time::{Duration, SystemTime};

use linewright_github::rate_limit::{Limit, wait};
use reqwest::StatusCode;
use reqwest::header::HeaderMap;

const NOW: u64 = 1_800_000_000;

fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.insert(*name, value.parse().unwrap());
    }
    headers
}

fn limit(status: StatusCode, headers: &HeaderMap, body: &str) -> Option<Limit> {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(NOW);
    wait(status, headers, body, now)
}

/// A refusal for the limit, lifting `seconds` from now.
fn refused(seconds: u64) -> Limit {
    Limit::Refused(Duration::from_secs(seconds))
}

/// An answer that reaches the limit, lifting `seconds` from now.
fn answered(seconds: u64) -> Limit {
    Limit::Answered(Duration::from_secs(seconds))
}

/// The time `seconds` from now, as `x-ratelimit-reset` gives it.
fn in_seconds(seconds: i64) -> String {
    NOW.saturating_add_signed(seconds).to_string()
}

/// The headers of a spent limit that resets `seconds` from now.
fn spent_for(seconds: i64) -> HeaderMap {
    headers(&[
        ("x-ratelimit-remaining", "0"),
        ("x-ratelimit-reset", &in_seconds(seconds)),
    ])
}

fn not_spent() -> HeaderMap {
    headers(&[("x-ratelimit-remaining", "4000")])
}

/// GitHub's refusal of a GraphQL query over the rate limit, as it gave it
/// to Linewright with HTTP 200.
const GRAPHQL_RATE_LIMIT: &str = r#"{"errors":[{"type":"RATE_LIMIT","code":"graphql_rate_limit","message":"API rate limit already exceeded for user ID 1."}]}"#;

/// GitHub's documented refusal of a GraphQL query over the rate limit
/// (<https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api#exceeding-the-rate-limit>).
const GRAPHQL_RATE_LIMITED: &str =
    r#"{"errors":[{"type":"RATE_LIMITED","message":"API rate limit exceeded for user ID 1."}]}"#;

/// GitHub's message for a secondary rate limit
/// (<https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api#about-secondary-rate-limits>).
const SECONDARY_LIMIT: &str = r#"{"message":"You have exceeded a secondary rate limit. Please wait a few minutes before you try again.","documentation_url":"https://docs.github.com/rest/overview/rate-limits-for-the-rest-api"}"#;

/// GitHub's message for a token that lacks a permission
/// (<https://docs.github.com/en/rest/using-the-rest-api/troubleshooting-the-rest-api#resource-not-accessible>).
const NOT_ACCESSIBLE: &str = r#"{"message":"Resource not accessible by personal access token","documentation_url":"https://docs.github.com/rest/issues/labels#add-labels-to-an-issue","status":"403"}"#;

/// GitHub's answer for a resource it lacks
/// (<https://docs.github.com/en/rest/using-the-rest-api/troubleshooting-the-rest-api#404-not-found-for-an-existing-resource>).
const NOT_FOUND: &str =
    r#"{"message":"Not Found","documentation_url":"https://docs.github.com/rest","status":"404"}"#;

const REPOSITORY: &str = linewright_core::store::fixtures::REST_REPOSITORY;

#[test_log::test]
fn a_429_is_refused() {
    let after = headers(&[("retry-after", "30"), ("x-ratelimit-remaining", "4000")]);

    assert_eq!(
        limit(StatusCode::TOO_MANY_REQUESTS, &not_spent(), ""),
        Some(refused(60))
    );
    assert_eq!(
        limit(StatusCode::TOO_MANY_REQUESTS, &after, ""),
        Some(refused(30))
    );
}

#[test_log::test]
fn a_403_with_retry_after_is_refused() {
    let after = headers(&[("retry-after", "30"), ("x-ratelimit-remaining", "4000")]);

    assert_eq!(
        limit(StatusCode::FORBIDDEN, &after, NOT_ACCESSIBLE),
        Some(refused(30))
    );
}

#[test_log::test]
fn a_403_whose_message_says_rate_limit_is_refused() {
    assert_eq!(
        limit(StatusCode::FORBIDDEN, &not_spent(), SECONDARY_LIMIT),
        Some(refused(60))
    );
}

#[test_log::test]
fn a_403_with_a_spent_limit_is_refused_whatever_its_message() {
    assert_eq!(
        limit(StatusCode::FORBIDDEN, &spent_for(600), NOT_ACCESSIBLE),
        Some(refused(600))
    );
}

#[test_log::test]
fn githubs_current_graphql_refusal_is_refused_until_the_reset() {
    assert_eq!(
        limit(StatusCode::OK, &spent_for(600), GRAPHQL_RATE_LIMIT),
        Some(refused(600))
    );
}

#[test_log::test]
fn a_graphql_error_of_either_rate_limit_type_is_refused() {
    assert_eq!(
        limit(StatusCode::OK, &not_spent(), GRAPHQL_RATE_LIMIT),
        Some(refused(60))
    );
    assert_eq!(
        limit(StatusCode::OK, &not_spent(), GRAPHQL_RATE_LIMITED),
        Some(refused(60))
    );
}

#[test_log::test]
fn a_spent_limit_on_any_other_answer_holds_after_it_until_the_reset() {
    assert_eq!(
        limit(StatusCode::OK, &spent_for(600), REPOSITORY),
        Some(answered(600))
    );
    assert_eq!(
        limit(StatusCode::NOT_FOUND, &spent_for(600), NOT_FOUND),
        Some(answered(600))
    );
    assert_eq!(
        limit(StatusCode::BAD_GATEWAY, &spent_for(600), ""),
        Some(answered(600))
    );
}

#[test_log::test]
fn retry_after_decides_before_the_reset() {
    let both = headers(&[
        ("retry-after", "30"),
        ("x-ratelimit-remaining", "0"),
        ("x-ratelimit-reset", &in_seconds(600)),
    ]);

    assert_eq!(
        limit(StatusCode::FORBIDDEN, &both, SECONDARY_LIMIT),
        Some(refused(30))
    );
    assert_eq!(limit(StatusCode::OK, &both, REPOSITORY), Some(answered(30)));
}

#[test_log::test]
fn a_reset_that_has_passed_lifts_the_limit_at_once() {
    assert_eq!(
        limit(StatusCode::OK, &spent_for(-5), GRAPHQL_RATE_LIMIT),
        Some(refused(0))
    );
    assert_eq!(
        limit(StatusCode::OK, &spent_for(-5), REPOSITORY),
        Some(answered(0))
    );
}

#[test_log::test]
fn a_limit_without_retry_after_or_a_spent_reset_lifts_after_a_minute() {
    let reset_not_spent = headers(&[
        ("x-ratelimit-remaining", "5"),
        ("x-ratelimit-reset", &in_seconds(600)),
    ]);
    let spent_without_reset = headers(&[("x-ratelimit-remaining", "0")]);

    assert_eq!(
        limit(StatusCode::TOO_MANY_REQUESTS, &reset_not_spent, ""),
        Some(refused(60))
    );
    assert_eq!(
        limit(StatusCode::OK, &spent_without_reset, REPOSITORY),
        Some(answered(60))
    );
}

#[test_log::test]
fn other_refusals_and_successes_are_not_rate_limits() {
    let data_mentioning_it = r#"{"data":{"repository":{"issue":{"body":"RATE_LIMITED errors"}}}}"#;

    assert_eq!(
        limit(StatusCode::FORBIDDEN, &not_spent(), NOT_ACCESSIBLE),
        None
    );
    assert_eq!(
        limit(StatusCode::OK, &not_spent(), data_mentioning_it),
        None
    );
    assert_eq!(limit(StatusCode::OK, &not_spent(), REPOSITORY), None);
    assert_eq!(limit(StatusCode::NOT_FOUND, &not_spent(), NOT_FOUND), None);
}

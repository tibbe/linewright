//! When the usage limit that ended a turn resets, where Codex tells it only
//! in the turn's error message.

use chrono::{NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use linewright_core::domain::Timestamp;

/// What Codex's message says before the time the usage limit resets at, in
/// the case it begins a sentence or follows a clause in:
/// <https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/protocol/src/error.rs>.
const TRY_AGAIN_AT: [&str; 2] = ["Try again at ", "try again at "];

/// How much later than the time Codex states the limit has reset by: Codex
/// states the time to the minute, leaving out its seconds.
const STATED_TO: chrono::TimeDelta = chrono::TimeDelta::minutes(1);

/// When the usage limit has reset by, as `message` says, Codex stating its
/// times in the time zone `zone` and having said it at `now`: a minute after
/// the time it states, as a time today or on another day, in the forms of
/// <https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/protocol/src/error.rs>.
/// `None` where it states no time.
pub(crate) fn resets_at<Tz: TimeZone>(
    message: &str,
    now: Timestamp,
    zone: &Tz,
) -> Option<Timestamp> {
    let start = TRY_AGAIN_AT
        .iter()
        .filter_map(|marker| message.rfind(marker).map(|at| at + marker.len()))
        .max()?;
    let stated = message[start..].trim().trim_end_matches('.').trim();
    let local = match NaiveTime::parse_from_str(stated, "%I:%M %p") {
        Ok(time) => now.with_timezone(zone).date_naive().and_time(time),
        Err(_) => on_a_day(stated)?,
    };
    zone.from_local_datetime(&local)
        .earliest()
        .map(|at| at.with_timezone(&chrono::Utc) + STATED_TO)
}

/// The time `stated` says, such as `Dec 24th, 2026 3:45 PM`.
fn on_a_day(stated: &str) -> Option<NaiveDateTime> {
    let (day, time) = stated.split_once(", ")?;
    let (month, day) = day.split_once(' ')?;
    let day = day.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let (year, time) = time.split_once(' ')?;
    let date = NaiveDate::parse_from_str(&format!("{month} {day} {year}"), "%b %d %Y").ok()?;
    let time = NaiveTime::parse_from_str(time, "%I:%M %p").ok()?;
    Some(date.and_time(time))
}

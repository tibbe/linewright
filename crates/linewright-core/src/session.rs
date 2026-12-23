//! Pure session origin types shared across crates.

mod origin;

use std::path::Path;

use crate::domain::Timestamp;
pub use origin::{
    AfterRefusal, Earlier, EarlierFrom, FreshReason, SessionOrigin, Staleness, origin,
};

/// The time a session record directory was made, parsed from its leading
/// `YYYYMMDDTHHMMSSZ` stamp.
pub fn record_made(dir: &Path) -> Option<Timestamp> {
    let name = dir.file_name()?.to_str()?;
    let stamp = name.get(..16)?;
    chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ")
        .ok()
        .map(|at| at.and_utc())
}

/// The commit Linewright is built from, abbreviated, or `unknown`.
pub const COMMIT: &str = env!("LINEWRIGHT_COMMIT");

pub mod cli;
#[cfg(feature = "fake-claude")]
pub mod fake_agy;
#[cfg(feature = "fake-claude")]
pub mod fake_claude;
#[cfg(feature = "fake-claude")]
pub mod fake_codex;

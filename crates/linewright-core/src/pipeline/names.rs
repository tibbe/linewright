//! The names of a pipeline's stages and workers.

use std::fmt;

/// The most characters that a name holds.
const MAX_LENGTH: usize = 32;

/// The word that ends a run, or a loop, where a stage would be named.
pub const END: &str = "end";

/// Why a text is not a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NameFault {
    NotGroups,
    TooLong,
}

impl NameFault {
    /// The problem of `text`, the value that `what` says where it is.
    pub(super) fn problem(self, what: &str, text: &str) -> String {
        match self {
            NameFault::NotGroups => format!(
                "{what} `{text}` is not lowercase letters and digits in groups joined by a \
                 single `-`"
            ),
            NameFault::TooLong => {
                format!("{what} `{text}` is longer than {MAX_LENGTH} characters")
            }
        }
    }
}

/// Whether `text` has the shape of a name: lowercase letters and digits in
/// groups joined by a single `-`, at most 32 characters.
pub(super) fn shape(text: &str) -> Result<(), NameFault> {
    let groups = text.split('-').all(|group| {
        !group.is_empty()
            && group
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    });
    if !groups {
        Err(NameFault::NotGroups)
    } else if text.len() > MAX_LENGTH {
        Err(NameFault::TooLong)
    } else {
        Ok(())
    }
}

/// The name of a stage: of the shape of a name, and not `end`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StageName(String);

impl StageName {
    /// `None` where `text` is not of the shape of a name, or is `end`.
    pub fn new(text: &str) -> Option<StageName> {
        (shape(text).is_ok() && text != END).then(|| StageName(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for StageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The name of a worker: of the shape of a name, and not `end`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorkerName(String);

impl WorkerName {
    /// `None` where `text` is not of the shape of a name, or is `end`.
    pub fn new(text: &str) -> Option<WorkerName> {
        (shape(text).is_ok() && text != END).then(|| WorkerName(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for WorkerName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

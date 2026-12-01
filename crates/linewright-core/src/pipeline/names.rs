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
        format!("{what} `{text}` {}", self.fails())
    }

    /// What a text with this fault is not, as in "`X` is longer than 32
    /// characters".
    fn fails(self) -> String {
        match self {
            NameFault::NotGroups => {
                "is not lowercase letters and digits in groups joined by a single `-`".into()
            }
            NameFault::TooLong => format!("is longer than {MAX_LENGTH} characters"),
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
        StageName::parse(text).ok()
    }

    /// `text` as a stage's name.
    ///
    /// # Errors
    ///
    /// Where `text` is no stage's name: `text` between double quotes, a
    /// space, then its problem, such as `"end" is not a stage's name`.
    pub fn parse(text: &str) -> Result<StageName, String> {
        match shape(text) {
            Err(fault) => Err(format!("\"{text}\" {}", fault.fails())),
            Ok(()) if text == END => Err(format!("\"{text}\" is not a stage's name")),
            Ok(()) => Ok(StageName(text.to_string())),
        }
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

impl std::str::FromStr for StageName {
    type Err = String;

    fn from_str(text: &str) -> Result<StageName, String> {
        StageName::parse(text)
    }
}

impl serde::Serialize for StageName {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// Text as [`StageName::parse`] takes it.
impl<'de> serde::Deserialize<'de> for StageName {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<StageName, D::Error> {
        let text = String::deserialize(deserializer)?;
        StageName::parse(&text).map_err(serde::de::Error::custom)
    }
}

impl schemars::JsonSchema for StageName {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "StageName".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^[a-z0-9]+(-[a-z0-9]+)*$",
            "maxLength": MAX_LENGTH,
        })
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

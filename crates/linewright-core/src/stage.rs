//! The stages that earlier releases fixed in their code: what the tasks and
//! benchmarks captured from their runs are of.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::domain::ItemKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "&'static str", try_from = "String")]
pub enum WorkKind {
    Triage,
    Design,
    Implement,
    Rework,
    FixCi,
    Update,
}

impl schemars::JsonSchema for WorkKind {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "WorkKind".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "enum": WorkKind::ALL.map(WorkKind::name),
        })
    }
}

impl WorkKind {
    pub const ALL: [WorkKind; 6] = [
        WorkKind::Triage,
        WorkKind::Design,
        WorkKind::Implement,
        WorkKind::Rework,
        WorkKind::FixCi,
        WorkKind::Update,
    ];

    /// What its runs worked on: the pull request for a stage on a pull
    /// request, and the issue otherwise.
    pub fn item_kind(self) -> ItemKind {
        ItemKind::of(self.is_on_pull())
    }

    pub fn is_on_pull(self) -> bool {
        match self {
            WorkKind::Rework | WorkKind::FixCi | WorkKind::Update => true,
            WorkKind::Triage | WorkKind::Design | WorkKind::Implement => false,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            WorkKind::Triage => "triage",
            WorkKind::Design => "design",
            WorkKind::Implement => "implement",
            WorkKind::Rework => "rework",
            WorkKind::FixCi => "fix-ci",
            WorkKind::Update => "update",
        }
    }
}

impl fmt::Display for WorkKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl From<WorkKind> for &'static str {
    fn from(kind: WorkKind) -> &'static str {
        kind.name()
    }
}

/// What the design stage was called before the Design area, in the run
/// records an earlier release wrote: read as the design stage, never written.
pub const OLD_DESIGN: &str = "tickets";

impl TryFrom<String> for WorkKind {
    type Error = String;

    fn try_from(name: String) -> Result<WorkKind, String> {
        match name.as_str() {
            OLD_DESIGN => Ok(WorkKind::Design),
            _ => name.parse(),
        }
    }
}

impl FromStr for WorkKind {
    type Err = String;

    fn from_str(name: &str) -> Result<WorkKind, String> {
        WorkKind::ALL
            .into_iter()
            .find(|kind| kind.name() == name)
            .ok_or_else(|| {
                let names: Vec<&str> = WorkKind::ALL.map(WorkKind::name).to_vec();
                format!("{name:?} is not a stage: one of {}", names.join(", "))
            })
    }
}

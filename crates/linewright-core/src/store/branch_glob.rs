//! A glob of branches, as an output's `allowed-base-branches` and
//! `allowed-branches` give it: the forms it refuses and the branches it
//! matches.

use super::glob::{ParseError, Program};

/// A glob of the names of branches: a glob of paths, with the name of the
/// branch as the path.
///
/// `*` and `?` match within one segment of the name, `**` as a whole
/// segment matches any number of segments, `[…]` one character of a set,
/// `[!…]` one character not of a set, `{a,b}` one of the alternatives, and
/// `\` the character after it. A leading `/`, a trailing `/` and a leading
/// `!` are characters like any other. Case matters.
#[derive(Clone, Debug)]
pub struct BranchGlob {
    pattern: String,
    program: Program,
}

/// Why a pattern is no glob of branches.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BranchGlobError {
    /// It has `**` beside another character in a segment.
    #[error("`**` is a whole segment, as in `release/**`")]
    PartialRecursive,
    /// It breaks the syntax otherwise, as the text says.
    #[error("{0}")]
    Malformed(String),
}

impl BranchGlob {
    /// The glob of `pattern`.
    ///
    /// # Errors
    ///
    /// Where `pattern` breaks the syntax of a glob of paths.
    pub fn new(pattern: &str) -> Result<BranchGlob, BranchGlobError> {
        let program = Program::parse(pattern).map_err(|error| match error {
            ParseError::PartialRecursive => BranchGlobError::PartialRecursive,
            ParseError::Malformed(text) => BranchGlobError::Malformed(text),
        })?;
        Ok(BranchGlob {
            pattern: pattern.to_string(),
            program,
        })
    }

    /// Whether it matches the whole of `branch`.
    pub fn matches(&self, branch: &str) -> bool {
        self.program.matches(branch)
    }
}

impl PartialEq for BranchGlob {
    fn eq(&self, other: &BranchGlob) -> bool {
        self.pattern == other.pattern
    }
}

impl Eq for BranchGlob {}

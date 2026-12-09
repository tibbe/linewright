//! A glob of names, as an output's `allowed` and `blocked` give it, and the
//! pattern of a result schema that matches where one of a list does.

/// A glob of names, such as labels, logins, issue types and statuses. It
/// matches a whole name: `*` matches any run of characters, `?` one
/// character, and every other character is itself. Case matters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameGlob {
    pattern: String,
}

impl NameGlob {
    pub fn new(pattern: &str) -> NameGlob {
        NameGlob {
            pattern: pattern.to_string(),
        }
    }

    /// An ECMA-262 pattern, without anchors, that matches what it matches.
    fn regex(&self) -> String {
        let mut regex = String::new();
        for c in self.pattern.chars() {
            match c {
                '*' => regex.push_str(".*"),
                '?' => regex.push('.'),
                c if "\\^$.|+()[]{}/".contains(c) => {
                    regex.push('\\');
                    regex.push(c);
                }
                c => regex.push(c),
            }
        }
        regex
    }
}

/// An ECMA-262 pattern that matches a whole text where one of `globs`
/// does, after what the ECMA-262 pattern `prefix` matches.
pub(super) fn pattern_after(prefix: &str, globs: &[NameGlob]) -> String {
    let alternatives: Vec<String> = globs.iter().map(NameGlob::regex).collect();
    format!("^{prefix}(?:{})$", alternatives.join("|"))
}

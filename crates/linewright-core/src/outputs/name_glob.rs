//! A glob of names, as an output's `allowed` and `blocked` give it, and the
//! pattern of a result schema that matches where one of a list does.

use regex_syntax::hir::{ClassUnicode, ClassUnicodeRange};

/// A glob of names, such as labels, logins, issue types and statuses. It
/// matches a whole name, whatever the case of the name: `*` matches any run
/// of characters, `/` included, and every other character, `?` and `[`
/// among them, is itself.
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

    /// An ECMA-262 pattern, without anchors or flags, that matches what it
    /// matches: each character as the class of its case variants under
    /// Unicode simple case folding. Variants beyond the Basic Multilingual
    /// Plane are alternatives instead, since without the `u` flag a class
    /// holds each half of their surrogate pairs:
    /// <https://tc39.es/ecma262/#sec-pattern-semantics>.
    fn regex(&self) -> String {
        let mut regex = String::new();
        for c in self.pattern.chars() {
            if c == '*' {
                regex.push_str(r"[\s\S]*");
                continue;
            }
            let variants = case_variants(c);
            match variants.as_slice() {
                [only] => push_escaped(&mut regex, *only, ESCAPED_IN_PATTERN),
                variants if variants.iter().all(|variant| variant.len_utf16() == 1) => {
                    regex.push('[');
                    for variant in variants {
                        push_escaped(&mut regex, *variant, ESCAPED_IN_CLASS);
                    }
                    regex.push(']');
                }
                variants => {
                    let alternatives: Vec<String> = variants.iter().map(char::to_string).collect();
                    regex.push_str(&format!("(?:{})", alternatives.join("|")));
                }
            }
        }
        regex
    }
}

/// The characters that ECMA-262 gives a meaning of their own in a pattern,
/// its `SyntaxCharacter`s and `/`, which a `\\` before makes themselves:
/// <https://tc39.es/ecma262/#prod-SyntaxCharacter>.
const ESCAPED_IN_PATTERN: &str = "\\^$.|?*+()[]{}/";

/// The characters that ECMA-262 gives a meaning of their own in a class:
/// <https://tc39.es/ecma262/#prod-ClassAtomNoDash>.
const ESCAPED_IN_CLASS: &str = "\\]^-[";

/// `c` and every character that is the same under Unicode simple case
/// folding, in the order of their code points: the `C` and `S` mappings of
/// <https://www.unicode.org/Public/UCD/latest/ucd/CaseFolding.txt>.
fn case_variants(c: char) -> Vec<char> {
    let mut class = ClassUnicode::new([ClassUnicodeRange::new(c, c)]);
    class.case_fold_simple();
    class
        .iter()
        .flat_map(|range| range.start()..=range.end())
        .collect()
}

fn push_escaped(regex: &mut String, c: char, special: &str) {
    if special.contains(c) {
        regex.push('\\');
    }
    regex.push(c);
}

/// An ECMA-262 pattern that matches a whole text where one of `globs`
/// does, after what the ECMA-262 pattern `prefix` matches.
pub(super) fn pattern_after(prefix: &str, globs: &[NameGlob]) -> String {
    let alternatives: Vec<String> = globs.iter().map(NameGlob::regex).collect();
    format!("^{prefix}(?:{})$", alternatives.join("|"))
}

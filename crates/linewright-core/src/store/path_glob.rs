//! A glob of paths, as an entry's `paths` filter gives it: its syntax, the
//! forms it refuses and the paths it matches.

use std::collections::HashSet;
use std::fmt;

/// A glob of paths in the repository, from its root.
///
/// `*` and `?` match within one segment of a path, `**` as a whole segment
/// matches any number of segments, `[…]` one character of a set, `[!…]`
/// one character not of a set, `{a,b}` one of the alternatives, and `\` the
/// character after it. A character is a Unicode scalar value, and case
/// matters.
#[derive(Clone, Debug)]
pub struct PathGlob {
    pattern: String,
    program: Vec<Step>,
}

/// A pattern that is no glob, with its problem.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{problem}")]
pub struct GlobError {
    pub pattern: String,
    pub problem: GlobProblem,
}

/// Why a pattern is no glob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GlobProblem {
    /// It starts with `/`.
    LeadingSlash,
    /// It starts with `!`.
    Negation,
    /// It ends with `/`.
    TrailingSlash,
    /// It has `**` beside another character in a segment.
    PartialRecursive,
    /// It breaks the syntax, as the text says.
    Malformed(String),
}

impl fmt::Display for GlobProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GlobProblem::LeadingSlash => {
                f.write_str("a glob starts at the root of the repository, without a leading `/`")
            }
            GlobProblem::Negation => f.write_str("a glob has no negation; use `not_in`"),
            GlobProblem::TrailingSlash => f.write_str(
                "a glob matches files; end it with `/**` for every file below a directory",
            ),
            GlobProblem::PartialRecursive => {
                f.write_str("`**` is a whole segment, as in `docs/**/*.md`")
            }
            GlobProblem::Malformed(text) => f.write_str(text),
        }
    }
}

impl PathGlob {
    /// The glob of `pattern`.
    ///
    /// # Errors
    ///
    /// Where `pattern` is no glob: one of the forms that `GlobProblem`
    /// names before any other, then a malformed one.
    pub fn new(pattern: &str) -> Result<PathGlob, GlobError> {
        let refuse = |problem| GlobError {
            pattern: pattern.to_string(),
            problem,
        };
        if pattern.starts_with('/') {
            return Err(refuse(GlobProblem::LeadingSlash));
        }
        if pattern.starts_with('!') {
            return Err(refuse(GlobProblem::Negation));
        }
        if pattern.ends_with('/') {
            return Err(refuse(GlobProblem::TrailingSlash));
        }
        let (program, malformed) = Parser::parse(pattern);
        if has_partial_recursive(&program) {
            return Err(refuse(GlobProblem::PartialRecursive));
        }
        if let Some(text) = malformed {
            return Err(refuse(GlobProblem::Malformed(text)));
        }
        Ok(PathGlob {
            pattern: pattern.to_string(),
            program,
        })
    }

    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// Whether it matches the whole of `path`.
    pub fn matches(&self, path: &str) -> bool {
        let path: Vec<char> = path.chars().collect();
        let mut seen = HashSet::new();
        let mut todo = vec![Thread::new(0, 0)];
        while let Some(thread) = todo.pop() {
            if !seen.insert(thread) {
                continue;
            }
            let Thread {
                at,
                read,
                slash_skipped,
            } = thread;
            let next = path.get(read).copied();
            match &self.program[at] {
                Step::Split(targets) => todo.extend(targets.iter().map(|&target| Thread {
                    at: target,
                    ..thread
                })),
                Step::Jump(target) => todo.push(Thread {
                    at: *target,
                    ..thread
                }),
                Step::Char('/') if slash_skipped => todo.push(Thread::new(at + 1, read)),
                _ if slash_skipped => {}
                Step::End => {
                    if next.is_none() {
                        return true;
                    }
                }
                Step::Char(c) => {
                    if next == Some(*c) {
                        todo.push(Thread::new(at + 1, read + 1));
                    }
                }
                Step::Any => {
                    if next.is_some_and(|c| c != '/') {
                        todo.push(Thread::new(at + 1, read + 1));
                    }
                }
                Step::Set(set) => {
                    if next.is_some_and(|c| c != '/' && set.holds(c)) {
                        todo.push(Thread::new(at + 1, read + 1));
                    }
                }
                Step::Star => {
                    todo.push(Thread::new(at + 1, read));
                    if next.is_some_and(|c| c != '/') {
                        todo.push(Thread::new(at, read + 1));
                    }
                }
                Step::SegmentsFirst => {
                    todo.push(Thread {
                        at: at + 2,
                        read,
                        slash_skipped: true,
                    });
                    if next.is_some() {
                        todo.push(Thread::new(at + 1, read + 1));
                    }
                }
                Step::SegmentsRest => {
                    todo.push(Thread::new(at + 1, read));
                    if next.is_some() {
                        todo.push(Thread::new(at, read + 1));
                    }
                }
            }
        }
        false
    }
}

impl PartialEq for PathGlob {
    fn eq(&self, other: &PathGlob) -> bool {
        self.pattern == other.pattern
    }
}

impl Eq for PathGlob {}

/// A state of matching: the step it is at, the characters of the path it
/// has read, and whether `**` matched no segment, so that the `/` after it
/// is passed over without reading.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Thread {
    at: usize,
    read: usize,
    slash_skipped: bool,
}

impl Thread {
    fn new(at: usize, read: usize) -> Thread {
        Thread {
            at,
            read,
            slash_skipped: false,
        }
    }
}

/// A step of a glob's program.
#[derive(Clone, Debug)]
enum Step {
    Char(char),
    /// `?`
    Any,
    /// `*`
    Star,
    Set(Set),
    /// `**`, by its first character of the path, or by none, when it
    /// matches no segment.
    SegmentsFirst,
    /// `**`, by each further character of the path.
    SegmentsRest,
    Split(Vec<usize>),
    Jump(usize),
    End,
}

impl Step {
    fn reads(&self) -> bool {
        !matches!(self, Step::Split(_) | Step::Jump(_))
    }
}

/// `[…]` or `[!…]`.
#[derive(Clone, Debug)]
struct Set {
    negated: bool,
    ranges: Vec<(char, char)>,
}

impl Set {
    fn holds(&self, c: char) -> bool {
        self.ranges.iter().any(|&(low, high)| low <= c && c <= high) != self.negated
    }
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    program: Vec<Step>,
    malformed: Option<String>,
}

impl Parser {
    /// The program of `pattern`, with the text of the first way it breaks
    /// the syntax, if any. A broken pattern's program reads an unclosed
    /// `[` as a set up to the end, an unclosed `{` as closed at the end,
    /// and a trailing `\` as nothing, so that its `**` can be checked.
    fn parse(pattern: &str) -> (Vec<Step>, Option<String>) {
        let mut parser = Parser {
            chars: pattern.chars().collect(),
            at: 0,
            program: Vec::new(),
            malformed: None,
        };
        parser.sequence(false);
        parser.program.push(Step::End);
        (parser.program, parser.malformed)
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += 1;
        Some(c)
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn breaks(&mut self, text: String) {
        self.malformed.get_or_insert(text);
    }

    /// Up to the end, or within braces up to the `,` or `}` that ends the
    /// alternative.
    fn sequence(&mut self, in_braces: bool) {
        while let Some(c) = self.peek() {
            if in_braces && (c == ',' || c == '}') {
                return;
            }
            self.at += 1;
            match c {
                '\\' => {
                    if let Some(escaped) = self.escaped() {
                        self.program.push(Step::Char(escaped));
                    }
                }
                '*' if self.peek() == Some('*') => {
                    self.at += 1;
                    self.program.push(Step::SegmentsFirst);
                    self.program.push(Step::SegmentsRest);
                }
                '*' => self.program.push(Step::Star),
                '?' => self.program.push(Step::Any),
                '[' => {
                    let set = self.set();
                    self.program.push(Step::Set(set));
                }
                '{' => self.alternatives(),
                c => self.program.push(Step::Char(c)),
            }
        }
    }

    /// After a `\`, the character it escapes.
    fn escaped(&mut self) -> Option<char> {
        let escaped = self.next();
        if escaped.is_none() {
            self.breaks("it ends with a `\\`, which escapes no character".to_string());
        }
        escaped
    }

    /// After a `[`, up to its `]`.
    fn set(&mut self) -> Set {
        let start = self.at - 1;
        let negated = self.peek() == Some('!');
        if negated {
            self.at += 1;
        }
        let mut ranges = Vec::new();
        loop {
            let low = match self.next() {
                None => {
                    self.breaks("a `[` is never closed by a `]`".to_string());
                    return Set { negated, ranges };
                }
                Some(']') => break,
                Some('\\') => match self.escaped() {
                    Some(c) => c,
                    None => continue,
                },
                Some(c) => c,
            };
            let is_range =
                self.peek() == Some('-') && self.chars.get(self.at + 1).is_some_and(|&c| c != ']');
            if !is_range {
                ranges.push((low, low));
                continue;
            }
            self.at += 1;
            let high = match self.next() {
                Some('\\') => self.escaped().unwrap_or(low),
                Some(c) => c,
                None => low,
            };
            if high < low {
                self.breaks(format!("the range `{low}-{high}` runs backwards"));
            }
            ranges.push((low, high));
        }
        if ranges.is_empty() {
            let text: String = self.chars[start..self.at].iter().collect();
            self.breaks(format!("the set `{text}` holds no character"));
        }
        Set { negated, ranges }
    }

    /// After a `{`, up to its `}`.
    fn alternatives(&mut self) {
        let split = self.program.len();
        self.program.push(Step::Split(Vec::new()));
        let mut starts = Vec::new();
        let mut jumps = Vec::new();
        loop {
            starts.push(self.program.len());
            self.sequence(true);
            jumps.push(self.program.len());
            self.program.push(Step::Jump(0));
            match self.next() {
                Some(',') => {}
                Some('}') => break,
                _ => {
                    self.breaks("a `{` is never closed by a `}`".to_string());
                    break;
                }
            }
        }
        let end = self.program.len();
        for jump in jumps {
            self.program[jump] = Step::Jump(end);
        }
        self.program[split] = Step::Split(starts);
    }
}

/// Whether a `**` of `program` can follow or precede a character other
/// than `/` in a path.
fn has_partial_recursive(program: &[Step]) -> bool {
    let after = |at: usize| -> Vec<usize> {
        match &program[at] {
            Step::Split(targets) => targets.clone(),
            Step::Jump(target) => vec![*target],
            Step::SegmentsFirst => vec![at + 1, at + 2],
            Step::End => vec![],
            Step::Char(_) | Step::Any | Step::Star | Step::Set(_) | Step::SegmentsRest => {
                vec![at + 1]
            }
        }
    };
    let mut before: Vec<Vec<usize>> = vec![Vec::new(); program.len()];
    for at in 0..program.len() {
        for target in after(at) {
            before[target].push(at);
        }
    }
    let is_slash_or_end = |at: usize| matches!(program[at], Step::Char('/') | Step::End);
    (0..program.len())
        .filter(|&at| matches!(program[at], Step::SegmentsFirst))
        .any(|at| {
            let next = reading_steps_reached(program, vec![at + 2], after);
            let previous =
                reading_steps_reached(program, before[at].clone(), |at| before[at].clone());
            !next.into_iter().chain(previous).all(is_slash_or_end)
        })
}

/// The steps that read a character of the path, or end, that `from`
/// reaches through steps that read none, following `edges`.
fn reading_steps_reached(
    program: &[Step],
    from: Vec<usize>,
    edges: impl Fn(usize) -> Vec<usize>,
) -> Vec<usize> {
    let mut seen = HashSet::new();
    let mut todo = from;
    let mut found = Vec::new();
    while let Some(at) = todo.pop() {
        if !seen.insert(at) {
            continue;
        }
        if program[at].reads() {
            found.push(at);
        } else {
            todo.extend(edges(at));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{GlobProblem, PathGlob};

    #[track_caller]
    fn assert_matches(pattern: &str, matching: &[&str], not_matching: &[&str]) {
        let glob = PathGlob::new(pattern).unwrap();
        for path in matching {
            assert!(glob.matches(path), "`{pattern}` should match `{path}`");
        }
        for path in not_matching {
            assert!(!glob.matches(path), "`{pattern}` should not match `{path}`");
        }
    }

    #[test_log::test]
    fn a_glob_matches_the_whole_path_from_the_root() {
        assert_matches(
            "README.md",
            &["README.md"],
            &["docs/README.md", "README.mdx", "xREADME.md", "readme.md"],
        );
        assert_matches("docs/a.md", &["docs/a.md"], &["docs/a.mdx", "x/docs/a.md"]);
    }

    #[test_log::test]
    fn a_leading_dot_is_a_character_like_any_other() {
        assert_matches("*", &[".github", "a"], &["a/b"]);
        assert_matches("*.yml", &[".yml", "a.yml"], &[".github/ci.yml"]);
        assert_matches(
            ".github/**",
            &[".github/workflows/ci.yml"],
            &["github/ci.yml"],
        );
        assert_matches("**/*.md", &[".x/.y.md"], &[]);
    }

    #[test_log::test]
    fn a_star_matches_any_run_of_characters_within_a_segment() {
        assert_matches(
            "docs/*.md",
            &["docs/a.md", "docs/.md", "docs/ä日.md"],
            &["docs/a/b.md", "docs/a.mdx", "a.md"],
        );
        assert_matches("a*b*c", &["abc", "aXbYc", "abbbc"], &["a/b/c", "abd"]);
    }

    #[test_log::test]
    fn a_double_star_as_a_whole_segment_matches_any_number_of_segments() {
        assert_matches(
            "docs/**",
            &["docs/a", "docs/a/b/c.md"],
            &["docs", "docsx/a", "x/docs/a"],
        );
        assert_matches(
            "**/*.md",
            &["a.md", "x/a.md", "x/y/z/a.md"],
            &["a.mdx", "x/a.txt"],
        );
        assert_matches(
            "a/**/b",
            &["a/b", "a/x/b", "a/x/y/b"],
            &["a/xb", "ab", "a/x/bc", "x/a/b"],
        );
        assert_matches("**", &["a", "a/b/c"], &[]);
    }

    #[test_log::test]
    fn a_question_mark_matches_one_character() {
        assert_matches(
            "a?c",
            &["abc", "aäc", "a日c", "a😀c"],
            &["ac", "abbc", "a/c"],
        );
    }

    #[test_log::test]
    fn a_set_matches_one_character_of_the_set_or_of_the_range() {
        assert_matches("[abc].md", &["a.md", "c.md"], &["d.md", "ab.md", "A.md"]);
        assert_matches("x[a-z]", &["xa", "xm", "xz"], &["xA", "x0", "x/"]);
        assert_matches("[äö日]", &["ä", "日"], &["a", "o"]);
        assert_matches("[α-ω]", &["β"], &["a"]);
        assert_matches("[-a]", &["-", "a"], &["b"]);
        assert_matches("[a-]", &["-", "a"], &["b"]);
    }

    #[test_log::test]
    fn a_set_with_a_leading_bang_matches_one_character_not_of_the_set() {
        assert_matches("[!abc]", &["d", "ä", "日"], &["a", "b", "c", "/", "dd"]);
        assert_matches("[!a-z]x", &["Ax", "0x"], &["bx"]);
    }

    #[test_log::test]
    fn a_set_with_a_leading_caret_holds_the_caret() {
        assert_matches("[^abc]", &["^", "a", "c"], &["d"]);
    }

    #[test_log::test]
    fn braces_match_one_of_the_alternatives() {
        assert_matches("{a,b}.md", &["a.md", "b.md"], &["c.md", "ab.md"]);
        assert_matches("x{,y}", &["x", "xy"], &["xz"]);
        assert_matches("{a,{b,c}d}", &["a", "bd", "cd"], &["b", "ad"]);
        assert_matches(
            "{docs/a,src/b}.rs",
            &["docs/a.rs", "src/b.rs"],
            &["docs/b.rs"],
        );
        assert_matches("a}", &["a}"], &["a"]);
        assert_matches("a,b", &["a,b"], &["a"]);
    }

    #[test_log::test]
    fn braces_may_hold_a_double_star() {
        assert_matches(
            "x/{**,src}/y",
            &["x/y", "x/a/y", "x/a/b/y", "x/src/y"],
            &["x/ay", "y"],
        );
        assert_matches("{**/,}a.md", &["a.md", "x/a.md", "x/y/a.md"], &["xa.md"]);
        assert_matches("{docs/**,*.md}", &["docs/a/b", "a.md"], &["docs", "x/a.md"]);
    }

    #[test_log::test]
    fn a_backslash_matches_the_character_after_it() {
        assert_matches("\\*", &["*"], &["a"]);
        assert_matches("a\\?", &["a?"], &["ab"]);
        assert_matches("\\[a]", &["[a]"], &["a"]);
        assert_matches("\\{a,b}", &["{a,b}"], &["a"]);
        assert_matches("\\!x", &["!x"], &["x"]);
        assert_matches("\\a", &["a"], &["\\a"]);
        assert_matches("a\\\\b", &["a\\b"], &["ab"]);
        assert_matches("[\\]]", &["]"], &["\\"]);
        assert_matches("{a\\,b,c}", &["a,b", "c"], &["a", "b"]);
    }

    #[test_log::test]
    fn case_matters() {
        assert_matches("Docs/*.MD", &["Docs/a.MD"], &["docs/a.md", "Docs/a.md"]);
    }

    #[track_caller]
    fn assert_refused(pattern: &str, problem: &GlobProblem, text: &str) {
        let error = PathGlob::new(pattern).unwrap_err();
        assert_eq!(error.pattern, pattern);
        assert_eq!(&error.problem, problem, "{pattern}");
        assert_eq!(error.to_string(), text, "{pattern}");
    }

    const LEADING_SLASH: &str =
        "a glob starts at the root of the repository, without a leading `/`";
    const NEGATION: &str = "a glob has no negation; use `not_in`";
    const TRAILING_SLASH: &str =
        "a glob matches files; end it with `/**` for every file below a directory";
    const PARTIAL_RECURSIVE: &str = "`**` is a whole segment, as in `docs/**/*.md`";

    #[test_log::test]
    fn four_forms_are_refused_each_with_its_own_text() {
        assert_refused("/docs/**", &GlobProblem::LeadingSlash, LEADING_SLASH);
        assert_refused("!docs/**", &GlobProblem::Negation, NEGATION);
        assert_refused("docs/", &GlobProblem::TrailingSlash, TRAILING_SLASH);
        for pattern in [
            "docs/**.md",
            "a**",
            "**b/c",
            "a/***",
            "x/{a,**}b",
            "{a**,b}",
            "**\\x",
        ] {
            assert_refused(pattern, &GlobProblem::PartialRecursive, PARTIAL_RECURSIVE);
        }
    }

    #[test_log::test]
    fn a_refusal_comes_before_any_other_error() {
        assert_refused("/[a", &GlobProblem::LeadingSlash, LEADING_SLASH);
        assert_refused("![a", &GlobProblem::Negation, NEGATION);
        assert_refused("[a/", &GlobProblem::TrailingSlash, TRAILING_SLASH);
        for pattern in [
            "a**/[a",
            "a,**/[x",
            "a}**/[x",
            "x/{a,**}b/[",
            "{a,**}b{",
            "**x\\",
        ] {
            assert_refused(pattern, &GlobProblem::PartialRecursive, PARTIAL_RECURSIVE);
        }
    }

    #[test_log::test]
    fn a_malformed_glob_is_refused_with_a_text_of_its_own() {
        let cases = [
            ("src/[a-", "a `[` is never closed by a `]`"),
            ("[a", "a `[` is never closed by a `]`"),
            ("{a", "a `{` is never closed by a `}`"),
            ("{a,{b}", "a `{` is never closed by a `}`"),
            ("[**", "a `[` is never closed by a `]`"),
            ("[a**]/{", "a `{` is never closed by a `}`"),
            ("a\\", "it ends with a `\\`, which escapes no character"),
            ("[z-a]", "the range `z-a` runs backwards"),
            ("[]", "the set `[]` holds no character"),
            ("[!]", "the set `[!]` holds no character"),
        ];
        for (pattern, text) in cases {
            assert_refused(pattern, &GlobProblem::Malformed(text.to_string()), text);
        }
    }

    #[test_log::test]
    fn globs_are_equal_by_their_pattern() {
        assert_eq!(PathGlob::new("a/*").unwrap(), PathGlob::new("a/*").unwrap());
        assert_ne!(PathGlob::new("a/*").unwrap(), PathGlob::new("a/?").unwrap());
        assert_eq!(PathGlob::new("a/*").unwrap().pattern(), "a/*");
    }
}

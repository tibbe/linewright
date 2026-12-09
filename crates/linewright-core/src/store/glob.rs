//! The syntax of a glob of paths, and the paths it matches. It refuses no
//! leading or trailing character.

use std::collections::HashSet;

/// A glob compiled from its pattern.
///
/// `*` and `?` match within one segment of a path, `**` as a whole segment
/// matches any number of segments, `[…]` one character of a set, `[!…]`
/// one character not of a set, `{a,b}` one of the alternatives, and `\` the
/// character after it. A character is a Unicode scalar value, and case
/// matters.
#[derive(Clone, Debug)]
pub(crate) struct Program {
    steps: Vec<Step>,
}

/// Why a pattern breaks the syntax.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ParseError {
    /// It has `**` beside another character in a segment.
    PartialRecursive,
    /// It breaks the syntax otherwise, as the text says.
    Malformed(String),
}

impl Program {
    /// The program of `pattern`.
    ///
    /// # Errors
    ///
    /// Where `pattern` breaks the syntax: `**` beside another character
    /// before any other way.
    pub(crate) fn parse(pattern: &str) -> Result<Program, ParseError> {
        let (steps, malformed) = Parser::parse(pattern);
        if has_partial_recursive(&steps) {
            return Err(ParseError::PartialRecursive);
        }
        if let Some(text) = malformed {
            return Err(ParseError::Malformed(text));
        }
        Ok(Program { steps })
    }

    /// Whether it matches the whole of `path`.
    pub(crate) fn matches(&self, path: &str) -> bool {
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
            match &self.steps[at] {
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

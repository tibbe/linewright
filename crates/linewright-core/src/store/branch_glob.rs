//! A glob of branches, as an output's `allowed-base-branches` and
//! `allowed-branches` give it.

/// A glob of the names of branches. It matches a whole name: `*` matches
/// any run of characters, `?` one character, and every other character is
/// itself. Case matters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchGlob {
    pattern: String,
}

impl BranchGlob {
    pub fn new(pattern: &str) -> BranchGlob {
        BranchGlob {
            pattern: pattern.to_string(),
        }
    }

    /// Whether it matches the whole of `branch`.
    pub fn matches(&self, branch: &str) -> bool {
        let glob: Vec<char> = self.pattern.chars().collect();
        let text: Vec<char> = branch.chars().collect();
        let (mut g, mut t) = (0, 0);
        let mut star: Option<(usize, usize)> = None;
        while t < text.len() {
            match glob.get(g) {
                Some('*') => {
                    star = Some((g, t));
                    g += 1;
                }
                Some(&c) if c == '?' || c == text[t] => {
                    g += 1;
                    t += 1;
                }
                Some(_) | None => match star {
                    Some((at, from)) => {
                        g = at + 1;
                        t = from + 1;
                        star = Some((at, from + 1));
                    }
                    None => return false,
                },
            }
        }
        glob[g..].iter().all(|c| *c == '*')
    }
}

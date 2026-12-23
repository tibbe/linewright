//! The head commit of each open pull request, as Linewright last read it,
//! which maps a CI delivery's commit to the pull requests it is the head of.

use std::collections::BTreeMap;

use crate::domain::{Number, Openness};

/// The head commit of each open pull request, as Linewright last read it.
/// Kept in memory only: the first poll after a restart reads them again.
#[derive(Debug, Default)]
pub struct OpenHeads(BTreeMap<Number, String>);

impl OpenHeads {
    /// Takes `heads`, a read of every open pull request's head, in place of
    /// what it knew.
    pub fn replace(&mut self, heads: &BTreeMap<Number, String>) {
        self.0.clone_from(heads);
    }

    /// Takes a read of the pull request `pull`, whose head is `head`, in
    /// `openness`: an open one has that head, and a closed one is forgotten.
    pub fn saw(&mut self, pull: Number, head: &str, openness: Openness) {
        if openness.is_open() {
            self.0.insert(pull, head.to_string());
        } else {
            self.0.remove(&pull);
        }
    }

    /// The open pull requests whose head is a commit that `is_delivered`
    /// holds for, each with its head, in the order of their numbers.
    pub fn of(&self, is_delivered: impl Fn(&str) -> bool) -> Vec<(Number, String)> {
        self.0
            .iter()
            .filter(|(_, head)| is_delivered(head))
            .map(|(pull, head)| (*pull, head.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    const A: &str = "aaaa";
    const B: &str = "bbbb";
    const C: &str = "cccc";

    fn closed() -> Openness {
        Openness::Closed {
            at: chrono::Utc.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap(),
        }
    }

    fn heads_of(heads: &OpenHeads, commits: &[&str]) -> Vec<(Number, String)> {
        heads.of(|commit| commits.contains(&commit))
    }

    #[test_log::test]
    fn a_commit_maps_to_each_open_pull_request_it_is_the_head_of() {
        let mut heads = OpenHeads::default();
        heads.replace(&BTreeMap::from([
            (Number(1), A.to_string()),
            (Number(2), B.to_string()),
            (Number(3), A.to_string()),
        ]));

        assert_eq!(
            heads_of(&heads, &[A]),
            [(Number(1), A.to_string()), (Number(3), A.to_string())]
        );
    }

    #[test_log::test]
    fn a_commit_that_is_no_open_pull_requests_head_maps_to_none() {
        let mut heads = OpenHeads::default();
        heads.replace(&BTreeMap::from([(Number(1), A.to_string())]));

        assert_eq!(heads_of(&heads, &[C]), []);
    }

    #[test_log::test]
    fn a_pull_request_read_since_has_the_head_it_was_read_with() {
        let mut heads = OpenHeads::default();
        heads.replace(&BTreeMap::from([(Number(1), A.to_string())]));

        heads.saw(Number(1), B, Openness::Open);
        heads.saw(Number(2), C, Openness::Open);

        assert_eq!(heads_of(&heads, &[A]), []);
        assert_eq!(
            heads_of(&heads, &[B, C]),
            [(Number(1), B.to_string()), (Number(2), C.to_string())]
        );
    }

    #[test_log::test]
    fn a_pull_request_read_closed_is_no_ones_head() {
        let mut heads = OpenHeads::default();
        heads.replace(&BTreeMap::from([(Number(1), A.to_string())]));

        heads.saw(Number(1), A, closed());

        assert_eq!(heads_of(&heads, &[A]), []);
    }

    #[test_log::test]
    fn a_read_of_every_open_head_replaces_what_it_knew() {
        let mut heads = OpenHeads::default();
        heads.saw(Number(1), A, Openness::Open);

        heads.replace(&BTreeMap::from([(Number(2), B.to_string())]));

        assert_eq!(heads_of(&heads, &[A, B]), [(Number(2), B.to_string())]);
    }
}

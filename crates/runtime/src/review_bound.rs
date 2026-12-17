//! What one review carries (`spec/protocol/operations.md`, `command.show`): at most
//! [`REVIEW_PER_CODE`] diagnostics with each code and advisories of each kind, the first in
//! order, and each advisory's subject cut to [`REVIEW_SUBJECT_BYTES`]. A 1 MiB file can give
//! hundreds of thousands of findings and megabytes of subjects, which no frame carries
//! (`spec/protocol/transport.md`); the bound applies before anything is located in the source,
//! so what it leaves out costs nothing either.

use std::collections::{BTreeMap, HashMap};

use overcoil_protocol::ops::{REVIEW_PER_CODE, REVIEW_SUBJECT_BYTES};

/// How many entries with each code or kind a list left out, absent when it left none out.
pub(crate) type Omitted = Option<BTreeMap<String, u64>>;

/// Counts the entries of one list by their code or kind.
#[derive(Debug, Default)]
pub(crate) struct Bound {
    kept: HashMap<String, usize>,
    omitted: BTreeMap<String, u64>,
}

impl Bound {
    /// Whether the next entry with `key` is carried. One that isn't counts as left out.
    pub(crate) fn admit(&mut self, key: &str) -> bool {
        let kept = self.kept.entry(key.to_owned()).or_default();
        if *kept < REVIEW_PER_CODE {
            *kept += 1;
            true
        } else {
            *self.omitted.entry(key.to_owned()).or_default() += 1;
            false
        }
    }

    /// How many entries with each key were left out, or none when every one was carried.
    pub(crate) fn omitted(self) -> Omitted {
        (!self.omitted.is_empty()).then_some(self.omitted)
    }
}

/// The subject a review carries, and whether it was cut: at most [`REVIEW_SUBJECT_BYTES`] bytes,
/// ending at the last character boundary within them.
pub(crate) fn cut_subject(mut subject: String) -> (String, bool) {
    if subject.len() <= REVIEW_SUBJECT_BYTES {
        return (subject, false);
    }
    let mut end = REVIEW_SUBJECT_BYTES;
    while !subject.is_char_boundary(end) {
        end -= 1;
    }
    subject.truncate(end);
    (subject, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_key_keeps_its_first_entries_and_counts_the_rest() {
        let mut bound = Bound::default();
        let mut kept = Vec::new();
        for index in 0..REVIEW_PER_CODE + 3 {
            for key in ["a", "b"] {
                if bound.admit(key) {
                    kept.push((key, index));
                }
            }
        }
        // `c` is carried after `a` and `b` reached the bound: the bound is each key's own.
        assert!(bound.admit("c"));
        assert_eq!(kept.len(), 2 * REVIEW_PER_CODE);
        assert!(kept.iter().all(|(_, index)| *index < REVIEW_PER_CODE));
        assert_eq!(
            bound.omitted(),
            Some(BTreeMap::from([("a".to_owned(), 3), ("b".to_owned(), 3)]))
        );
    }

    #[test]
    fn a_list_within_the_bound_is_carried_whole() {
        let mut bound = Bound::default();
        assert!((0..REVIEW_PER_CODE).all(|_| bound.admit("a")));
        assert_eq!(bound.omitted(), None);
    }

    #[test]
    fn a_subject_within_the_bound_is_carried_whole() {
        let whole = "x".repeat(REVIEW_SUBJECT_BYTES);
        assert_eq!(cut_subject(whole.clone()), (whole, false));
    }

    #[test]
    fn a_longer_subject_ends_at_a_character_boundary_within_the_bound() {
        assert_eq!(
            cut_subject("x".repeat(REVIEW_SUBJECT_BYTES + 1)),
            ("x".repeat(REVIEW_SUBJECT_BYTES), true)
        );
        // A three-byte character straddling the bound is left out whole.
        let straddling = format!("{}€tail", "x".repeat(REVIEW_SUBJECT_BYTES - 1));
        let (cut, truncated) = cut_subject(straddling);
        assert!(truncated);
        assert_eq!(cut, "x".repeat(REVIEW_SUBJECT_BYTES - 1));
    }
}

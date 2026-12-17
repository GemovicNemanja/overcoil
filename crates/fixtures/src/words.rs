//! The words a test checks a sentence for a person against.
//!
//! - The fixed words of a run's outcome, read from the design contract
//!   (`spec/design/core-screens.md`, Run outcomes): the row word of each run state, from the
//!   section's table, and the row word of each task outcome, from the sentence beneath it. Every
//!   place that says how a run ended, the app's rows and the runtime's finish notification among
//!   them, is checked against these, so the words have one home.
//! - A straight apostrophe in a message that sets the typographic one, `straight_apostrophe`.

use std::collections::BTreeMap;

use crate::{Error, spec_path, spec_text};

/// The document that holds the words.
const DOCUMENT: &str = "design/core-screens.md";

/// The words of `spec/design/core-screens.md`, Run outcomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcomes {
    /// Each run state's row word, keyed by the state as the protocol spells it.
    pub states: BTreeMap<String, String>,
    /// Each task outcome's row word, keyed by the routine's `status` (`complete`, `incomplete`,
    /// `failed`) or by the result file's state when no status is read (`missing`, `invalid`).
    pub tasks: BTreeMap<String, String>,
}

/// Reads the Run outcomes words from the design contract.
pub fn run_outcomes() -> Result<RunOutcomes, Error> {
    parse(&spec_text(DOCUMENT)?)
}

fn passage(what: &str) -> Error {
    Error::Passage {
        path: spec_path(DOCUMENT),
        what: what.to_owned(),
    }
}

/// The backticked identifiers in `text`, in order.
fn identifiers(text: &str) -> Vec<&str> {
    text.split('`').skip(1).step_by(2).collect()
}

/// The double-quoted phrases in `text`, in order.
fn quoted(text: &str) -> Vec<&str> {
    text.split('"').skip(1).step_by(2).collect()
}

fn parse(text: &str) -> Result<RunOutcomes, Error> {
    let start = text
        .find("\n### Run outcomes\n")
        .ok_or_else(|| passage("no Run outcomes section"))?;
    let section = &text[start + 1..];
    let section = section[1..]
        .find("\n#")
        .map_or(section, |end| &section[..=end]);

    let mut states = BTreeMap::new();
    for row in section.lines().filter(|line| line.starts_with("| `")) {
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        let (Some(named), Some(word)) = (cells.get(1), cells.get(2)) else {
            return Err(passage(&format!(
                "a Run outcomes row without a row word: {row}"
            )));
        };
        for state in identifiers(named) {
            states.insert(state.to_owned(), (*word).to_owned());
        }
    }
    if states.is_empty() {
        return Err(passage("the Run outcomes table lists no state"));
    }

    let reports = section
        .split("\n\n")
        .find(|paragraph| paragraph.starts_with("What the routine reports"))
        .ok_or_else(|| passage("no sentence of what the routine reports"))?
        .replace('\n', " ");
    let mut tasks = BTreeMap::new();
    for clause in reports.split(';') {
        let named = identifiers(clause);
        let phrases = quoted(clause);
        let (Some(key), [_card, row]) = (named.last(), phrases.as_slice()) else {
            return Err(passage(&format!(
                "a task outcome without its card and row words: {clause}"
            )));
        };
        tasks.insert((*key).to_owned(), (*row).to_owned());
    }
    Ok(RunOutcomes { states, tasks })
}

/// The first word of `text` that writes its apostrophe as the straight `'`, where the runtime's
/// messages, the format diagnostics and the engine's findings set the typographic `’`
/// (`spec/protocol/errors.md`, messages); none when there is no such word. An apostrophe counts
/// when a letter follows it and a letter, a digit or a closing backtick comes before it, or when
/// it ends a word of letters ending in `s` and a space and a letter follow, as a plural's
/// possessive does ("schedules' runs"). So a quoted argument such as `''`, `'%s'` or `'yes' and`
/// doesn't.
pub fn straight_apostrophe(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let word_start = |at: usize| {
        text[..at]
            .rfind(char::is_whitespace)
            .map_or(0, |space| space + 1)
    };
    let at = (1..bytes.len().saturating_sub(1)).find(|&index| {
        if bytes[index] != b'\'' {
            return false;
        }
        let (before, after) = (bytes[index - 1], bytes[index + 1]);
        let inside =
            after.is_ascii_alphabetic() && (before.is_ascii_alphanumeric() || before == b'`');
        let plural = before == b's'
            && after == b' '
            && bytes.get(index + 2).is_some_and(u8::is_ascii_alphabetic)
            && bytes[word_start(index)..index]
                .iter()
                .all(u8::is_ascii_alphabetic);
        inside || plural
    })?;
    let start = word_start(at);
    let end = text[at..]
        .find(char::is_whitespace)
        .map_or(text.len(), |space| at + space);
    Some(&text[start..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_contract_names_a_row_word_for_every_state_and_task_outcome() {
        let words = run_outcomes().unwrap();
        assert_eq!(words.states["succeeded"], "Finished");
        assert_eq!(words.states["queued"], "Waiting to start");
        assert_eq!(words.states.len(), 11, "{:?}", words.states);
        assert_eq!(
            words.tasks.keys().collect::<Vec<_>>(),
            ["complete", "failed", "incomplete", "invalid", "missing"]
        );
        assert_eq!(words.tasks["complete"], "reports done");
        assert_eq!(words.tasks["missing"], "no report");
    }

    #[test]
    fn a_straight_apostrophe_is_found_in_its_word_and_a_quote_is_not() {
        assert_eq!(straight_apostrophe("The run's output"), Some("run's"));
        assert_eq!(straight_apostrophe("`claude`'s prompt"), Some("`claude`'s"));
        assert_eq!(straight_apostrophe("The run\u{2019}s output"), None);
        assert_eq!(
            straight_apostrophe("--setting-sources '' and 'value'"),
            None
        );
        assert_eq!(straight_apostrophe("'"), None);
        assert_eq!(
            straight_apostrophe("The schedules' runs stop"),
            Some("schedules'")
        );
        assert_eq!(straight_apostrophe("Type 'yes' to go on"), None);
        assert_eq!(straight_apostrophe("The schedules\u{2019} runs"), None);
    }

    #[test]
    fn a_clause_without_its_row_word_is_an_error() {
        let text = "\n### Run outcomes\n\n| `succeeded` | Finished | Process finished |\n\n\
                    What the routine reports: `complete` is \"Task done\".\n\n### Next\n";
        assert!(matches!(parse(text), Err(Error::Passage { .. })));
        let text = "\n### Run outcomes\n\nNo table.\n";
        assert!(matches!(parse(text), Err(Error::Passage { .. })));
    }
}

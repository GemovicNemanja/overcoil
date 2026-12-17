//! Creation content: a command file without its `id`, which the runtime generates and inserts
//! when it creates the file (`spec/format/parsing.md`, creation content).
//!
//! Creation content is judged as the file it becomes: the `id` member inserted the way
//! [`set_member`] inserts it, and that file parsed. A missing `id` is therefore never a
//! diagnostic, and every other diagnostic is the written file's, located in the content as
//! given. Content that holds an `id` member, valid or not, isn't creation content.
//!
//! [`parse_creation`] judges the file as [`parse`] does, version 1 alone, and
//! [`parse_document_creation`] as [`parse_document`] does, version 1 or 2.

use serde_json::Value;

use crate::diagnostic::{ByteSpan, Diagnostic, DiagnosticCode};
use crate::edit::{remove_member, set_member};
use crate::parse::{Parsed, ParsedDocument, parse, parse_document};

/// What creation content makes.
#[derive(Debug, Clone, PartialEq)]
pub enum Creation {
    /// The content has an `id` member, so it isn't creation content.
    IdPresent,
    /// The content with the `id` inserted, when its frontmatter can take a member.
    Parsed {
        /// The file the content becomes: the content itself when its frontmatter can take no
        /// member.
        file: Vec<u8>,
        /// The parse of `file`, whose command, when valid, carries the inserted `id`. Boxed,
        /// because it is large.
        parsed: Box<Parsed>,
        /// `parsed`'s diagnostics with their spans located in the content: a span past the
        /// inserted bytes moves back by their length, and one inside them lands where they were
        /// inserted. A missing `id` is never among them.
        diagnostics: Vec<Diagnostic>,
    },
}

/// What creation content of either format version makes: [`Creation`], with the file parsed by
/// [`parse_document`].
#[derive(Debug, Clone, PartialEq)]
pub enum DocumentCreation {
    /// The content has an `id` member, so it isn't creation content.
    IdPresent,
    /// The content with the `id` inserted, when its frontmatter can take a member.
    Parsed {
        /// The file the content becomes: the content itself when its frontmatter can take no
        /// member.
        file: Vec<u8>,
        /// The parse of `file`, whose document, when valid, carries the inserted `id`.
        parsed: Box<ParsedDocument>,
        /// `parsed`'s diagnostics located in the content, as [`Creation::Parsed`] locates them.
        diagnostics: Vec<Diagnostic>,
    },
}

/// Whether the file's frontmatter holds an `id` member, valid or not. A file whose frontmatter
/// can't be read has none that can be found.
pub fn has_id(bytes: &[u8]) -> bool {
    remove_member(bytes, "id").is_ok_and(|without| without != bytes)
}

/// Parses creation content as the file it becomes with `id` inserted, by [`parse`].
pub fn parse_creation(content: &[u8], id: &str) -> Creation {
    match create(content, id, parse, |parsed| &parsed.diagnostics) {
        None => Creation::IdPresent,
        Some((file, parsed, diagnostics)) => Creation::Parsed {
            file,
            parsed,
            diagnostics,
        },
    }
}

/// Parses creation content as the file it becomes with `id` inserted, by [`parse_document`].
pub fn parse_document_creation(content: &[u8], id: &str) -> DocumentCreation {
    match create(content, id, parse_document, |parsed| &parsed.diagnostics) {
        None => DocumentCreation::IdPresent,
        Some((file, parsed, diagnostics)) => DocumentCreation::Parsed {
            file,
            parsed,
            diagnostics,
        },
    }
}

/// The file creation content becomes, its parse and its located diagnostics; `None` when the
/// content holds an `id`.
fn create<P>(
    content: &[u8],
    id: &str,
    read: fn(&[u8]) -> P,
    diagnostics_of: fn(&P) -> &Vec<Diagnostic>,
) -> Option<(Vec<u8>, Box<P>, Vec<Diagnostic>)> {
    if has_id(content) {
        return None;
    }
    let Ok(file) = set_member(content, "id", &Value::String(id.to_owned())) else {
        // The frontmatter fails a stage that stops parsing before any member is validated, so
        // no member, `id` included, is reported missing.
        let parsed = Box::new(read(content));
        let diagnostics = without_missing_id(diagnostics_of(&parsed));
        return Some((content.to_vec(), parsed, diagnostics));
    };
    let parsed = Box::new(read(&file));
    let diagnostics = located(content, &file, &without_missing_id(diagnostics_of(&parsed)));
    Some((file, parsed, diagnostics))
}

fn without_missing_id(diagnostics: &[Diagnostic]) -> Vec<Diagnostic> {
    diagnostics
        .iter()
        .filter(|d| !(d.code == DiagnosticCode::FieldMissing && d.field.as_deref() == Some("/id")))
        .cloned()
        .collect()
}

/// Locates a span of `file`, the file creation content becomes, in the content itself: a span
/// past the inserted bytes moves back by their length, and one inside them lands where they
/// were inserted. A caller that reports findings on the file locates them with this, as the
/// diagnostics are.
pub fn locate(content: &[u8], file: &[u8], span: ByteSpan) -> ByteSpan {
    let at = content.iter().zip(file).take_while(|(a, b)| a == b).count() as u64;
    let inserted = file.len().saturating_sub(content.len()) as u64;
    let map = |offset: u64| {
        if offset <= at {
            offset
        } else if offset >= at + inserted {
            offset - inserted
        } else {
            at
        }
    };
    ByteSpan {
        start: map(span.start),
        end: map(span.end),
    }
}

fn located(content: &[u8], file: &[u8], diagnostics: &[Diagnostic]) -> Vec<Diagnostic> {
    diagnostics
        .iter()
        .map(|found| Diagnostic {
            span: locate(content, file, found.span),
            ..found.clone()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";

    fn file(frontmatter: &str) -> Vec<u8> {
        format!("---\n{frontmatter}---\n\n## Run\n\n```argv\n[\"/usr/bin/true\"]\n```\n")
            .into_bytes()
    }

    #[test]
    fn content_with_an_id_is_not_creation_content_whatever_the_id() {
        for id in [ID, "not an id", ""] {
            let content = file(&format!(
                "overcoil: 1\nid: \"{id}\"\nname: a\ntitle: A\nrisk: low\ncwd: /tmp\n"
            ));
            assert_eq!(parse_creation(&content, ID), Creation::IdPresent, "{id}");
            assert!(has_id(&content));
        }
    }

    #[test]
    fn a_missing_id_is_not_a_diagnostic_and_the_file_carries_the_given_one() {
        let content = file("overcoil: 1\nname: a\ntitle: A\nrisk: low\ncwd: /tmp\n");
        let Creation::Parsed {
            file,
            parsed,
            diagnostics,
        } = parse_creation(&content, ID)
        else {
            panic!("creation content");
        };
        assert!(parsed.is_valid(), "{:?}", parsed.diagnostics);
        assert!(diagnostics.is_empty());
        assert_eq!(parsed.command.unwrap().frontmatter.id, ID);
        assert_eq!(remove_member(&file, "id").unwrap(), content);
    }

    #[test]
    fn diagnostics_after_the_insertion_are_located_in_the_content() {
        // An unknown risk, before the inserted member, and a Run block that isn't one, after it.
        let content = b"---\novercoil: 1\nname: a\ntitle: A\nrisk: odd\ncwd: /tmp\n---\n\n## Run\n\n```sh\ntrue\n```\n";
        let Creation::Parsed {
            parsed,
            diagnostics,
            ..
        } = parse_creation(content, ID)
        else {
            panic!("creation content");
        };
        assert!(!parsed.is_valid());
        let direct = parse(content);
        let expected: Vec<_> = direct
            .diagnostics
            .iter()
            .filter(|d| d.field.as_deref() != Some("/id"))
            .map(|d| (d.code, d.span))
            .collect();
        let found: Vec<_> = diagnostics.iter().map(|d| (d.code, d.span)).collect();
        assert_eq!(found, expected);
        for diagnostic in &diagnostics {
            assert!(diagnostic.span.end as usize <= content.len());
        }
    }

    #[test]
    fn unreadable_frontmatter_reports_the_content_as_it_is() {
        let content = b"no frontmatter here\n";
        let Creation::Parsed {
            file, diagnostics, ..
        } = parse_creation(content, ID)
        else {
            panic!("creation content");
        };
        assert_eq!(file, content);
        assert_eq!(diagnostics, parse(content).diagnostics);
        assert!(!has_id(content));
        // An id the YAML stage refuses can't be found either: the content is judged as it is.
        let content =
            super::tests::file("overcoil: 1\nid: 4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\nname: a\n");
        let Creation::Parsed {
            file: written,
            diagnostics,
            ..
        } = parse_creation(&content, ID)
        else {
            panic!("an unreadable id is not found");
        };
        assert_eq!(written, content);
        assert_eq!(diagnostics, parse(&content).diagnostics);
    }
}

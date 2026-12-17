//! A YAML document in the subset `spec/format/parsing.md` defines, read on its own rather than
//! as a command file's frontmatter. The settings file (`spec/storage/settings-file.md`) is
//! written in it, and its reader takes the tree with each node's span from here, so it rejects
//! exactly what a command file's frontmatter rejects.

use crate::diagnostic::{ByteSpan, DiagnosticCode};

pub use crate::yaml::{Entry, Node, Value};

/// Why bytes are no document in the subset: the code of the first problem in document order,
/// an encoding problem first, and the bytes it spans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub code: DiagnosticCode,
    pub span: ByteSpan,
}

/// Parses `bytes` as one document, nested no deeper than a version 1 frontmatter may be. The
/// bytes must pass the encoding stage first: UTF-8 with no byte-order mark, no NUL and no CR
/// that isn't followed by LF. A document with no content, such as one of comments alone, is
/// null.
pub fn parse(bytes: &[u8]) -> Result<Node, Problem> {
    if let Some(diagnostic) = crate::parse::encoding_problem(bytes) {
        return Err(Problem {
            code: diagnostic.code,
            span: diagnostic.span,
        });
    }
    crate::yaml::parse_nested(bytes, 0, bytes.len(), crate::yaml::MAX_DEPTH).map_err(|error| {
        Problem {
            code: error.code,
            span: error.span,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mapping_keeps_each_span() {
        let text = b"runs:\n  at_the_same_time: 3\n";
        let node = parse(text).unwrap();
        let Value::Mapping(entries) = node.value else {
            panic!("a mapping");
        };
        assert_eq!(entries[0].key, "runs");
        let Value::Mapping(inner) = &entries[0].value.value else {
            panic!("a nested mapping");
        };
        assert_eq!(inner[0].value.value, Value::Integer(3));
        let span = inner[0].value.span;
        assert_eq!(&text[span.start as usize..span.end as usize], b"3");
    }

    #[test]
    fn comments_alone_are_null() {
        assert_eq!(parse(b"# nothing here\n").unwrap().value, Value::Null);
        assert_eq!(parse(b"").unwrap().value, Value::Null);
    }

    #[test]
    fn the_subset_and_the_encoding_are_refused() {
        assert_eq!(
            parse(b"a: yes\n").unwrap_err().code,
            DiagnosticCode::YamlAmbiguousScalar
        );
        assert_eq!(
            parse(b"a: 1\na: 2\n").unwrap_err().code,
            DiagnosticCode::YamlDuplicateKey
        );
        let problem = parse(b"a: 1\r b\n").unwrap_err();
        assert_eq!(problem.code, DiagnosticCode::EncodingInvalid);
        assert_eq!(problem.span.start, 4);
    }
}

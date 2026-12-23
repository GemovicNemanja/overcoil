//! The Overcoil command file format.
//!
//! This crate is responsible for parsing and validating command files, reporting diagnostics with
//! source spans, canonicalizing behavior fields for the executable digest, and serializing command
//! files deterministically.
//!
//! It is pure: bytes in; structure, spans, diagnostics and digest input out. It never touches the
//! file system, network, clock, environment or other processes, so every caller reaches the same
//! verdict and the same digest from the same bytes.
//!
//! [`parse`] takes a file's bytes through the stages `spec/format/diagnostics.md` defines and
//! returns a [`Parsed`]: the [`Command`] when no diagnostic is an error, and every diagnostic
//! with its byte span into the original bytes. It reads format version 1, the version Overcoil
//! runs, and reports a file that declares version 2 as `format_version_unsupported`.
//! [`parse_document`] reads versions 1 and 2 and returns a [`ParsedDocument`] whose
//! [`Document`] is a version 1 [`Command`] or a [`v2::Command`]: a work command, a service, or a
//! flow with its [`v2::FlowGraph`].
//!
//! The types here are the shapes `spec/format/` defines: the frontmatter as written
//! ([`Frontmatter`]), the executable digest's canonical form ([`CanonicalForm`]) and a
//! [`Diagnostic`]. The shapes carry no validation of their own; the parser reports every schema
//! and parameter rule as a diagnostic before it builds them.
//!
//! From a parsed command, [`executable_digest`] hashes the canonical form
//! `spec/format/digests.md` defines, [`schema_digest`] hashes its parameter declarations alone,
//! [`full_file_revision`] hashes any file's exact bytes and [`content_revision`] the same without
//! its signature lines; a [`Document`] hashes the canonical
//! form of its own version the same way.
//! [`serialize`] writes a frontmatter and a body as one deterministic byte sequence, and
//! [`set_member`], [`remove_member`] and [`set_run_source`] change one part of an existing file
//! while every byte outside the edited span stays where it was. [`parse_creation`] judges
//! creation content, a command file without its `id`, as the file it becomes once the `id` is
//! inserted.
#![forbid(unsafe_code)]

mod argv;
mod body;
mod canonical;
mod creation;
mod cursor;
mod diagnostic;
mod digest;
mod edit;
mod flow;
mod flow_check;
mod frontmatter;
mod lines;
mod link;
mod parse;
mod pattern;
pub mod schedule;
mod serialize;
pub mod subset;
pub mod v2;
mod validate;
mod value_schema;
mod yaml;

pub use argv::ArgvElement;
pub use canonical::{
    CANONICALIZATION_VERSION, CanonicalCwd, CanonicalForm, CanonicalParameter, CanonicalRun,
    canonical_json, json_string_form,
};
pub use creation::{
    Creation, DocumentCreation, has_id, locate, parse_creation, parse_document_creation,
};
pub use cursor::TextCursor;
pub use diagnostic::{ByteSpan, Diagnostic, DiagnosticCode, Severity};
pub use digest::{
    RevisionHasher, content_revision, examples_folder, executable_digest, full_file_revision,
    schema_digest,
};
pub use edit::{EditError, remove_member, set_member, set_run_source, set_schedule_timing};
pub use frontmatter::{
    Button, Cwd, EnvValue, FORMAT_VERSION, Frontmatter, Parameter, ParameterType, PathKind, Risk,
    RunSetting, Runner, SecretReference,
};
pub use link::{is_link_url, link_host};
pub use parse::{
    Command, Document, MAX_FILE_SIZE, MemberSpan, Parsed, ParsedDocument, RunBlock, file_too_large,
    parse, parse_document,
};
pub use pattern::{Error as PatternError, Pattern};
pub use serialize::{run_section, serialize};

/// Declares an enum whose variants are fixed strings, with serde renames, the list of every
/// variant in [`ALL`](Self::ALL) and its string form, so a test can check the enum against the
/// schema or registry that lists those strings.
#[macro_export]
macro_rules! string_enum {
    ($(#[$meta:meta])* $vis:vis enum $name:ident { $($(#[$vmeta:meta])* $variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, ::serde::Serialize, ::serde::Deserialize)]
        $vis enum $name {
            $($(#[$vmeta])* #[serde(rename = $text)] $variant,)+
        }

        impl $name {
            /// Every variant, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The string the schema or registry writes for this variant.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text,)+
                }
            }
        }

        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

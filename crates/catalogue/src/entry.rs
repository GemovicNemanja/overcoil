//! Catalogue entries, the catalogue they make up, and how a reference resolves.

use std::path::PathBuf;

use overcoil_format::{Button, Command, Diagnostic, Risk, TextCursor, v2};
use overcoil_protocol::ops::CatalogueState;

use crate::root::{Root, RootStatus};

/// What identifies a file on its volume, so a root-containment check can compare files and not
/// paths (`ARCHITECTURE.md` §8.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIdentity {
    pub device: u64,
    pub inode: u64,
    pub size: u64,
}

/// What a scan saw of a file before it read it: its identity and its modification and
/// status-change times, to the nanosecond, so a later rescan can tell whether the file may have
/// changed since. Writing a file's bytes changes its status-change time, which no program can
/// set back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub identity: FileIdentity,
    /// Seconds and nanoseconds since the Unix epoch.
    pub modified: (i64, i64),
    /// Seconds and nanoseconds since the Unix epoch.
    pub changed: (i64, i64),
}

/// One path under a root that the catalogue knows about: a file a scan found, or one the store
/// remembers that is missing or unavailable now.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub root: Root,
    /// The path inside the root, with `/` separators.
    pub path: String,
    pub absolute: PathBuf,
    pub state: CatalogueState,
    pub id: Option<String>,
    pub name: Option<String>,
    /// The authored title and risk: from the file when it parsed, or from the last observation
    /// of a file that is missing or unavailable now.
    pub title: Option<String>,
    pub risk: Option<Risk>,
    pub tags: Vec<String>,
    /// None only for an entry the store remembers without a revision.
    pub full_file_revision: Option<String>,
    pub executable_digest: Option<String>,
    pub schema_digest: Option<String>,
    pub identity: Option<FileIdentity>,
    /// What the scan saw of the file before reading it, present only when the read came at
    /// least `SETTLE_MS` after the file last changed, so a later rescan that sees the same
    /// stamp may keep this entry without reading the file again. None for every entry the scan
    /// did not read, and for a read too close to a change for a coarse file-system clock to
    /// show a second change in the same tick.
    pub stamp: Option<Stamp>,
    /// The parsed command of a format version 1 file, present exactly when the file was read
    /// and parsed without an error.
    pub command: Option<Command>,
    /// The parsed command of a format version 2 file, a work command, a service or a flow,
    /// present exactly when the file was read and parsed without an error. At most one of
    /// [`Entry::command`] and this is present.
    pub version_2: Option<Box<v2::Command>>,
    pub diagnostics: Vec<Diagnostic>,
    /// Where a file the scan holds only in part ends, counted over the whole file as a span's
    /// position counts it, so a diagnostic that spans to the end of the file is located there;
    /// none when [`Entry::bytes`] is the whole file or the file was not read.
    pub end: Option<TextCursor>,
    /// The bytes the scan holds, for locating diagnostics: the whole file, or the first
    /// `MAX_FILE_SIZE` bytes of a longer one, where its size diagnostic starts; empty when the
    /// file was not read.
    pub bytes: Vec<u8>,
}

impl Entry {
    /// `<root name>/<path>`, the source name spans carry (`spec/protocol/envelopes.md`).
    pub fn source_name(&self) -> String {
        format!("{}/{}", self.root.name, self.path)
    }

    /// The parameters a valid file declares, in version 2's shape, which declares every version
    /// 1 type the same way; none for any other file.
    pub fn params(&self) -> Vec<v2::Parameter> {
        match (&self.command, &self.version_2) {
            (Some(command), _) => command
                .frontmatter
                .params
                .iter()
                .flatten()
                .map(crate::compose::from_version_1)
                .collect(),
            (None, Some(command)) => command.frontmatter.params.clone().unwrap_or_default(),
            (None, None) => Vec::new(),
        }
    }

    /// The flow block of a valid version 2 flow, which no other entry has.
    pub fn flow(&self) -> Option<&v2::FlowBlock> {
        match &self.version_2.as_deref()?.run {
            v2::Run::Flow(block) => Some(block),
            v2::Run::Process(_) => None,
        }
    }

    /// The buttons the entry's current, valid file lists, in [`Button::ALL`]'s order, and none
    /// for a file that lists none or isn't present and valid (`spec/format/parsing.md`, the
    /// buttons; `spec/protocol/operations.md`, approval and provenance).
    pub fn buttons(&self) -> Vec<Button> {
        if !self.is_present() || self.state != CatalogueState::Valid {
            return Vec::new();
        }
        match (&self.command, &self.version_2) {
            (Some(command), _) => command.frontmatter.buttons(),
            (None, Some(command)) => command.frontmatter.buttons(),
            (None, None) => Vec::new(),
        }
    }

    /// Whether the scan saw the file: every state but `missing` and `unavailable`.
    pub fn is_present(&self) -> bool {
        !matches!(
            self.state,
            CatalogueState::Missing | CatalogueState::Unavailable
        )
    }
}

/// What the catalogue holds: every root's status and every entry, ordered by root name, then
/// command name, then ID, with unnamed entries ordered by path after the named ones of their
/// root (`spec/protocol/operations.md`, `command.list`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Catalogue {
    pub roots: Vec<RootStatus>,
    pub entries: Vec<Entry>,
}

/// How a reference resolved.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolution<'a> {
    One(&'a Entry),
    /// Several files claim the identity; the run cannot proceed, and the entries say where.
    Conflict(Vec<&'a Entry>),
}

/// Why a reference didn't resolve to an identity.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolveError<'a> {
    NotFound,
    /// The reference matches commands with different identities: a bare name in several roots,
    /// or a name two files of one root both declare.
    Ambiguous(Vec<&'a Entry>),
}

/// Whether the text is a lowercase UUID, the form of a command ID (`ARCHITECTURE.md` §3.1).
pub fn is_command_id(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, b)| match index {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit() && !b.is_ascii_uppercase(),
        })
}

/// Whether the part of a reference after its root names a path: it ends in `.md`, which no
/// command name does, since a name is a lowercase slug (`ARCHITECTURE.md` §3.1).
fn is_path_reference(rest: &str) -> bool {
    rest.ends_with(".md")
}

impl Catalogue {
    /// Sorts the entries into the order `command.list` states.
    pub fn sort(&mut self) {
        self.entries.sort_by(|a, b| {
            (&a.root.name, a.name.is_none(), &a.name, &a.id, &a.path).cmp(&(
                &b.root.name,
                b.name.is_none(),
                &b.name,
                &b.id,
                &b.path,
            ))
        });
    }

    /// Resolves a command ID, `root/path.md`, `root/name` or bare name
    /// (`spec/protocol/operations.md`). Missing and unavailable entries resolve too, so a client
    /// learns why the command cannot run.
    pub fn resolve(&self, reference: &str) -> Result<Resolution<'_>, ResolveError<'_>> {
        let matches: Vec<&Entry> = if is_command_id(reference) {
            self.by_id(reference)
        } else if let Some((root, path)) = reference
            .split_once('/')
            .filter(|(_, rest)| is_path_reference(rest))
        {
            // One root holds one entry per path. A file whose ID other files claim resolves to
            // every claimant, as its ID would.
            match self
                .entries
                .iter()
                .find(|entry| entry.root.name == root && entry.path == path)
            {
                None => Vec::new(),
                Some(entry) => match &entry.id {
                    Some(id) => self.by_id(id),
                    None => vec![entry],
                },
            }
        } else if let Some((root, name)) = reference.split_once('/') {
            self.entries
                .iter()
                .filter(|entry| entry.root.name == root && entry.name.as_deref() == Some(name))
                .collect()
        } else {
            self.entries
                .iter()
                .filter(|entry| entry.name.as_deref() == Some(reference))
                .collect()
        };
        match matches.as_slice() {
            [] => Err(ResolveError::NotFound),
            [one] => Ok(Resolution::One(one)),
            many => {
                let first_id = many[0].id.as_deref();
                if many.iter().all(|entry| entry.id.as_deref() == first_id) {
                    Ok(Resolution::Conflict(matches))
                } else {
                    Err(ResolveError::Ambiguous(matches))
                }
            }
        }
    }

    /// The entries that claim an ID.
    pub fn by_id(&self, id: &str) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|entry| entry.id.as_deref() == Some(id))
            .collect()
    }

    /// A root's status by name.
    pub fn root(&self, name: &str) -> Option<&RootStatus> {
        self.roots.iter().find(|status| status.root.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_ids_are_lowercase_uuids() {
        assert!(is_command_id("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d"));
        assert!(!is_command_id("4B3A2C1D-0E9F-4A8B-9C7D-6E5F4A3B2C1D"));
        assert!(!is_command_id("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1"));
        assert!(!is_command_id("weekly-report"));
    }
}

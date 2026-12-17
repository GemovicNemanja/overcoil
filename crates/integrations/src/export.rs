//! The Raycast export (`spec/export/`): the shim a command becomes, the mapping of its
//! parameters onto Raycast's arguments, and the manifest that tells a current shim from a stale,
//! edited or missing one.
//!
//! [`shim`] is pure: a parsed command and the command-line tool's path in, exact bytes out.
//! [`state`] and [`plan`] compare manifest rows with what is on disk, which a caller reads with
//! [`look`], and [`apply`] carries out a plan. Nothing here approves, grants or enables anything,
//! and nothing runs a shim: a shim's runs pass every gate when they happen.

use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use overcoil_format::v2::{self, Kind, Person};
use overcoil_format::{Command, Document, Parameter, schema_digest};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The shim format version, recorded in its `# overcoil.export` line.
pub const EXPORT_VERSION: u32 = 1;

/// The protocol version a shim names.
pub const SHIM_PROTOCOL: u32 = 1;

/// The most arguments Raycast offers a script command.
pub const MAX_ARGUMENTS: usize = 3;

/// One Raycast argument and the parameter it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Argument {
    /// The parameter's name.
    pub parameter: String,
    /// The argument's JSON, exactly as the shim writes it.
    pub json: String,
}

/// How a command's parameters reach a run from Raycast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mapping {
    /// `argument1` onwards, in order.
    pub arguments: Vec<Argument>,
    /// Parameters no argument carries, in declaration order; each has a default.
    pub unmapped: Vec<String>,
}

/// Why a command can't be exported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotExportable {
    /// These parameters have no default and no argument can carry them, and one of them isn't
    /// sensitive: it is left over past the third argument.
    Inputs { names: Vec<String> },
    /// These parameters have no default, and every one of them is sensitive, which no argument
    /// ever carries.
    Sensitive { names: Vec<String> },
    /// The file has no ID.
    NoId,
    /// The file declares a service, which runs only inside a flow's scope.
    Service,
}

impl std::fmt::Display for NotExportable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Inputs { names } => write!(
                f,
                "no Raycast argument can carry the inputs {}",
                names.join(", ")
            ),
            Self::Sensitive { names } => write!(
                f,
                "a Raycast argument never carries a sensitive value, and the inputs {} have no default",
                names.join(", ")
            ),
            Self::NoId => write!(f, "the command file has no ID"),
            Self::Service => write!(f, "a service runs only inside a flow's scope"),
        }
    }
}

impl std::error::Error for NotExportable {}

/// A parameter declaration as the mapping reads it: version 1's, or version 2's, which adds the
/// `json` type.
pub trait Declaration {
    fn declared_name(&self) -> &str;
    fn is_sensitive(&self) -> bool;
    fn has_default(&self) -> bool;
    /// A dropdown's items, in order, or none for a `text` argument.
    fn dropdown(&self) -> Option<Vec<String>>;
}

impl Declaration for Parameter {
    fn declared_name(&self) -> &str {
        self.name()
    }

    fn is_sensitive(&self) -> bool {
        match self {
            Self::Text { sensitive, .. }
            | Self::Enum { sensitive, .. }
            | Self::Integer { sensitive, .. }
            | Self::Boolean { sensitive, .. }
            | Self::Path { sensitive, .. } => sensitive.unwrap_or(false),
        }
    }

    fn has_default(&self) -> bool {
        match self {
            Self::Text { default, .. }
            | Self::Enum { default, .. }
            | Self::Path { default, .. } => default.is_some(),
            Self::Integer { default, .. } => default.is_some(),
            Self::Boolean { default, .. } => default.is_some(),
        }
    }

    fn dropdown(&self) -> Option<Vec<String>> {
        match self {
            Self::Enum { values, .. } => Some(values.clone()),
            Self::Boolean { .. } => Some(boolean_items()),
            Self::Text { .. } | Self::Integer { .. } | Self::Path { .. } => None,
        }
    }
}

impl Declaration for v2::Parameter {
    fn declared_name(&self) -> &str {
        self.name()
    }

    fn is_sensitive(&self) -> bool {
        match self {
            Self::Text { sensitive, .. }
            | Self::Enum { sensitive, .. }
            | Self::Integer { sensitive, .. }
            | Self::Boolean { sensitive, .. }
            | Self::Path { sensitive, .. }
            | Self::Json { sensitive, .. } => sensitive.unwrap_or(false),
        }
    }

    fn has_default(&self) -> bool {
        match self {
            Self::Text { default, .. }
            | Self::Enum { default, .. }
            | Self::Path { default, .. } => default.is_some(),
            Self::Integer { default, .. } => default.is_some(),
            Self::Boolean { default, .. } => default.is_some(),
            Self::Json { default, .. } => default.is_some(),
        }
    }

    fn dropdown(&self) -> Option<Vec<String>> {
        match self {
            Self::Enum { values, .. } => Some(values.clone()),
            Self::Boolean { .. } => Some(boolean_items()),
            Self::Text { .. } | Self::Integer { .. } | Self::Path { .. } | Self::Json { .. } => {
                None
            }
        }
    }
}

/// A `boolean` parameter's dropdown items.
fn boolean_items() -> Vec<String> {
    vec!["true".to_owned(), "false".to_owned()]
}

/// An argument's JSON: `type`, `placeholder`, `optional`, then `data` for a dropdown.
fn argument_json(param: &impl Declaration) -> String {
    let (kind, data) = match param.dropdown() {
        Some(values) => {
            let data: Vec<String> = values
                .into_iter()
                .map(|value| {
                    let value = Value::String(value);
                    format!("{{\"title\":{value},\"value\":{value}}}")
                })
                .collect();
            ("dropdown", format!(",\"data\":[{}]", data.join(",")))
        }
        None => ("text", String::new()),
    };
    format!(
        "{{\"type\":\"{kind}\",\"placeholder\":{},\"optional\":{}{data}}}",
        json!(param.declared_name()),
        param.has_default()
    )
}

/// The mapping of `params` onto Raycast's arguments (`spec/export/raycast.md`).
pub fn mapping<P: Declaration>(params: &[P]) -> Result<Mapping, NotExportable> {
    let eligible = |required: bool| {
        params
            .iter()
            .filter(move |param| !param.is_sensitive() && param.has_default() != required)
    };
    let ordered: Vec<&P> = eligible(true).chain(eligible(false)).collect();
    let mapped: Vec<&P> = ordered.iter().take(MAX_ARGUMENTS).copied().collect();
    let unmapped: Vec<&P> = params
        .iter()
        .filter(|param| {
            !mapped
                .iter()
                .any(|m| m.declared_name() == param.declared_name())
        })
        .collect();
    let blocked: Vec<&P> = unmapped
        .iter()
        .filter(|param| !param.has_default())
        .copied()
        .collect();
    if !blocked.is_empty() {
        let sensitive = blocked.iter().all(|param| param.is_sensitive());
        let names = blocked
            .iter()
            .map(|param| param.declared_name().to_owned())
            .collect();
        return Err(if sensitive {
            NotExportable::Sensitive { names }
        } else {
            NotExportable::Inputs { names }
        });
    }
    Ok(Mapping {
        arguments: mapped
            .iter()
            .map(|param| Argument {
                parameter: param.declared_name().to_owned(),
                json: argument_json(*param),
            })
            .collect(),
        unmapped: unmapped
            .iter()
            .map(|param| param.declared_name().to_owned())
            .collect(),
    })
}

/// A generated shim with the values the manifest records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shim {
    pub command_id: String,
    pub file_name: String,
    pub bytes: Vec<u8>,
    pub mapping: Mapping,
    pub schema_revision: String,
    pub metadata_revision: String,
    pub generated_hash: String,
}

/// The SHA-256 of `bytes` in lowercase hexadecimal.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Every control character, `U+2028` and `U+2029` as a space.
fn escape_line(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// A string in single quotes for `sh`.
fn single_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// A command file the export reads: version 1, or version 2 of any kind.
#[derive(Debug, Clone, Copy)]
pub enum CommandFile<'a> {
    V1(&'a Command),
    V2(&'a v2::Command),
}

impl<'a> From<&'a Command> for CommandFile<'a> {
    fn from(command: &'a Command) -> Self {
        Self::V1(command)
    }
}

impl<'a> From<&'a v2::Command> for CommandFile<'a> {
    fn from(command: &'a v2::Command) -> Self {
        Self::V2(command)
    }
}

impl<'a> From<&'a Document> for CommandFile<'a> {
    fn from(document: &'a Document) -> Self {
        match document {
            Document::V1(command) => Self::V1(command),
            Document::V2(command) => Self::V2(command),
        }
    }
}

/// Whether a flow has a step of its own block, a scope's inner steps included, that waits for
/// the person (`person: wait`). A sub-flow's steps are in its own file and never count.
fn waits_for_person(command: &v2::Command) -> bool {
    match &command.run {
        v2::Run::Flow(block) => block
            .graph
            .all_steps()
            .iter()
            .any(|step| step.person == Some(Person::Wait)),
        v2::Run::Process(_) => false,
    }
}

/// What the shim's request asks of the app, and what it tells the person when the request
/// succeeds.
struct Request {
    app: &'static str,
    requested: &'static str,
}

const REQUESTED: Request = Request {
    app: "--open",
    requested: "Requested in Overcoil.",
};

const STARTED_WAITING: Request = Request {
    app: "--show",
    requested: "Started. Answer its step in Overcoil.",
};

/// The shim `command` becomes, calling the command-line tool at `cli`, an absolute path. A
/// version 1 command, a version 2 work command and a flow each give one; a service gives none.
pub fn shim<'a>(command: impl Into<CommandFile<'a>>, cli: &str) -> Result<Shim, NotExportable> {
    let (id, name, title, description, mapping, digest, request) = match command.into() {
        CommandFile::V1(command) => {
            let front = &command.frontmatter;
            if front.id.is_empty() {
                return Err(NotExportable::NoId);
            }
            (
                &front.id,
                &front.name,
                &front.title,
                front.description.as_deref(),
                mapping(front.params.as_deref().unwrap_or_default())?,
                schema_digest(command),
                REQUESTED,
            )
        }
        CommandFile::V2(command) => {
            if command.kind == Kind::Service {
                return Err(NotExportable::Service);
            }
            let front = &command.frontmatter;
            if front.id.is_empty() {
                return Err(NotExportable::NoId);
            }
            (
                &front.id,
                &front.name,
                &front.title,
                front.description.as_deref(),
                mapping(front.params.as_deref().unwrap_or_default())?,
                command.schema_digest(),
                if waits_for_person(command) {
                    STARTED_WAITING
                } else {
                    REQUESTED
                },
            )
        }
    };

    let mut raycast = vec![
        "# @raycast.schemaVersion 1".to_owned(),
        format!("# @raycast.title {}", escape_line(title)),
        "# @raycast.mode compact".to_owned(),
        "# @raycast.packageName Overcoil".to_owned(),
    ];
    let description = description
        .map(|text| escape_line(text.split('\n').next().unwrap_or_default()))
        .map(|line| line.trim_matches(' ').to_owned())
        .filter(|line| !line.is_empty());
    if let Some(description) = description {
        raycast.push(format!("# @raycast.description {description}"));
    }
    for (index, argument) in mapping.arguments.iter().enumerate() {
        raycast.push(format!(
            "# @raycast.argument{} {}",
            index + 1,
            argument.json
        ));
    }
    let raycast: String = raycast.iter().map(|line| format!("{line}\n")).collect();

    let mut text = String::new();
    text.push_str("#!/bin/sh\n");
    text.push_str(&format!(
        "# Generated by Overcoil from the command {name}. Overcoil reports an edited copy and never\n"
    ));
    text.push_str("# overwrites it; export the command again from Overcoil to update this file.\n");
    text.push_str("#\n");
    text.push_str(&raycast);
    text.push_str("#\n");
    text.push_str(&format!("# overcoil.export {EXPORT_VERSION}\n"));
    text.push_str(&format!("# overcoil.protocol {SHIM_PROTOCOL}\n"));
    text.push_str(&format!("# overcoil.command_id {id}\n"));
    text.push_str(&format!("# overcoil.schema_digest {digest}\n"));
    text.push('\n');
    text.push_str(&format!("cli={}\n", single_quoted(cli)));
    for index in 1..=mapping.arguments.len() {
        text.push_str(&format!("a{index}=${{{index}-}}\n"));
    }
    text.push_str(&format!(
        "set -- --json --schema {SHIM_PROTOCOL} --client raycast run {id} --expect-schema-digest {digest} {}\n",
        request.app
    ));
    for (index, argument) in mapping.arguments.iter().enumerate() {
        text.push_str(&format!(
            "[ -n \"$a{n}\" ] && set -- \"$@\" --param \"{p}=$a{n}\"\n",
            n = index + 1,
            p = argument.parameter
        ));
    }
    text.push_str(&OUTCOMES.replace("<requested>", request.requested));

    let bytes = text.into_bytes();
    Ok(Shim {
        command_id: id.clone(),
        file_name: format!(
            "overcoil-{name}-{}.sh",
            id.chars().take(8).collect::<String>()
        ),
        metadata_revision: sha256_hex(raycast.as_bytes()),
        generated_hash: sha256_hex(&bytes),
        bytes,
        mapping,
        schema_revision: digest,
    })
}

/// The shim's tail: the call and the one short line it tells the person for each outcome,
/// `<requested>` standing for what it says when the run was requested. Raycast shows only the last
/// line a script writes, cut short past about 40 characters, so each outcome is one line within
/// that; a refusal names its reason by the error code in the tool's one JSON document, whose
/// compact form puts a code exactly as `"code":"<code>"` and nowhere inside a string.
const OUTCOMES: &str = r#"out=$("$cli" "$@" 2>/dev/null)
code=$?
case $code in
  0) echo '<requested>' ;;
  3) echo 'An input is missing or invalid.' ;;
  4) echo 'Overcoil no longer has this command.' ;;
  5) echo 'Export out of date. Export it again.' ;;
  6) case $out in
       *'"code":"not_approved"'*) echo 'Needs your approval in Overcoil.' ;;
       *'"code":"command_disabled"'*) echo 'Turned off in Overcoil.' ;;
       *) echo 'Overcoil refused the run.' ;;
     esac ;;
  7) echo 'Confirm the run in Overcoil.' ;;
  8) echo 'Overcoil is not running. Open Overcoil.' ;;
  9) echo 'The command file is invalid.' ;;
  12) echo 'Blocked. Run overcoil doctor to see why.' ;;
  13) echo 'Overcoil is busy. Try again shortly.' ;;
  *) echo "Overcoil could not run it (exit $code)." ;;
esac
exit "$code"
"#;

/// One manifest row, as far as reconciliation reads it (`spec/export/manifest.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The shim's absolute path.
    pub path: PathBuf,
    pub command_id: String,
    pub schema_digest: String,
    pub metadata_revision: String,
    pub generated_hash: String,
}

impl Row {
    fn of(path: PathBuf, shim: &Shim) -> Self {
        Self {
            path,
            command_id: shim.command_id.clone(),
            schema_digest: shim.schema_revision.clone(),
            metadata_revision: shim.metadata_revision.clone(),
            generated_hash: shim.generated_hash.clone(),
        }
    }
}

/// A row's state, as `export.status` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Current,
    Stale,
    UserEdited,
    Missing,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Stale => "stale",
            Self::UserEdited => "user_edited",
            Self::Missing => "missing",
        }
    }
}

/// What is at a path, read without following a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Absent,
    /// A regular file and its bytes.
    File(Vec<u8>),
    /// Anything else: a link, a directory, a device.
    Other,
}

/// What is at `path`. A file that can't be read is [`Entry::Other`], never guessed at.
pub fn look(path: &Path) -> Entry {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Entry::Absent,
        Ok(meta) if meta.file_type().is_file() => match fs::read(path) {
            Ok(bytes) => Entry::File(bytes),
            Err(_) => Entry::Other,
        },
        _ => Entry::Other,
    }
}

/// A row's state against what is at its path and the shim its command gives now, or none when
/// the command has no present, valid entry that can be exported.
pub fn state(row: &Row, at_path: &Entry, now: Option<&Shim>) -> State {
    let Entry::File(bytes) = at_path else {
        return State::Missing;
    };
    if sha256_hex(bytes) != row.generated_hash {
        return State::UserEdited;
    }
    match now {
        Some(shim)
            if shim.command_id == row.command_id
                && shim.schema_revision == row.schema_digest
                && shim.metadata_revision == row.metadata_revision =>
        {
            State::Current
        }
        _ => State::Stale,
    }
}

/// Whether a write adds a shim or replaces Overcoil's own unedited one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Added,
    Changed,
}

/// One file an export writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub change: Change,
    /// The SHA-256 the file must still have when it is replaced; none for an addition, which
    /// needs the path still empty.
    pub replaces: Option<String>,
}

/// One file an export removes, with the SHA-256 it must still have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub path: PathBuf,
    pub hash: String,
}

/// Why an export left a path alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    UserEdited,
    NotOwned,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserEdited => "user_edited",
            Self::NotOwned => "not_owned",
        }
    }
}

/// A path an export left alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub path: PathBuf,
    pub command_id: String,
    pub reason: Reason,
}

/// Every change an export makes in one directory, decided before any is made.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    pub writes: Vec<Write>,
    pub unchanged: Vec<PathBuf>,
    pub removals: Vec<Removal>,
    pub conflicts: Vec<Conflict>,
    /// The directory's manifest rows once the plan is carried out, ordered by path.
    pub rows: Vec<Row>,
}

/// Plans an export of `wanted`, every shim `dir` should hold, against the manifest's `rows` (only
/// those in `dir` are read) and what `look_at` finds at each path (`spec/export/manifest.md`).
pub fn plan(dir: &Path, rows: &[Row], wanted: &[Shim], look_at: impl Fn(&Path) -> Entry) -> Plan {
    let in_dir: Vec<&Row> = rows
        .iter()
        .filter(|row| row.path.parent() == Some(dir))
        .collect();
    let mut plan = Plan::default();
    for shim in wanted {
        let path = dir.join(&shim.file_name);
        let row = in_dir.iter().find(|row| row.path == path);
        let conflict = |reason| Conflict {
            path: path.clone(),
            command_id: shim.command_id.clone(),
            reason,
        };
        match (look_at(&path), row) {
            (Entry::Absent, Some(row)) if row.command_id != shim.command_id => {
                plan.conflicts.push(conflict(Reason::NotOwned));
                plan.rows.push((*row).clone());
            }
            (Entry::Absent, _) => {
                plan.writes.push(Write {
                    path: path.clone(),
                    bytes: shim.bytes.clone(),
                    change: Change::Added,
                    replaces: None,
                });
                plan.rows.push(Row::of(path, shim));
            }
            (Entry::Other, row) => {
                plan.conflicts.push(conflict(Reason::NotOwned));
                if let Some(row) = row {
                    plan.rows.push((*row).clone());
                }
            }
            (Entry::File(bytes), row) => {
                let ours = row.filter(|row| row.command_id == shim.command_id);
                if bytes == shim.bytes && row.is_none_or(|row| row.command_id == shim.command_id) {
                    plan.unchanged.push(path.clone());
                    plan.rows.push(Row::of(path, shim));
                } else if let Some(row) =
                    ours.filter(|row| sha256_hex(&bytes) == row.generated_hash)
                {
                    plan.writes.push(Write {
                        path: path.clone(),
                        bytes: shim.bytes.clone(),
                        change: Change::Changed,
                        replaces: Some(row.generated_hash.clone()),
                    });
                    plan.rows.push(Row::of(path, shim));
                } else if let Some(row) = ours {
                    plan.conflicts.push(conflict(Reason::UserEdited));
                    plan.rows.push((*row).clone());
                } else {
                    plan.conflicts.push(conflict(Reason::NotOwned));
                    if let Some(row) = row {
                        plan.rows.push((*row).clone());
                    }
                }
            }
        }
    }
    for row in in_dir {
        if plan.rows.iter().any(|kept| kept.path == row.path)
            || plan.conflicts.iter().any(|c| c.path == row.path)
        {
            continue;
        }
        match look_at(&row.path) {
            Entry::Absent => {}
            Entry::File(bytes) if sha256_hex(&bytes) == row.generated_hash => {
                plan.removals.push(Removal {
                    path: row.path.clone(),
                    hash: row.generated_hash.clone(),
                });
            }
            entry => {
                plan.conflicts.push(Conflict {
                    path: row.path.clone(),
                    command_id: row.command_id.clone(),
                    reason: if matches!(entry, Entry::File(_)) {
                        Reason::UserEdited
                    } else {
                        Reason::NotOwned
                    },
                });
                plan.rows.push(row.clone());
            }
        }
    }
    plan.rows.sort_by(|a, b| a.path.cmp(&b.path));
    plan
}

/// Carries out a plan: each write to a new file beside its path renamed over it, each removal,
/// each only while the path still holds what the plan saw. Returns the paths that changed in
/// between, which are left alone.
pub fn apply(plan: &Plan) -> io::Result<Vec<PathBuf>> {
    let mut moved = Vec::new();
    for write in &plan.writes {
        let still = match (&write.replaces, look(&write.path)) {
            (None, Entry::Absent) => true,
            (Some(hash), Entry::File(bytes)) => sha256_hex(&bytes) == *hash,
            _ => false,
        };
        if !still {
            moved.push(write.path.clone());
            continue;
        }
        let file_name = write
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let temporary = write
            .path
            .with_file_name(format!(".{file_name}.overcoil-write"));
        let _ = fs::remove_file(&temporary);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o755)
            .open(&temporary)?;
        file.write_all(&write.bytes)?;
        file.sync_all()?;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o755))?;
        fs::rename(&temporary, &write.path)?;
    }
    for removal in &plan.removals {
        match look(&removal.path) {
            Entry::File(bytes) if sha256_hex(&bytes) == removal.hash => {
                fs::remove_file(&removal.path)?;
            }
            Entry::Absent => {}
            _ => moved.push(removal.path.clone()),
        }
    }
    Ok(moved)
}

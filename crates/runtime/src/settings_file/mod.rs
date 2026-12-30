//! The settings file, `~/Overcoil/overcoil.yaml` (`spec/storage/settings-file.md`): every default
//! and decision a person may change, which the person or their agent edits and the runtime reads.
//!
//! [`resolve::resolve`] turns the file's bytes into each valid line and the file's problems
//! against the catalogue (`overcoil_protocol::settings`), with no I/O; [`read`] reads the file as
//! the contract allows; [`write_new`] writes the file setup asks for, never over one. [`Held`] is
//! what the runtime holds: the latest read, the last good one, whose preferences are in force,
//! the watch on the file's folder and the burst of changes waiting to be read. Nothing here
//! approves, grants or registers anything, and no gate reads a line: a safety line is read and
//! checked, and its key keeps its value in force.

pub mod resolve;
pub mod safety;
pub mod upgrade;
pub mod write_back;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read as _, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use overcoil_format::subset::{self, Entry, Value};
use overcoil_protocol::decisions::SettingChange;
use overcoil_protocol::ops::{
    AgentName, AgentOpenIn, AgentSettings, AgentTerminal, AppSettings, Appearance,
    ConnectionSettings, FixFailedRuns, MenuBarSettings, NotificationSettings, SettingsProblem,
    SettingsProblemReason, SettingsRead, SettingsStatus, WhenARunFinishes,
};
use overcoil_protocol::settings::{MAX_FILE_BYTES, SettingValue, Shortcut};
use overcoil_store::open::Store;
use tokio::sync::{Notify, watch};

use crate::gates::Limits;
use crate::server::Shared;
use crate::watching::{Change, Debounce, Sink, Watch};
use resolve::{Context, Known, Target};

/// The largest settings file the runtime reads; a larger one is a problem of the whole file.
pub const MAX_BYTES: u64 = MAX_FILE_BYTES;

/// The settings file's name, in the default command folder.
pub const FILE_NAME: &str = "overcoil.yaml";

/// The default command folder's name, in the account's home folder.
pub const FOLDER_NAME: &str = "Overcoil";

/// What the runtime holds of the file: the lines in force, the latest read's problem of the whole
/// file when it found one, and which reads these are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// The lines and problems of the last good read: the latest read, unless it found the whole
    /// file broken; no line while no read since the runtime started was good.
    pub lines: resolve::Read,
    /// The latest read's problem of the whole file; the lines are then an earlier read's.
    pub broken: Option<SettingsProblem>,
    /// The latest read; none before the first, and for a runtime that reads no file.
    pub read: Option<SettingsRead>,
    /// The read whose lines are in force; none while no read since the runtime started was good.
    pub in_force: Option<SettingsRead>,
    /// Whether the read in force found no file.
    pub absent: bool,
    /// The keys whose line in the read in force is an earlier release's own default
    /// ([`upgrade::generated`]), which asks for nothing.
    pub generated: BTreeSet<String>,
}

/// What a run's settings are resolved for (`settings-file.md`, scopes): its command, the folder
/// it was requested from, the client that requested it and the schedule that did, each by the
/// name a scope's entry gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunScope {
    pub command: String,
    pub folder: Option<String>,
    pub client: Option<String>,
    pub schedule: Option<String>,
}

impl RunScope {
    /// The scope of `run`: its folder is the registered root it was requested from, and its
    /// client the name the current enrollment of the principal that requested it gives.
    pub fn of(
        run: &overcoil_store::runs::RunRow,
        roots: &[crate::catalogue::RegisteredRoot],
        records: &[overcoil_store::chain::ChainRecord],
    ) -> Self {
        Self {
            command: run.command_id.clone(),
            folder: roots
                .iter()
                .find(|root| root.root.root_id == run.root_id)
                .map(|root| root.root.name.clone()),
            client: run.principal_id.as_deref().and_then(|principal| {
                crate::chain::ChainView::new(records)
                    .enrollment(principal)
                    .map(|enrollment| enrollment.payload.name)
            }),
            schedule: run.schedule_id.clone(),
        }
    }

    /// The resolver's context for this scope.
    pub fn context(&self) -> Context<'_> {
        Context {
            command: Some(&self.command),
            folder: self.folder.as_deref(),
            client: self.client.as_deref(),
            schedule: self.schedule.as_deref(),
        }
    }
}

/// A key the runtime honours today, by its dotted name: each is a catalogue key, which the
/// catalogue's tests check.
pub mod keys {
    pub const WHEN_A_RUN_FINISHES: &str = "notifications.when_a_run_finishes";
    pub const WHEN_SOMETHING_NEEDS_YOU: &str = "notifications.when_something_needs_you";
    pub const AT_THE_SAME_TIME: &str = "runs.at_the_same_time";
    pub const KEEP_MAC_AWAKE: &str = "runs.keep_mac_awake";
    pub const QUEUE_LIMIT: &str = "runs.queue_limit";
    pub const STOP_GRACE_SECONDS: &str = "runs.stop_grace_seconds";
    pub const DISABLE_CANCELS_RUNNING: &str = "runs.disable_cancels_running";
    pub const MENU_BAR_SHOW: &str = "menu_bar.show";
    pub const OPEN_AT_LOGIN: &str = "menu_bar.open_at_login";
    pub const MENU_SHORTCUT: &str = "menu_bar.shortcut";
    pub const DECISION_WINDOW_OPENS_ITSELF: &str = "app.decision_window_opens_itself";
    pub const APPEARANCE: &str = "appearance";
    pub const AGENT_USE: &str = "agent.use";
    pub const AGENT_OPEN_IN: &str = "agent.open_in";
    pub const AGENT_TERMINAL: &str = "agent.terminal";
    pub const ASK_EACH_TIME: &str = "fix_failed_runs.ask_each_time";
    pub const PROBLEMS_KEEP_DAYS: &str = "problems.keep_days";
    pub const LOG_FILE_MEGABYTES: &str = "runtime.log_file_megabytes";
    pub const LOG_FILES: &str = "runtime.log_files";

    /// Every one of them.
    pub const ALL: [&str; 19] = [
        WHEN_A_RUN_FINISHES,
        WHEN_SOMETHING_NEEDS_YOU,
        AT_THE_SAME_TIME,
        KEEP_MAC_AWAKE,
        QUEUE_LIMIT,
        STOP_GRACE_SECONDS,
        DISABLE_CANCELS_RUNNING,
        MENU_BAR_SHOW,
        OPEN_AT_LOGIN,
        MENU_SHORTCUT,
        DECISION_WINDOW_OPENS_ITSELF,
        APPEARANCE,
        AGENT_USE,
        AGENT_OPEN_IN,
        AGENT_TERMINAL,
        ASK_EACH_TIME,
        PROBLEMS_KEEP_DAYS,
        LOG_FILE_MEGABYTES,
        LOG_FILES,
    ];
}

impl Settings {
    /// A key's top-level value in force.
    fn global(&self, key: &str) -> Option<SettingValue> {
        self.lines.value(key, &Context::default())
    }

    fn flag(&self, key: &str, default: bool) -> bool {
        self.global(key)
            .and_then(|value| value.as_bool())
            .unwrap_or(default)
    }

    fn choice<T: Copy + Choice>(&self, key: &str, all: &[T]) -> Option<T> {
        let value = self.global(key)?;
        let word = value.as_text()?;
        all.iter().copied().find(|choice| choice.text() == word)
    }

    /// `runs.at_the_same_time` as the file gives it, none while it gives no valid one, so the
    /// runtime's configured cap applies.
    pub fn running_limit(&self) -> Option<u64> {
        self.whole_number(keys::AT_THE_SAME_TIME)
    }

    /// `runs.queue_limit` as the file gives it, none while it gives no valid one, so the
    /// runtime's configured bound applies.
    pub fn queue_limit(&self) -> Option<u64> {
        self.whole_number(keys::QUEUE_LIMIT)
    }

    /// `problems.keep_days` as the file gives it, none while it gives no valid one, so the
    /// store's default applies.
    pub fn problems_keep_days(&self) -> Option<u64> {
        self.lines
            .line(keys::PROBLEMS_KEEP_DAYS, &Target::Global)
            .and_then(|line| line.value.as_integer())
            .and_then(|days| u64::try_from(days).ok())
    }

    /// A whole number of the top level as the file gives it, none while it gives no valid one.
    fn whole_number(&self, key: &str) -> Option<u64> {
        self.lines
            .line(key, &Target::Global)
            .and_then(|line| line.value.as_integer())
            .and_then(|number| u64::try_from(number).ok())
    }

    /// `runtime.log_file_megabytes` as the file gives it, none while it gives no valid one.
    pub fn log_file_megabytes(&self) -> Option<u64> {
        self.whole_number(keys::LOG_FILE_MEGABYTES)
    }

    /// `runtime.log_files` as the file gives it, none while it gives no valid one.
    pub fn log_files(&self) -> Option<u64> {
        self.whole_number(keys::LOG_FILES)
    }

    /// The runtime log's rotation this read gives, each key at its default while the file gives
    /// no valid one.
    pub fn log_rotation(&self) -> crate::runtime_log::Rotation {
        crate::runtime_log::Rotation::of(
            self.log_file_megabytes()
                .unwrap_or(crate::runtime_log::FILE_MEGABYTES_DEFAULT),
            self.log_files()
                .unwrap_or(crate::runtime_log::FILES_DEFAULT),
        )
    }

    /// `menu_bar.shortcut` as the file gives it: the shortcut, or `Some(None)` for `none`; none
    /// while it gives no valid one, so the default applies.
    fn menu_shortcut(&self) -> Option<Option<Shortcut>> {
        match self.global(keys::MENU_SHORTCUT)? {
            SettingValue::None => Some(None),
            value => value.as_text().and_then(Shortcut::parse).map(Some),
        }
    }

    /// `runs.keep_mac_awake` in force.
    pub fn keep_mac_awake(&self) -> bool {
        self.flag(keys::KEEP_MAC_AWAKE, false)
    }

    /// The problems `runtime.status` reports: the latest read's problem of the whole file, or
    /// every problem of the read in force.
    pub fn problems(&self) -> Vec<SettingsProblem> {
        match &self.broken {
            Some(problem) => vec![problem.clone()],
            None => self.lines.problems.clone(),
        }
    }

    /// `runtime.status`'s `settings`.
    pub fn status(&self) -> SettingsStatus {
        let defaults = SettingsStatus::default();
        SettingsStatus {
            // The chain's, which `runtime.status` reads in its hold on the store.
            presence: overcoil_protocol::presence::PresenceSettings::default(),
            notifications: NotificationSettings {
                when_a_run_finishes: self
                    .choice(keys::WHEN_A_RUN_FINISHES, WhenARunFinishes::ALL)
                    .unwrap_or(defaults.notifications.when_a_run_finishes),
                when_something_needs_you: self.flag(
                    keys::WHEN_SOMETHING_NEEDS_YOU,
                    defaults.notifications.when_something_needs_you,
                ),
            },
            menu_bar: MenuBarSettings {
                show: self.flag(keys::MENU_BAR_SHOW, defaults.menu_bar.show),
                open_at_login: self.flag(keys::OPEN_AT_LOGIN, defaults.menu_bar.open_at_login),
                shortcut: self.menu_shortcut().unwrap_or(defaults.menu_bar.shortcut),
            },
            app: AppSettings {
                decision_window_opens_itself: self.flag(
                    keys::DECISION_WINDOW_OPENS_ITSELF,
                    defaults.app.decision_window_opens_itself,
                ),
            },
            appearance: self
                .choice(keys::APPEARANCE, Appearance::ALL)
                .unwrap_or(defaults.appearance),
            agent: AgentSettings {
                agent: self.choice(keys::AGENT_USE, AgentName::ALL),
                open_in: self
                    .choice(keys::AGENT_OPEN_IN, AgentOpenIn::ALL)
                    .unwrap_or(defaults.agent.open_in),
                terminal: self
                    .choice(keys::AGENT_TERMINAL, AgentTerminal::ALL)
                    .unwrap_or(defaults.agent.terminal),
            },
            fix_failed_runs: FixFailedRuns {
                ask_each_time: self
                    .flag(keys::ASK_EACH_TIME, defaults.fix_failed_runs.ask_each_time),
            },
            // A safety value the app acts on is read from the chain where `runtime.status` is
            // answered; until then it holds what installs nothing.
            connections: ConnectionSettings::default(),
            approval: defaults.approval,
            problems: self.problems(),
            read: self.read.clone(),
            in_force: self.in_force.clone(),
        }
    }

    /// Holds what the read numbered `number`, made at `at_ms`, found: a good read's lines, or the
    /// lines in force kept beside a problem of the whole file. True when the lines in force
    /// changed.
    fn take(&mut self, found: Found, known: &Known, number: u64, at_ms: i64) -> bool {
        let read = SettingsRead {
            number,
            at: overcoil_protocol::time::to_time(at_ms),
        };
        let absent = found == Found::Absent;
        let generated = match &found {
            Found::Bytes(bytes) => upgrade::generated(bytes),
            _ => BTreeSet::new(),
        };
        let resolved = match found {
            Found::Absent => Ok(resolve::Read::empty(known)),
            Found::Bytes(bytes) => resolve::resolve(&bytes, known, Some(&self.lines)),
            Found::Broken(problem) => Err(problem),
        };
        self.read = Some(read.clone());
        match resolved {
            Ok(lines) => {
                let changed = lines != self.lines;
                self.lines = lines;
                self.broken = None;
                self.in_force = Some(read);
                self.absent = absent;
                self.generated = generated;
                changed
            }
            Err(problem) => {
                self.broken = Some(problem);
                false
            }
        }
    }
}

/// A string enumeration of the settings file's keys.
trait Choice {
    fn text(self) -> &'static str;
}

macro_rules! choice {
    ($($name:ty),+) => {
        $(impl Choice for $name {
            fn text(self) -> &'static str {
                self.as_str()
            }
        })+
    };
}

choice!(
    AgentName,
    AgentOpenIn,
    AgentTerminal,
    Appearance,
    WhenARunFinishes
);

/// What a read of the file found before it is resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// No file is there: no line, and no problem.
    Absent,
    /// The file's bytes.
    Bytes(Vec<u8>),
    /// A file the runtime doesn't read: its problem.
    Broken(SettingsProblem),
}

/// Reads the file at `path` as the contract allows. A file that is a symbolic link, isn't a
/// regular file, isn't owned by `uid` or can't be read is `unreadable`, and one larger than
/// [`MAX_BYTES`] is `too_large`.
pub fn read(path: &Path, uid: u32) -> Found {
    let broken = |reason| Found::Broken(resolve::whole_file(None, reason));
    // Opened without following a link, and judged by the open file's own metadata, so nothing
    // swapped in between a check and the read is read.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    let file = match file {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Found::Absent,
        Err(_) => return broken(SettingsProblemReason::Unreadable),
    };
    let Ok(meta) = file.metadata() else {
        return broken(SettingsProblemReason::Unreadable);
    };
    if !meta.file_type().is_file() || meta.uid() != uid {
        return broken(SettingsProblemReason::Unreadable);
    }
    if meta.len() > MAX_BYTES {
        return broken(SettingsProblemReason::TooLarge);
    }
    let mut bytes = Vec::new();
    // One byte past the bound, so a file that grew after the check is still caught.
    if file.take(MAX_BYTES + 1).read_to_end(&mut bytes).is_err() {
        return broken(SettingsProblemReason::Unreadable);
    }
    if bytes.len() as u64 > MAX_BYTES {
        return broken(SettingsProblemReason::TooLarge);
    }
    Found::Bytes(bytes)
}

/// The account's home folder, which holds the settings file's folder, as the file system names
/// it through any link on its way: a folder's `path` there may start with `~/`, and reads as the
/// canonical path a registration records.
pub fn home_of(settings: &Path) -> Option<PathBuf> {
    let home = settings.parent()?.parent()?;
    Some(fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf()))
}

/// The commands, folders, clients and schedules the store holds, which a scope's entry may name:
/// every command the catalogue lists, each folder `roots` registers, each client ever enrolled,
/// under the name it asked for and the name its enrollment gave it, and every schedule; the
/// account's home folder `home`; and what the file may change of each connected client's
/// capabilities. A part the store can't read names nothing, so its entries are reported.
pub fn known(
    store: &Store,
    roots: &[crate::catalogue::RegisteredRoot],
    home: Option<&Path>,
) -> Known {
    let commands: BTreeSet<String> = store
        .catalogue_entries()
        .map(|rows| rows.into_iter().filter_map(|row| row.command_id).collect())
        .unwrap_or_default();
    let records = store.records().unwrap_or_default();
    let mut clients: BTreeSet<String> = store
        .principals()
        .map(|rows| rows.into_iter().map(|row| row.name).collect())
        .unwrap_or_default();
    clients.extend(
        crate::chain::ChainView::new(&records)
            .enrolled()
            .into_iter()
            .map(|enrollment| enrollment.payload.name),
    );
    let schedules = store
        .schedules()
        .map(|rows| rows.into_iter().map(|row| row.schedule_id).collect())
        .unwrap_or_default();
    Known {
        commands,
        folders: roots.iter().map(|root| root.root.name.clone()).collect(),
        clients,
        schedules,
        safety: safety::recorded(store),
        home: home.map(Path::to_path_buf),
        changeable: safety::changeable(&records),
    }
}

/// The `use` line as setup's file holds it, without its indentation: the agent, then a comment
/// naming the other one.
fn use_line(agent: AgentName) -> String {
    let other = match agent {
        AgentName::ClaudeCode => AgentName::Codex,
        AgentName::Codex => AgentName::ClaudeCode,
    };
    format!("use: {}        # or {}", agent.as_str(), other.as_str())
}

/// The file setup writes before the first update adds the catalogue blocks,
/// and a `use` line only when an agent is named.
pub fn template(agent: Option<AgentName>) -> String {
    let agent = agent.map_or_else(String::new, |agent| format!("  {}\n", use_line(agent)));
    let header = write_back::SETUP_HEADER;
    format!(
        "{header}\n\
         notifications:\n\
         \x20 when_a_run_finishes: failures    # all, failures or none\n\
         \x20 when_something_needs_you: true\n\
         \n\
         runs:\n\
         \x20 at_the_same_time: 4\n\
         \x20 keep_mac_awake: false\n\
         \n\
         menu_bar:\n\
         \x20 show: true\n\
         \x20 open_at_login: true\n\
         \n\
         appearance: system    # or light, dark\n\
         \n\
         agent:\n\
         {agent}\
         \x20 open_in: terminal       # or app (the Claude / Codex desktop app)\n\
         \x20 terminal: default       # default | terminal | iterm | ghostty | kitty | warp\n\
         \n\
         fix_failed_runs:\n\
         \x20 ask_each_time: false\n"
    )
}

/// Writes [`template`] with no agent at `path` when nothing is there, creating its folder with
/// the person's default permissions when it is absent. True when it wrote the file; false when
/// something was already at the path, which it never replaces. The bytes are written whole to a
/// file of their own first and linked into place, so the path never holds part of them.
pub fn write_new(path: &Path) -> io::Result<bool> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::other("the settings file has no folder"))?;
    match fs::DirBuilder::new().create(folder) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if fs::symlink_metadata(path).is_ok() {
        return Ok(false);
    }
    let staging = folder.join(format!(".{FILE_NAME}.{}.new", std::process::id()));
    let written = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&staging)?;
        file.write_all(template(None).as_bytes())?;
        file.sync_all()?;
        match fs::hard_link(&staging, path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error),
        }
    })();
    let _ = fs::remove_file(&staging);
    written
}

/// Why a line of the settings file can't be changed (`settings_file_unwritable`): the file is
/// left as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unwritable {
    /// The file isn't a regular file owned by the account, can't be read, or is, or with the
    /// line would be, larger than [`MAX_BYTES`].
    Unreadable,
    /// It isn't YAML in the format's subset.
    NotYaml,
    /// Its top level, or the member's parent, holds something other than a mapping.
    NotAMapping,
    /// Writing the changed file failed.
    WriteFailed,
}

impl Unwritable {
    /// The reason as `settings_file_unwritable`'s details name it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unreadable => "unreadable",
            Self::NotYaml => "not_yaml",
            Self::NotAMapping => "not_a_mapping",
            Self::WriteFailed => "write_failed",
        }
    }
}

/// The line a member's value is written on, without its indentation.
fn member_line(change: SettingChange, key: &str) -> String {
    match change {
        SettingChange::AgentUse(agent) => use_line(agent),
        _ => format!("{key}: {}", change.value_text()),
    }
}

/// The line terminator the file already uses, LF unless its first line ends in CRLF.
fn terminator(bytes: &[u8]) -> &'static str {
    match bytes.iter().position(|&b| b == b'\n') {
        Some(at) if at > 0 && bytes.get(at - 1) == Some(&b'\r') => "\r\n",
        _ => "\n",
    }
}

/// Where the line after the one holding `offset` starts, and whether that line ended in a
/// terminator: the end of the bytes otherwise.
fn next_line(bytes: &[u8], offset: usize) -> (usize, bool) {
    match bytes
        .get(offset..)
        .and_then(|rest| rest.iter().position(|&b| b == b'\n'))
    {
        Some(at) => (offset + at + 1, true),
        None => (bytes.len(), false),
    }
}

/// The column `offset` stands at in its line.
fn column(bytes: &[u8], offset: usize) -> usize {
    let start = bytes
        .get(..offset)
        .and_then(|before| before.iter().rposition(|&b| b == b'\n'))
        .map_or(0, |at| at + 1);
    offset - start
}

fn splice(bytes: &[u8], start: usize, end: usize, text: &str) -> Vec<u8> {
    let mut edited = Vec::with_capacity(bytes.len() + text.len());
    edited.extend_from_slice(bytes.get(..start).unwrap_or_default());
    edited.extend_from_slice(text.as_bytes());
    edited.extend_from_slice(bytes.get(end..).unwrap_or_default());
    edited
}

/// The bytes with `text` appended as whole lines at the end, after a terminator the last line
/// lacked.
fn append_lines(bytes: &[u8], text: &str, eol: &str) -> Vec<u8> {
    let mut edited = bytes.to_vec();
    if !edited.is_empty() && !edited.ends_with(b"\n") {
        edited.extend_from_slice(eol.as_bytes());
    }
    edited.extend_from_slice(text.as_bytes());
    edited
}

/// Changes one member's value in the file's bytes, leaving every other byte (`spec/policy/
/// decisions.md`, `settings.set`): the value of the member's line when it has one, comments
/// kept; otherwise the line added directly under its parent's key at the indentation of the
/// parent's members, two spaces when it has none; otherwise the parent and the line, or a top-level
/// member's line, appended at the end of the file. The result reads with the member at its new
/// value; bytes that would read otherwise are refused rather than written.
pub fn edit(bytes: &[u8], change: SettingChange) -> Result<Vec<u8>, Unwritable> {
    let root = subset::parse(bytes).map_err(|_| Unwritable::NotYaml)?;
    let eol = terminator(bytes);
    let path: Vec<&str> = change.member().split('.').collect();
    let mut top: &[Entry] = match &root.value {
        Value::Null => &[],
        Value::Mapping(entries) => entries,
        _ => return Err(Unwritable::NotAMapping),
    };
    // Down the member's parents as far as the file holds them.
    let mut section: Option<&Entry> = None;
    let mut depth = 0;
    let edited = loop {
        let Some(found) = top
            .iter()
            .find(|entry| Some(&entry.key.as_str()) == path.get(depth))
        else {
            let missing = path.get(depth..).unwrap_or_default();
            break match section {
                Some(section) => insert_in(bytes, section, missing, change, eol)?,
                None => append_lines(bytes, &lines_of(missing, change, 0, eol), eol),
            };
        };
        depth += 1;
        if depth == path.len() {
            break replace_value(bytes, found, change);
        }
        top = match &found.value.value {
            Value::Mapping(entries) => entries,
            Value::Null => &[],
            _ => return Err(Unwritable::NotAMapping),
        };
        section = Some(found);
    };
    let read = resolve::resolve(&edited, &Known::default(), None);
    if !read.is_ok_and(|read| reads_as(&read, change)) || edited.len() as u64 > MAX_BYTES {
        return Err(if edited.len() as u64 > MAX_BYTES {
            Unwritable::Unreadable
        } else {
            Unwritable::NotYaml
        });
    }
    Ok(edited)
}

/// Whether a read of a file holds the change as its top-level line.
fn reads_as(read: &resolve::Read, change: SettingChange) -> bool {
    read.line(change.member(), &Target::Global)
        .is_some_and(|line| match &line.value {
            SettingValue::Bool(value) => value.to_string() == change.value_text(),
            SettingValue::Text(text) => text == change.value_text(),
            _ => false,
        })
}

/// The member's value replaced in place: a scalar's bytes, or the empty value after the key's
/// colon.
fn replace_value(bytes: &[u8], entry: &Entry, change: SettingChange) -> Vec<u8> {
    let value = &entry.value;
    let (start, end) = (value.span.start as usize, value.span.end as usize);
    if value.value == Value::Null && start == end {
        return splice(bytes, start, end, &format!(" {}", change.value_text()));
    }
    splice(bytes, start, end, change.value_text())
}

/// The lines that hold the member's value under the parents of `path`, the file's missing part
/// of the member's name, each two spaces further in than the one above it, from `indent`.
fn lines_of(path: &[&str], change: SettingChange, indent: usize, eol: &str) -> String {
    let last = path.len().saturating_sub(1);
    path.iter()
        .enumerate()
        .map(|(at, key)| {
            let pad = " ".repeat(indent + 2 * at);
            if at == last {
                format!("{pad}{}{eol}", member_line(change, key))
            } else {
                format!("{pad}{key}:{eol}")
            }
        })
        .collect()
}

/// The member added under a parent the file holds, with the parents between them it lacks:
/// directly after the parent's key line, at its members' own column, or two spaces past the
/// parent's when it has none.
fn insert_in(
    bytes: &[u8],
    section: &Entry,
    missing: &[&str],
    change: SettingChange,
    eol: &str,
) -> Result<Vec<u8>, Unwritable> {
    let node = &section.value;
    let entries: &[Entry] = match &node.value {
        Value::Mapping(entries) => entries,
        Value::Null => &[],
        _ => return Err(Unwritable::NotAMapping),
    };
    if bytes.get(node.span.start as usize) == Some(&b'{') && node.value != Value::Null {
        // A flow mapping takes the member before its closing brace.
        let close = (node.span.end as usize).saturating_sub(1);
        let mut text = change.value_text().to_owned();
        for (at, key) in missing.iter().rev().enumerate() {
            text = if at == 0 {
                format!("{key}: {text}")
            } else {
                format!("{key}: {{{text}}}")
            };
        }
        let text = if entries.is_empty() {
            text
        } else {
            format!(", {text}")
        };
        return Ok(splice(bytes, close, close, &text));
    }
    let key_start = section.key_span.start as usize;
    let indent = entries.first().map_or_else(
        || column(bytes, key_start) + 2,
        |first| column(bytes, first.key_span.start as usize),
    );
    let (at, ended) = next_line(bytes, section.key_span.end as usize);
    let lines = lines_of(missing, change, indent, eol);
    let text = if ended {
        lines
    } else {
        format!("{eol}{lines}")
    };
    Ok(splice(bytes, at, at, &text))
}

/// Reads the file at `path` for an edit as [`read`] reads it, but keeps the bytes and the file's
/// permission bits; none when nothing is there.
fn read_for_edit(path: &Path, uid: u32) -> Result<Option<(Vec<u8>, u32)>, Unwritable> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    let file = match file {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Unwritable::Unreadable),
    };
    let meta = file.metadata().map_err(|_| Unwritable::Unreadable)?;
    if !meta.file_type().is_file() || meta.uid() != uid || meta.len() > MAX_BYTES {
        return Err(Unwritable::Unreadable);
    }
    let mut bytes = Vec::new();
    if file.take(MAX_BYTES + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_BYTES {
        return Err(Unwritable::Unreadable);
    }
    Ok(Some((bytes, meta.mode() & 0o7777)))
}

/// Writes `bytes` whole to a file of their own in the settings file's folder, then puts it at
/// `path`: renamed over the file that was there, or, when `replace` is false, linked into place
/// only while nothing is there. False when something appeared at the path first.
fn put(path: &Path, bytes: &[u8], mode: u32, replace: bool) -> io::Result<bool> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::other("the settings file has no folder"))?;
    let staging = folder.join(format!(".{FILE_NAME}.{}.edit", std::process::id()));
    let _ = fs::remove_file(&staging);
    let written = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&staging)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        if replace {
            fs::rename(&staging, path)?;
            return Ok(true);
        }
        match fs::hard_link(&staging, path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error),
        }
    })();
    let _ = fs::remove_file(&staging);
    written
}

/// Changes one member's line of the file at `path` as [`edit`] does, or, when no file is there,
/// writes setup's file ([`template`] with no agent) with the change made, creating its folder
/// with the person's default permissions when it is absent. The file is replaced whole, keeping
/// its permission bits, so the path never holds part of it.
pub fn set(path: &Path, uid: u32, change: SettingChange) -> Result<(), Unwritable> {
    // Twice at most: a file that appears between the read and the link is edited instead.
    for _ in 0..2 {
        match read_for_edit(path, uid)? {
            Some((bytes, mode)) => {
                let edited = edit(&bytes, change)?;
                return put(path, &edited, mode, true)
                    .map(drop)
                    .map_err(|_| Unwritable::WriteFailed);
            }
            None => {
                let edited = edit(template(None).as_bytes(), change)?;
                let folder = path.parent().ok_or(Unwritable::WriteFailed)?;
                match fs::DirBuilder::new().create(folder) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(_) => return Err(Unwritable::WriteFailed),
                }
                match put(path, &edited, 0o644, false) {
                    Ok(true) => return Ok(()),
                    Ok(false) => {}
                    Err(_) => return Err(Unwritable::WriteFailed),
                }
            }
        }
    }
    Err(Unwritable::WriteFailed)
}

/// What the runtime holds of the settings file: where it is, the latest read and the last good
/// one, how many reads it made, the watch on its folder and the burst of changes waiting to be
/// read.
pub struct Held {
    path: Option<PathBuf>,
    current: Mutex<Settings>,
    /// The number of the latest read, 0 before the first.
    reads: Mutex<u64>,
    /// The limits on runs while the file gives none.
    default_limits: Limits,
    pending: Arc<Pending>,
    watcher: Arc<dyn crate::watching::RootWatcher>,
    watch: Mutex<Option<Box<dyn Watch>>>,
    /// Held while the app's change to a line, or a write-back, is read and written, so two
    /// changes never write from the same read.
    writing: Arc<Mutex<()>>,
    /// The lines a write-back couldn't write, which the next write that succeeds writes.
    behind: Mutex<BTreeMap<write_back::Slot, write_back::Behind>>,
    /// Where a watch that can't start is logged.
    log: crate::runtime_log::RuntimeLog,
    /// Whether the loop brings the file up to date as it starts ([`write_back::update`]).
    update_at_start: bool,
    /// Whether every stricter value the file states is on the chain, so the current defaults
    /// apply ([`upgrade`]). Set and read with the store held.
    settled: AtomicBool,
}

/// The burst of changes the watch reported and not yet read.
#[derive(Default)]
struct Pending {
    /// When the burst's first and latest changes arrived; none when nothing waits.
    burst: Mutex<Option<(Instant, Instant)>>,
    wake: Notify,
}

impl Pending {
    fn mark(&self) {
        let now = Instant::now();
        let mut burst = self.burst.lock().unwrap_or_else(PoisonError::into_inner);
        let first = burst.map_or(now, |(first, _)| first);
        *burst = Some((first, now));
        drop(burst);
        self.wake.notify_one();
    }

    /// How much longer the burst gathers; none once it is due or when nothing waits.
    fn remaining(&self) -> Option<Duration> {
        let burst = *self.burst.lock().unwrap_or_else(PoisonError::into_inner);
        let (first, last) = burst?;
        let debounce = Debounce::DEFAULT;
        let due = (last + Duration::from_millis(debounce.quiet_ms))
            .min(first + Duration::from_millis(debounce.max_ms));
        due.checked_duration_since(Instant::now())
            .filter(|wait| !wait.is_zero())
    }

    /// Whether a burst waits, emptying it.
    fn take(&self) -> bool {
        self.burst
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .is_some()
    }
}

impl Held {
    /// Reads the file at `path` now, its scope entries checked against `known`, as read 1 made
    /// at `now_ms`; none reads nothing and holds every default. `watcher` watches the file's
    /// folder once the loop runs.
    pub fn new(
        path: Option<PathBuf>,
        default_limits: Limits,
        watcher: Arc<dyn crate::watching::RootWatcher>,
        known: &Known,
        now_ms: i64,
    ) -> Self {
        let held = Self {
            path,
            current: Mutex::new(Settings::default()),
            reads: Mutex::new(0),
            default_limits,
            pending: Arc::new(Pending::default()),
            watcher,
            watch: Mutex::new(None),
            writing: Arc::new(Mutex::new(())),
            behind: Mutex::new(BTreeMap::new()),
            log: crate::runtime_log::RuntimeLog::disabled(),
            update_at_start: false,
            settled: AtomicBool::new(false),
        };
        held.settled.store(held.path.is_none(), Ordering::SeqCst);
        if let Some(path) = held.path.as_deref() {
            let found = read(path, crate::platform::current_uid());
            held.take(found, known, now_ms);
        }
        held
    }

    /// Holds what a read found as the next read, made at `now_ms`; true when the lines in force
    /// changed.
    fn take(&self, found: Found, known: &Known, now_ms: i64) -> bool {
        let mut reads = self.reads.lock().unwrap_or_else(PoisonError::into_inner);
        *reads = reads.saturating_add(1);
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(found, known, *reads, now_ms)
    }

    /// Logs to `log` a watch of the file's folder that can't start.
    #[must_use]
    pub fn logging(mut self, log: crate::runtime_log::RuntimeLog) -> Self {
        self.log = log;
        self
    }

    /// Has the loop bring the file up to date as it starts, adding each key the file lacks
    /// (`spec/storage/settings-file.md`, writes, an update).
    #[must_use]
    pub fn updating(mut self, on: bool) -> Self {
        self.update_at_start = on;
        self
    }

    /// Whether the current defaults of the approval keys apply ([`upgrade`]): not from a start
    /// until the file was judged, nor from a reset until it is judged again.
    pub fn settled(&self) -> bool {
        self.settled.load(Ordering::SeqCst)
    }

    /// Says whether the file is settled; a runtime that reads none always is.
    pub(crate) fn settle(&self, settled: bool) {
        self.settled
            .store(settled || self.path.is_none(), Ordering::SeqCst);
    }

    /// Where the settings file is; none for a runtime that reads none.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The lines in force and the latest read.
    pub fn current(&self) -> Settings {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// `runtime.status`'s `settings`: the lines in force, with a `not_written_back` problem for
    /// each line a write-back couldn't write.
    pub fn status(&self) -> SettingsStatus {
        let current = self.current();
        let mut status = current.status();
        status
            .problems
            .extend(write_back::problems(&self.behind(), &current.lines));
        status
    }

    /// The lines a write-back couldn't write.
    pub fn behind(&self) -> BTreeMap<write_back::Slot, write_back::Behind> {
        self.behind
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The lines a write-back couldn't write, taken for the write that tries them again.
    fn take_behind(&self) -> BTreeMap<write_back::Slot, write_back::Behind> {
        std::mem::take(&mut *self.behind.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Keeps `slots` for the next write, beside any a write meanwhile left.
    fn keep_behind(&self, slots: BTreeMap<write_back::Slot, write_back::Behind>) {
        self.behind
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(slots);
    }

    /// The limits on runs in force: `runs.at_the_same_time` and `runs.queue_limit`.
    pub fn limits(&self) -> Limits {
        let current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        Limits {
            running: current
                .running_limit()
                .unwrap_or(self.default_limits.running),
            queued: current.queue_limit().unwrap_or(self.default_limits.queued),
        }
    }

    /// `runs.stop_grace_seconds` in force for a run of the command `command_id`: how long its
    /// process group has between `SIGTERM` and `SIGKILL` (`spec/environment/baseline.md`,
    /// Stopping a run).
    pub fn stop_grace(&self, command_id: &str) -> Duration {
        let scope = Context {
            command: Some(command_id),
            ..Context::default()
        };
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .lines
            .value(keys::STOP_GRACE_SECONDS, &scope)
            .and_then(|value| value.as_integer())
            .and_then(|seconds| u64::try_from(seconds).ok())
            .map_or(overcoil_engine::process::STOP_GRACE, Duration::from_secs)
    }

    /// `runs.disable_cancels_running` in force: whether disabling or archiving a command also
    /// cancels its active runs.
    pub fn disable_cancels_running(&self) -> bool {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .flag(keys::DISABLE_CANCELS_RUNNING, false)
    }

    /// `problems.keep_days` in force: how many days a problem is kept after it was recorded.
    pub fn problems_keep_days(&self) -> u64 {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .problems_keep_days()
            .unwrap_or(overcoil_store::problems::KEEP_DAYS_DEFAULT)
    }

    /// The runtime log's rotation in force: `runtime.log_file_megabytes` and
    /// `runtime.log_files`, each at its default while the file gives no valid one.
    pub fn log_rotation(&self) -> crate::runtime_log::Rotation {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .log_rotation()
    }

    /// `notifications.when_a_run_finishes` in force for a run of `scope` (`settings-file.md`,
    /// precedence): the command's line, then its folder's, the client's that requested it or its
    /// schedule's, then the top level's, then the default.
    pub fn when_a_run_finishes_for(&self, scope: &RunScope) -> WhenARunFinishes {
        let current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        current
            .lines
            .value(keys::WHEN_A_RUN_FINISHES, &scope.context())
            .as_ref()
            .and_then(SettingValue::as_text)
            .and_then(|word| {
                WhenARunFinishes::ALL
                    .iter()
                    .copied()
                    .find(|choice| choice.text() == word)
            })
            .unwrap_or(NotificationSettings::default().when_a_run_finishes)
    }

    pub(crate) fn awake_requested(&self) -> bool {
        let current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        current.lines.awake_requested()
    }

    /// Decide the one power assertion from one coherent read over all processes.
    pub fn keeps_awake(&self, runs: &[overcoil_store::keep_awake::HeldRun]) -> bool {
        let current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        runs.iter().any(|run| {
            let scope = Context {
                command: Some(&run.command_id),
                schedule: run.schedule_id.as_deref(),
                ..Context::default()
            };
            current
                .lines
                .value(keys::KEEP_MAC_AWAKE, &scope)
                .and_then(|value| value.as_bool())
                .unwrap_or(false)
        })
    }

    /// The cap the entry of the client named `client` sets on how many of the runs it requested
    /// run at once, none while its entry gives no valid one; the global cap applies to every
    /// run beside it, so the smaller of the two decides.
    pub fn client_running_limit(&self, client: &str) -> Option<u64> {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .lines
            .line(keys::AT_THE_SAME_TIME, &Target::Client(client.to_owned()))
            .and_then(|line| line.value.as_integer())
            .and_then(|limit| u64::try_from(limit).ok())
    }

    /// `notifications.when_something_needs_you` in force.
    pub fn when_something_needs_you(&self) -> bool {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .status()
            .notifications
            .when_something_needs_you
    }

    /// Whether both of the file's own notification settings in force are off.
    pub fn notifications_both_off(&self) -> bool {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .status()
            .notifications
            .both_off()
    }

    /// Watches the file's folder when it exists and isn't watched yet; a change there marks the
    /// file to be read again.
    fn arm(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let Some(folder) = path.parent() else {
            return;
        };
        let mut watch = self.watch.lock().unwrap_or_else(PoisonError::into_inner);
        if watch.is_some() || !folder.is_dir() {
            return;
        }
        let (file, folder_path) = (path.clone(), folder.to_path_buf());
        let pending = Arc::clone(&self.pending);
        let sink: Sink = Arc::new(move |changes: Vec<Change>| {
            let relevant = changes.iter().any(|change| match change {
                Change::At(at) => *at == file || *at == folder_path,
                Change::Lost | Change::Moved => true,
            });
            if relevant {
                pending.mark();
            }
        });
        match self.watcher.watch(&[folder.to_path_buf()], sink) {
            Ok(started) => *watch = Some(started),
            Err(error) => {
                eprintln!("overcoil-runtime: the settings file is not watched: {error}");
                self.log.failed(crate::runtime_log::Failure::Watch(
                    crate::runtime_log::Watched::SettingsFile,
                ));
            }
        }
    }

    /// Stops the watch; nothing marks the file afterwards.
    pub fn stop(&self) {
        self.watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

/// Reads the file again, off the async threads, and holds what it found as the next read, its
/// scope entries checked against what the store holds then: when the lines in force changed, the
/// limits on runs and keeping the Mac awake move in the same hold on the store, so a dispatch
/// decided after the read meets the new values, and a higher cap starts what waits at once. The
/// file's folder is watched first when it has appeared.
pub async fn reload(shared: &Arc<Shared>) {
    let Some(path) = shared.settings.path().map(Path::to_path_buf) else {
        return;
    };
    shared.settings.arm();
    let uid = crate::platform::current_uid();
    let Ok(found) = tokio::task::spawn_blocking(move || read(&path, uid)).await else {
        return;
    };
    let held = Arc::clone(shared);
    let changed = shared
        .with_store(move |store| {
            let home = held.settings.path().and_then(home_of);
            let known = known(store, &held.roots(), home.as_deref());
            let changed = held.settings.take(found, &known, held.now_ms());
            // Every good read judges its safety lines; a line that didn't change causes nothing.
            safety::judge_held(&held, store);
            if !changed {
                return false;
            }
            let current = held.settings.current();
            held.limits.set(held.settings.limits());
            held.log.set_rotation(current.log_rotation());
            held.settle_keep_awake(store);
            true
        })
        .await;
    if changed.unwrap_or(false) {
        shared.executor.notify_one();
        // Turning both notification settings off, or one on again, moves the attention count.
        shared.notified.touch();
    }
    // The updater reads `auto_update` in force at each evaluation, which a read may change.
    shared.updater.nudge();
}

/// The members `settings.set` writes, by their dotted names.
const SETTABLE: [&str; 6] = [
    "appearance",
    "agent.use",
    "agent.open_in",
    "fix_failed_runs.ask_each_time",
    "auto_update",
    crate::unapproved::NEEDED_WHEN_ACCESS,
];

/// `settings.set` (`spec/policy/decisions.md`, preferences the app writes): changes one line of
/// the settings file as [`set`] does, reads the file again so `runtime.status` reports the new
/// value, and answers the line as written. A member outside the allowlist is `invalid_params` at
/// `/params/member`, a value its schema refuses at `/params/value`; a file the runtime can't
/// change, or a runtime that reads none, is `settings_file_unwritable`.
pub async fn serve_set(
    shared: &Arc<Shared>,
    params: &serde_json::Map<String, serde_json::Value>,
) -> Result<
    serde_json::Map<String, serde_json::Value>,
    Box<overcoil_protocol::envelope::ProtocolError>,
> {
    use serde_json::{Value as Json, json};
    let invalid = |field: &str| {
        crate::error::error(
            "invalid_params",
            "The parameters don\u{2019}t match the operation.",
            Some(field),
            json!({}),
        )
    };
    if let Some(extra) = params
        .keys()
        .find(|key| *key != "member" && *key != "value")
    {
        return Err(invalid(&format!("/params/{extra}")));
    }
    match params.get("member").and_then(Json::as_str) {
        Some(member) if SETTABLE.contains(&member) => {}
        _ => return Err(invalid("/params/member")),
    }
    let change: SettingChange = serde_json::from_value(Json::Object(params.clone()))
        .map_err(|_| invalid("/params/value"))?;
    let unwritable = |reason: Unwritable, message: &str| {
        crate::error::error(
            "settings_file_unwritable",
            message.to_owned(),
            None,
            json!({"reason": reason.as_str()}),
        )
    };
    let Some(path) = shared.settings.path().map(Path::to_path_buf) else {
        return Err(unwritable(
            Unwritable::WriteFailed,
            "This runtime reads no settings file.",
        ));
    };
    let writing = Arc::clone(&shared.settings.writing);
    let uid = crate::platform::current_uid();
    let written = tokio::task::spawn_blocking(move || {
        let _held = writing.lock().unwrap_or_else(PoisonError::into_inner);
        set(&path, uid, change)
    })
    .await
    .map_err(|_| crate::ops::internal("the settings file write stopped".to_owned()))?;
    if let Err(reason) = written {
        let message = match reason {
            Unwritable::Unreadable => {
                "The settings file can\u{2019}t be read as Overcoil reads it, so it was left as it was."
            }
            Unwritable::NotYaml => {
                "The settings file isn\u{2019}t YAML Overcoil reads, so it was left as it was."
            }
            Unwritable::NotAMapping => {
                "The settings file doesn\u{2019}t hold that setting\u{2019}s section as a mapping, so it was left as it was."
            }
            Unwritable::WriteFailed => "The settings file couldn\u{2019}t be written.",
        };
        return Err(unwritable(reason, message));
    }
    reload(shared).await;
    crate::decisions::to_map(&change)
}

/// How often the loop reads the file again whatever the watch said, and watches its folder once
/// it exists: a folder created after the start, and an event the platform lost, are caught then.
pub const CHECK_INTERVAL: Duration = crate::watching::CHECK_INTERVAL;

/// Reads the file each time a burst of changes in its folder is over, and every
/// [`CHECK_INTERVAL`], until `stop`.
pub(crate) async fn run_loop(shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    if shared.settings.path().is_none() {
        return;
    }
    if shared.settings.update_at_start {
        write_back::update(&shared).await;
    }
    shared.settings.arm();
    let mut checks =
        tokio::time::interval_at(tokio::time::Instant::now() + CHECK_INTERVAL, CHECK_INTERVAL);
    checks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let pending = Arc::clone(&shared.settings.pending);
    loop {
        tokio::select! {
            () = pending.wake.notified() => {}
            _ = checks.tick() => {
                // A line a write-back couldn't write is tried again before the file is read.
                if !shared.settings.behind().is_empty() {
                    write_back::write_back(&shared, write_back::Moved::new()).await;
                }
                reload(&shared).await;
                continue;
            }
            _ = stop.changed() => break,
        }
        while let Some(wait) = pending.remaining() {
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                _ = stop.changed() => {
                    shared.settings.stop();
                    return;
                }
            }
        }
        if pending.take() {
            reload(&shared).await;
        }
    }
    shared.settings.stop();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(member: Option<&str>, line: u64, reason: SettingsProblemReason) -> SettingsProblem {
        SettingsProblem {
            member: member.map(str::to_owned),
            line: Some(line),
            reason,
            nearest: None,
            other: None,
        }
    }

    /// What a good read of `bytes` holds.
    fn resolved(bytes: &[u8]) -> Settings {
        let mut settings = Settings::default();
        settings.take(Found::Bytes(bytes.to_vec()), &Known::default(), 1, 0);
        settings
    }

    fn edited(bytes: &str, change: SettingChange) -> String {
        String::from_utf8(edit(bytes.as_bytes(), change).unwrap()).unwrap()
    }

    /// Setup's file, then its connect step's first agent: the file the contract shows, byte for
    /// byte.
    #[test]
    fn setup_then_the_first_agent_is_the_contracts_file() {
        let first = edited(
            &template(None),
            SettingChange::AgentUse(AgentName::ClaudeCode),
        );
        assert_eq!(first, template(Some(AgentName::ClaudeCode)));
        let codex = edited(&template(None), SettingChange::AgentUse(AgentName::Codex));
        assert_eq!(codex, template(Some(AgentName::Codex)));
        assert!(codex.contains("  use: codex        # or claude-code\n"));
    }

    /// A line the file holds changes its value alone: its comment, every other line and the
    /// other members stay.
    #[test]
    fn a_line_the_file_holds_changes_its_value_alone() {
        let file = template(Some(AgentName::ClaudeCode));
        let dark = edited(&file, SettingChange::Appearance(Appearance::Dark));
        assert_eq!(
            dark,
            file.replace(
                "appearance: system    # or light, dark",
                "appearance: dark    # or light, dark"
            )
        );
        let app = edited(&file, SettingChange::AgentOpenIn(AgentOpenIn::App));
        assert_eq!(
            app,
            file.replace("open_in: terminal       #", "open_in: app       #")
        );
        let asks = edited(&file, SettingChange::AskEachTime(true));
        assert_eq!(
            asks,
            file.replace("ask_each_time: false", "ask_each_time: true")
        );
        let codex = edited(&file, SettingChange::AgentUse(AgentName::Codex));
        assert_eq!(
            codex,
            file.replace("use: claude-code        #", "use: codex        #")
        );
        // An invalid value and an empty one are replaced the same way.
        assert_eq!(
            edited(
                "appearance: Dark # mine\n",
                SettingChange::Appearance(Appearance::Light)
            ),
            "appearance: light # mine\n"
        );
        assert_eq!(
            edited(
                "appearance:\nruns:\n  keep_mac_awake: true\n",
                SettingChange::Appearance(Appearance::Light)
            ),
            "appearance: light\nruns:\n  keep_mac_awake: true\n"
        );
    }

    /// A missing line goes directly under its parent at its members' column; a missing parent,
    /// or a missing top-level member, at the end of the file.
    #[test]
    fn a_missing_line_is_added_under_its_parent_or_at_the_end() {
        assert_eq!(
            edited(
                "agent:\n    terminal: kitty\nruns:\n  keep_mac_awake: true\n",
                SettingChange::AgentOpenIn(AgentOpenIn::App)
            ),
            "agent:\n    open_in: app\n    terminal: kitty\nruns:\n  keep_mac_awake: true\n"
        );
        assert_eq!(
            edited(
                "agent:   # mine\nruns: {}\n",
                SettingChange::AgentUse(AgentName::Codex)
            ),
            "agent:   # mine\n  use: codex        # or claude-code\nruns: {}\n"
        );
        assert_eq!(
            edited(
                "runs:\n  keep_mac_awake: true",
                SettingChange::AskEachTime(true)
            ),
            "runs:\n  keep_mac_awake: true\nfix_failed_runs:\n  ask_each_time: true\n"
        );
        assert_eq!(
            edited(
                "# only a comment\n",
                SettingChange::Appearance(Appearance::Dark)
            ),
            "# only a comment\nappearance: dark\n"
        );
        assert_eq!(
            edited("", SettingChange::Appearance(Appearance::Dark)),
            "appearance: dark\n"
        );
        // A parent with nothing under it on the last line, a flow mapping, and CRLF lines.
        assert_eq!(
            edited("fix_failed_runs:", SettingChange::AskEachTime(false)),
            "fix_failed_runs:\n  ask_each_time: false\n"
        );
        assert_eq!(
            edited(
                "agent: {terminal: kitty}\n",
                SettingChange::AgentOpenIn(AgentOpenIn::App)
            ),
            "agent: {terminal: kitty, open_in: app}\n"
        );
        assert_eq!(
            edited("agent: {}\n", SettingChange::AgentOpenIn(AgentOpenIn::App)),
            "agent: {open_in: app}\n"
        );
        assert_eq!(
            edited(
                "runs:\r\n  keep_mac_awake: true\r\n",
                SettingChange::Appearance(Appearance::Dark)
            ),
            "runs:\r\n  keep_mac_awake: true\r\nappearance: dark\r\n"
        );
    }

    /// A member two parents deep takes the parents the file lacks with it, wherever they stop.
    #[test]
    fn a_member_under_two_parents_is_changed_or_added_with_the_parents_it_lacks() {
        let ask = SettingChange::AskForAccess(true);
        for (before, after) in [
            ("", "approval:\n  needed_when:\n    access: true\n"),
            (
                "approval:\n  needed_when:\n    # Mine.\n    access: false # kept\n    always: false\n",
                "approval:\n  needed_when:\n    # Mine.\n    access: true # kept\n    always: false\n",
            ),
            (
                "approval:\n    needed_when:\n        always: false\nappearance: dark\n",
                "approval:\n    needed_when:\n        access: true\n        always: false\nappearance: dark\n",
            ),
            (
                "approval:\n  offer_unchanged_after_recovery: true\n",
                "approval:\n  needed_when:\n    access: true\n  offer_unchanged_after_recovery: true\n",
            ),
            ("approval:", "approval:\n  needed_when:\n    access: true\n"),
            (
                "approval: {}\n",
                "approval: {needed_when: {access: true}}\n",
            ),
            (
                "approval: {needed_when: {always: false}}\r\n",
                "approval: {needed_when: {always: false, access: true}}\r\n",
            ),
        ] {
            assert_eq!(edited(before, ask), after, "{before:?}");
        }
        assert_eq!(
            edit(b"approval:\n  needed_when: always\n", ask).unwrap_err(),
            Unwritable::NotAMapping
        );
    }

    #[test]
    fn a_file_or_parent_the_edit_cant_place_a_line_in_is_refused() {
        let refused = |text: &str, change| edit(text.as_bytes(), change).unwrap_err();
        assert_eq!(
            refused(
                "runs:\n  keep_mac_awake: yes\n",
                SettingChange::Appearance(Appearance::Dark)
            ),
            Unwritable::NotYaml
        );
        assert_eq!(
            refused("- runs\n", SettingChange::Appearance(Appearance::Dark)),
            Unwritable::NotAMapping
        );
        assert_eq!(
            refused("agent: codex\n", SettingChange::AgentUse(AgentName::Codex)),
            Unwritable::NotAMapping
        );
        let big = format!("# {}\n", "x".repeat(MAX_BYTES as usize - 4));
        assert_eq!(
            refused(&big, SettingChange::Appearance(Appearance::Dark)),
            Unwritable::Unreadable
        );
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "overcoil-settings-edit-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// No file: setup's file with the change, its folder created; a file: replaced whole with
    /// its permission bits kept.
    #[test]
    fn set_writes_setups_file_or_changes_the_one_there() {
        let dir = scratch("set");
        let path = dir.join(FOLDER_NAME).join(FILE_NAME);
        let uid = crate::platform::current_uid();
        set(&path, uid, SettingChange::Appearance(Appearance::Dark)).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            template(None).replace("appearance: system", "appearance: dark")
        );
        fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        set(&path, uid, SettingChange::AgentUse(AgentName::ClaudeCode)).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            template(Some(AgentName::ClaudeCode)).replace("appearance: system", "appearance: dark")
        );
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, 0o600);
        // Nothing is left beside it.
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A link, a folder, another owner's file or a file the edit can't read is left as it was.
    #[test]
    fn set_leaves_a_file_it_cant_change() {
        let dir = scratch("refused");
        let uid = crate::platform::current_uid();
        let target = dir.join("elsewhere.yaml");
        fs::write(&target, "appearance: light\n").unwrap();
        let link = dir.join("link.yaml");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(
            set(&link, uid, SettingChange::Appearance(Appearance::Dark)),
            Err(Unwritable::Unreadable)
        );
        assert_eq!(
            set(
                &target,
                uid.wrapping_add(1),
                SettingChange::Appearance(Appearance::Dark)
            ),
            Err(Unwritable::Unreadable)
        );
        let folder = dir.join("folder.yaml");
        fs::create_dir(&folder).unwrap();
        assert_eq!(
            set(&folder, uid, SettingChange::Appearance(Appearance::Dark)),
            Err(Unwritable::Unreadable)
        );
        let broken = dir.join("broken.yaml");
        fs::write(&broken, "appearance: [dark\n").unwrap();
        assert_eq!(
            set(&broken, uid, SettingChange::Appearance(Appearance::Dark)),
            Err(Unwritable::NotYaml)
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "appearance: light\n");
        assert_eq!(fs::read_to_string(&broken).unwrap(), "appearance: [dark\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_template_reads_as_every_default() {
        let settings = resolved(template(None).as_bytes());
        assert_eq!(
            settings.running_limit(),
            Some(overcoil_protocol::ops::RUNNING_LIMIT_DEFAULT)
        );
        let status = settings.status();
        assert_eq!(
            SettingsStatus {
                read: None,
                in_force: None,
                ..status
            },
            SettingsStatus::default()
        );
        let named = resolved(template(Some(AgentName::Codex)).as_bytes());
        assert_eq!(named.status().agent.agent, Some(AgentName::Codex));
        assert!(named.problems().is_empty());
    }

    /// Setup keeps the earlier file's body. Both exact headers reach the same update.
    #[test]
    fn the_template_is_the_contracts() {
        let text = overcoil_fixtures::spec_text("storage/settings-file.md").unwrap();
        let section = text
            .find("\n## The file an earlier release wrote\n")
            .unwrap();
        let start = section + text[section..].find("```yaml\n").unwrap() + "```yaml\n".len();
        let end = start + text[start..].find("```").unwrap();
        let old = &text[start..end];
        let (_, compact) = text.split_once("  ```yaml\n").unwrap();
        let (compact, _) = compact.split_once("  ```\n").unwrap();
        let header: String = compact
            .lines()
            .map(|line| format!("{}\n", line.strip_prefix("  ").unwrap()))
            .collect();
        assert_eq!(header, write_back::SETUP_HEADER);
        let setup = template(Some(AgentName::ClaudeCode));
        assert_eq!(
            setup,
            old.replacen(write_back::EARLIER_HEADER, write_back::SETUP_HEADER, 1)
        );
        let upgraded = write_back::migrated(old.as_bytes()).unwrap();
        assert_eq!(write_back::migrated(setup.as_bytes()).unwrap(), upgraded);
        let custom = old.replacen("Folders", "My folders", 1);
        assert_eq!(write_back::migrated(custom.as_bytes()), None);
    }

    /// An `agent` with no valid `use` asks, and is reported like any member.
    #[test]
    fn an_agent_without_a_valid_use_asks() {
        let settings = resolved(b"agent:\n  use: claude\n  open_in: app\n");
        assert_eq!(
            settings.status().agent,
            AgentSettings {
                agent: None,
                open_in: AgentOpenIn::App,
                terminal: AgentTerminal::Default,
            }
        );
        assert_eq!(
            settings.problems(),
            vec![problem(
                Some("agent.use"),
                2,
                SettingsProblemReason::InvalidValue
            )]
        );
        // The member Fix with had before is no member now.
        let old = resolved(b"fix_failed_runs:\n  with: claude-code\n");
        assert_eq!(old.status().agent.agent, None);
        assert_eq!(
            old.problems(),
            vec![problem(
                Some("fix_failed_runs.with"),
                2,
                SettingsProblemReason::UnknownMember
            )]
        );
    }

    #[test]
    fn every_member_takes_a_valid_value() {
        let settings = resolved(
            b"notifications:\n  when_a_run_finishes: all\n  when_something_needs_you: false\n\
              runs:\n  at_the_same_time: 2\n  keep_mac_awake: true\n\
              menu_bar:\n  show: false\n  open_at_login: false\n  shortcut: control+shift+f5\n\
              app:\n  decision_window_opens_itself: true\n\
              appearance: dark\n\
              agent:\n  use: codex\n  open_in: app\n  terminal: kitty\n\
              fix_failed_runs:\n  ask_each_time: true\n\
              problems:\n  keep_days: 90\n\
              runtime:\n  log_file_megabytes: 20\n  log_files: 5\n",
        );
        assert_eq!(settings.running_limit(), Some(2));
        assert!(settings.keep_mac_awake());
        assert_eq!(settings.problems_keep_days(), Some(90));
        assert_eq!(settings.log_file_megabytes(), Some(20));
        assert_eq!(settings.log_files(), Some(5));
        assert_eq!(
            settings.status(),
            SettingsStatus {
                notifications: NotificationSettings {
                    when_a_run_finishes: WhenARunFinishes::All,
                    when_something_needs_you: false,
                },
                menu_bar: MenuBarSettings {
                    show: false,
                    open_at_login: false,
                    shortcut: Shortcut::parse("control+shift+f5"),
                },
                app: AppSettings {
                    decision_window_opens_itself: true,
                },
                appearance: Appearance::Dark,
                agent: AgentSettings {
                    agent: Some(AgentName::Codex),
                    open_in: AgentOpenIn::App,
                    terminal: AgentTerminal::Kitty,
                },
                fix_failed_runs: FixFailedRuns {
                    ask_each_time: true,
                },
                connections: ConnectionSettings::default(),
                approval: overcoil_protocol::ops::ApprovalSettings::default(),
                problems: Vec::new(),
                presence: overcoil_protocol::presence::PresenceSettings::default(),
                read: Some(SettingsRead {
                    number: 1,
                    at: overcoil_protocol::time::to_time(0),
                }),
                in_force: Some(SettingsRead {
                    number: 1,
                    at: overcoil_protocol::time::to_time(0),
                }),
            }
        );
    }

    #[test]
    fn a_bad_member_takes_its_default_and_the_others_keep_theirs() {
        let settings =
            resolved(b"runs:\n  at_the_same_time: 9\n  keep_mac_awake: true\nappearance: Dark\n");
        // A cap of 9 is the default, never the nearest bound.
        assert_eq!(settings.running_limit(), None);
        assert!(settings.keep_mac_awake());
        assert_eq!(settings.status().appearance, Appearance::System);
        assert_eq!(
            settings.problems(),
            vec![
                problem(
                    Some("runs.at_the_same_time"),
                    2,
                    SettingsProblemReason::InvalidValue
                ),
                problem(Some("appearance"), 4, SettingsProblemReason::InvalidValue),
            ]
        );
    }

    /// The menu's shortcut: one the file spells, `none` to turn it off, and the default for an
    /// absent line or one its type refuses, which is a problem like any bad value.
    #[test]
    fn the_menu_shortcut_is_the_files_or_the_default() {
        let default = Some(overcoil_protocol::settings::MENU_SHORTCUT_DEFAULT);
        assert_eq!(resolved(b"").status().menu_bar.shortcut, default);
        for (text, shortcut) in [
            ("control+option+k", Shortcut::parse("control+option+k")),
            ("command+1", Shortcut::parse("command+1")),
            ("none", None),
        ] {
            let bytes = format!("menu_bar:\n  shortcut: {text}\n");
            let settings = resolved(bytes.as_bytes());
            assert_eq!(settings.status().menu_bar.shortcut, shortcut, "{text}");
            assert!(settings.problems().is_empty(), "{text}");
        }
        for text in [
            "command+option+o",
            "shift+o",
            "option+command+tab",
            "false",
            "\"\"",
        ] {
            let bytes = format!("menu_bar:\n  shortcut: {text}\n");
            let settings = resolved(bytes.as_bytes());
            assert_eq!(settings.status().menu_bar.shortcut, default, "{text}");
            assert_eq!(
                settings.problems(),
                vec![problem(
                    Some("menu_bar.shortcut"),
                    2,
                    SettingsProblemReason::InvalidValue
                )],
                "{text}"
            );
        }
    }

    #[test]
    fn the_running_cap_takes_only_whole_numbers_in_its_range() {
        for (text, limit) in [
            ("1", Some(1)),
            ("8", Some(8)),
            ("4.0", Some(4)),
            ("0", None),
            ("-1", None),
            ("2.5", None),
            ("\"3\"", None),
        ] {
            let bytes = format!("runs:\n  at_the_same_time: {text}\n");
            assert_eq!(resolved(bytes.as_bytes()).running_limit(), limit, "{text}");
        }
    }

    #[test]
    fn the_log_rotation_keys_past_their_ranges_are_the_defaults() {
        for (text, megabytes, files) in [
            ("log_file_megabytes: 1\n  log_files: 1", Some(1), Some(1)),
            (
                "log_file_megabytes: 100\n  log_files: 10",
                Some(100),
                Some(10),
            ),
            ("log_file_megabytes: 0\n  log_files: 11", None, None),
            ("log_file_megabytes: 101\n  log_files: 0", None, None),
            ("log_file_megabytes: 2.5\n  log_files: \"3\"", None, None),
        ] {
            let bytes = format!("runtime:\n  {text}\n");
            let settings = resolved(bytes.as_bytes());
            assert_eq!(settings.log_file_megabytes(), megabytes, "{text}");
            assert_eq!(settings.log_files(), files, "{text}");
            assert_eq!(
                settings.problems().is_empty(),
                megabytes.is_some(),
                "{text}"
            );
        }
        assert_eq!(
            resolved(b"").log_rotation(),
            crate::runtime_log::Rotation::default()
        );
        assert_eq!(
            resolved(b"runtime:\n  log_file_megabytes: 20\n  log_files: 5\n").log_rotation(),
            crate::runtime_log::Rotation::of(20, 5)
        );
        // Another key of the section leaves the rotation at its defaults.
        assert_eq!(
            resolved(b"runtime:\n  check_seconds: 60\n").log_rotation(),
            crate::runtime_log::Rotation::default()
        );
    }

    #[test]
    fn a_section_that_is_no_mapping_gives_its_defaults() {
        let settings = resolved(b"runs: 5\nmenu_bar:\n  show: false\n");
        assert_eq!(settings.running_limit(), None);
        assert!(!settings.status().menu_bar.show);
        assert_eq!(
            settings.problems(),
            vec![problem(Some("runs"), 1, SettingsProblemReason::NotAMapping)]
        );
        // A section with nothing under it is no problem.
        assert!(resolved(b"runs:\nagent:\n").problems().is_empty());
    }

    /// A whole file that isn't YAML in the subset, isn't a mapping, or can't be read keeps the
    /// lines of the last good read beside its problem; before any good read, the defaults.
    #[test]
    fn a_broken_file_keeps_the_last_good_read() {
        let known = Known::default();
        let mut settings = Settings::default();
        assert!(settings.take(
            Found::Bytes(b"runs:\n  at_the_same_time: 2\nappearance: dark\n".to_vec()),
            &known,
            1,
            0
        ));
        for (number, found, reason, line) in [
            (
                2,
                Found::Bytes(b"# a list\n- runs\n".to_vec()),
                SettingsProblemReason::NotAMapping,
                Some(2),
            ),
            (
                3,
                Found::Bytes(b"runs:\n  keep_mac_awake: yes\n".to_vec()),
                SettingsProblemReason::NotYaml,
                Some(2),
            ),
            (
                4,
                Found::Bytes(b"runs:\n\x00\n".to_vec()),
                SettingsProblemReason::NotYaml,
                Some(2),
            ),
            (
                5,
                Found::Broken(resolve::whole_file(None, SettingsProblemReason::TooLarge)),
                SettingsProblemReason::TooLarge,
                None,
            ),
        ] {
            assert!(!settings.take(found, &known, number, 1_000));
            assert_eq!(settings.running_limit(), Some(2), "{reason:?}");
            assert_eq!(settings.status().appearance, Appearance::Dark);
            assert_eq!(settings.problems(), vec![resolve::whole_file(line, reason)]);
            assert_eq!(settings.read.as_ref().map(|read| read.number), Some(number));
            assert_eq!(settings.in_force.as_ref().map(|read| read.number), Some(1));
        }
        // A good read again: its lines, and no problem.
        assert!(settings.take(Found::Absent, &known, 6, 2_000));
        assert_eq!(settings.running_limit(), None);
        assert!(settings.problems().is_empty());
        assert_eq!(settings.in_force.as_ref().map(|read| read.number), Some(6));

        let mut first = Settings::default();
        first.take(Found::Bytes(b"- runs\n".to_vec()), &known, 1, 0);
        assert_eq!(
            SettingsStatus {
                problems: Vec::new(),
                read: None,
                ..first.status()
            },
            SettingsStatus::default(),
            "no good read yet: every default"
        );
        assert_eq!(first.in_force, None);
        assert_eq!(resolved(b"").status().problems, Vec::new());
        assert_eq!(resolved(b"# nothing\n").status().problems, Vec::new());
    }
}

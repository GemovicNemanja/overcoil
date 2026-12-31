//! The runtime log (`spec/storage/runtime-log.md`, decision 0038): JSON lines in the account's log
//! folder, rotated by size, read by `log.read` and by `overcoil log` when no runtime answers.
//!
//! Every entry is built here, from an [`Event`] whose members are typed facts: codes, IDs,
//! numbers, instants, an endpoint's name, an operating system error's kind and a source
//! location. No member takes free text from an error, a command, a client or a file, so no entry
//! can hold a secret, an invocation, a run's output or a path; the sanitizers below drop any value
//! that isn't the shape its member promises.
//!
//! A write never stops anything: [`RuntimeLog::record`] returns nothing, a write that fails is
//! dropped, and the next write opens the file again.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use overcoil_protocol::ops::{LogEntry, LogEvent, LogIds, LogLevel, LogReadParams, LogReadResult};
use overcoil_protocol::time::{parse_time, to_time};

use crate::clock::Clock;
use crate::doctor::StartedBy;

/// The current file's name; older files add `.1`, `.2` and so on.
pub const FILE_NAME: &str = "runtime.log";

/// The longest line, its newline included.
pub const MAX_LINE_BYTES: usize = 4096;

/// The longest message.
pub const MAX_MESSAGE_BYTES: usize = 1024;

/// `runtime.log_file_megabytes`: its default and range (`spec/storage/settings.json`).
pub const FILE_MEGABYTES_DEFAULT: u64 = 5;
pub const FILE_MEGABYTES_MIN: u64 = 1;
pub const FILE_MEGABYTES_MAX: u64 = 100;

/// `runtime.log_files`: its default and range (`spec/storage/settings.json`).
pub const FILES_DEFAULT: u64 = 3;
pub const FILES_MIN: u64 = 1;
pub const FILES_MAX: u64 = 10;

/// `log.read`'s `lines`: its default and most.
pub const READ_LINES_DEFAULT: u64 = 100;
pub const READ_LINES_MAX: u64 = 1000;

const MIB: u64 = 1024 * 1024;

/// How large the current file grows and how many files are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rotation {
    pub max_bytes: u64,
    pub files: u64,
}

impl Default for Rotation {
    fn default() -> Self {
        Self::of(FILE_MEGABYTES_DEFAULT, FILES_DEFAULT)
    }
}

impl Rotation {
    /// The rotation the settings file's two keys give, each clamped to its range.
    pub fn of(megabytes: u64, files: u64) -> Self {
        Self {
            max_bytes: megabytes
                .clamp(FILE_MEGABYTES_MIN, FILE_MEGABYTES_MAX)
                .saturating_mul(MIB),
            files: files.clamp(FILES_MIN, FILES_MAX),
        }
    }
}

/// The folder the runtime serving `support` writes its log in: the account's log folder,
/// `~/Library/Logs/Overcoil`, for the account's own support directory, and `<support>/logs` for
/// any other, so a runtime a developer or a test starts never writes the person's log.
pub fn log_dir(support: &Path, user: &overcoil_engine::environment::LoginUser) -> PathBuf {
    if support == crate::support::support_dir(user) {
        user.home.join("Library").join("Logs").join("Overcoil")
    } else {
        support.join("logs")
    }
}

/// The path of a kept file: `runtime.log` for 0, `runtime.log.<n>` otherwise.
pub fn file_path(dir: &Path, number: u64) -> PathBuf {
    if number == 0 {
        dir.join(FILE_NAME)
    } else {
        dir.join(format!("{FILE_NAME}.{number}"))
    }
}

/// Which endpoint a session was on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointName {
    Protocol,
    Approval,
}

impl EndpointName {
    fn as_str(self) -> &'static str {
        match self {
            Self::Protocol => "protocol",
            Self::Approval => "approval",
        }
    }
}

/// An operating system error as an entry may name it: its kind and number, never its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OsError {
    pub kind: io::ErrorKind,
    pub number: Option<i32>,
}

impl From<&io::Error> for OsError {
    fn from(error: &io::Error) -> Self {
        Self {
            kind: error.kind(),
            number: error.raw_os_error(),
        }
    }
}

impl OsError {
    fn words(self) -> String {
        match self.number {
            Some(number) => format!("{:?}, os error {number}", self.kind),
            None => format!("{:?}", self.kind),
        }
    }
}

/// The power state an evaluation was held for (decision 0042).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldFor {
    /// A maintenance wake, without the display.
    DarkWake,
    /// The system read as asleep: a sleep beginning, or a wake it had not yet recorded.
    Asleep,
}

/// What happened, with the typed facts its entry is built from (`spec/storage/runtime-log.md`,
/// entries).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Started {
        version: String,
        schema: Option<u32>,
        started_by: StartedBy,
    },
    /// A start that failed, with `runtime_already_running`, a `runtime_start_failed` reason, or
    /// none.
    StartFailed {
        code: Option<&'static str>,
    },
    StoreCreated {
        schema: Option<u32>,
    },
    StoreMigrated {
        from: u32,
        to: Option<u32>,
    },
    Lockdown {
        cause: &'static str,
    },
    Draining,
    Stopping,
    Stopped,
    /// The helper refused a quit event that didn't end the session, so the runtime goes on
    /// serving.
    QuitRefused,
    /// macOS's notification service no longer knows the helper, so the runtime stops for launchd
    /// to start it again (`crate::relaunch`).
    NotificationServiceLost,
    /// A session that closed because a frame broke the framing (`os_error` none) or a read
    /// failed.
    SessionFailed {
        endpoint: EndpointName,
        os_error: Option<OsError>,
    },
    PeerRefused {
        kind: &'static str,
        status: Option<i32>,
    },
    ProblemRecorded {
        problem_id: String,
        kind: String,
        code: Option<String>,
    },
    Panic {
        thread: Option<String>,
        file: String,
        line: u32,
        column: u32,
        /// The panic's own message, only when it is a string fixed when the runtime was built.
        message: Option<&'static str>,
    },
    ScheduleMissed {
        schedule_id: String,
        cause: &'static str,
        count: u64,
        first_ms: i64,
        last_ms: i64,
    },
    ScheduleUnreadable {
        schedule_id: String,
    },
    SchedulerFailed,
    /// An evaluation the power state held, with how many schedules had an occurrence due.
    SchedulesHeld {
        held_for: HeldFor,
        due: u64,
    },
    /// Evaluations read the system as asleep for the bound's awake time in a row, so the
    /// scheduler evaluates as on a full wake.
    PowerStateStuck,
    /// A failure of the runtime's own work, with no free text.
    Failed(Failure),
    /// An updater check ended, with the version it staged or names.
    UpdateChecked {
        outcome: overcoil_protocol::decisions::UpdateOutcome,
        version: Option<String>,
    },
    /// The update the app started installed this runtime's version over `from`.
    UpdateInstalled {
        version: String,
        from: String,
    },
    /// The update the app started rolled back, or changed nothing.
    UpdateRolledBack {
        outcome: overcoil_protocol::decisions::UpdateOutcome,
        version: String,
    },
}

/// A failure of the runtime's own work that its standard-error line names with free text; the
/// entry keeps only which failure it was and its counts (decision 0039).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The start stopped the process groups an earlier runtime left running: how many it found
    /// and how many of them it stopped.
    ProcessesLeftRunning {
        found: u64,
        stopped: u64,
    },
    RunRecord(RunPart),
    Dispatch(DispatchWork),
    StoreRead(BackgroundRead),
    Housekeeping(Housekeeping),
    ProblemNotRecorded,
    CatalogueScan(CatalogueScan),
    Watch(Watched),
    KeychainItemLeft,
    /// Keychain items a refused import couldn't put back: how many.
    KeychainRestore {
        count: u64,
    },
    FileMove(MoveIntoFiles),
    RaycastExport(RaycastExport),
    UnapprovedBundle(UnapprovedBundle),
    KeepAwake,
}

/// Which part of a run a store write failed to record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunPart {
    Start,
    End,
    Output,
    Ready,
    State,
}

/// What the executor failed to dispatch or advance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchWork {
    Flow,
    StepRun,
    FlowEvaluation,
    StepEnd,
    Verification,
}

/// A read the runtime's own background work makes, for its notices, the menu's Needs you and
/// keeping the Mac awake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundRead {
    WaitingRequests,
    AwaitingApproval,
    BlockedSchedules,
    FlowAttention,
    DetachedRuns,
    RunWaiting,
    HeldRuns,
}

/// A clean-up the runtime does on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Housekeeping {
    UnusableConfirmations,
    InvalidatedConfirmations,
    TypedSecrets,
    EndedOffers,
    Retention,
    ExpiredArtifacts,
    RunDirectories,
    DecisionRefusals,
}

/// A scan of the registered roots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogueScan {
    Rescan,
    Roots,
    RecoveredChain,
}

/// What a platform watch was to report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watched {
    Roots,
    SettingsFile,
    FullDiskAccess,
}

/// What a start moves out of the store into the command files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveIntoFiles {
    Schedules,
    RaycastExports,
}

/// A step of keeping the Raycast export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaycastExport {
    Folder,
    Record,
    Follow,
}

/// A part of what a run without approval starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnapprovedBundle {
    BashCopy,
    EarlierRecords,
    Bundle,
    ArchivedRecords,
}

/// The fixed sentence of a failure that has one level and no code.
fn failure(level: LogLevel, event: LogEvent, sentence: &str) -> Built {
    (level, event, sentence.to_owned(), None)
}

type Built = (LogLevel, LogEvent, String, Option<String>);

/// The entry parts of the events that record a failure of the runtime's own work. Each sentence
/// is fixed for its variant, so nothing read at run time reaches it.
fn failure_entry(failed: Failure) -> Built {
    use LogLevel::{Error, Warning};
    match failed {
        Failure::ProcessesLeftRunning { found, stopped } => {
            let groups = if found == 1 {
                "process group"
            } else {
                "process groups"
            };
            if stopped >= found {
                (
                    Warning,
                    LogEvent::ProcessesLeftRunning,
                    format!("The start stopped {found} {groups} an earlier runtime left running."),
                    None,
                )
            } else {
                (
                    Error,
                    LogEvent::ProcessesLeftRunning,
                    format!(
                        "The start stopped {stopped} of {found} {groups} an earlier runtime left running; the rest still held a process."
                    ),
                    None,
                )
            }
        }
        Failure::RunRecord(part) => failure(
            Error,
            LogEvent::RunRecordFailed,
            match part {
                RunPart::Start => "Recording a run\u{2019}s start in the store failed.",
                RunPart::End => {
                    "Recording a run\u{2019}s end in the store failed; the run stays as the store last recorded it."
                }
                RunPart::Output => "Storing a run\u{2019}s output failed.",
                RunPart::Ready => "Recording that a service is ready failed.",
                RunPart::State => "Recording the measured size of a command\u{2019}s state failed.",
            },
        ),
        Failure::Dispatch(work) => failure(
            Error,
            LogEvent::DispatchFailed,
            match work {
                DispatchWork::Flow => "Dispatching a flow failed.",
                DispatchWork::StepRun => "Dispatching a flow\u{2019}s step run failed.",
                DispatchWork::FlowEvaluation => "Evaluating a running flow failed.",
                DispatchWork::StepEnd => "Reading the step of a run that ended failed.",
                DispatchWork::Verification => "Advancing a verification failed.",
            },
        ),
        Failure::StoreRead(read) => failure(
            Warning,
            LogEvent::StoreReadFailed,
            match read {
                BackgroundRead::WaitingRequests => {
                    "Reading the requests that wait for the person failed."
                }
                BackgroundRead::AwaitingApproval => {
                    "Reading the commands that wait for approval failed."
                }
                BackgroundRead::BlockedSchedules => "Reading the blocked schedules failed.",
                BackgroundRead::FlowAttention => "Reading what flows leave for the person failed.",
                BackgroundRead::DetachedRuns => "Reading the detached runs that wait failed.",
                BackgroundRead::RunWaiting => "Reading whether a run still waits failed.",
                BackgroundRead::HeldRuns => {
                    "Reading whether runs are past their dispatch boundary failed."
                }
            },
        ),
        Failure::Housekeeping(task) => failure(
            Error,
            LogEvent::HousekeepingFailed,
            match task {
                Housekeeping::UnusableConfirmations => {
                    "Ending the confirmations that can no longer be used failed."
                }
                Housekeeping::InvalidatedConfirmations => {
                    "Ending the confirmations a decision invalidated failed."
                }
                Housekeeping::TypedSecrets => {
                    "Dropping the typed secret values of ended requests failed."
                }
                Housekeeping::EndedOffers => "Closing the offers that ended failed.",
                Housekeeping::Retention => "The retention job failed.",
                Housekeeping::ExpiredArtifacts => "Removing expired artifacts failed.",
                Housekeeping::RunDirectories => {
                    "Reconciling the run directories at the start failed; the next start tries again."
                }
                Housekeeping::DecisionRefusals => {
                    "Resolving the refusals a decision made again failed."
                }
            },
        ),
        Failure::ProblemNotRecorded => failure(
            Error,
            LogEvent::ProblemNotRecorded,
            "A refused decision wasn\u{2019}t recorded in the problem log.",
        ),
        Failure::CatalogueScan(scan) => failure(
            Error,
            LogEvent::CatalogueScanFailed,
            match scan {
                CatalogueScan::Rescan => {
                    "Scanning the roots again failed, so the catalogue serves what it last read."
                }
                CatalogueScan::Roots => "Reading the registered roots failed.",
                CatalogueScan::RecoveredChain => {
                    "Scanning the roots of the recovered chain failed."
                }
            },
        ),
        Failure::Watch(watched) => failure(
            Warning,
            LogEvent::WatchFailed,
            match watched {
                Watched::Roots => {
                    "The registered roots aren\u{2019}t watched, so changes are found only at the runtime\u{2019}s checks."
                }
                Watched::SettingsFile => "The settings file isn\u{2019}t watched.",
                Watched::FullDiskAccess => {
                    "Full Disk Access changes aren\u{2019}t watched; the grant is still checked before every run."
                }
            },
        ),
        Failure::KeychainItemLeft => failure(
            Warning,
            LogEvent::KeychainItemLeft,
            "The keychain item of a removed secret slot was left in the keychain.",
        ),
        Failure::KeychainRestore { count } => (
            Error,
            LogEvent::KeychainRestoreFailed,
            if count == 1 {
                "1 keychain item couldn\u{2019}t be put back after a refused import.".to_owned()
            } else {
                format!(
                    "{count} keychain items couldn\u{2019}t be put back after a refused import."
                )
            },
            None,
        ),
        Failure::FileMove(moved) => failure(
            Error,
            LogEvent::FileMoveFailed,
            match moved {
                MoveIntoFiles::Schedules => "Moving the schedules into their command files failed.",
                MoveIntoFiles::RaycastExports => {
                    "Moving the Raycast exports into their command files failed."
                }
            },
        ),
        Failure::RaycastExport(step) => failure(
            Warning,
            LogEvent::RaycastExportFailed,
            match step {
                RaycastExport::Folder => "Creating the Raycast export folder failed.",
                RaycastExport::Record => "Recording the Raycast export failed.",
                RaycastExport::Follow => {
                    "Following the command files in the Raycast export failed."
                }
            },
        ),
        Failure::UnapprovedBundle(part) => match part {
            UnapprovedBundle::BashCopy => failure(
                Error,
                LogEvent::UnapprovedBundleFailed,
                "The copy of the bundled Bash that runs without approval start from couldn\u{2019}t be written.",
            ),
            UnapprovedBundle::EarlierRecords => failure(
                Error,
                LogEvent::UnapprovedBundleFailed,
                "The privacy records of a command\u{2019}s earlier bundle couldn\u{2019}t be removed, so it runs nothing without approval.",
            ),
            UnapprovedBundle::Bundle => failure(
                Error,
                LogEvent::UnapprovedBundleFailed,
                "A command\u{2019}s bundle couldn\u{2019}t be written, so it runs nothing without approval.",
            ),
            UnapprovedBundle::ArchivedRecords => failure(
                Warning,
                LogEvent::UnapprovedBundleFailed,
                "The privacy records of an archived command\u{2019}s bundle couldn\u{2019}t be removed yet.",
            ),
        },
        Failure::KeepAwake => failure(
            Warning,
            LogEvent::KeepAwakeFailed,
            "The runtime couldn\u{2019}t keep the Mac awake while a run is under way.",
        ),
    }
}

/// A registered code, reason or cause: lowercase words joined by `_`, at most 64 bytes.
fn code(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let shaped = text.len() <= 64
        && chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    shaped.then(|| text.to_owned())
}

/// An ID with its prefix and the store's 26 lowercase base-32 characters.
fn id(text: &str, prefix: &str) -> Option<String> {
    let rest = text.strip_prefix(prefix)?;
    let shaped = rest.len() == 26
        && rest
            .chars()
            .all(|c| c.is_ascii_digit() || (c.is_ascii_lowercase() && !"ilou".contains(c)));
    shaped.then(|| text.to_owned())
}

/// A version string of the characters a version holds, at most 64 bytes.
fn version(text: &str) -> Option<&str> {
    (!text.is_empty()
        && text.len() <= 64
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".+-".contains(c)))
    .then_some(text)
}

/// A thread's name of the characters thread names take, at most 64 bytes.
fn thread(text: &str) -> Option<&str> {
    (!text.is_empty()
        && text.len() <= 64
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " _-.".contains(c)))
    .then_some(text)
}

/// A source file as a location names it: a path inside the workspace as it is, and the last
/// three parts of any other, so a dependency's location names no home folder.
fn source_file(text: &str) -> String {
    let parts: Vec<&str> = text.split('/').filter(|part| !part.is_empty()).collect();
    let kept = if text.starts_with('/') {
        &parts[parts.len().saturating_sub(3)..]
    } else {
        &parts[..]
    };
    kept.iter()
        .map(|part| {
            part.chars()
                .filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// `text` cut at a character boundary to at most `max` bytes.
fn cut(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// The entry an event at `at_ms` makes.
pub fn entry(event: &Event, at_ms: i64) -> LogEntry {
    let mut ids = LogIds::default();
    let (level, kind, message, found) = match event {
        Event::Started {
            version: running,
            schema,
            started_by,
        } => {
            let who = match started_by {
                StartedBy::Launchd => "under launchd",
                StartedBy::Foreground => "outside launchd",
            };
            let named = version(running).map_or_else(String::new, |v| format!(" {v}"));
            let schema = schema.map_or_else(String::new, |s| format!(", on store schema {s}"));
            (
                LogLevel::Info,
                LogEvent::RuntimeStarted,
                format!("The runtime{named} started {who}{schema}."),
                None,
            )
        }
        Event::StartFailed { code: found } => {
            let found = found.and_then(code);
            let level = if found.as_deref() == Some("runtime_already_running") {
                LogLevel::Warning
            } else {
                LogLevel::Error
            };
            let message = match &found {
                Some(found) => format!("The runtime didn\u{2019}t start: {found}."),
                None => "The runtime didn\u{2019}t start.".to_owned(),
            };
            (level, LogEvent::RuntimeStartFailed, message, found)
        }
        Event::StoreCreated { schema } => (
            LogLevel::Info,
            LogEvent::StoreCreated,
            match schema {
                Some(schema) => format!("The store was created at schema {schema}."),
                None => "The store was created.".to_owned(),
            },
            None,
        ),
        Event::StoreMigrated { from, to } => (
            LogLevel::Info,
            LogEvent::StoreMigrated,
            match to {
                Some(to) => format!(
                    "The store was migrated from schema {from} to {to}; the copy from before is in its backups."
                ),
                None => format!(
                    "The store was migrated from schema {from}; the copy from before is in its backups."
                ),
            },
            None,
        ),
        Event::Lockdown { cause } => (
            LogLevel::Error,
            LogEvent::IntegrityLockdown,
            "The policy chain failed verification, so nothing runs until the person recovers in the app."
                .to_owned(),
            code(cause),
        ),
        Event::Draining => (
            LogLevel::Info,
            LogEvent::RuntimeDraining,
            "The runtime is draining for an uninstall or update, so it takes no new runs."
                .to_owned(),
            None,
        ),
        Event::Stopping => (
            LogLevel::Info,
            LogEvent::RuntimeStopping,
            "The runtime was asked to stop.".to_owned(),
            None,
        ),
        Event::Stopped => (
            LogLevel::Info,
            LogEvent::RuntimeStopped,
            "The runtime stopped.".to_owned(),
            None,
        ),
        Event::QuitRefused => (
            LogLevel::Warning,
            LogEvent::RuntimeQuitRefused,
            "The runtime refused a quit that wasn\u{2019}t a logout, restart or shut down, so it goes on serving."
                .to_owned(),
            None,
        ),
        Event::NotificationServiceLost => (
            LogLevel::Warning,
            LogEvent::NotificationServiceLost,
            "macOS\u{2019}s notification service no longer knows the runtime, so it stops for launchd to start it again."
                .to_owned(),
            None,
        ),
        Event::SessionFailed { endpoint, os_error } => {
            let endpoint = endpoint.as_str();
            match os_error {
                None => (
                    LogLevel::Warning,
                    LogEvent::SessionFailed,
                    format!(
                        "A session on the {endpoint} endpoint closed: a frame broke the framing."
                    ),
                    Some("invalid_frame".to_owned()),
                ),
                Some(error) => (
                    LogLevel::Warning,
                    LogEvent::SessionFailed,
                    format!(
                        "A session on the {endpoint} endpoint closed: reading failed ({}).",
                        error.words()
                    ),
                    None,
                ),
            }
        }
        Event::PeerRefused { kind, status } => {
            let status = status.map_or_else(String::new, |status| format!(" (status {status})"));
            (
                LogLevel::Warning,
                LogEvent::PeerRefused,
                format!(
                    "The approval endpoint refused a peer it couldn\u{2019}t verify: {kind}{status}."
                ),
                code(kind),
            )
        }
        Event::ProblemRecorded {
            problem_id,
            kind,
            code: found,
        } => {
            ids.problem_id = id(problem_id, "prb_");
            let kind = code(kind).unwrap_or_else(|| "problem".to_owned());
            (
                LogLevel::Warning,
                LogEvent::ProblemRecorded,
                format!("A {kind} problem was recorded; problem.show reads it."),
                found.as_deref().and_then(code),
            )
        }
        Event::Panic {
            thread: name,
            file,
            line,
            column,
            message,
        } => {
            let name = name.as_deref().and_then(thread).unwrap_or("unnamed");
            let said = match message {
                Some(said) => cut((*said).to_owned(), 256),
                None => "its message isn\u{2019}t kept".to_owned(),
            };
            (
                LogLevel::Error,
                LogEvent::Panic,
                format!(
                    "The thread {name} panicked at {}:{line}:{column}: {said}.",
                    source_file(file)
                ),
                None,
            )
        }
        Event::ScheduleMissed {
            schedule_id,
            cause,
            count,
            first_ms,
            last_ms,
        } => {
            ids.schedule_id = id(schedule_id, "sch_");
            let message = if *count == 1 {
                format!(
                    "1 occurrence of the schedule due at {} was missed.",
                    to_time(*first_ms)
                )
            } else {
                format!(
                    "{count} occurrences of the schedule due from {} to {} were missed.",
                    to_time(*first_ms),
                    to_time(*last_ms)
                )
            };
            (
                LogLevel::Warning,
                LogEvent::ScheduleMissed,
                message,
                code(cause),
            )
        }
        Event::ScheduleUnreadable { schedule_id } => {
            ids.schedule_id = id(schedule_id, "sch_");
            (
                LogLevel::Error,
                LogEvent::ScheduleUnreadable,
                "The schedule\u{2019}s timing can\u{2019}t be evaluated, so the scheduler passes over it."
                    .to_owned(),
                None,
            )
        }
        Event::SchedulerFailed => (
            LogLevel::Error,
            LogEvent::SchedulerFailed,
            "Evaluating the schedules failed; the scheduler tries again at its next wake."
                .to_owned(),
            None,
        ),
        Event::SchedulesHeld { held_for, due } => {
            let schedules = if *due == 1 {
                "1 schedule".to_owned()
            } else {
                format!("{due} schedules")
            };
            let why = match held_for {
                HeldFor::DarkWake => "the Mac is in a dark wake, which counts as sleep",
                HeldFor::Asleep => "macOS reads the Mac as asleep until it has recorded the wake",
            };
            (
                LogLevel::Info,
                LogEvent::SchedulesHeld,
                format!("An evaluation held {schedules} with an occurrence due: {why}."),
                None,
            )
        }
        Event::PowerStateStuck => (
            LogLevel::Warning,
            LogEvent::PowerStateStuck,
            "macOS has read the Mac as asleep for 2 minutes while it runs, so the scheduler evaluates as on a full wake."
                .to_owned(),
            None,
        ),
        Event::Failed(failed) => failure_entry(*failed),
        Event::UpdateChecked { outcome, version: named } => {
            let level = if outcome.is_failure() {
                LogLevel::Warning
            } else {
                LogLevel::Info
            };
            let message = match (outcome, named.as_deref().and_then(version)) {
                (overcoil_protocol::decisions::UpdateOutcome::UpToDate, _) => {
                    "The updater found no newer signed release.".to_owned()
                }
                (overcoil_protocol::decisions::UpdateOutcome::Staged, Some(v)) => {
                    format!("The updater built {v}, which installs once nothing is running.")
                }
                (_, Some(v)) => format!("The updater\u{2019}s check for {v} failed."),
                (_, None) => "The updater\u{2019}s check failed.".to_owned(),
            };
            (level, LogEvent::UpdateChecked, message, code(outcome.as_str()))
        }
        Event::UpdateInstalled { version: to, from } => {
            let to = version(to).unwrap_or("a new version");
            let from = version(from).unwrap_or("the earlier version");
            (
                LogLevel::Info,
                LogEvent::UpdateInstalled,
                format!("Overcoil {to} is installed; it replaced {from}."),
                None,
            )
        }
        Event::UpdateRolledBack {
            outcome,
            version: tried,
        } => {
            let tried = version(tried).unwrap_or("a new version");
            (
                LogLevel::Error,
                LogEvent::UpdateRolledBack,
                format!("The update to {tried} did not install; the earlier version runs."),
                code(outcome.as_str()),
            )
        }
    };
    LogEntry {
        at: to_time(at_ms),
        level,
        event: kind,
        message: cut(message, MAX_MESSAGE_BYTES),
        code: found,
        ids,
    }
}

/// What a runtime writes its log with: a folder, a clock, and the file it holds open. A clone
/// writes the same log. A disabled log writes nothing and reads as empty.
#[derive(Clone, Default)]
pub struct RuntimeLog {
    inner: Option<Arc<Inner>>,
}

struct Inner {
    dir: PathBuf,
    clock: Arc<dyn Clock>,
    writer: Mutex<Writer>,
}

#[derive(Default)]
struct Writer {
    file: Option<File>,
    rotation: Rotation,
}

impl std::fmt::Debug for RuntimeLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeLog")
            .field("dir", &self.dir())
            .finish()
    }
}

impl RuntimeLog {
    /// A log in `dir`, its entries stamped by `clock`. Nothing is created until the first write.
    pub fn open(dir: PathBuf, clock: Arc<dyn Clock>) -> Self {
        Self {
            inner: Some(Arc::new(Inner {
                dir,
                clock,
                writer: Mutex::new(Writer::default()),
            })),
        }
    }

    /// A log that writes nothing.
    pub fn disabled() -> Self {
        Self::default()
    }

    /// The folder the log is written in, or none for a disabled log.
    pub fn dir(&self) -> Option<&Path> {
        self.inner.as_ref().map(|inner| inner.dir.as_path())
    }

    /// Whether the log writes anything.
    pub fn is_enabled(&self) -> bool {
        self.inner.is_some()
    }

    /// Sets how large the current file grows and how many files are kept, from the next write.
    pub fn set_rotation(&self, rotation: Rotation) {
        if let Some(inner) = &self.inner {
            inner
                .writer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .rotation = rotation;
        }
    }

    /// Writes the event's entry, stamped now. A write that fails is dropped.
    pub fn record(&self, event: &Event) {
        if let Some(inner) = &self.inner {
            let _ = self.write(&entry(event, inner.clock.now_ms()));
        }
    }

    /// Writes a failure's entry, stamped now. A write that fails is dropped.
    pub fn failed(&self, failure: Failure) {
        self.record(&Event::Failed(failure));
    }

    /// Writes one entry as one line, rotating first when it would take the current file past
    /// its size, and says whether it was written.
    pub fn write(&self, entry: &LogEntry) -> io::Result<()> {
        let Some(inner) = &self.inner else {
            return Ok(());
        };
        let mut line = serde_json::to_vec(entry).map_err(io::Error::other)?;
        if line.len() >= MAX_LINE_BYTES {
            return Err(io::Error::other("the entry is longer than a line may be"));
        }
        line.push(b'\n');
        let mut writer = inner.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let result = writer.append(&inner.dir, &line);
        if result.is_err() {
            // The next write opens the file again.
            writer.file = None;
        }
        result
    }

    /// Reads the kept files with `params`' filters, as `log.read` serves them.
    pub fn read(&self, params: &LogReadParams) -> LogReadResult {
        match self.dir() {
            Some(dir) => read(dir, params),
            None => LogReadResult {
                entries: Vec::new(),
                truncated: false,
            },
        }
    }
}

impl Writer {
    fn append(&mut self, dir: &Path, line: &[u8]) -> io::Result<()> {
        let path = file_path(dir, 0);
        // Another process, such as a runtime launchd started while this one held the lock, may
        // have rotated the file this one holds open.
        if let Some(file) = &self.file
            && !names(file, &path)
        {
            self.file = None;
        }
        let file = match &mut self.file {
            Some(file) => file,
            None => self.file.insert(open_current(dir)?),
        };
        let size = file.metadata()?.len();
        if size > 0 && size.saturating_add(line.len() as u64) > self.rotation.max_bytes {
            self.file = None;
            rotate(dir, self.rotation.files)?;
            let file = self.file.insert(open_current(dir)?);
            return file.write_all(line);
        }
        file.write_all(line)
    }
}

/// Whether `path` still names the open `file`.
fn names(file: &File, path: &Path) -> bool {
    match (file.metadata(), fs::symlink_metadata(path)) {
        (Ok(open), Ok(named)) => open.dev() == named.dev() && open.ino() == named.ino(),
        _ => false,
    }
}

/// Opens `runtime.log` for appending, creating the folder with mode 0700 and the file with mode
/// 0600, and never through a symbolic link.
fn open_current(dir: &Path) -> io::Result<File> {
    match fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
    {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(file_path(dir, 0))
}

/// Moves each kept file one number up and `runtime.log` to `runtime.log.1`, deleting every file
/// numbered `files` or more, so at most `files` are kept with the new current one.
fn rotate(dir: &Path, files: u64) -> io::Result<()> {
    let ignore_missing = |result: io::Result<()>| match result {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    for number in files.max(1)..=FILES_MAX {
        ignore_missing(fs::remove_file(file_path(dir, number)))?;
    }
    if files <= 1 {
        return ignore_missing(fs::remove_file(file_path(dir, 0)));
    }
    for number in (1..files - 1).rev() {
        ignore_missing(fs::rename(
            file_path(dir, number),
            file_path(dir, number + 1),
        ))?;
    }
    ignore_missing(fs::rename(file_path(dir, 0), file_path(dir, 1)))
}

/// Reads the kept files in `dir`, oldest first, and keeps the newest `lines` entries that pass
/// the filters, oldest first. A line that isn't an entry and a file that can't be read are
/// skipped. `overcoil log` calls this directly when no runtime answers.
pub fn read(dir: &Path, params: &LogReadParams) -> LogReadResult {
    let lines = params
        .lines
        .unwrap_or(READ_LINES_DEFAULT)
        .clamp(1, READ_LINES_MAX) as usize;
    let min_level = params.min_level.unwrap_or(LogLevel::Info);
    let since = params
        .since
        .clone()
        .flatten()
        .and_then(|at| parse_time(&at));
    let mut kept: VecDeque<LogEntry> = VecDeque::with_capacity(lines.min(64));
    let mut truncated = false;
    for number in (0..=FILES_MAX).rev() {
        let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(file_path(dir, number))
        else {
            continue;
        };
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let Ok(entry) = serde_json::from_slice::<LogEntry>(&line) else {
                continue;
            };
            let passes = entry.level.at_least(min_level)
                && params
                    .events
                    .as_ref()
                    .is_none_or(|events| events.contains(&entry.event))
                && since.is_none_or(|since| parse_time(&entry.at).is_some_and(|at| at >= since));
            if !passes {
                continue;
            }
            if kept.len() == lines {
                kept.pop_front();
                truncated = true;
            }
            kept.push_back(entry);
        }
    }
    LogReadResult {
        entries: kept.into(),
        truncated,
    }
}

/// The log the panic hook writes to: the latest one [`install_panic_hook`] was given.
static PANIC_LOG: OnceLock<Mutex<RuntimeLog>> = OnceLock::new();

/// Makes `log` the one a panic of any thread writes its `panic` entry to, installing the hook
/// the first time: it writes the entry and then calls the hook it replaced, so the default
/// report still reaches standard error. The runtime binaries call it at their top level.
pub fn install_panic_hook(log: &RuntimeLog) {
    let mut first = false;
    let held = PANIC_LOG.get_or_init(|| {
        first = true;
        Mutex::new(log.clone())
    });
    *held.lock().unwrap_or_else(PoisonError::into_inner) = log.clone();
    if first {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Some(held) = PANIC_LOG.get() {
                let log = held.lock().unwrap_or_else(PoisonError::into_inner).clone();
                log.record(&panic_event(info));
            }
            previous(info);
        }));
    }
}

/// The `panic` event of a panic: the thread's name, the source location, and the panic's own
/// message only when it is a string fixed when the runtime was built.
pub fn panic_event(info: &std::panic::PanicHookInfo<'_>) -> Event {
    let (file, line, column) = info.location().map_or((String::new(), 0, 0), |location| {
        (
            location.file().to_owned(),
            location.line(),
            location.column(),
        )
    });
    Event::Panic {
        thread: std::thread::current().name().map(str::to_owned),
        file,
        line,
        column,
        message: info.payload().downcast_ref::<&'static str>().copied(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Fixed(i64);

    impl Clock for Fixed {
        fn now_ms(&self) -> i64 {
            self.0
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "overcoil-runtime-log-unit-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn log_in(dir: &Path) -> RuntimeLog {
        RuntimeLog::open(dir.join("logs"), Arc::new(Fixed(1_757_925_600_000)))
    }

    fn stopped() -> Event {
        Event::Stopped
    }

    /// The bytes one `runtime_stopped` line takes at the fixed clock.
    fn line_bytes() -> u64 {
        let mut line = serde_json::to_vec(&entry(&stopped(), 1_757_925_600_000)).unwrap();
        line.push(b'\n');
        line.len() as u64
    }

    #[test]
    fn a_write_creates_the_folder_and_file_privately_and_appends_one_line() {
        let dir = temp("create");
        let log = log_in(&dir);
        log.record(&Event::Stopping);
        log.record(&stopped());
        let folder = dir.join("logs");
        assert_eq!(
            fs::metadata(&folder).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let file = folder.join(FILE_NAME);
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let text = fs::read_to_string(&file).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        let first: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["event"], "runtime_stopping");
        assert_eq!(first["level"], "info");
        assert_eq!(first["at"], "2025-09-15T08:40:00Z");
        assert_eq!(first["ids"], serde_json::json!({}));
        assert_eq!(first["code"], serde_json::Value::Null);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A quit the helper refused is a warning with no code and no IDs, in the runtime\u{2019}s
    /// own words, which name neither who sent it nor why.
    #[test]
    fn a_refused_quit_is_a_warning_with_no_code() {
        let written = entry(&Event::QuitRefused, 0);
        assert_eq!(written.event, LogEvent::RuntimeQuitRefused);
        assert_eq!(written.level, LogLevel::Warning);
        assert_eq!(written.code, None);
        assert_eq!(written.ids, LogIds::default());
        assert!(
            overcoil_fixtures::words::straight_apostrophe(&written.message).is_none(),
            "{}",
            written.message
        );
    }

    /// A relaunch is a warning with no code and no IDs.
    #[test]
    fn a_lost_notification_service_is_a_warning_with_no_code() {
        let written = entry(&Event::NotificationServiceLost, 0);
        assert_eq!(written.event, LogEvent::NotificationServiceLost);
        assert_eq!(written.level, LogLevel::Warning);
        assert_eq!(written.code, None);
        assert_eq!(written.ids, LogIds::default());
        assert!(
            overcoil_fixtures::words::straight_apostrophe(&written.message).is_none(),
            "{}",
            written.message
        );
    }

    #[test]
    fn the_file_rotates_at_its_cap_and_keeps_as_many_files_as_asked() {
        let dir = temp("rotate");
        let log = log_in(&dir);
        let per_line = line_bytes();
        // Three lines fit a file; the fourth starts a new one.
        log.set_rotation(Rotation {
            max_bytes: per_line * 3,
            files: 3,
        });
        for _ in 0..3 {
            log.record(&stopped());
        }
        let folder = dir.join("logs");
        assert_eq!(
            fs::metadata(file_path(&folder, 0)).unwrap().len(),
            per_line * 3
        );
        assert!(!file_path(&folder, 1).exists());
        log.record(&stopped());
        assert_eq!(fs::metadata(file_path(&folder, 0)).unwrap().len(), per_line);
        assert_eq!(
            fs::metadata(file_path(&folder, 1)).unwrap().len(),
            per_line * 3
        );
        // Two more rotations: the oldest file goes, and three files are kept.
        for _ in 0..6 {
            log.record(&stopped());
        }
        assert!(file_path(&folder, 0).exists());
        assert!(file_path(&folder, 1).exists());
        assert!(file_path(&folder, 2).exists());
        assert!(!file_path(&folder, 3).exists());
        // Fewer files asked for: the next rotation deletes those past the new count.
        log.set_rotation(Rotation {
            max_bytes: per_line * 3,
            files: 1,
        });
        for _ in 0..3 {
            log.record(&stopped());
        }
        assert!(file_path(&folder, 0).exists());
        assert!(!file_path(&folder, 1).exists());
        assert!(!file_path(&folder, 2).exists());
        // A line longer than the cap still goes into an empty file.
        log.set_rotation(Rotation {
            max_bytes: 1,
            files: 2,
        });
        log.record(&stopped());
        log.record(&stopped());
        assert_eq!(fs::metadata(file_path(&folder, 0)).unwrap().len(), per_line);
        assert_eq!(fs::metadata(file_path(&folder, 1)).unwrap().len(), per_line);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_settings_keys_clamp_to_their_ranges() {
        assert_eq!(Rotation::default(), Rotation::of(5, 3));
        assert_eq!(Rotation::default().max_bytes, 5 * MIB);
        assert_eq!(Rotation::of(0, 0), Rotation::of(1, 1));
        assert_eq!(Rotation::of(1000, 1000), Rotation::of(100, 10));
    }

    #[test]
    fn reading_keeps_the_newest_matching_entries_oldest_first() {
        let dir = temp("read");
        let folder = dir.join("logs");
        let log = RuntimeLog::open(folder.clone(), Arc::new(Fixed(0)));
        let at = |ms: i64, event: &Event| log.write(&entry(event, ms)).unwrap();
        at(1_000, &Event::Stopping);
        at(2_000, &Event::SchedulerFailed);
        // A line a crash cut short, and one that isn't an entry, are skipped.
        {
            let mut file = OpenOptions::new()
                .append(true)
                .open(file_path(&folder, 0))
                .unwrap();
            file.write_all(b"{\"at\":\"2025-\n").unwrap();
            file.write_all(b"not json at all\n").unwrap();
        }
        at(3_000, &Event::Draining);
        at(
            4_000,
            &Event::StartFailed {
                code: Some("runtime_already_running"),
            },
        );
        // An older file is read before the current one.
        fs::rename(file_path(&folder, 0), file_path(&folder, 1)).unwrap();
        at(5_000, &stopped());

        let all = read(&folder, &LogReadParams::default());
        let events: Vec<LogEvent> = all.entries.iter().map(|entry| entry.event).collect();
        assert_eq!(
            events,
            [
                LogEvent::RuntimeStopping,
                LogEvent::SchedulerFailed,
                LogEvent::RuntimeDraining,
                LogEvent::RuntimeStartFailed,
                LogEvent::RuntimeStopped,
            ]
        );
        assert!(!all.truncated);

        let newest = read(
            &folder,
            &LogReadParams {
                lines: Some(2),
                ..LogReadParams::default()
            },
        );
        let events: Vec<LogEvent> = newest.entries.iter().map(|entry| entry.event).collect();
        assert_eq!(
            events,
            [LogEvent::RuntimeStartFailed, LogEvent::RuntimeStopped]
        );
        assert!(newest.truncated);

        let warnings = read(
            &folder,
            &LogReadParams {
                min_level: Some(LogLevel::Warning),
                ..LogReadParams::default()
            },
        );
        let events: Vec<LogEvent> = warnings.entries.iter().map(|entry| entry.event).collect();
        assert_eq!(
            events,
            [LogEvent::SchedulerFailed, LogEvent::RuntimeStartFailed]
        );

        let chosen = read(
            &folder,
            &LogReadParams {
                events: Some(vec![LogEvent::RuntimeDraining, LogEvent::RuntimeStopped]),
                since: Some(Some(to_time(3_000))),
                ..LogReadParams::default()
            },
        );
        let events: Vec<LogEvent> = chosen.entries.iter().map(|entry| entry.event).collect();
        assert_eq!(
            events,
            [LogEvent::RuntimeDraining, LogEvent::RuntimeStopped]
        );

        // No folder reads as no entries.
        let none = read(&dir.join("absent"), &LogReadParams::default());
        assert!(none.entries.is_empty());
        assert!(
            RuntimeLog::disabled()
                .read(&LogReadParams::default())
                .entries
                .is_empty()
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_write_that_fails_is_dropped_and_the_next_one_opens_again() {
        let dir = temp("fails");
        // The folder's place holds a file, so nothing can be created there.
        fs::write(dir.join("logs"), b"not a folder").unwrap();
        let log = log_in(&dir);
        log.record(&Event::Stopping);
        assert!(log.write(&entry(&stopped(), 0)).is_err());
        // Once the folder can be made, the next write goes through.
        fs::remove_file(dir.join("logs")).unwrap();
        log.record(&stopped());
        let text = fs::read_to_string(dir.join("logs").join(FILE_NAME)).unwrap();
        assert_eq!(text.lines().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_symbolic_link_in_the_files_place_is_never_written_through() {
        let dir = temp("link");
        let folder = dir.join("logs");
        fs::create_dir_all(&folder).unwrap();
        let target = dir.join("elsewhere");
        fs::write(&target, b"kept").unwrap();
        std::os::unix::fs::symlink(&target, folder.join(FILE_NAME)).unwrap();
        let log = log_in(&dir);
        log.record(&stopped());
        assert_eq!(fs::read(&target).unwrap(), b"kept");
        assert!(read(&folder, &LogReadParams::default()).entries.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_another_process_rotated_is_opened_again() {
        let dir = temp("reopen");
        let folder = dir.join("logs");
        let log = log_in(&dir);
        log.record(&Event::Stopping);
        // Another runtime renamed the file this one holds open.
        fs::rename(file_path(&folder, 0), file_path(&folder, 1)).unwrap();
        log.record(&stopped());
        let current = fs::read_to_string(file_path(&folder, 0)).unwrap();
        assert_eq!(current.lines().count(), 1);
        assert!(current.contains("runtime_stopped"));
        let older = fs::read_to_string(file_path(&folder, 1)).unwrap();
        assert_eq!(older.lines().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_entry_keeps_only_values_of_the_shape_its_member_promises() {
        let recorded = entry(
            &Event::ProblemRecorded {
                problem_id: "prb_01j8x4c0b2c4d6e8f0g2h4j6k8".to_owned(),
                kind: "run_rejected".to_owned(),
                code: Some("not_approved".to_owned()),
            },
            0,
        );
        assert_eq!(recorded.level, LogLevel::Warning);
        assert_eq!(recorded.code.as_deref(), Some("not_approved"));
        assert_eq!(
            recorded.ids.problem_id.as_deref(),
            Some("prb_01j8x4c0b2c4d6e8f0g2h4j6k8")
        );
        assert!(recorded.message.contains("run_rejected"));
        // Text that isn't a code, an ID or a kind is dropped, never written.
        let odd = entry(
            &Event::ProblemRecorded {
                problem_id: "prb_ secret".to_owned(),
                kind: "Run Rejected: hunter2".to_owned(),
                code: Some("token=hunter2".to_owned()),
            },
            0,
        );
        let written = serde_json::to_string(&odd).unwrap();
        assert!(!written.contains("hunter2"), "{written}");
        assert!(!written.contains("secret"), "{written}");
        assert_eq!(odd.code, None);
        assert_eq!(odd.ids.problem_id, None);
        let started = entry(
            &Event::Started {
                version: "0.8.5 $(rm -rf ~)".to_owned(),
                schema: Some(26),
                started_by: StartedBy::Launchd,
            },
            0,
        );
        assert_eq!(
            started.message,
            "The runtime started under launchd, on store schema 26."
        );
        let failed = entry(
            &Event::StartFailed {
                code: Some("runtime_already_running"),
            },
            0,
        );
        assert_eq!(failed.level, LogLevel::Warning);
        let failed = entry(
            &Event::StartFailed {
                code: Some("store_corrupt"),
            },
            0,
        );
        assert_eq!(failed.level, LogLevel::Error);
        assert_eq!(failed.code.as_deref(), Some("store_corrupt"));
        let missed = entry(
            &Event::ScheduleMissed {
                schedule_id: "sch_01j8x3k9m2p4q6r8s0t2v4w6y8".to_owned(),
                cause: "asleep",
                count: 2,
                first_ms: 0,
                last_ms: 3_600_000,
            },
            0,
        );
        assert_eq!(
            missed.message,
            "2 occurrences of the schedule due from 1970-01-01T00:00:00Z to 1970-01-01T01:00:00Z were missed."
        );
        assert_eq!(missed.code.as_deref(), Some("asleep"));
        // Every message stays within its bound.
        let long = cut("\u{2019}".repeat(MAX_MESSAGE_BYTES), MAX_MESSAGE_BYTES);
        assert!(long.len() <= MAX_MESSAGE_BYTES);
        assert!(long.chars().all(|c| c == '\u{2019}'));
    }

    #[test]
    fn a_panic_entry_names_the_thread_and_location_and_only_a_fixed_message() {
        let fixed = entry(
            &Event::Panic {
                thread: Some("runtime".to_owned()),
                file: "crates/runtime/src/executor.rs".to_owned(),
                line: 120,
                column: 9,
                message: Some("an invariant broke"),
            },
            0,
        );
        assert_eq!(
            fixed.message,
            "The thread runtime panicked at crates/runtime/src/executor.rs:120:9: an invariant broke."
        );
        let elsewhere = entry(
            &Event::Panic {
                thread: Some("worker\u{1b}[2J".to_owned()),
                file: "/Users/someone/.cargo/registry/src/index/tokio-1.0/src/task.rs".to_owned(),
                line: 1,
                column: 2,
                message: None,
            },
            0,
        );
        assert_eq!(
            elsewhere.message,
            "The thread unnamed panicked at tokio-1.0/src/task.rs:1:2: its message isn\u{2019}t kept."
        );
        assert!(!elsewhere.message.contains("someone"));
    }

    #[test]
    fn the_panic_hook_writes_the_entry_before_the_report_and_keeps_no_formatted_message() {
        let dir = temp("panic");
        let log = log_in(&dir);
        install_panic_hook(&log);
        let secret = "fake-secret-value-for-the-hook";
        let joined = std::thread::Builder::new()
            .name("log-hook-test".to_owned())
            .spawn(move || panic!("formatted with {secret}"))
            .unwrap()
            .join();
        assert!(joined.is_err());
        let fixed = std::thread::Builder::new()
            .name("log-hook-fixed".to_owned())
            .spawn(|| panic!("a fixed message"))
            .unwrap()
            .join();
        assert!(fixed.is_err());
        install_panic_hook(&RuntimeLog::disabled());
        let text = fs::read_to_string(dir.join("logs").join(FILE_NAME)).unwrap();
        assert!(!text.contains("fake-secret-value"), "{text}");
        let entries = read(&dir.join("logs"), &LogReadParams::default()).entries;
        let ours: Vec<&LogEntry> = entries
            .iter()
            .filter(|entry| entry.message.contains("log-hook-"))
            .collect();
        assert_eq!(ours.len(), 2, "{text}");
        assert!(ours.iter().all(|entry| entry.event == LogEvent::Panic));
        assert!(ours[0].message.contains("its message isn\u{2019}t kept"));
        assert!(ours[1].message.ends_with(": a fixed message."));
        assert!(
            ours[0]
                .message
                .contains("crates/runtime/src/runtime_log.rs")
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_log_folder_is_the_accounts_only_for_its_own_support_directory() {
        let user = overcoil_engine::environment::LoginUser {
            home: PathBuf::from("/Users/example"),
            name: "example".to_owned(),
        };
        assert_eq!(
            log_dir(&crate::support::support_dir(&user), &user),
            Path::new("/Users/example/Library/Logs/Overcoil")
        );
        assert_eq!(
            log_dir(Path::new("/tmp/support"), &user),
            Path::new("/tmp/support/logs")
        );
    }

    /// Every failure variant once, with the event and level its entry takes.
    fn failures() -> Vec<(Failure, LogEvent, LogLevel)> {
        use LogLevel::{Error, Warning};
        let mut all = vec![
            (
                Failure::ProcessesLeftRunning {
                    found: 2,
                    stopped: 2,
                },
                LogEvent::ProcessesLeftRunning,
                Warning,
            ),
            (
                Failure::ProcessesLeftRunning {
                    found: 2,
                    stopped: 1,
                },
                LogEvent::ProcessesLeftRunning,
                Error,
            ),
            (
                Failure::ProblemNotRecorded,
                LogEvent::ProblemNotRecorded,
                Error,
            ),
            (
                Failure::KeychainItemLeft,
                LogEvent::KeychainItemLeft,
                Warning,
            ),
            (
                Failure::KeychainRestore { count: 2 },
                LogEvent::KeychainRestoreFailed,
                Error,
            ),
            (Failure::KeepAwake, LogEvent::KeepAwakeFailed, Warning),
        ];
        for part in [
            RunPart::Start,
            RunPart::End,
            RunPart::Output,
            RunPart::Ready,
            RunPart::State,
        ] {
            all.push((Failure::RunRecord(part), LogEvent::RunRecordFailed, Error));
        }
        for work in [
            DispatchWork::Flow,
            DispatchWork::StepRun,
            DispatchWork::FlowEvaluation,
            DispatchWork::StepEnd,
            DispatchWork::Verification,
        ] {
            all.push((Failure::Dispatch(work), LogEvent::DispatchFailed, Error));
        }
        for read in [
            BackgroundRead::WaitingRequests,
            BackgroundRead::AwaitingApproval,
            BackgroundRead::BlockedSchedules,
            BackgroundRead::FlowAttention,
            BackgroundRead::DetachedRuns,
            BackgroundRead::RunWaiting,
            BackgroundRead::HeldRuns,
        ] {
            all.push((Failure::StoreRead(read), LogEvent::StoreReadFailed, Warning));
        }
        for task in [
            Housekeeping::UnusableConfirmations,
            Housekeeping::InvalidatedConfirmations,
            Housekeeping::TypedSecrets,
            Housekeeping::EndedOffers,
            Housekeeping::Retention,
            Housekeeping::ExpiredArtifacts,
            Housekeeping::RunDirectories,
            Housekeeping::DecisionRefusals,
        ] {
            all.push((
                Failure::Housekeeping(task),
                LogEvent::HousekeepingFailed,
                Error,
            ));
        }
        for scan in [
            CatalogueScan::Rescan,
            CatalogueScan::Roots,
            CatalogueScan::RecoveredChain,
        ] {
            all.push((
                Failure::CatalogueScan(scan),
                LogEvent::CatalogueScanFailed,
                Error,
            ));
        }
        for watched in [
            Watched::Roots,
            Watched::SettingsFile,
            Watched::FullDiskAccess,
        ] {
            all.push((Failure::Watch(watched), LogEvent::WatchFailed, Warning));
        }
        for moved in [MoveIntoFiles::Schedules, MoveIntoFiles::RaycastExports] {
            all.push((Failure::FileMove(moved), LogEvent::FileMoveFailed, Error));
        }
        for step in [
            RaycastExport::Folder,
            RaycastExport::Record,
            RaycastExport::Follow,
        ] {
            all.push((
                Failure::RaycastExport(step),
                LogEvent::RaycastExportFailed,
                Warning,
            ));
        }
        for (part, level) in [
            (UnapprovedBundle::BashCopy, Error),
            (UnapprovedBundle::EarlierRecords, Error),
            (UnapprovedBundle::Bundle, Error),
            (UnapprovedBundle::ArchivedRecords, Warning),
        ] {
            all.push((
                Failure::UnapprovedBundle(part),
                LogEvent::UnapprovedBundleFailed,
                level,
            ));
        }
        // A failure added without a case here stops this match from compiling.
        for (failure, _, _) in &all {
            match failure {
                Failure::ProcessesLeftRunning { .. }
                | Failure::RunRecord(_)
                | Failure::Dispatch(_)
                | Failure::StoreRead(_)
                | Failure::Housekeeping(_)
                | Failure::ProblemNotRecorded
                | Failure::CatalogueScan(_)
                | Failure::Watch(_)
                | Failure::KeychainItemLeft
                | Failure::KeychainRestore { .. }
                | Failure::FileMove(_)
                | Failure::RaycastExport(_)
                | Failure::UnapprovedBundle(_)
                | Failure::KeepAwake => {}
            }
        }
        all
    }

    /// Each failure writes its event at its level, with no code and no IDs, and a sentence fixed
    /// for its variant: one per variant, ending in a full stop, with the runtime\u{2019}s
    /// apostrophe, naming no path.
    #[test]
    fn a_failure_is_written_as_its_event_with_a_fixed_sentence_and_no_code() {
        let dir = temp("failures");
        let log = log_in(&dir);
        let all = failures();
        let mut sentences = std::collections::BTreeSet::new();
        for (failure, event, level) in &all {
            log.failed(*failure);
            let written = entry(&Event::Failed(*failure), 0);
            assert_eq!(written.event, *event, "{failure:?}");
            assert_eq!(written.level, *level, "{failure:?}");
            assert_eq!(written.code, None, "{failure:?}");
            assert_eq!(written.ids, LogIds::default(), "{failure:?}");
            assert!(written.message.ends_with('.'), "{}", written.message);
            assert!(!written.message.contains('/'), "{}", written.message);
            assert!(
                overcoil_fixtures::words::straight_apostrophe(&written.message).is_none(),
                "{}",
                written.message
            );
            sentences.insert(written.message);
        }
        assert_eq!(
            sentences.len(),
            all.len(),
            "each variant says something of its own"
        );
        // Each is a line of the file, of the schema's shape.
        let read = read(
            &dir.join("logs"),
            &LogReadParams {
                lines: Some(1000),
                ..LogReadParams::default()
            },
        );
        let events: Vec<LogEvent> = read.entries.iter().map(|entry| entry.event).collect();
        let expected: Vec<LogEvent> = all.iter().map(|(_, event, _)| *event).collect();
        assert_eq!(events, expected);
        // Counts are the only numbers, singular and plural.
        assert_eq!(
            entry(
                &Event::Failed(Failure::ProcessesLeftRunning {
                    found: 1,
                    stopped: 1
                }),
                0
            )
            .message,
            "The start stopped 1 process group an earlier runtime left running."
        );
        assert_eq!(
            entry(
                &Event::Failed(Failure::ProcessesLeftRunning {
                    found: 3,
                    stopped: 1
                }),
                0
            )
            .message,
            "The start stopped 1 of 3 process groups an earlier runtime left running; the rest still held a process."
        );
        assert_eq!(
            entry(&Event::Failed(Failure::KeychainRestore { count: 1 }), 0).message,
            "1 keychain item couldn\u{2019}t be put back after a refused import."
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    /// An evaluation held for the power state is logged at `info` with no code and no IDs,
    /// counting the schedules it held and saying which state held them.
    #[test]
    fn a_held_evaluation_counts_the_schedules_and_names_the_state() {
        let held = |held_for, due| entry(&Event::SchedulesHeld { held_for, due }, 0);
        let dark = held(HeldFor::DarkWake, 1);
        assert_eq!(dark.event, LogEvent::SchedulesHeld);
        assert_eq!(dark.level, LogLevel::Info);
        assert_eq!(dark.code, None);
        assert_eq!(dark.ids, LogIds::default());
        assert_eq!(
            dark.message,
            "An evaluation held 1 schedule with an occurrence due: the Mac is in a dark wake, which counts as sleep."
        );
        let stuck = entry(&Event::PowerStateStuck, 0);
        assert_eq!(stuck.event, LogEvent::PowerStateStuck);
        assert_eq!(stuck.level, LogLevel::Warning);
        assert_eq!(stuck.code, None);
        assert_eq!(stuck.ids, LogIds::default());
        assert_eq!(
            held(HeldFor::Asleep, 3).message,
            "An evaluation held 3 schedules with an occurrence due: macOS reads the Mac as asleep until it has recorded the wake."
        );
    }

    /// The registry: `runtime-log.md`'s table of entries has one row for each event the schema
    /// lists and no other, and each failure's level is one its row names.
    #[test]
    fn the_spec_table_lists_every_event_and_each_failures_level() {
        let text = overcoil_fixtures::spec_text("storage/runtime-log.md").unwrap();
        let mut rows = std::collections::BTreeMap::new();
        let mut in_table = false;
        for line in text.lines() {
            if line.starts_with("| `event` | `level` |") {
                in_table = true;
                continue;
            }
            if !in_table || line.starts_with("|---") {
                continue;
            }
            if !line.starts_with('|') {
                break;
            }
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            let event = cells[1].trim_matches('`').to_owned();
            assert!(
                rows.insert(event.clone(), cells[2].to_owned()).is_none(),
                "{event} has two rows"
            );
        }
        let listed: Vec<&str> = LogEvent::ALL.iter().map(|event| event.as_str()).collect();
        assert_eq!(
            rows.keys().map(String::as_str).collect::<Vec<_>>(),
            {
                let mut sorted = listed.clone();
                sorted.sort_unstable();
                sorted
            },
            "the table's events are the schema's"
        );
        for (failure, event, level) in failures() {
            let cell = &rows[event.as_str()];
            assert!(
                cell.contains(&format!("`{}`", level.as_str())),
                "{failure:?}: {cell}"
            );
        }
    }
}

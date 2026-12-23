//! The command line: the grammar and usage errors of `spec/protocol/cli.md`, for the commands this
//! CLI provides.
//!
//! Options are long options only, written `--name value` or `--name=value`, and may appear before
//! or after positional arguments; `--` ends option parsing; `-h` stands for `--help`. An unknown
//! option, a missing option value, a repeated single-value option, an option the command doesn't
//! take, or a missing or extra positional argument is a usage error, and nothing is sent.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use overcoil_protocol::decisions::{SecretImportDecision, SecretImportEntry};
use overcoil_protocol::ops::{
    CatalogueState, ClientKind, ClientRequestKind, LogEvent, LogLevel, ProblemKind, ReviewState,
    SubjectKind,
};

/// The help text `--help` writes.
pub const HELP: &str = "\
usage: overcoil [--json] [--schema <n>] [--client <name>] <command> [arguments] [options]

commands:
  check <path>... [--examples <dir>]
                                  validate command files offline; - reads stdin; a flow's
                                  steps resolve among the files given with it; with
                                  --examples, one command file and its examples folder,
                                  whose cases are checked against the file's parameters
  format <path>                   validate one command file offline, alone, and write its
                                  canonical text to stdout; it never writes a file
  list [--root <name>] [--state <state>]... [--tag <tag>]... [--query <text>]
       [--limit <n>] [--cursor <c>]
                                  the catalogue's commands, invalid ones included; each
                                  --state is a catalogue state, such as invalid, or a
                                  review state, such as needs_review
  show <command> [--source] [--revisions] [--graph] [--used-by]
                                  one command, with its file's bytes, the revisions
                                  Overcoil observed, a flow's steps and the flows that
                                  use it when asked
  preview <command> [inputs]      describe the run the inputs would give, without running it
  run <command> [inputs] [--wait | --follow] [--open | --show]
                                  request a run; inputs are --param <name>=<value> and
                                  --inputs-json <file>, where - reads stdin; --follow
                                  also streams its states and output; --open asks the
                                  app to show the run when it waits for your confirmation,
                                  and --show to show the run once it is requested
  run status <run>                the run record
  run output <run> [--follow] [--after-seq <n>]
                                  the run's captured output; --follow streams it until
                                  the run ends
  run cancel <run> [--step <step> [--item <n>]...]
                                  ask the runtime to cancel the run; with --step, the
                                  runs in flight of that step of a flow's run, and each
                                  --item names one instance of it, outermost first; a
                                  flow's clean-up steps still run, and only the app
                                  skips them
  run steps <run> [--limit <n>] [--cursor <c>]
                                  a flow's run, one line per step: its items, where it
                                  is, and how it settled
  results <run>                   the process outcome Overcoil observed and the task
                                  outcome the routine reported, side by side
  artifacts <run> [--limit <n>] [--cursor <c>]
                                  the files the run left that Overcoil admitted, with
                                  their size, type, expiry and removal
  artifacts <run> <name> --output <file>
                                  write one artifact's bytes to a new file; - writes them
                                  to stdout
  state <command> [--limit <n>] [--cursor <c>]
                                  the files the command's runs keep as routine state, and
                                  its last measurement
  state <command> <path> --output <file>
                                  write one routine state file's bytes to a new file; -
                                  writes them to stdout
  offers [--run <run>] [--limit <n>] [--cursor <c>]
                                  what flows left for you: each open offer and each step
                                  waiting for you; taking or answering one happens in the
                                  app
  schedule list [--command <command>]
                                  the schedules, with their state and next due instant
  schedule show <schedule>        one schedule with its recent occurrences
  examples <command>              the command's saved example cases, and whether each
                                  executable version passed, failed or is unverified
  examples put <command> <case> --dir <directory> --expect-revision <rev>
                                  write one case folder whole from a directory; none
                                  expects no saved examples yet
  examples remove <command> <case> --expect-revision <rev>
                                  remove one case folder
  verify <command> [--case <case>]... [--wait]
                                  run the saved examples as real runs through every gate;
                                  --wait waits for the record
  verify status <verification>    a verification's state, and its record once complete
  history [--command <command>] [--kind <kind>]... [--limit <n>] [--cursor <c>]
                                  runs, proposals, verifications and schedule
                                  occurrences, newest first; kinds are run, proposal,
                                  verification and schedule_occurrence
  problems [--command <command>] [--kind <kind>]... [--all] [--limit <n>] [--cursor <c>]
                                  what went wrong that this client may read, newest first:
                                  refused or failed runs, blocked schedule occurrences and
                                  refused decisions, each with why and the next step; only
                                  open ones without --all; kinds are decision_refused,
                                  run_rejected, run_failed and occurrence_blocked
  problems show <problem>         one problem with every member; what it asks of the person,
                                  they decide in the app
  repair <run> [--note-file <file>]
                                  build a repair package from a run, with the person's
                                  note; - reads stdin
  repair show <package>           a repair package this client may read
  new --root <name> --path <path> --file <file>
                                  propose a new command file; - reads stdin
  edit <command> --file <file> --expect-revision <rev>
                                  propose a revision of a command file
  adopt <root>/<path> --expect-revision <rev>
                                  give an existing file without an ID its ID
  archive <command> --expect-revision <rev>
                                  archive an unapproved proposal this client wrote; the
                                  person restores it in the app
  root list                       the registered roots, and whether this client may write
                                  proposals in each
  profile list                    the environment profiles
  profile show <name>             one profile, stored or shipped
  profile save <name> --file <file> --expect-revision <rev>
                                  create or edit a profile no approved command uses; the
                                  file holds the profile as JSON, - reads stdin, and none
                                  expects no stored profile
  profile delete <name> --expect-revision <rev>
                                  delete a profile no approved command uses
  request create <kind> --decision-json <file>
                                  ask the person for a decision only they make: a change
                                  to a profile an approved command uses, scheduled-runs
                                  access, an artifact's deletion or protection, a state
                                  reset, a command folder, less run history or a secret
                                  import; - reads stdin, and the person answers in the app
  request status <request>        where one of this client's requests stands
  secret list                     the secret slots by name, with the commands granted each;
                                  never a value
  secret add <slot>               ask the person to save the value piped into standard
                                  input under <slot>; never an argument, never a terminal
                                  it would echo, and Overcoil keeps it only in memory until
                                  the person approves in the app
  secret import --from <file> (--key <key> | --whole-file) --slot <slot>...
                                  ask the person to save values from a YAML, JSON or .env
                                  file, or a whole file, as secrets; each --key or
                                  --whole-file pairs with the --slot after it, Overcoil
                                  reads the file only when the person approves, and no
                                  value is ever shown
  retention show [--command <command>]
                                  the global retention limits in force, and the command's
                                  own; the person reduces them in the app
  client list                     the enrolled, pending and revoked clients
  client enroll [--name <name>] [--kind cli|mcp|raycast] [--wait]
                                  ask to be enrolled; the person approves in the app
  client request-access           ask the person to let this client read every run, its
                                  output and files, and every repair package; the person
                                  allows it in the app with Touch ID
  export status                   the Raycast export folder and each shim in it
  export raycast                  bring the export folder in step with the commands whose
                                  files list raycast; edited shims are never overwritten
  doctor [--probe <check>]...     passive diagnostics; each --probe runs one named probe,
                                  such as checking that an agent CLI is signed in
  log [--lines <n>] [--level <level>] [--event <event>]... [--since <time>]
                                  the runtime's own log, newest entries last: starts,
                                  stops, failures, crashes, missed schedules and each
                                  problem's ID; levels are info, warning and error, and
                                  with no runtime answering it reads the file itself
  serve [--support <dir>] [--root <name>=<dir>]... [--bash-dir <dir>]
                                  run the runtime in the foreground
  mcp                             the MCP server over stdin and stdout, as the client
                                  --client or OVERCOIL_CLIENT names, else mcp
  --version                       the CLI, protocol and output versions
  --help, -h                      this text

preview takes the same inputs as run. run also takes --request-id <id> and
--expect-schema-digest <digest>. new, edit, adopt and archive take --request-id <id>;
none of them approves anything, and a written file that needs approval waits for it in the app. repair also
takes --request-id <id>; the person previews a package and shares it in the app. examples put,
examples remove and verify take --request-id <id>; a passed verification says the recorded cases
passed on that version, not that the command is safe or correct. export raycast takes
--request-id <id>; a shim approves nothing, and each run from Raycast passes every gate. client enroll
shows a pairing code to match in the app, and keeps the key in the client's credential file.
profile save, profile delete, request create and client request-access take --request-id <id>; a request decides
nothing until the person answers it, and it expires after 7 days.
";

/// A malformed command line. `argument` is the offending argument as written, or none when no
/// single argument is at fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    /// The `command` member of the document that reports it.
    pub command: &'static str,
    pub message: String,
    pub argument: Option<String>,
}

/// One `--param name=value`, split at the first `=`. The value keeps its bytes when they aren't
/// UTF-8, so the conversion can refuse them by the declared parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamArg {
    pub name: String,
    pub value: ParamValue,
    /// The argument as written, for the usage error a duplicate name reports.
    pub written: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamValue {
    Text(String),
    NotUtf8,
}

/// `preview <command> [inputs]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewArgs {
    pub command: String,
    pub params: Vec<ParamArg>,
    /// The `--inputs-json` file, or `-` for stdin.
    pub inputs_json: Option<String>,
}

/// `run <command> [inputs] [--wait | --follow] [--open | --show]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunArgs {
    pub command: String,
    pub params: Vec<ParamArg>,
    /// The `--inputs-json` file, or `-` for stdin.
    pub inputs_json: Option<String>,
    pub wait: bool,
    /// Waits like `wait`, and streams the run's states and output meanwhile.
    pub follow: bool,
    /// Asks the app to show the run when it waits for the person's confirmation.
    pub open: bool,
    /// Asks the app to show the run once it is requested, whatever its state.
    pub show: bool,
    pub expect_schema_digest: Option<String>,
}

/// `new --root <name> --path <path> --file <file>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewArgs {
    pub root: String,
    pub path: String,
    /// The file to read the content from, or `-` for stdin.
    pub file: String,
}

/// `edit <command> --file <file> --expect-revision <rev>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditArgs {
    pub command: String,
    /// The file to read the new content from, or `-` for stdin; exactly one of this and
    /// `edits`.
    pub file: Option<String>,
    /// The file to read the edits from as a JSON array of `{"old", "new"}` objects, or `-` for
    /// stdin.
    pub edits: Option<String>,
    pub expect_revision: String,
}

/// `adopt <root>/<path> --expect-revision <rev>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptArgs {
    pub root: String,
    pub path: String,
    pub expect_revision: String,
}

/// `repair <run> [--note-file <file>]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairArgs {
    pub run_id: String,
    /// The file to read the note from, or `-` for stdin.
    pub note_file: Option<String>,
}

/// `examples put <command> <case> --dir <directory> --expect-revision <rev>`, where `none`
/// expects no saved examples yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExamplePutArgs {
    pub command: String,
    pub case: String,
    pub dir: String,
    pub expect_revision: Option<String>,
}

/// `examples remove <command> <case> --expect-revision <rev>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExampleRemoveArgs {
    pub command: String,
    pub case: String,
    pub expect_revision: String,
}

/// `verify <command> [--case <case>]... [--wait]`. A case given twice is sent once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyArgs {
    pub command: String,
    pub cases: Vec<String>,
    pub wait: bool,
}

/// `archive <command> --expect-revision <rev>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveArgs {
    pub command: String,
    pub expect_revision: String,
}

/// `list [--root <name>] [--state <state>]... [--tag <tag>]... [--query <text>] [--limit <n>]
/// [--cursor <c>]`. Each `--state` value lands in the filter whose values include it; a state or
/// tag given twice is sent once, since `command.list` takes each at most once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListArgs {
    pub root: Option<String>,
    pub catalogue_states: Vec<CatalogueState>,
    pub review_states: Vec<ReviewState>,
    pub tags: Vec<String>,
    pub query: Option<String>,
    /// `--archived`: list archived commands too.
    pub archived: bool,
    pub limit: Option<u64>,
    pub cursor: Option<String>,
}

/// `show <command> [--source] [--revisions] [--graph] [--used-by]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowArgs {
    pub command: String,
    pub source: bool,
    pub revisions: bool,
    pub graph: bool,
    pub used_by: bool,
}

/// `log [--lines <n>] [--level <level>] [--event <event>]... [--since <time>]`. An event given
/// twice is sent once, since `log.read` takes each event at most once.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LogArgs {
    pub lines: Option<u64>,
    pub level: Option<LogLevel>,
    pub events: Vec<LogEvent>,
    pub since: Option<String>,
}

/// `history [--command <command>] [--kind <kind>]... [--limit <n>] [--cursor <c>]`. A kind given
/// twice is sent once, since `history.list` takes each kind at most once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryArgs {
    pub command: Option<String>,
    pub kinds: Vec<SubjectKind>,
    pub limit: Option<u64>,
    pub cursor: Option<String>,
}

/// `problems [--command <command>] [--kind <kind>]... [--all] [--limit <n>] [--cursor <c>]`. A
/// kind given twice is sent once, since `problem.list` takes each kind at most once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemsArgs {
    pub command: Option<String>,
    pub kinds: Vec<ProblemKind>,
    /// `--all`: resolved problems too.
    pub all: bool,
    pub limit: Option<u64>,
    pub cursor: Option<String>,
}

/// `artifacts <run> [--limit <n>] [--cursor <c>]`, or with an artifact's name and `--output`,
/// that artifact's bytes written to a new file or, with `-`, to stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactsArgs {
    pub run_id: String,
    pub name: Option<String>,
    pub output: Option<String>,
    pub limit: Option<u64>,
    pub cursor: Option<String>,
}

/// `state <command> [--limit <n>] [--cursor <c>]`, or with a file's path and `--output`, that
/// routine state file's bytes written to a new file or, with `-`, to stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateArgs {
    pub command: String,
    pub path: Option<String>,
    pub output: Option<String>,
    pub limit: Option<u64>,
    pub cursor: Option<String>,
}

/// `profile save <name> --file <file> --expect-revision <rev>`, where `none` expects no stored
/// profile of the name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileSaveArgs {
    pub name: String,
    /// The file to read the profile object from, or `-` for stdin.
    pub file: String,
    pub expect_revision: Option<u64>,
}

/// `request create <kind> --decision-json <file>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestCreateArgs {
    pub kind: ClientRequestKind,
    /// The file to read the decision from, or `-` for stdin.
    pub decision_json: String,
}

/// `client enroll [--name <name>] [--kind <kind>] [--wait]`. Without `--name` the principal the
/// global selection names asks; without `--kind` it asks as `cli`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollArgs {
    pub name: Option<String>,
    pub kind: Option<ClientKind>,
    pub wait: bool,
}

/// `serve`, with the arguments the runtime's own binary takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServeArgs {
    pub support: Option<PathBuf>,
    pub roots: Vec<(String, PathBuf)>,
    pub bash_dir: Option<PathBuf>,
    /// A keychain file to hold the chain key and head instead of the login keychain. Only a
    /// debug build's `serve` takes it, so a `macos` test keeps its items out of the login
    /// keychain.
    pub keychain: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    Check {
        paths: Vec<String>,
        /// The examples folder whose cases are checked against the one command file's
        /// parameters.
        examples: Option<String>,
    },
    Format {
        path: String,
    },
    List(ListArgs),
    Show(ShowArgs),
    Preview(PreviewArgs),
    Run(RunArgs),
    RunStatus {
        run_id: String,
    },
    RunOutput {
        run_id: String,
        after_seq: Option<u64>,
        follow: bool,
    },
    RunCancel {
        run_id: String,
        /// The step of a flow's run whose runs in flight to cancel instead of the run.
        step: Option<String>,
        /// With `step`, the one instance's item indexes, outermost first.
        items: Vec<u16>,
    },
    RunSteps {
        run_id: String,
        limit: Option<u64>,
        cursor: Option<String>,
    },
    Offers {
        /// The flow's run whose offers and waiting steps to list; none for every flow run.
        run_id: Option<String>,
        limit: Option<u64>,
        cursor: Option<String>,
    },
    Results {
        run_id: String,
    },
    Artifacts(ArtifactsArgs),
    State(StateArgs),
    History(HistoryArgs),
    Problems(ProblemsArgs),
    ProblemShow {
        problem_id: String,
    },
    ScheduleList {
        command: Option<String>,
    },
    ScheduleShow {
        schedule_id: String,
    },
    Examples {
        command: String,
    },
    ExamplePut(ExamplePutArgs),
    ExampleRemove(ExampleRemoveArgs),
    Verify(VerifyArgs),
    VerifyStatus {
        verification_id: String,
    },
    Repair(RepairArgs),
    RepairShow {
        repair_package_id: String,
    },
    RootList,
    ProfileList,
    SecretList,
    RetentionShow {
        command: Option<String>,
    },
    ProfileShow {
        name: String,
    },
    ProfileSave(ProfileSaveArgs),
    ProfileDelete {
        name: String,
        expect_revision: u64,
    },
    RequestCreate(RequestCreateArgs),
    /// `secret import`: the request it makes, holding the file and its entries.
    SecretImport(SecretImportDecision),
    /// `secret add <slot>`: the value comes from standard input.
    SecretAdd {
        slot: String,
    },
    RequestStatus {
        request_id: String,
    },
    New(NewArgs),
    Edit(EditArgs),
    Adopt(AdoptArgs),
    Archive(ArchiveArgs),
    ClientList,
    ClientEnroll(EnrollArgs),
    /// `client request-access`: asks the person to let this client read every run.
    ClientRequestAccess,
    ExportStatus,
    /// `export raycast`, which names no commands: each file's `buttons` says which are exported.
    ExportRaycast,
    /// `key record <command-id>`, what the Stream Deck plugin runs for each key it sees.
    KeyRecord {
        command_id: String,
    },
    /// `doctor`, with the probes `--probe` names, in the order given.
    Log(LogArgs),
    Doctor {
        probes: Vec<String>,
    },
    Serve(ServeArgs),
    /// `mcp`: the stdio MCP adapter.
    Mcp,
}

impl Command {
    /// The `command` member of the document the command writes.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Help => "help",
            Self::Version => "version",
            Self::Check { .. } => "check",
            Self::Format { .. } => "format",
            Self::List(_) => "list",
            Self::Show(_) => "show",
            Self::Preview(_) => "preview",
            Self::Run(_) => "run",
            Self::RunStatus { .. } => "run status",
            Self::RunOutput { .. } => "run output",
            Self::RunCancel { .. } => "run cancel",
            Self::RunSteps { .. } => "run steps",
            Self::Offers { .. } => "offers",
            Self::Results { .. } => "results",
            Self::Artifacts(_) => "artifacts",
            Self::State(_) => "state",
            Self::History(_) => "history",
            Self::Problems(_) => "problems",
            Self::ProblemShow { .. } => "problems show",
            Self::ScheduleList { .. } => "schedule list",
            Self::ScheduleShow { .. } => "schedule show",
            Self::Examples { .. } => "examples",
            Self::ExamplePut(_) => "examples put",
            Self::ExampleRemove(_) => "examples remove",
            Self::Verify(_) => "verify",
            Self::VerifyStatus { .. } => "verify status",
            Self::Repair(_) => "repair",
            Self::RepairShow { .. } => "repair show",
            Self::RootList => "root list",
            Self::ProfileList => "profile list",
            Self::SecretList => "secret list",
            Self::RetentionShow { .. } => "retention show",
            Self::ProfileShow { .. } => "profile show",
            Self::ProfileSave(_) => "profile save",
            Self::ProfileDelete { .. } => "profile delete",
            Self::RequestCreate(_) => "request create",
            Self::SecretImport(_) => "secret import",
            Self::SecretAdd { .. } => "secret add",
            Self::RequestStatus { .. } => "request status",
            Self::New(_) => "new",
            Self::Edit(_) => "edit",
            Self::Adopt(_) => "adopt",
            Self::Archive(_) => "archive",
            Self::ClientList => "client list",
            Self::ClientEnroll(_) => "client enroll",
            Self::ClientRequestAccess => "client request-access",
            Self::ExportStatus => "export status",
            Self::ExportRaycast => "export raycast",
            Self::KeyRecord { .. } => "key record",
            Self::Doctor { .. } => "doctor",
            Self::Log(_) => "log",
            Self::Serve(_) => "serve",
            Self::Mcp => "mcp",
        }
    }
}

/// A parsed command line: the global options and the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub json: bool,
    pub schema: Option<u32>,
    pub client: Option<String>,
    pub request_id: Option<String>,
    pub command: Command,
}

/// Whether `--json` appears before `--`. It applies to usage errors too, so it is read before the
/// command line is parsed.
pub fn json_mode(argv: &[OsString]) -> bool {
    argv.iter()
        .take_while(|arg| arg.as_os_str() != "--")
        .any(|arg| arg.as_os_str() == "--json")
}

/// Whether an option takes a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arity {
    Flag,
    Value,
}

/// Every option any command takes, so an option can be recognized before the command is known.
/// The commands say which of them they take.
const OPTIONS: &[(&str, Arity)] = &[
    ("json", Arity::Flag),
    ("schema", Arity::Value),
    ("client", Arity::Value),
    ("request-id", Arity::Value),
    ("help", Arity::Flag),
    ("version", Arity::Flag),
    ("param", Arity::Value),
    ("inputs-json", Arity::Value),
    ("wait", Arity::Flag),
    ("expect-schema-digest", Arity::Value),
    ("after-seq", Arity::Value),
    ("support", Arity::Value),
    ("root", Arity::Value),
    ("bash-dir", Arity::Value),
    ("keychain", Arity::Value),
    ("path", Arity::Value),
    ("file", Arity::Value),
    ("edits", Arity::Value),
    ("expect-revision", Arity::Value),
    ("name", Arity::Value),
    ("kind", Arity::Value),
    ("probe", Arity::Value),
    ("command", Arity::Value),
    ("limit", Arity::Value),
    ("cursor", Arity::Value),
    ("state", Arity::Value),
    ("tag", Arity::Value),
    ("query", Arity::Value),
    ("source", Arity::Flag),
    ("revisions", Arity::Flag),
    ("graph", Arity::Flag),
    ("used-by", Arity::Flag),
    ("archived", Arity::Flag),
    ("follow", Arity::Flag),
    ("note-file", Arity::Value),
    ("output", Arity::Value),
    ("dir", Arity::Value),
    ("case", Arity::Value),
    ("none", Arity::Flag),
    ("examples", Arity::Value),
    ("open", Arity::Flag),
    ("show", Arity::Flag),
    ("step", Arity::Value),
    ("item", Arity::Value),
    ("run", Arity::Value),
    ("decision-json", Arity::Value),
    ("from", Arity::Value),
    ("key", Arity::Value),
    ("slot", Arity::Value),
    ("whole-file", Arity::Flag),
    ("lines", Arity::Value),
    ("level", Arity::Value),
    ("event", Arity::Value),
    ("since", Arity::Value),
    ("all", Arity::Flag),
];

const GLOBAL: &[&str] = &["json", "schema", "help", "version"];
const CHECK: &[&str] = &["examples"];
const CLIENT: &[&str] = &["client"];
const PREVIEW: &[&str] = &["param", "inputs-json"];
const RUN: &[&str] = &[
    "request-id",
    "param",
    "inputs-json",
    "wait",
    "follow",
    "expect-schema-digest",
    "open",
    "show",
];
const RUN_OUTPUT: &[&str] = &["after-seq", "follow"];
const RUN_CANCEL: &[&str] = &["step", "item"];
const RUN_STEPS: &[&str] = &["limit", "cursor"];
const OFFERS: &[&str] = &["run", "limit", "cursor"];
const LIST: &[&str] = &[
    "root", "state", "tag", "query", "archived", "limit", "cursor",
];
const SHOW: &[&str] = &["source", "revisions", "graph", "used-by"];
const NEW: &[&str] = &["request-id", "root", "path", "file"];
const EDIT: &[&str] = &["request-id", "file", "edits", "expect-revision"];
const ADOPT: &[&str] = &["request-id", "expect-revision"];
const ARCHIVE: &[&str] = &["request-id", "expect-revision"];
const EXPORT_RAYCAST: &[&str] = &["request-id"];
const ENROLL: &[&str] = &["name", "kind", "wait"];
const DOCTOR: &[&str] = &["probe"];
const LOG: &[&str] = &["lines", "level", "event", "since"];
const HISTORY: &[&str] = &["command", "kind", "limit", "cursor"];
const PROBLEMS: &[&str] = &["command", "kind", "all", "limit", "cursor"];
const REPAIR: &[&str] = &["request-id", "note-file"];
const EXAMPLE_PUT: &[&str] = &["request-id", "dir", "expect-revision"];
const EXAMPLE_REMOVE: &[&str] = &["request-id", "expect-revision"];
const VERIFY: &[&str] = &["request-id", "case", "wait"];
const ARTIFACTS: &[&str] = &["limit", "cursor", "output"];
const SCHEDULE_LIST: &[&str] = &["command"];
const RETENTION_SHOW: &[&str] = &["command"];
const PROFILE_SAVE: &[&str] = &["request-id", "file", "expect-revision"];
const PROFILE_DELETE: &[&str] = &["request-id", "expect-revision"];
const REQUEST_CREATE: &[&str] = &["request-id", "decision-json"];
const SECRET_IMPORT: &[&str] = &["request-id", "from", "key", "slot", "whole-file"];
#[cfg(debug_assertions)]
const SERVE: &[&str] = &["support", "root", "bash-dir", "keychain"];
#[cfg(not(debug_assertions))]
const SERVE: &[&str] = &["support", "root", "bash-dir"];

/// One option occurrence: its name, its value when it takes one, and the argument as written.
#[derive(Debug)]
struct Occurrence {
    name: &'static str,
    value: Option<OsString>,
    written: String,
}

#[derive(Debug, Default)]
struct Tokens {
    options: Vec<Occurrence>,
    positionals: Vec<OsString>,
    /// Arguments after `--`.
    rest: Vec<OsString>,
}

fn usage(command: &'static str, message: impl Into<String>, argument: Option<&OsStr>) -> Usage {
    Usage {
        command,
        message: message.into(),
        argument: argument.map(|arg| arg.to_string_lossy().into_owned()),
    }
}

/// Splits argv into option occurrences and positional arguments. Every option is recognized
/// here; which command takes which comes later.
fn tokenize(argv: &[OsString]) -> Result<Tokens, Usage> {
    let mut tokens = Tokens::default();
    let mut iter = argv.iter();
    while let Some(arg) = iter.next() {
        let bytes = arg.as_bytes();
        if bytes == b"--" {
            tokens.rest.extend(iter.cloned());
            break;
        }
        if bytes == b"-h" {
            tokens.options.push(Occurrence {
                name: "help",
                value: None,
                written: "-h".to_owned(),
            });
            continue;
        }
        if bytes.starts_with(b"--") {
            let body = &bytes[2..];
            let (name, inline) = match body.iter().position(|b| *b == b'=') {
                Some(at) => (&body[..at], Some(OsStr::from_bytes(&body[at + 1..]))),
                None => (body, None),
            };
            let Some((name, arity)) = std::str::from_utf8(name)
                .ok()
                .and_then(|name| OPTIONS.iter().find(|(known, _)| *known == name))
                .map(|(name, arity)| (*name, *arity))
            else {
                return Err(usage(
                    "overcoil",
                    format!("Unknown option {}.", arg.to_string_lossy()),
                    Some(arg),
                ));
            };
            let value = match (arity, inline) {
                (Arity::Flag, None) => None,
                (Arity::Flag, Some(_)) => {
                    return Err(usage(
                        "overcoil",
                        format!("--{name} takes no value."),
                        Some(arg),
                    ));
                }
                (Arity::Value, Some(inline)) => Some(inline.to_os_string()),
                (Arity::Value, None) => match iter.next() {
                    Some(next) => Some(next.clone()),
                    None => {
                        return Err(usage(
                            "overcoil",
                            format!("--{name} needs a value."),
                            Some(arg),
                        ));
                    }
                },
            };
            tokens.options.push(Occurrence {
                name,
                value,
                written: arg.to_string_lossy().into_owned(),
            });
            continue;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            return Err(usage(
                "overcoil",
                format!("Unknown option {}.", arg.to_string_lossy()),
                Some(arg),
            ));
        }
        tokens.positionals.push(arg.clone());
    }
    Ok(tokens)
}

/// `secret import`'s entries, in the order written: each `--key <key>` or `--whole-file` pairs
/// with the `--slot` after it.
fn import_entries(tokens: &Tokens, command: &'static str) -> Result<Vec<SecretImportEntry>, Usage> {
    let mut entries = Vec::new();
    let mut source: Option<&Occurrence> = None;
    for option in &tokens.options {
        let text = |option: &Occurrence| -> Result<String, Usage> {
            let value = option.value.as_deref().unwrap_or_default();
            value.to_str().map(str::to_owned).ok_or_else(|| {
                usage(
                    command,
                    format!("--{} needs UTF-8 text.", option.name),
                    Some(value),
                )
            })
        };
        match option.name {
            "key" | "whole-file" => {
                if let Some(earlier) = source {
                    return Err(usage(
                        command,
                        format!("--{} needs a --slot after it.", earlier.name),
                        Some(OsStr::new(&option.written)),
                    ));
                }
                source = Some(option);
            }
            "slot" => {
                let Some(found) = source.take() else {
                    return Err(usage(
                        command,
                        "Each --slot follows the --key or --whole-file it saves.",
                        Some(OsStr::new(&option.written)),
                    ));
                };
                let slot = text(option)?;
                entries.push(if found.name == "key" {
                    SecretImportEntry::key(slot, text(found)?)
                } else {
                    SecretImportEntry::whole_file(slot)
                });
            }
            _ => {}
        }
    }
    if let Some(earlier) = source {
        return Err(usage(
            command,
            format!("--{} needs a --slot after it.", earlier.name),
            Some(OsStr::new(&earlier.written)),
        ));
    }
    if entries.is_empty() {
        return Err(usage(
            command,
            "secret import needs at least one --key or --whole-file, each with its --slot.",
            None,
        ));
    }
    Ok(entries)
}

impl Tokens {
    fn has(&self, name: &str) -> bool {
        self.options.iter().any(|option| option.name == name)
    }

    /// The one value of a single-value option, or a usage error when it is repeated.
    fn single(&self, command: &'static str, name: &str) -> Result<Option<&OsStr>, Usage> {
        let mut found = self.options.iter().filter(|option| option.name == name);
        let first = found.next();
        if let Some(second) = found.next() {
            return Err(usage(
                command,
                format!("--{name} may be given once."),
                Some(OsStr::new(&second.written)),
            ));
        }
        Ok(first.and_then(|option| option.value.as_deref()))
    }

    /// A single-value option's value as text.
    fn single_text(&self, command: &'static str, name: &str) -> Result<Option<String>, Usage> {
        match self.single(command, name)? {
            Some(value) => match value.to_str() {
                Some(text) => Ok(Some(text.to_owned())),
                None => Err(usage(
                    command,
                    format!("--{name} needs UTF-8 text."),
                    Some(value),
                )),
            },
            None => Ok(None),
        }
    }

    /// Refuses every option outside the lists the command takes.
    fn allow(&self, command: &'static str, lists: &[&[&str]]) -> Result<(), Usage> {
        for option in &self.options {
            if !lists.iter().any(|list| list.contains(&option.name)) {
                return Err(usage(
                    command,
                    format!("{command} doesn't take --{}.", option.name),
                    Some(OsStr::new(&option.written)),
                ));
            }
        }
        Ok(())
    }

    fn positional_text(&self, command: &'static str, index: usize) -> Result<String, Usage> {
        let value = &self.positionals[index];
        value.to_str().map(str::to_owned).ok_or_else(|| {
            usage(
                command,
                "Arguments must be UTF-8 text.",
                Some(value.as_os_str()),
            )
        })
    }

    /// Exactly `count` positional arguments after the command words, and nothing after `--`.
    fn exactly(&self, command: &'static str, words: usize, count: usize) -> Result<(), Usage> {
        let given = self.positionals.len() - words;
        if given < count {
            return Err(usage(
                command,
                format!("{command} needs {count} argument(s)."),
                None,
            ));
        }
        if given > count {
            return Err(usage(
                command,
                format!("{command} takes {count} argument(s)."),
                Some(self.positionals[words + count].as_os_str()),
            ));
        }
        if let Some(extra) = self.rest.first() {
            return Err(usage(
                command,
                format!("{command} takes no arguments after --."),
                Some(extra.as_os_str()),
            ));
        }
        Ok(())
    }
}

/// A profile revision written on the command line: a non-negative integer.
fn revision_number(command: &'static str, written: &str) -> Result<u64, Usage> {
    written.parse::<u64>().map_err(|_| {
        usage(
            command,
            "--expect-revision needs a profile revision, a non-negative integer.",
            Some(OsStr::new(written)),
        )
    })
}

/// Parses a command line.
pub fn parse(argv: &[OsString]) -> Result<Invocation, Usage> {
    let tokens = tokenize(argv)?;
    let mut invocation = Invocation {
        json: tokens.has("json"),
        schema: None,
        client: None,
        request_id: None,
        command: Command::Help,
    };
    if tokens.has("help") {
        return Ok(invocation);
    }
    if tokens.has("version") {
        tokens.allow("version", &[GLOBAL])?;
        invocation.schema = schema(&tokens, "version")?;
        invocation.command = Command::Version;
        return Ok(invocation);
    }
    let Some(word) = tokens.positionals.first() else {
        return Err(usage("overcoil", "A command is needed.", None));
    };
    let command = match word.to_str() {
        Some("check") => "check",
        Some("format") => "format",
        Some("list") => "list",
        Some("show") => "show",
        Some("preview") => "preview",
        Some("run") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("status") => "run status",
            Some("output") => "run output",
            Some("cancel") => "run cancel",
            Some("steps") => "run steps",
            _ => "run",
        },
        Some("results") => "results",
        Some("offers") => "offers",
        Some("artifacts") => "artifacts",
        Some("state") => "state",
        Some("request") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("create") => "request create",
            Some("status") => "request status",
            other => {
                return Err(usage(
                    "request",
                    "request takes create or status.",
                    other.map(OsStr::new),
                ));
            }
        },
        Some("history") => "history",
        Some("problems") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("show") => "problems show",
            _ => "problems",
        },
        Some("schedule") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("list") => "schedule list",
            Some("show") => "schedule show",
            other => {
                return Err(usage(
                    "schedule",
                    "schedule takes list or show.",
                    other.map(OsStr::new),
                ));
            }
        },
        Some("examples") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("put") => "examples put",
            Some("remove") => "examples remove",
            _ => "examples",
        },
        Some("verify") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("status") => "verify status",
            _ => "verify",
        },
        Some("repair") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("show") => "repair show",
            _ => "repair",
        },
        Some("root") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("list") => "root list",
            other => {
                return Err(usage("root", "root takes list.", other.map(OsStr::new)));
            }
        },
        Some("profile") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("list") => "profile list",
            Some("show") => "profile show",
            Some("save") => "profile save",
            Some("delete") => "profile delete",
            other => {
                return Err(usage(
                    "profile",
                    "profile takes list, show, save or delete.",
                    other.map(OsStr::new),
                ));
            }
        },
        Some("secret") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("list") => "secret list",
            Some("import") => "secret import",
            Some("add") => "secret add",
            other => {
                return Err(usage(
                    "secret",
                    "secret takes list, add or import.",
                    other.map(OsStr::new),
                ));
            }
        },
        Some("retention") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("show") => "retention show",
            other => {
                return Err(usage(
                    "retention",
                    "retention takes show.",
                    other.map(OsStr::new),
                ));
            }
        },
        Some("new") => "new",
        Some("edit") => "edit",
        Some("adopt") => "adopt",
        Some("archive") => "archive",
        Some("client") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("list") => "client list",
            Some("enroll") => "client enroll",
            Some("request-access") => "client request-access",
            other => {
                return Err(usage(
                    "client",
                    "client takes list, enroll or request-access.",
                    other.map(OsStr::new),
                ));
            }
        },
        Some("export") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("status") => "export status",
            Some("raycast") => "export raycast",
            other => {
                return Err(usage(
                    "export",
                    "export takes status or raycast.",
                    other.map(OsStr::new),
                ));
            }
        },
        Some("key") => match tokens.positionals.get(1).and_then(|w| w.to_str()) {
            Some("record") => "key record",
            other => {
                return Err(usage("key", "key takes record.", other.map(OsStr::new)));
            }
        },
        Some("doctor") => "doctor",
        Some("log") => "log",
        Some("serve") => "serve",
        Some("mcp") => "mcp",
        _ => {
            return Err(usage(
                "overcoil",
                format!("Unknown command {}.", word.to_string_lossy()),
                Some(word),
            ));
        }
    };
    invocation.schema = schema(&tokens, command)?;
    invocation.command = match command {
        "check" => {
            tokens.allow(command, &[GLOBAL, CHECK])?;
            let mut paths = Vec::new();
            for index in 1..tokens.positionals.len() {
                paths.push(tokens.positional_text(command, index)?);
            }
            for extra in &tokens.rest {
                paths.push(
                    extra.to_str().map(str::to_owned).ok_or_else(|| {
                        usage(command, "Arguments must be UTF-8 text.", Some(extra))
                    })?,
                );
            }
            if paths.is_empty() {
                return Err(usage(command, "check needs at least one path.", None));
            }
            let examples = tokens.single_text(command, "examples")?;
            if examples.is_some() && paths.len() != 1 {
                return Err(usage(
                    command,
                    "--examples checks one command file's examples, so check takes one path with it.",
                    None,
                ));
            }
            Command::Check { paths, examples }
        }
        "format" => {
            tokens.allow(command, &[GLOBAL])?;
            tokens.exactly(command, 1, 1)?;
            Command::Format {
                path: tokens.positional_text(command, 1)?,
            }
        }
        "list" => {
            tokens.allow(command, &[GLOBAL, CLIENT, LIST])?;
            tokens.exactly(command, 1, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            let mut list = ListArgs {
                root: tokens.single_text(command, "root")?,
                catalogue_states: Vec::new(),
                review_states: Vec::new(),
                tags: Vec::new(),
                query: tokens.single_text(command, "query")?,
                archived: tokens.has("archived"),
                limit: count(&tokens, command, "limit")?,
                cursor: tokens.single_text(command, "cursor")?,
            };
            for value in repeated(&tokens, command, "state")? {
                if let Some(state) = CatalogueState::ALL.iter().find(|s| s.as_str() == value) {
                    if !list.catalogue_states.contains(state) {
                        list.catalogue_states.push(*state);
                    }
                } else if let Some(state) = ReviewState::ALL.iter().find(|s| s.as_str() == value) {
                    if !list.review_states.contains(state) {
                        list.review_states.push(*state);
                    }
                } else {
                    return Err(usage(
                        command,
                        format!(
                            "--state is a catalogue state ({}) or a review state ({}).",
                            names(CatalogueState::ALL.iter().map(|s| s.as_str())),
                            names(ReviewState::ALL.iter().map(|s| s.as_str())),
                        ),
                        Some(OsStr::new(&value)),
                    ));
                }
            }
            for tag in repeated(&tokens, command, "tag")? {
                if !list.tags.contains(&tag) {
                    list.tags.push(tag);
                }
            }
            Command::List(list)
        }
        "show" => {
            tokens.allow(command, &[GLOBAL, CLIENT, SHOW])?;
            tokens.exactly(command, 1, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::Show(ShowArgs {
                command: tokens.positional_text(command, 1)?,
                source: tokens.has("source"),
                revisions: tokens.has("revisions"),
                graph: tokens.has("graph"),
                used_by: tokens.has("used-by"),
            })
        }
        "preview" => {
            tokens.allow(command, &[GLOBAL, CLIENT, PREVIEW])?;
            tokens.exactly(command, 1, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::Preview(PreviewArgs {
                command: tokens.positional_text(command, 1)?,
                params: params(&tokens, command)?,
                inputs_json: tokens.single_text(command, "inputs-json")?,
            })
        }
        "run" => {
            tokens.allow(command, &[GLOBAL, CLIENT, RUN])?;
            tokens.exactly(command, 1, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            if tokens.has("wait") && tokens.has("follow") {
                return Err(usage(
                    command,
                    "run takes --wait or --follow, not both.",
                    Some(OsStr::new("--follow")),
                ));
            }
            if tokens.has("open") && tokens.has("show") {
                return Err(usage(
                    command,
                    "run takes --open or --show, not both.",
                    Some(OsStr::new("--show")),
                ));
            }
            Command::Run(RunArgs {
                command: tokens.positional_text(command, 1)?,
                params: params(&tokens, command)?,
                inputs_json: tokens.single_text(command, "inputs-json")?,
                wait: tokens.has("wait"),
                follow: tokens.has("follow"),
                expect_schema_digest: tokens.single_text(command, "expect-schema-digest")?,
                open: tokens.has("open"),
                show: tokens.has("show"),
            })
        }
        "repair" => {
            tokens.allow(command, &[GLOBAL, CLIENT, REPAIR])?;
            tokens.exactly(command, 1, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            Command::Repair(RepairArgs {
                run_id: tokens.positional_text(command, 1)?,
                note_file: tokens.single_text(command, "note-file")?,
            })
        }
        "examples" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 1, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::Examples {
                command: tokens.positional_text(command, 1)?,
            }
        }
        "examples put" => {
            tokens.allow(command, &[GLOBAL, CLIENT, EXAMPLE_PUT])?;
            tokens.exactly(command, 2, 2)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            let dir = tokens
                .single_text(command, "dir")?
                .ok_or_else(|| usage(command, "examples put needs --dir.", None))?;
            let expect_revision = tokens.single_text(command, "expect-revision")?.ok_or_else(
                || {
                    usage(
                        command,
                        "examples put needs --expect-revision; none expects no saved examples yet.",
                        None,
                    )
                },
            )?;
            Command::ExamplePut(ExamplePutArgs {
                command: tokens.positional_text(command, 2)?,
                case: tokens.positional_text(command, 3)?,
                dir,
                expect_revision: (expect_revision != "none").then_some(expect_revision),
            })
        }
        "examples remove" => {
            tokens.allow(command, &[GLOBAL, CLIENT, EXAMPLE_REMOVE])?;
            tokens.exactly(command, 2, 2)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            Command::ExampleRemove(ExampleRemoveArgs {
                command: tokens.positional_text(command, 2)?,
                case: tokens.positional_text(command, 3)?,
                expect_revision: tokens.single_text(command, "expect-revision")?.ok_or_else(
                    || usage(command, "examples remove needs --expect-revision.", None),
                )?,
            })
        }
        "verify" => {
            tokens.allow(command, &[GLOBAL, CLIENT, VERIFY])?;
            tokens.exactly(command, 1, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            let mut cases: Vec<String> = Vec::new();
            for case in repeated(&tokens, command, "case")? {
                if !cases.contains(&case) {
                    cases.push(case);
                }
            }
            Command::Verify(VerifyArgs {
                command: tokens.positional_text(command, 1)?,
                cases,
                wait: tokens.has("wait"),
            })
        }
        "verify status" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::VerifyStatus {
                verification_id: tokens.positional_text(command, 2)?,
            }
        }
        "repair show" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::RepairShow {
                repair_package_id: tokens.positional_text(command, 2)?,
            }
        }
        "run status" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::RunStatus {
                run_id: tokens.positional_text(command, 2)?,
            }
        }
        "run output" => {
            tokens.allow(command, &[GLOBAL, CLIENT, RUN_OUTPUT])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::RunOutput {
                run_id: tokens.positional_text(command, 2)?,
                after_seq: count(&tokens, command, "after-seq")?,
                follow: tokens.has("follow"),
            }
        }
        "run cancel" => {
            tokens.allow(command, &[GLOBAL, CLIENT, RUN_CANCEL])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            let step = tokens.single_text(command, "step")?;
            let mut items = Vec::new();
            for item in repeated(&tokens, command, "item")? {
                items.push(item.parse::<u16>().map_err(|_| {
                    usage(
                        command,
                        "--item needs an item index, a non-negative integer.",
                        Some(OsStr::new(&item)),
                    )
                })?);
            }
            if step.is_none() && !items.is_empty() {
                return Err(usage(command, "--item needs --step.", None));
            }
            Command::RunCancel {
                run_id: tokens.positional_text(command, 2)?,
                step,
                items,
            }
        }
        "run steps" => {
            tokens.allow(command, &[GLOBAL, CLIENT, RUN_STEPS])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::RunSteps {
                run_id: tokens.positional_text(command, 2)?,
                limit: count(&tokens, command, "limit")?,
                cursor: tokens.single_text(command, "cursor")?,
            }
        }
        "offers" => {
            tokens.allow(command, &[GLOBAL, CLIENT, OFFERS])?;
            tokens.exactly(command, 1, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::Offers {
                run_id: tokens.single_text(command, "run")?,
                limit: count(&tokens, command, "limit")?,
                cursor: tokens.single_text(command, "cursor")?,
            }
        }
        "results" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 1, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::Results {
                run_id: tokens.positional_text(command, 1)?,
            }
        }
        "artifacts" => {
            tokens.allow(command, &[GLOBAL, CLIENT, ARTIFACTS])?;
            let given = tokens.positionals.len().saturating_sub(1);
            tokens.exactly(command, 1, given.clamp(1, 2))?;
            invocation.client = tokens.single_text(command, "client")?;
            let name = if given == 2 {
                Some(tokens.positional_text(command, 2)?)
            } else {
                None
            };
            let output = tokens.single_text(command, "output")?;
            let limit = count(&tokens, command, "limit")?;
            let cursor = tokens.single_text(command, "cursor")?;
            match (&name, output.as_deref()) {
                (Some(_), None) => {
                    return Err(usage(
                        command,
                        "artifacts <run> <name> needs --output <file>.",
                        None,
                    ));
                }
                (None, Some(_)) => {
                    return Err(usage(
                        command,
                        "--output needs the name of an artifact.",
                        Some(OsStr::new("--output")),
                    ));
                }
                (Some(_), Some(_)) if limit.is_some() || cursor.is_some() => {
                    let option = if limit.is_some() {
                        "--limit"
                    } else {
                        "--cursor"
                    };
                    return Err(usage(
                        command,
                        "--limit and --cursor page the listing, not one artifact.",
                        Some(OsStr::new(option)),
                    ));
                }
                (Some(_), Some("-")) if tokens.has("json") => {
                    return Err(usage(
                        command,
                        "--output - writes the artifact's bytes to stdout; --json is a usage error.",
                        Some(OsStr::new("--json")),
                    ));
                }
                _ => {}
            }
            Command::Artifacts(ArtifactsArgs {
                run_id: tokens.positional_text(command, 1)?,
                name,
                output,
                limit,
                cursor,
            })
        }
        "state" => {
            tokens.allow(command, &[GLOBAL, CLIENT, ARTIFACTS])?;
            let given = tokens.positionals.len().saturating_sub(1);
            tokens.exactly(command, 1, given.clamp(1, 2))?;
            invocation.client = tokens.single_text(command, "client")?;
            let path = if given == 2 {
                Some(tokens.positional_text(command, 2)?)
            } else {
                None
            };
            let output = tokens.single_text(command, "output")?;
            let limit = count(&tokens, command, "limit")?;
            let cursor = tokens.single_text(command, "cursor")?;
            match (&path, output.as_deref()) {
                (Some(_), None) => {
                    return Err(usage(
                        command,
                        "state <command> <path> needs --output <file>.",
                        None,
                    ));
                }
                (None, Some(_)) => {
                    return Err(usage(
                        command,
                        "--output needs the path of a routine state file.",
                        Some(OsStr::new("--output")),
                    ));
                }
                (Some(_), Some(_)) if limit.is_some() || cursor.is_some() => {
                    let option = if limit.is_some() {
                        "--limit"
                    } else {
                        "--cursor"
                    };
                    return Err(usage(
                        command,
                        "--limit and --cursor page the listing, not one file.",
                        Some(OsStr::new(option)),
                    ));
                }
                (Some(_), Some("-")) if tokens.has("json") => {
                    return Err(usage(
                        command,
                        "--output - writes the file's bytes to stdout; --json is a usage error.",
                        Some(OsStr::new("--json")),
                    ));
                }
                _ => {}
            }
            Command::State(StateArgs {
                command: tokens.positional_text(command, 1)?,
                path,
                output,
                limit,
                cursor,
            })
        }
        "profile save" => {
            tokens.allow(command, &[GLOBAL, CLIENT, PROFILE_SAVE])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            let expect = tokens.single_text(command, "expect-revision")?.ok_or_else(|| {
                usage(
                    command,
                    "profile save needs --expect-revision; none creates a profile the store doesn't hold.",
                    None,
                )
            })?;
            let expect_revision = if expect == "none" {
                None
            } else {
                Some(revision_number(command, &expect)?)
            };
            Command::ProfileSave(ProfileSaveArgs {
                name: tokens.positional_text(command, 2)?,
                file: required(&tokens, command, "file")?,
                expect_revision,
            })
        }
        "profile delete" => {
            tokens.allow(command, &[GLOBAL, CLIENT, PROFILE_DELETE])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            let expect = required(&tokens, command, "expect-revision")?;
            Command::ProfileDelete {
                name: tokens.positional_text(command, 2)?,
                expect_revision: revision_number(command, &expect)?,
            }
        }
        "request create" => {
            tokens.allow(command, &[GLOBAL, CLIENT, REQUEST_CREATE])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            let written = tokens.positional_text(command, 2)?;
            let kind = ClientRequestKind::ALL
                .iter()
                .copied()
                .find(|kind| kind.as_str() == written)
                .ok_or_else(|| {
                    usage(
                        command,
                        "The kind is profile_save, profile_delete, grant_capability, artifact, state_reset, register_root, retention or secret_import.",
                        Some(OsStr::new(&written)),
                    )
                })?;
            Command::RequestCreate(RequestCreateArgs {
                kind,
                decision_json: required(&tokens, command, "decision-json")?,
            })
        }
        "secret add" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::SecretAdd {
                slot: tokens.positional_text(command, 2)?,
            }
        }
        "secret import" => {
            tokens.allow(command, &[GLOBAL, CLIENT, SECRET_IMPORT])?;
            tokens.exactly(command, 2, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            Command::SecretImport(SecretImportDecision {
                file: required(&tokens, command, "from")?,
                entries: import_entries(&tokens, command)?,
            })
        }
        "request status" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::RequestStatus {
                request_id: tokens.positional_text(command, 2)?,
            }
        }
        "history" => {
            tokens.allow(command, &[GLOBAL, CLIENT, HISTORY])?;
            tokens.exactly(command, 1, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            let mut kinds: Vec<SubjectKind> = Vec::new();
            for option in tokens.options.iter().filter(|o| o.name == "kind") {
                let value = option.value.as_deref().unwrap_or_default();
                let kind = value
                    .to_str()
                    .and_then(|text| SubjectKind::ALL.iter().find(|k| k.as_str() == text))
                    .ok_or_else(|| {
                        usage(
                            command,
                            "--kind is run, proposal, verification or schedule_occurrence.",
                            Some(value),
                        )
                    })?;
                if !kinds.contains(kind) {
                    kinds.push(*kind);
                }
            }
            Command::History(HistoryArgs {
                command: tokens.single_text(command, "command")?,
                kinds,
                limit: count(&tokens, command, "limit")?,
                cursor: tokens.single_text(command, "cursor")?,
            })
        }
        "problems" => {
            tokens.allow(command, &[GLOBAL, CLIENT, PROBLEMS])?;
            tokens.exactly(command, 1, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            let mut kinds: Vec<ProblemKind> = Vec::new();
            for option in tokens.options.iter().filter(|o| o.name == "kind") {
                let value = option.value.as_deref().unwrap_or_default();
                let kind = value
                    .to_str()
                    .and_then(|text| ProblemKind::ALL.iter().find(|k| k.as_str() == text))
                    .ok_or_else(|| {
                        usage(
                            command,
                            "--kind is decision_refused, run_rejected, run_failed or occurrence_blocked.",
                            Some(value),
                        )
                    })?;
                if !kinds.contains(kind) {
                    kinds.push(*kind);
                }
            }
            Command::Problems(ProblemsArgs {
                command: tokens.single_text(command, "command")?,
                kinds,
                all: tokens.has("all"),
                limit: count(&tokens, command, "limit")?,
                cursor: tokens.single_text(command, "cursor")?,
            })
        }
        "problems show" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::ProblemShow {
                problem_id: tokens.positional_text(command, 2)?,
            }
        }
        "schedule list" => {
            tokens.allow(command, &[GLOBAL, CLIENT, SCHEDULE_LIST])?;
            tokens.exactly(command, 2, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::ScheduleList {
                command: tokens.single_text(command, "command")?,
            }
        }
        "schedule show" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::ScheduleShow {
                schedule_id: tokens.positional_text(command, 2)?,
            }
        }
        "root list" | "profile list" | "secret list" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 2, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            match command {
                "root list" => Command::RootList,
                "profile list" => Command::ProfileList,
                _ => Command::SecretList,
            }
        }
        "retention show" => {
            tokens.allow(command, &[GLOBAL, CLIENT, RETENTION_SHOW])?;
            tokens.exactly(command, 2, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::RetentionShow {
                command: tokens.single_text(command, "command")?,
            }
        }
        "profile show" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::ProfileShow {
                name: tokens.positional_text(command, 2)?,
            }
        }
        "new" => {
            tokens.allow(command, &[GLOBAL, CLIENT, NEW])?;
            tokens.exactly(command, 1, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            Command::New(NewArgs {
                root: required(&tokens, command, "root")?,
                path: required(&tokens, command, "path")?,
                file: required(&tokens, command, "file")?,
            })
        }
        "edit" => {
            tokens.allow(command, &[GLOBAL, CLIENT, EDIT])?;
            tokens.exactly(command, 1, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            let file = tokens.single_text(command, "file")?;
            let edits = tokens.single_text(command, "edits")?;
            if file.is_some() == edits.is_some() {
                return Err(usage(
                    command,
                    "edit takes exactly one of --file and --edits.",
                    None,
                ));
            }
            Command::Edit(EditArgs {
                command: tokens.positional_text(command, 1)?,
                file,
                edits,
                expect_revision: required(&tokens, command, "expect-revision")?,
            })
        }
        "adopt" => {
            tokens.allow(command, &[GLOBAL, CLIENT, ADOPT])?;
            tokens.exactly(command, 1, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            let reference = tokens.positional_text(command, 1)?;
            let Some((root, path)) = reference
                .split_once('/')
                .filter(|(root, path)| !root.is_empty() && !path.is_empty())
            else {
                return Err(usage(
                    command,
                    "adopt takes <root>/<path>.",
                    Some(OsStr::new(&reference)),
                ));
            };
            Command::Adopt(AdoptArgs {
                root: root.to_owned(),
                path: path.to_owned(),
                expect_revision: required(&tokens, command, "expect-revision")?,
            })
        }
        "archive" => {
            tokens.allow(command, &[GLOBAL, CLIENT, ARCHIVE])?;
            tokens.exactly(command, 1, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            Command::Archive(ArchiveArgs {
                command: tokens.positional_text(command, 1)?,
                expect_revision: required(&tokens, command, "expect-revision")?,
            })
        }
        "export status" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 2, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::ExportStatus
        }
        "export raycast" => {
            tokens.allow(command, &[GLOBAL, CLIENT, EXPORT_RAYCAST])?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            tokens.exactly(command, 2, 0)?;
            Command::ExportRaycast
        }
        "key record" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 2, 1)?;
            invocation.client = tokens.single_text(command, "client")?;
            let command_id = tokens.positional_text(command, 2)?;
            if !overcoil_catalogue::is_command_id(&command_id) {
                return Err(usage(
                    command,
                    "key record takes a command ID, a lowercase UUID.",
                    Some(OsStr::new(&command_id)),
                ));
            }
            Command::KeyRecord { command_id }
        }
        "client list" => {
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 2, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::ClientList
        }
        "client request-access" => {
            tokens.allow(command, &[GLOBAL, CLIENT, EXPORT_RAYCAST])?;
            tokens.exactly(command, 2, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            invocation.request_id = tokens.single_text(command, "request-id")?;
            Command::ClientRequestAccess
        }
        "client enroll" => {
            tokens.allow(command, &[GLOBAL, CLIENT, ENROLL])?;
            tokens.exactly(command, 2, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            let kind = match tokens.single_text(command, "kind")? {
                Some(text) => Some(
                    [
                        ClientKind::Cli,
                        ClientKind::Mcp,
                        ClientKind::Raycast,
                        ClientKind::StreamDeck,
                    ]
                    .into_iter()
                    .find(|kind| kind.as_str() == text)
                    .ok_or_else(|| {
                        usage(
                            command,
                            "--kind is cli, mcp, raycast or stream_deck.",
                            Some(OsStr::new(&text)),
                        )
                    })?,
                ),
                None => None,
            };
            Command::ClientEnroll(EnrollArgs {
                name: tokens.single_text(command, "name")?,
                kind,
                wait: tokens.has("wait"),
            })
        }
        "doctor" => {
            tokens.allow(command, &[GLOBAL, CLIENT, DOCTOR])?;
            tokens.exactly(command, 1, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            let mut probes: Vec<String> = Vec::new();
            for option in tokens.options.iter().filter(|o| o.name == "probe") {
                let value = option.value.as_deref().unwrap_or_default();
                let Some(check) = value.to_str() else {
                    return Err(usage(
                        command,
                        "--probe needs UTF-8 text.",
                        Some(OsStr::new(&option.written)),
                    ));
                };
                if probes.iter().any(|named| named == check) {
                    return Err(usage(
                        command,
                        format!("--probe names {check} twice."),
                        Some(OsStr::new(&option.written)),
                    ));
                }
                probes.push(check.to_owned());
            }
            Command::Doctor { probes }
        }
        "log" => {
            tokens.allow(command, &[GLOBAL, CLIENT, LOG])?;
            tokens.exactly(command, 1, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            let mut events: Vec<LogEvent> = Vec::new();
            for option in tokens.options.iter().filter(|o| o.name == "event") {
                let value = option.value.as_deref().unwrap_or_default();
                let event = value
                    .to_str()
                    .and_then(|text| LogEvent::ALL.iter().find(|e| e.as_str() == text))
                    .ok_or_else(|| {
                        usage(
                            command,
                            "--event is an event of the runtime log, such as runtime_started or problem_recorded.",
                            Some(value),
                        )
                    })?;
                if !events.contains(event) {
                    events.push(*event);
                }
            }
            let level = match tokens.single_text(command, "level")? {
                Some(text) => Some(
                    LogLevel::ALL
                        .iter()
                        .copied()
                        .find(|level| level.as_str() == text)
                        .ok_or_else(|| {
                            usage(
                                command,
                                "--level is info, warning or error.",
                                Some(OsStr::new(&text)),
                            )
                        })?,
                ),
                None => None,
            };
            let since = tokens.single_text(command, "since")?;
            if let Some(text) = &since
                && overcoil_protocol::time::parse_time(text).is_none()
            {
                return Err(usage(
                    command,
                    "--since is a time such as 2026-09-15T08:40:00Z.",
                    Some(OsStr::new(text)),
                ));
            }
            Command::Log(LogArgs {
                lines: count(&tokens, command, "lines")?,
                level,
                events,
                since,
            })
        }
        "mcp" => {
            if tokens.has("json") {
                return Err(usage(
                    command,
                    "mcp speaks MCP on stdout; --json is a usage error.",
                    Some(OsStr::new("--json")),
                ));
            }
            tokens.allow(command, &[GLOBAL, CLIENT])?;
            tokens.exactly(command, 1, 0)?;
            invocation.client = tokens.single_text(command, "client")?;
            Command::Mcp
        }
        _ => {
            if tokens.has("json") {
                return Err(usage(
                    "serve",
                    "serve writes no JSON; --json is a usage error.",
                    Some(OsStr::new("--json")),
                ));
            }
            tokens.allow("serve", &[GLOBAL, SERVE])?;
            tokens.exactly("serve", 1, 0)?;
            let mut roots = Vec::new();
            for option in tokens.options.iter().filter(|o| o.name == "root") {
                let value = option.value.as_deref().unwrap_or_default();
                let bytes = value.as_bytes();
                let Some(at) = bytes.iter().position(|b| *b == b'=') else {
                    return Err(usage(
                        "serve",
                        "--root takes <name>=<dir>.",
                        Some(OsStr::new(&option.written)),
                    ));
                };
                let name = std::str::from_utf8(&bytes[..at]).map_err(|_| {
                    usage(
                        "serve",
                        "A root name is UTF-8 text.",
                        Some(OsStr::new(&option.written)),
                    )
                })?;
                roots.push((
                    name.to_owned(),
                    PathBuf::from(OsStr::from_bytes(&bytes[at + 1..])),
                ));
            }
            Command::Serve(ServeArgs {
                support: tokens.single("serve", "support")?.map(PathBuf::from),
                roots,
                bash_dir: tokens.single("serve", "bash-dir")?.map(PathBuf::from),
                keychain: tokens.single("serve", "keychain")?.map(PathBuf::from),
            })
        }
    };
    Ok(invocation)
}

/// A single-value option the command can't do without.
fn required(tokens: &Tokens, command: &'static str, name: &str) -> Result<String, Usage> {
    tokens
        .single_text(command, name)?
        .ok_or_else(|| usage(command, format!("{command} needs --{name}."), None))
}

/// A single-value option holding a non-negative integer.
fn count(tokens: &Tokens, command: &'static str, name: &str) -> Result<Option<u64>, Usage> {
    match tokens.single_text(command, name)? {
        Some(text) => text.parse::<u64>().map(Some).map_err(|_| {
            usage(
                command,
                format!("--{name} needs a non-negative integer."),
                Some(OsStr::new(&text)),
            )
        }),
        None => Ok(None),
    }
}

/// Every value of a repeatable option, as text, in the order given.
fn repeated(tokens: &Tokens, command: &'static str, name: &str) -> Result<Vec<String>, Usage> {
    tokens
        .options
        .iter()
        .filter(|option| option.name == name)
        .map(|option| {
            let value = option.value.as_deref().unwrap_or_default();
            value.to_str().map(str::to_owned).ok_or_else(|| {
                usage(
                    command,
                    format!("--{name} needs UTF-8 text."),
                    Some(OsStr::new(&option.written)),
                )
            })
        })
        .collect()
}

fn names<'a>(values: impl Iterator<Item = &'a str>) -> String {
    values.collect::<Vec<_>>().join(", ")
}

fn schema(tokens: &Tokens, command: &'static str) -> Result<Option<u32>, Usage> {
    match tokens.single_text(command, "schema")? {
        Some(text) => text.parse::<u32>().map(Some).map_err(|_| {
            usage(
                command,
                "--schema needs a positive integer.",
                Some(OsStr::new(&text)),
            )
        }),
        None => Ok(None),
    }
}

/// Every `--param`, split at the first `=`, with a duplicate name refused.
fn params(tokens: &Tokens, command: &'static str) -> Result<Vec<ParamArg>, Usage> {
    let mut params: Vec<ParamArg> = Vec::new();
    for option in tokens.options.iter().filter(|o| o.name == "param") {
        let value = option.value.as_deref().unwrap_or_default();
        let bytes = value.as_bytes();
        let Some(at) = bytes.iter().position(|b| *b == b'=') else {
            return Err(usage(
                command,
                "--param takes <name>=<value>.",
                Some(OsStr::new(&option.written)),
            ));
        };
        let name = std::str::from_utf8(&bytes[..at])
            .map_err(|_| {
                usage(
                    command,
                    "A parameter name is UTF-8 text.",
                    Some(OsStr::new(&option.written)),
                )
            })?
            .to_owned();
        if params.iter().any(|param| param.name == name) {
            return Err(usage(
                command,
                format!("The input {name} is given twice."),
                Some(OsStr::new(&option.written)),
            ));
        }
        let value = match std::str::from_utf8(&bytes[at + 1..]) {
            Ok(text) => ParamValue::Text(text.to_owned()),
            Err(_) => ParamValue::NotUtf8,
        };
        params.push(ParamArg {
            name,
            value,
            written: option.written.clone(),
        });
    }
    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn options_may_precede_or_follow_positionals_and_stop_at_a_double_dash() {
        let parsed = parse(&argv(&[
            "--json",
            "check",
            "a.md",
            "--schema=1",
            "--",
            "--b.md",
        ]))
        .unwrap();
        assert!(parsed.json);
        assert_eq!(parsed.schema, Some(1));
        assert_eq!(
            parsed.command,
            Command::Check {
                paths: vec!["a.md".to_owned(), "--b.md".to_owned()],
                examples: None,
            }
        );
        assert_eq!(
            parse(&argv(&["check", "a.md", "--examples", "a.examples"]))
                .unwrap()
                .command,
            Command::Check {
                paths: vec!["a.md".to_owned()],
                examples: Some("a.examples".to_owned()),
            }
        );
        assert!(json_mode(&argv(&["check", "--json", "x"])));
        assert!(!json_mode(&argv(&["check", "--", "--json"])));
    }

    #[test]
    fn subcommand_names_win_after_run() {
        let parsed = parse(&argv(&["run", "status", "run_x"])).unwrap();
        assert_eq!(
            parsed.command,
            Command::RunStatus {
                run_id: "run_x".to_owned()
            }
        );
        let parsed = parse(&argv(&["run", "output", "run_x", "--after-seq", "3"])).unwrap();
        assert_eq!(
            parsed.command,
            Command::RunOutput {
                run_id: "run_x".to_owned(),
                after_seq: Some(3),
                follow: false,
            }
        );
        assert_eq!(
            parse(&argv(&["run", "cancel", "run_x"])).unwrap().command,
            Command::RunCancel {
                run_id: "run_x".to_owned(),
                step: None,
                items: Vec::new(),
            }
        );
        assert_eq!(
            parse(&argv(&[
                "run", "cancel", "run_x", "--step", "fix", "--item", "2", "--item", "0"
            ]))
            .unwrap()
            .command,
            Command::RunCancel {
                run_id: "run_x".to_owned(),
                step: Some("fix".to_owned()),
                items: vec![2, 0],
            }
        );
        assert_eq!(
            parse(&argv(&["run", "steps", "run_x", "--limit", "5"]))
                .unwrap()
                .command,
            Command::RunSteps {
                run_id: "run_x".to_owned(),
                limit: Some(5),
                cursor: None,
            }
        );
        assert_eq!(
            parse(&argv(&["offers", "--run", "run_x", "--limit", "5"]))
                .unwrap()
                .command,
            Command::Offers {
                run_id: Some("run_x".to_owned()),
                limit: Some(5),
                cursor: None,
            }
        );
        assert_eq!(
            parse(&argv(&["offers"])).unwrap().command,
            Command::Offers {
                run_id: None,
                limit: None,
                cursor: None,
            }
        );
        assert_eq!(
            parse(&argv(&["results", "run_x"])).unwrap().command,
            Command::Results {
                run_id: "run_x".to_owned()
            }
        );
        // A command named `cancel` is named by its ID or `root/name` form instead.
        let Command::Run(run) = parse(&argv(&["run", "fixtures/cancel"])).unwrap().command else {
            panic!("a run");
        };
        assert_eq!(run.command, "fixtures/cancel");
    }

    #[test]
    fn history_collects_its_filters_and_page() {
        let parsed = parse(&argv(&[
            "history",
            "--command",
            "fixtures/base",
            "--kind",
            "run",
            "--kind=proposal",
            "--kind",
            "run",
            "--limit",
            "5",
            "--cursor",
            "c1",
        ]))
        .unwrap();
        assert_eq!(parsed.command.name(), "history");
        assert_eq!(
            parsed.command,
            Command::History(HistoryArgs {
                command: Some("fixtures/base".to_owned()),
                kinds: vec![SubjectKind::Run, SubjectKind::Proposal],
                limit: Some(5),
                cursor: Some("c1".to_owned()),
            })
        );
        assert_eq!(
            parse(&argv(&["history"])).unwrap().command,
            Command::History(HistoryArgs {
                command: None,
                kinds: Vec::new(),
                limit: None,
                cursor: None,
            })
        );
    }

    #[test]
    fn problems_collect_their_filters_and_page_and_show_takes_one_problem() {
        let parsed = parse(&argv(&[
            "problems",
            "--command",
            "fixtures/base",
            "--kind",
            "run_failed",
            "--kind=decision_refused",
            "--kind",
            "run_failed",
            "--all",
            "--limit",
            "5",
            "--cursor",
            "c1",
        ]))
        .unwrap();
        assert_eq!(parsed.command.name(), "problems");
        assert_eq!(
            parsed.command,
            Command::Problems(ProblemsArgs {
                command: Some("fixtures/base".to_owned()),
                kinds: vec![ProblemKind::RunFailed, ProblemKind::DecisionRefused],
                all: true,
                limit: Some(5),
                cursor: Some("c1".to_owned()),
            })
        );
        assert_eq!(
            parse(&argv(&["problems"])).unwrap().command,
            Command::Problems(ProblemsArgs {
                command: None,
                kinds: Vec::new(),
                all: false,
                limit: None,
                cursor: None,
            })
        );
        // Every kind `problem.list` takes is a --kind value.
        for kind in ProblemKind::ALL {
            assert_eq!(
                parse(&argv(&["problems", "--kind", kind.as_str()]))
                    .unwrap()
                    .command,
                Command::Problems(ProblemsArgs {
                    command: None,
                    kinds: vec![*kind],
                    all: false,
                    limit: None,
                    cursor: None,
                })
            );
        }
        let shown = parse(&argv(&["problems", "show", "prb_x", "--client", "agent"])).unwrap();
        assert_eq!(shown.command.name(), "problems show");
        assert_eq!(
            shown.command,
            Command::ProblemShow {
                problem_id: "prb_x".to_owned()
            }
        );
        assert_eq!(shown.client.as_deref(), Some("agent"));
    }

    #[test]
    fn root_and_profile_take_their_subcommands() {
        assert_eq!(
            parse(&argv(&["root", "list"])).unwrap().command,
            Command::RootList
        );
        assert_eq!(
            parse(&argv(&["profile", "list", "--client", "c"]))
                .unwrap()
                .command,
            Command::ProfileList
        );
        assert_eq!(
            parse(&argv(&["profile", "show", "agent-cli"]))
                .unwrap()
                .command,
            Command::ProfileShow {
                name: "agent-cli".to_owned()
            }
        );
        assert_eq!(
            parse(&argv(&["secret", "list", "--client", "c"]))
                .unwrap()
                .command,
            Command::SecretList
        );
        assert_eq!(
            parse(&argv(&["retention", "show", "--command", "base"]))
                .unwrap()
                .command,
            Command::RetentionShow {
                command: Some("base".to_owned())
            }
        );
        assert_eq!(
            parse(&argv(&["retention", "show"])).unwrap().command,
            Command::RetentionShow { command: None }
        );
        assert_eq!(
            parse(&argv(&["export", "status"])).unwrap().command,
            Command::ExportStatus
        );
        let parsed = parse(&argv(&["export", "raycast", "--request-id", "r"])).unwrap();
        assert_eq!(parsed.request_id.as_deref(), Some("r"));
        assert_eq!(parsed.command, Command::ExportRaycast);
    }

    #[test]
    fn profile_changes_requests_and_state_take_their_arguments() {
        let parsed = parse(&argv(&[
            "profile",
            "save",
            "tools",
            "--file",
            "-",
            "--expect-revision",
            "none",
            "--request-id",
            "s",
        ]))
        .unwrap();
        assert_eq!(parsed.request_id.as_deref(), Some("s"));
        assert_eq!(
            parsed.command,
            Command::ProfileSave(ProfileSaveArgs {
                name: "tools".to_owned(),
                file: "-".to_owned(),
                expect_revision: None,
            })
        );
        assert_eq!(
            parse(&argv(&[
                "profile",
                "save",
                "tools",
                "--file",
                "p.json",
                "--expect-revision",
                "3"
            ]))
            .unwrap()
            .command,
            Command::ProfileSave(ProfileSaveArgs {
                name: "tools".to_owned(),
                file: "p.json".to_owned(),
                expect_revision: Some(3),
            })
        );
        assert_eq!(
            parse(&argv(&[
                "profile",
                "delete",
                "tools",
                "--expect-revision",
                "2"
            ]))
            .unwrap()
            .command,
            Command::ProfileDelete {
                name: "tools".to_owned(),
                expect_revision: 2,
            }
        );
        assert_eq!(
            parse(&argv(&[
                "request",
                "create",
                "state_reset",
                "--decision-json",
                "d.json"
            ]))
            .unwrap()
            .command,
            Command::RequestCreate(RequestCreateArgs {
                kind: ClientRequestKind::StateReset,
                decision_json: "d.json".to_owned(),
            })
        );
        assert_eq!(
            parse(&argv(&["request", "status", "req_x"]))
                .unwrap()
                .command,
            Command::RequestStatus {
                request_id: "req_x".to_owned()
            }
        );
        assert_eq!(
            parse(&argv(&["secret", "add", "fake_slot"]))
                .unwrap()
                .command,
            Command::SecretAdd {
                slot: "fake_slot".to_owned()
            }
        );
        let import = parse(&argv(&[
            "secret",
            "import",
            "--from",
            "~/keys.env",
            "--key",
            "A",
            "--slot",
            "fake_a",
            "--whole-file",
            "--slot",
            "fake_whole",
            "--request-id",
            "r1",
        ]))
        .unwrap();
        assert_eq!(import.request_id.as_deref(), Some("r1"));
        assert_eq!(
            import.command,
            Command::SecretImport(SecretImportDecision {
                file: "~/keys.env".to_owned(),
                entries: vec![
                    SecretImportEntry::key("fake_a", "A"),
                    SecretImportEntry::whole_file("fake_whole"),
                ],
            })
        );
        assert_eq!(
            parse(&argv(&["state", "keeper", "--limit", "5"]))
                .unwrap()
                .command,
            Command::State(StateArgs {
                command: "keeper".to_owned(),
                path: None,
                output: None,
                limit: Some(5),
                cursor: None,
            })
        );
        assert_eq!(
            parse(&argv(&["state", "keeper", "seen", "--output", "out"]))
                .unwrap()
                .command,
            Command::State(StateArgs {
                command: "keeper".to_owned(),
                path: Some("seen".to_owned()),
                output: Some("out".to_owned()),
                limit: None,
                cursor: None,
            })
        );
        for refused in [
            &["profile", "save", "tools", "--file", "p.json"][..],
            &["profile", "save", "tools", "--expect-revision", "none"],
            &["profile", "delete", "tools", "--expect-revision", "none"],
            &["profile", "edit", "tools"],
            &["request", "create", "approve", "--decision-json", "d.json"],
            &["request", "create", "state_reset"],
            &["request", "decide", "req_x"],
            &["state", "keeper", "seen"],
            &["state", "keeper", "--output", "out"],
            &["state", "keeper", "seen", "--output", "-", "--json"],
        ] {
            assert!(parse(&argv(refused)).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn the_read_commands_refuse_what_they_do_not_take() {
        let cases: &[(&[&str], Option<&str>)] = &[
            (&["run", "cancel"], None),
            (&["run", "cancel", "a", "--item", "0"], None),
            (
                &["run", "cancel", "a", "--step", "s", "--item", "x"],
                Some("x"),
            ),
            (
                &["run", "cancel", "a", "--step", "s", "--step", "t"],
                Some("--step"),
            ),
            (&["run", "steps"], None),
            (&["run", "steps", "a", "--wait"], Some("--wait")),
            (&["offers", "a"], Some("a")),
            (&["offers", "--step", "s"], Some("--step")),
            (&["run", "cancel", "a", "b"], Some("b")),
            (&["run", "cancel", "a", "--wait"], Some("--wait")),
            (
                &["run", "cancel", "a", "--request-id", "r"],
                Some("--request-id"),
            ),
            (&["results"], None),
            (&["results", "a", "b"], Some("b")),
            (&["results", "a", "--follow"], Some("--follow")),
            (&["artifacts"], None),
            (&["artifacts", "a", "b", "c"], Some("c")),
            (&["artifacts", "a", "b"], None),
            (&["artifacts", "a", "--output", "f"], Some("--output")),
            (
                &["artifacts", "a", "b", "--output", "f", "--limit", "2"],
                Some("--limit"),
            ),
            (
                &["artifacts", "a", "b", "--output", "f", "--cursor", "c"],
                Some("--cursor"),
            ),
            (
                &["artifacts", "a", "b", "--output", "-", "--json"],
                Some("--json"),
            ),
            (&["artifacts", "a", "--limit", "x"], Some("x")),
            (&["artifacts", "a", "--follow"], Some("--follow")),
            (&["history", "x"], Some("x")),
            (&["history", "--kind", "runs"], Some("runs")),
            (&["history", "--limit", "many"], Some("many")),
            (&["history", "--limit", "-1"], Some("-1")),
            (
                &["history", "--limit", "1", "--limit", "2"],
                Some("--limit"),
            ),
            (
                &["history", "--cursor", "a", "--cursor", "b"],
                Some("--cursor"),
            ),
            (
                &["history", "--command", "a", "--command", "b"],
                Some("--command"),
            ),
            (&["history", "--request-id", "r"], Some("--request-id")),
            (&["history", "--state", "x"], Some("--state")),
            (&["problems", "x"], Some("x")),
            (&["problems", "--kind", "failed"], Some("failed")),
            (&["problems", "--kind", "run"], Some("run")),
            (&["problems", "--state", "open"], Some("--state")),
            (&["problems", "--limit", "many"], Some("many")),
            (
                &["problems", "--command", "a", "--command", "b"],
                Some("--command"),
            ),
            (&["problems", "--request-id", "r"], Some("--request-id")),
            (&["problems", "show"], None),
            (&["problems", "show", "a", "b"], Some("b")),
            (&["problems", "show", "a", "--all"], Some("--all")),
            (
                &["problems", "show", "a", "--kind", "run_failed"],
                Some("--kind"),
            ),
            (&["history", "--all"], Some("--all")),
            (&["root"], None),
            (&["root", "add", "/tmp"], Some("add")),
            (&["root", "list", "extra"], Some("extra")),
            (&["root", "list", "--limit", "1"], Some("--limit")),
            (&["profile"], None),
            (&["profile", "edit", "x"], Some("edit")),
            (&["profile", "list", "x"], Some("x")),
            (&["profile", "show"], None),
            (&["profile", "show", "a", "b"], Some("b")),
            (&["secret"], None),
            (&["secret", "remove", "fake_slot"], Some("remove")),
            (&["secret", "add", "fake_slot", "extra"], Some("extra")),
            (&["secret", "list", "x"], Some("x")),
            (&["retention"], None),
            (&["retention", "set"], Some("set")),
            (&["retention", "show", "x"], Some("x")),
            (&["retention", "show", "--limit", "1"], Some("--limit")),
            (&["export"], None),
            (&["export", "all"], Some("all")),
            (&["export", "status", "x"], Some("x")),
            (&["export", "raycast", "a"], Some("a")),
            (&["export", "raycast", "--none"], Some("--none")),
            (&["key"], None),
            (&["key", "remove", "x"], Some("remove")),
            (&["key", "record"], None),
            (&["key", "record", "personal/hello"], Some("personal/hello")),
            (
                &["key", "record", "3F9C2A71-5B6E-4D08-9A1C-7E2F4B8D6C05"],
                Some("3F9C2A71-5B6E-4D08-9A1C-7E2F4B8D6C05"),
            ),
            (
                &["key", "record", "3f9c2a71-5b6e-4d08-9a1c-7e2f4b8d6c05", "x"],
                Some("x"),
            ),
            (
                &["client", "enroll", "--kind", "stream-deck"],
                Some("stream-deck"),
            ),
        ];
        for (words, argument) in cases {
            let error = parse(&argv(words)).unwrap_err();
            assert_eq!(error.argument.as_deref(), *argument, "{words:?}: {error:?}");
        }
    }

    #[test]
    fn key_record_takes_one_command_id_and_client_enroll_the_stream_deck_kind() {
        assert_eq!(
            parse(&argv(&[
                "key",
                "record",
                "3f9c2a71-5b6e-4d08-9a1c-7e2f4b8d6c05"
            ]))
            .unwrap()
            .command,
            Command::KeyRecord {
                command_id: "3f9c2a71-5b6e-4d08-9a1c-7e2f4b8d6c05".to_owned()
            }
        );
        assert_eq!(
            parse(&argv(&["client", "enroll", "--kind", "stream_deck"]))
                .unwrap()
                .command,
            Command::ClientEnroll(EnrollArgs {
                name: None,
                kind: Some(ClientKind::StreamDeck),
                wait: false,
            })
        );
    }

    #[test]
    fn artifacts_lists_a_page_or_writes_one_artifact() {
        assert_eq!(
            parse(&argv(&[
                "artifacts",
                "run_x",
                "--limit",
                "5",
                "--cursor",
                "c"
            ]))
            .unwrap()
            .command,
            Command::Artifacts(ArtifactsArgs {
                run_id: "run_x".to_owned(),
                name: None,
                output: None,
                limit: Some(5),
                cursor: Some("c".to_owned()),
            })
        );
        let parsed = parse(&argv(&["artifacts", "run_x", "out/a.txt", "--output", "-"])).unwrap();
        assert_eq!(parsed.command.name(), "artifacts");
        assert_eq!(
            parsed.command,
            Command::Artifacts(ArtifactsArgs {
                run_id: "run_x".to_owned(),
                name: Some("out/a.txt".to_owned()),
                output: Some("-".to_owned()),
                limit: None,
                cursor: None,
            })
        );
        assert!(
            parse(&argv(&[
                "artifacts",
                "run_x",
                "a",
                "--output",
                "f",
                "--json"
            ]))
            .is_ok(),
            "a file output takes --json"
        );
    }

    #[test]
    fn run_collects_its_inputs() {
        let parsed = parse(&argv(&[
            "run",
            "hello",
            "--param",
            "a=1=2",
            "--param=b=",
            "--inputs-json",
            "-",
            "--wait",
            "--request-id",
            "r",
        ]))
        .unwrap();
        assert_eq!(parsed.request_id.as_deref(), Some("r"));
        let Command::Run(run) = parsed.command else {
            panic!("a run");
        };
        assert_eq!(run.command, "hello");
        assert_eq!(run.params[0].name, "a");
        assert_eq!(run.params[0].value, ParamValue::Text("1=2".to_owned()));
        assert_eq!(run.params[1].value, ParamValue::Text(String::new()));
        assert_eq!(run.inputs_json.as_deref(), Some("-"));
        assert!(run.wait);
    }

    #[test]
    fn run_takes_open_or_show_but_not_both() {
        for (flag, open, show) in [("--open", true, false), ("--show", false, true)] {
            let Command::Run(run) = parse(&argv(&["run", "hello", flag])).unwrap().command else {
                panic!("a run");
            };
            assert_eq!((run.open, run.show), (open, show), "{flag}");
        }
        let both = parse(&argv(&["run", "hello", "--open", "--show"])).unwrap_err();
        assert_eq!(both.command, "run");
        assert_eq!(both.argument.as_deref(), Some("--show"));
        let elsewhere = parse(&argv(&["preview", "hello", "--show"])).unwrap_err();
        assert_eq!(elsewhere.argument.as_deref(), Some("--show"));
    }

    #[test]
    fn preview_takes_the_inputs_of_run_and_nothing_else() {
        let parsed = parse(&argv(&[
            "preview",
            "hello",
            "--param",
            "a=1",
            "--inputs-json",
            "-",
            "--client",
            "c",
        ]))
        .unwrap();
        assert_eq!(parsed.client.as_deref(), Some("c"));
        assert_eq!(parsed.request_id, None);
        assert_eq!(
            parsed.command,
            Command::Preview(PreviewArgs {
                command: "hello".to_owned(),
                params: vec![ParamArg {
                    name: "a".to_owned(),
                    value: ParamValue::Text("1".to_owned()),
                    written: "--param".to_owned(),
                }],
                inputs_json: Some("-".to_owned()),
            })
        );
        assert_eq!(parsed.command.name(), "preview");
        let twice =
            parse(&argv(&["preview", "x", "--param", "a=1", "--param", "a=2"])).unwrap_err();
        assert_eq!(twice.command, "preview");
    }

    #[test]
    fn usage_errors_name_the_argument() {
        let cases: &[(&[&str], Option<&str>)] = &[
            (&["run", "x", "--parm", "a=b"], Some("--parm")),
            (&["preview", "x", "--wait"], Some("--wait")),
            (&["preview", "x", "--request-id", "r"], Some("--request-id")),
            (&["preview"], None),
            (&["preview", "x", "y"], Some("y")),
            (&["run", "x", "--param"], Some("--param")),
            (&["run", "x", "--json=1"], Some("--json=1")),
            (
                &["run", "x", "--client", "a", "--client", "b"],
                Some("--client"),
            ),
            (&["check", "a.md", "--wait"], Some("--wait")),
            (&["check", "a.md", "b.md", "--examples", "d"], None),
            (&["check", "--examples", "d"], None),
            (&["run", "x", "extra"], Some("extra")),
            (&["run", "x", "--", "extra"], Some("extra")),
            (&["run"], None),
            (&["check"], None),
            (&[], None),
            (&["frobnicate"], Some("frobnicate")),
            (&["run", "x", "--param", "a"], Some("--param")),
            (
                &["run", "x", "--param", "a=1", "--param", "a=2"],
                Some("--param"),
            ),
            (
                &["run", "status", "r", "--request-id", "x"],
                Some("--request-id"),
            ),
            (&["serve", "--json"], Some("--json")),
            (&["mcp", "--json"], Some("--json")),
            (&["mcp", "extra"], Some("extra")),
            (&["mcp", "--root", "a=b"], Some("--root")),
            (&["serve", "--root", "noequals"], Some("--root")),
            (&["run", "x", "-x"], Some("-x")),
        ];
        for (words, argument) in cases {
            let error = parse(&argv(words)).unwrap_err();
            assert_eq!(error.argument.as_deref(), *argument, "{words:?}: {error:?}");
        }
    }

    #[test]
    fn mcp_takes_the_client_and_nothing_else() {
        let parsed = parse(&argv(&["mcp", "--client", "agent"])).unwrap();
        assert_eq!(parsed.command, Command::Mcp);
        assert_eq!(parsed.client.as_deref(), Some("agent"));
        assert_eq!(parse(&argv(&["mcp"])).unwrap().client, None);
    }

    #[test]
    fn serve_takes_a_keychain_file_in_a_debug_build_only() {
        let parsed = parse(&argv(&["serve", "--keychain", "/tmp/test.keychain"]));
        if cfg!(debug_assertions) {
            let Command::Serve(serve) = parsed.unwrap().command else {
                panic!("not serve");
            };
            assert_eq!(serve.keychain, Some(PathBuf::from("/tmp/test.keychain")));
        } else {
            assert_eq!(parsed.unwrap_err().argument.as_deref(), Some("--keychain"));
        }
        let Command::Serve(serve) = parse(&argv(&["serve"])).unwrap().command else {
            panic!("not serve");
        };
        assert_eq!(serve.keychain, None);
    }

    #[test]
    fn the_write_commands_take_their_options() {
        let parsed = parse(&argv(&[
            "new",
            "--root",
            "personal",
            "--path",
            "a/b.md",
            "--file",
            "-",
            "--request-id",
            "r",
        ]))
        .unwrap();
        assert_eq!(parsed.request_id.as_deref(), Some("r"));
        assert_eq!(
            parsed.command,
            Command::New(NewArgs {
                root: "personal".to_owned(),
                path: "a/b.md".to_owned(),
                file: "-".to_owned(),
            })
        );
        let parsed = parse(&argv(&[
            "edit",
            "personal/b",
            "--file",
            "b.md",
            "--expect-revision",
            "abc",
        ]))
        .unwrap();
        assert_eq!(
            parsed.command,
            Command::Edit(EditArgs {
                command: "personal/b".to_owned(),
                file: Some("b.md".to_owned()),
                edits: None,
                expect_revision: "abc".to_owned(),
            })
        );
        let parsed = parse(&argv(&[
            "edit",
            "personal/b",
            "--edits",
            "-",
            "--expect-revision",
            "abc",
        ]))
        .unwrap();
        assert_eq!(
            parsed.command,
            Command::Edit(EditArgs {
                command: "personal/b".to_owned(),
                file: None,
                edits: Some("-".to_owned()),
                expect_revision: "abc".to_owned(),
            })
        );
        // Exactly one of the whole content and the edits.
        for both_or_neither in [
            &["edit", "personal/b", "--expect-revision", "abc"][..],
            &[
                "edit",
                "personal/b",
                "--file",
                "b.md",
                "--edits",
                "e.json",
                "--expect-revision",
                "abc",
            ][..],
        ] {
            assert!(
                parse(&argv(both_or_neither)).is_err(),
                "{both_or_neither:?}"
            );
        }
        // The root is the text before the first `/`; the rest is the path inside it.
        let parsed = parse(&argv(&[
            "adopt",
            "personal/a/b.md",
            "--expect-revision=abc",
        ]))
        .unwrap();
        assert_eq!(
            parsed.command,
            Command::Adopt(AdoptArgs {
                root: "personal".to_owned(),
                path: "a/b.md".to_owned(),
                expect_revision: "abc".to_owned(),
            })
        );
        assert_eq!(parsed.command.name(), "adopt");
        let parsed = parse(&argv(&[
            "examples",
            "put",
            "probe",
            "known",
            "--dir",
            "cases/known",
            "--expect-revision",
            "none",
        ]))
        .unwrap();
        assert_eq!(
            parsed.command,
            Command::ExamplePut(ExamplePutArgs {
                command: "probe".to_owned(),
                case: "known".to_owned(),
                dir: "cases/known".to_owned(),
                expect_revision: None,
            })
        );
        assert_eq!(parsed.command.name(), "examples put");
        let parsed = parse(&argv(&[
            "verify", "probe", "--case", "a", "--case", "a", "--wait",
        ]))
        .unwrap();
        assert_eq!(
            parsed.command,
            Command::Verify(VerifyArgs {
                command: "probe".to_owned(),
                cases: vec!["a".to_owned()],
                wait: true,
            })
        );
        assert_eq!(
            parse(&argv(&["verify", "status", "ver_x"]))
                .unwrap()
                .command,
            Command::VerifyStatus {
                verification_id: "ver_x".to_owned()
            }
        );
        assert_eq!(
            parse(&argv(&["examples", "probe"])).unwrap().command,
            Command::Examples {
                command: "probe".to_owned()
            }
        );
        for bad in [
            &["examples", "put", "probe", "known", "--dir", "d"][..],
            &["examples", "remove", "probe", "known"][..],
            &["examples", "probe", "--wait"][..],
            &["verify", "status", "ver_x", "--case", "a"][..],
        ] {
            assert!(parse(&argv(bad)).is_err(), "{bad:?}");
        }
        let parsed = parse(&argv(&["repair", "run_x", "--note-file", "-"])).unwrap();
        assert_eq!(
            parsed.command,
            Command::Repair(RepairArgs {
                run_id: "run_x".to_owned(),
                note_file: Some("-".to_owned()),
            })
        );
        let parsed = parse(&argv(&["repair", "show", "rpk_x"])).unwrap();
        assert_eq!(
            parsed.command,
            Command::RepairShow {
                repair_package_id: "rpk_x".to_owned()
            }
        );
        assert_eq!(parsed.command.name(), "repair show");
        for (args, argument) in [
            (&["repair"][..], None),
            (&["repair", "a", "b"][..], Some("b")),
            (&["repair", "show"][..], None),
            (
                &["repair", "show", "p", "--note-file", "f"][..],
                Some("--note-file"),
            ),
        ] {
            let error = parse(&argv(args)).unwrap_err();
            assert_eq!(error.argument.as_deref(), argument, "{args:?}");
        }
        let parsed = parse(&argv(&[
            "archive",
            "personal/b",
            "--expect-revision",
            "abc",
            "--request-id",
            "r",
        ]))
        .unwrap();
        assert_eq!(parsed.request_id.as_deref(), Some("r"));
        assert_eq!(
            parsed.command,
            Command::Archive(ArchiveArgs {
                command: "personal/b".to_owned(),
                expect_revision: "abc".to_owned(),
            })
        );
        assert_eq!(parsed.command.name(), "archive");
        let cases: &[(&[&str], Option<&str>)] = &[
            (&["archive", "x"], None),
            (&["archive", "--expect-revision", "a"], None),
            (
                &["archive", "x", "--expect-revision", "a", "--file", "f"],
                Some("--file"),
            ),
            (&["new", "--root", "r", "--path", "p.md"], None),
            (
                &["new", "--root", "r", "--path", "p.md", "--file", "f", "x"],
                Some("x"),
            ),
            (
                &[
                    "new", "--root", "r", "--root", "s", "--path", "p.md", "--file", "f",
                ],
                Some("--root"),
            ),
            (&["edit", "x", "--file", "f"], None),
            (&["edit", "--file", "f", "--expect-revision", "a"], None),
            (
                &[
                    "edit",
                    "x",
                    "--file",
                    "f",
                    "--expect-revision",
                    "a",
                    "--wait",
                ],
                Some("--wait"),
            ),
            (
                &["adopt", "noslash", "--expect-revision", "a"],
                Some("noslash"),
            ),
            (&["adopt", "/p.md", "--expect-revision", "a"], Some("/p.md")),
            (&["adopt", "r/p.md"], None),
            (
                &["adopt", "r/p.md", "--expect-revision", "a", "--file", "f"],
                Some("--file"),
            ),
        ];
        for (words, argument) in cases {
            let error = parse(&argv(words)).unwrap_err();
            assert_eq!(error.argument.as_deref(), *argument, "{words:?}: {error:?}");
        }
    }

    #[test]
    fn a_param_value_keeps_bytes_that_are_not_utf8() {
        let mut argv = argv(&["run", "x", "--param"]);
        argv.push(OsString::from_vec(b"name=\xff".to_vec()));
        let Command::Run(run) = parse(&argv).unwrap().command else {
            panic!("a run");
        };
        assert_eq!(run.params[0].value, ParamValue::NotUtf8);
    }

    #[test]
    fn help_and_version_are_commands_of_their_own() {
        assert_eq!(parse(&argv(&["run", "-h"])).unwrap().command, Command::Help);
        assert_eq!(
            parse(&argv(&["--version", "--json"])).unwrap().command,
            Command::Version
        );
        assert_eq!(
            parse(&argv(&["--version", "--wait"]))
                .unwrap_err()
                .argument
                .as_deref(),
            Some("--wait")
        );
    }

    use std::os::unix::ffi::OsStringExt;
}

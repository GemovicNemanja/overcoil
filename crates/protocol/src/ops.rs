//! Every operation's parameters and result, and every event's data:
//! `spec/protocol/operations.schema.json`.
//!
//! Parameters are strict, because the runtime refuses a request with a member the schema doesn't
//! define; results and event data are open, because a client ignores members it doesn't know.
//! Payloads another area owns travel as plain objects, except the shapes the schema references by
//! `$ref`: the `format` area's parameter declarations and working directory, and the schedule
//! object, proposal and occurrence in [`crate::scheduling`].

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use overcoil_format::{Cwd, Risk, Runner, string_enum, v2};

use crate::envelope::{Chunk, Diagnostic, Encoding, NextStep, ProtocolError, Span, Stream};
use crate::scheduling::{Occurrence, Schedule, ScheduleState};
use crate::serde_util::optional_nullable;
use crate::{
    CommandId, EnrollmentId, Key, PrincipalId, RepairPackageId, RequestId, Revision, RootId, RunId,
    ScheduleId, SessionId, SubscriptionId, Time, VerificationId,
};

string_enum! {
    /// Every operation, named as the `op` member writes it.
    pub enum OperationName {
        SessionHello = "session.hello",
        SessionAuthenticate = "session.authenticate",
        RuntimeStatus = "runtime.status",
        ClientEnrollBegin = "client.enroll.begin",
        ClientEnrollStatus = "client.enroll.status",
        ClientList = "client.list",
        RequestCreate = "request.create",
        RequestStatus = "request.status",
        SubscriptionCancel = "subscription.cancel",
        CommandList = "command.list",
        CommandShow = "command.show",
        CommandSource = "command.source",
        CommandRevisions = "command.revisions",
        CommandGraph = "command.graph",
        CommandDependents = "command.dependents",
        ProposalCreate = "proposal.create",
        ProposalUpdate = "proposal.update",
        ProposalAdopt = "proposal.adopt",
        ProposalArchive = "proposal.archive",
        ExampleList = "example.list",
        ExamplePut = "example.put",
        ExampleRemove = "example.remove",
        RunPreview = "run.preview",
        RunRequest = "run.request",
        RunStatus = "run.status",
        RunOutput = "run.output",
        RunWatch = "run.watch",
        RunCancel = "run.cancel",
        RunSteps = "run.steps",
        OfferList = "offer.list",
        ResultGet = "result.get",
        ArtifactList = "artifact.list",
        ArtifactRead = "artifact.read",
        StateList = "state.list",
        StateRead = "state.read",
        VerifyRequest = "verify.request",
        VerifyStatus = "verify.status",
        HistoryList = "history.list",
        ProblemList = "problem.list",
        ProblemShow = "problem.show",
        RepairBuild = "repair.build",
        RepairGet = "repair.get",
        ScheduleList = "schedule.list",
        ScheduleShow = "schedule.show",
        AppOpen = "app.open",
        RootList = "root.list",
        ProfileList = "profile.list",
        ProfileShow = "profile.show",
        ProfileSave = "profile.save",
        ProfileDelete = "profile.delete",
        SecretList = "secret.list",
        SecretImport = "secret.import",
        SecretAdd = "secret.add",
        ExportStatus = "export.status",
        ExportRaycast = "export.raycast",
        KeyRecord = "key.record",
        RetentionShow = "retention.show",
        DoctorReport = "doctor.report",
        LogRead = "log.read",
        DoctorProbe = "doctor.probe",
        EventsWatch = "events.watch",
    }
}

string_enum! {
    /// Every event, named as the `event` member writes it.
    pub enum EventName {
        SessionClosing = "session.closing",
        SubscriptionEnded = "subscription.ended",
        RunState = "run.state",
        RunOutput = "run.output",
        RunEnded = "run.ended",
        RunStep = "run.step",
        CatalogueChanged = "catalogue.changed",
        ScheduleChanged = "schedule.changed",
        AttentionChanged = "attention.changed",
        RuntimeChanged = "runtime.changed",
    }
}

// Shared shapes, in the order the schema's `$defs` declares them.

string_enum! {
    /// What kind of program a principal is.
    pub enum ClientKind {
        App = "app",
        Cli = "cli",
        Mcp = "mcp",
        Raycast = "raycast",
        StreamDeck = "stream_deck",
    }
}

string_enum! {
    /// Where a principal's enrollment stands.
    pub enum EnrollmentState {
        Enrolled = "enrolled",
        Pending = "pending",
        Revoked = "revoked",
    }
}

string_enum! {
    /// What a history entry is about.
    pub enum SubjectKind {
        Run = "run",
        Proposal = "proposal",
        Verification = "verification",
        ScheduleOccurrence = "schedule_occurrence",
    }
}

string_enum! {
    /// What a principal may do.
    pub enum Capability {
        CatalogueRead = "catalogue.read",
        ProposalsWrite = "proposals.write",
        RunsRequest = "runs.request",
        RunsWithoutApproval = "runs.without_approval",
        RunsObserveOwn = "runs.observe_own",
        RunsObserveScheduled = "runs.observe_scheduled",
        RunsObserveAll = "runs.observe_all",
        RunsCancelOwn = "runs.cancel_own",
        RunsCancelAll = "runs.cancel_all",
        SchedulesPropose = "schedules.propose",
        RepairBuild = "repair.build",
        RepairReadShared = "repair.read_shared",
        RepairReadOwn = "repair.read_own",
        RepairReadAll = "repair.read_all",
        AppOpen = "app.open",
        DiagnosticsRead = "diagnostics.read",
        DiagnosticsProbe = "diagnostics.probe",
        ExportsWrite = "exports.write",
        KeysRecord = "keys.record",
    }
}

string_enum! {
    /// Whether the catalogue can use a command file.
    pub enum CatalogueState {
        Valid = "valid",
        Invalid = "invalid",
        Missing = "missing",
        Unavailable = "unavailable",
        UnsupportedVersion = "unsupported_version",
        IdentityConflict = "identity_conflict",
    }
}

string_enum! {
    /// Where a command stands with the person.
    pub enum ReviewState {
        Proposed = "proposed",
        Approved = "approved",
        NeedsReview = "needs_review",
        Rejected = "rejected",
        Archived = "archived",
    }
}

string_enum! {
    /// A run policy, as the `policy` area defines the three.
    pub enum RunPolicy {
        Confirm = "confirm",
        AllowScoped = "allow_scoped",
        ConfirmTarget = "confirm_target",
    }
}

string_enum! {
    /// Where a run stands.
    pub enum RunState {
        Requested = "requested",
        AwaitingConfirmation = "awaiting_confirmation",
        Queued = "queued",
        Starting = "starting",
        Running = "running",
        Succeeded = "succeeded",
        Failed = "failed",
        Cancelled = "cancelled",
        TimedOut = "timed_out",
        InterruptedUnknown = "interrupted_unknown",
        Rejected = "rejected",
    }
}

string_enum! {
    /// The runtime's state.
    pub enum RuntimeState {
        Starting = "starting",
        Ready = "ready",
        ShuttingDown = "shutting_down",
    }
}

string_enum! {
    /// The runtime's state as `session.hello` reports it, before shutdown is possible.
    pub enum HelloState {
        Starting = "starting",
        Ready = "ready",
    }
}

string_enum! {
    /// Whether the policy chain verifies.
    pub enum Integrity {
        Verified = "verified",
        Lockdown = "lockdown",
    }
}

string_enum! {
    /// Why verification put Overcoil into lockdown: `spec/policy/record.schema.json`'s
    /// `lockdown_cause`.
    pub enum LockdownCause {
        RecordAltered = "record_altered",
        ChainBroken = "chain_broken",
        HeadBehind = "head_behind",
        KeyMissing = "key_missing",
        KeyUnreadable = "key_unreadable",
    }
}

/// The lockdown `runtime.status` and `runtime.changed` report: its cause, and when the runtime
/// observed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockdownStatus {
    pub cause: LockdownCause,
    pub since: Time,
}

string_enum! {
    /// Whether the runtime holds Full Disk Access.
    pub enum FullDiskAccess {
        Granted = "granted",
        Missing = "missing",
        Unknown = "unknown",
    }
}

string_enum! {
    /// Where the runtime helper's notification settings stand (decision 0009).
    pub enum Notifications {
        Authorized = "authorized",
        NotAsked = "not_asked",
        Asking = "asking",
        /// The system answered the latest request with an error, and nobody was asked.
        Refused = "refused",
        Off = "off",
        Unavailable = "unavailable",
    }
}

string_enum! {
    /// How `runtime.status` gets the helper's notification settings: read again, or as the
    /// runtime last read them, which reads nothing.
    #[derive(Default)]
    pub enum NotificationsRead {
        #[default]
        Read = "read",
        LastRead = "last_read",
    }
}

string_enum! {
    /// The views `app.open` can ask for.
    pub enum AppView {
        Review = "review",
        Run = "run",
        Schedule = "schedule",
        RootRegistration = "root_registration",
        Profile = "profile",
        Secrets = "secrets",
        Clients = "clients",
        Export = "export",
        Attention = "attention",
    }
}

/// The most entries one page of a listing holds (`$defs/page`), which a client that reads a
/// whole listing asks for, so it makes as few requests as the listing allows.
pub const PAGE_LIMIT_MAX: u64 = 200;

/// The entries one page of a listing holds when the request names no limit (`$defs/page`).
pub const PAGE_LIMIT_DEFAULT: u64 = 50;

/// A page request. Both members have defaults, so both may be left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub cursor: Option<Option<String>>,
}

/// A typed input as a client sends it: a string, an integer or a boolean, or for a `json`
/// parameter its JSON value itself (`$defs/value`), which binding checks against the
/// declaration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InputValue {
    Text(String),
    Integer(i64),
    Boolean(bool),
    Json(Value),
}

impl InputValue {
    /// The value's string form (`spec/format/parameters.md`), which a target is compared with
    /// byte for byte and a person reads: a `json` value's RFC 8785 form, or the empty string for
    /// one with none, which no declaration accepts.
    pub fn string_form(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Integer(number) => number.to_string(),
            Self::Boolean(flag) => flag.to_string(),
            Self::Json(value) => json_text(value),
        }
    }
}

fn json_text(value: &Value) -> String {
    overcoil_format::json_string_form(value)
        .and_then(|form| String::from_utf8(form).ok())
        .unwrap_or_default()
}

/// Inputs by parameter name.
pub type Inputs = BTreeMap<String, InputValue>;

/// A sensitive value, shown by its parameter's name and no part of its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Masked {
    pub masked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
}

/// A bound input as the runtime reports it: the value, a `json` parameter's as its JSON value
/// itself, or a mask for a sensitive one. A `json` value is never sensitive, so read against its
/// declaration an object that reads as a mask is that `json` value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BoundValue {
    Text(String),
    Integer(i64),
    Boolean(bool),
    Masked(Masked),
    Json(Value),
}

impl BoundValue {
    /// The value's string form, as [`InputValue::string_form`] gives it; none for a masked one,
    /// whose value is never shown.
    pub fn string_form(&self) -> Option<String> {
        match self {
            Self::Text(text) => Some(text.clone()),
            Self::Integer(number) => Some(number.to_string()),
            Self::Boolean(flag) => Some(flag.to_string()),
            Self::Json(value) => Some(json_text(value)),
            Self::Masked(_) => None,
        }
    }
}

/// Bound inputs by parameter name.
pub type BoundInputs = BTreeMap<String, BoundValue>;

/// A file a client sends, such as one of a saved example case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    pub path: String,
    pub encoding: Encoding,
    pub content: String,
}

/// An enrolled client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    pub principal_id: PrincipalId,
    pub name: String,
    pub kind: ClientKind,
    pub display_name: String,
    pub capabilities: Vec<Capability>,
    pub writable_roots: Vec<RootId>,
}

/// A command named by identity, root and name, with its title: for a run's command the title
/// the run was requested under, and otherwise the catalogue's (`spec/protocol/operations.md`,
/// command summaries).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSummary {
    pub id: CommandId,
    pub root: String,
    pub name: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub title: Option<String>,
}

/// Where a command file is: its root and its path inside the root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub root: String,
    pub path: String,
}

/// A command's most recent run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastRun {
    pub run_id: RunId,
    pub state: RunState,
    pub ended_at: Option<Time>,
    /// Whether the run's stored result flags findings (`spec/results/result-file.md`).
    pub findings: bool,
    /// The run's task outcome, as `run.status` reports it.
    pub task_outcome: Option<TaskOutcome>,
    /// The code of the run's rejection, none for a run that was not rejected.
    pub rejection_code: Option<String>,
}

string_enum! {
    /// A command's risk as it is reported: `low` or `high`, as the format reads the file
    /// (`spec/format/parsing.md`, the risk). `confirm` and `destructive` are the earlier words,
    /// which a runtime of an earlier release reports.
    pub enum ReportedRisk {
        Low = "low",
        High = "high",
        Confirm = "confirm",
        Destructive = "destructive",
    }
}

impl From<Risk> for ReportedRisk {
    fn from(risk: Risk) -> Self {
        match risk {
            Risk::Low | Risk::Confirm => Self::Low,
            Risk::Destructive => Self::High,
        }
    }
}

string_enum! {
    /// What a run of a command requested now would rest on (`spec/protocol/operations.md`,
    /// approval and provenance): `ordinary` runs without approval, `admitted` under the approval
    /// in force, `review` needs approval, `held` waits for a script review and `blocked` is
    /// refused for a reason of its own.
    pub enum CommandBasis {
        Ordinary = "ordinary",
        Admitted = "admitted",
        Review = "review",
        Held = "held",
        Blocked = "blocked",
    }
}

string_enum! {
    /// Where the review of the scripts a command calls stands (`spec/policy/eligibility.md`,
    /// script review).
    pub enum ScriptReview {
        NotNeeded = "not_needed",
        Off = "off",
        Pending = "pending",
        Unavailable = "unavailable",
        Withdrawn = "withdrawn",
        Unresolved = "unresolved",
        Current = "current",
    }
}

/// What a run is given beyond the person's own session (`spec/policy/eligibility.md`, what a run
/// without approval gets). Never a secret's value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunAccess {
    /// Whether it starts under Overcoil's responsibility, and so with its Full Disk Access.
    pub full_disk_access: bool,
    /// The saved secrets injected, by slot name.
    pub secrets: Vec<String>,
    /// The profiles, by name in the file's order.
    pub profiles: Vec<String>,
}

/// The current basis of a command and what a run of it would get. It is advisory, and no client
/// can send it back as evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Eligibility {
    pub access: RunAccess,
    pub basis: CommandBasis,
    pub script_review: ScriptReview,
    /// The fingerprint of a trusted signer of the version, none without one.
    pub signer: Option<Revision>,
}

/// What every catalogue entry carries, whether or not its file parses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandCore {
    pub id: Option<CommandId>,
    pub root: String,
    pub name: Option<String>,
    pub source: Source,
    pub catalogue_state: CatalogueState,
    pub review_state: Option<ReviewState>,
    pub disabled: bool,
    /// Whether the command's current `command_settings` record allows it parallel runs.
    pub allow_parallel_runs: bool,
    /// Whether the command's current `finish_notification` record turns the finish notification
    /// on; false when none was recorded.
    pub notify_when_finished: bool,
    /// The last measurement of the command's routine state directory, none before the first.
    pub state: Option<RoutineState>,
    pub effective_policy: Option<RunPolicy>,
    pub full_file_revision: Option<Revision>,
    pub executable_digest: Option<Revision>,
    pub schema_digest: Option<Revision>,
    pub last_run: Option<LastRun>,
    /// The approval in force, whether or not it names the file's current digests; none when
    /// the command has none.
    pub approval: Option<Approval>,
    /// When the chain recorded the `command_disable` record that disables the command; none
    /// while it is not disabled.
    pub disabled_at: Option<Time>,
    /// When the command's latest tombstone was made, while its review state is `archived`; none
    /// otherwise.
    pub archived_at: Option<Time>,
    /// The buttons the entry's current, valid file lists, in `Button::ALL`'s order; empty for a
    /// file that lists none or isn't valid.
    pub buttons: Vec<overcoil_format::Button>,
    /// How the entry's current full-file revision came to be; none for a file that declares no
    /// ID.
    pub current_revision: Option<CurrentRevision>,
    /// Why `export.raycast` would refuse to export the command now; none when it would export
    /// it. It decides nothing.
    pub raycast_refusal: Option<RaycastRefusal>,
    /// Why a Stream Deck key can't be given the command now; none when it can. It decides
    /// nothing.
    pub key_refusal: Option<KeyRefusal>,
    /// Whether the command needs approval: false exactly when its current file meets conditions
    /// 1 to 5 and 7 of the no-approval rule as the runtime's records read them, for a requester
    /// that is no button's, and condition 6 as far as the file fixes it; none for a file that
    /// isn't present and valid. The gate still decides each run.
    pub needs_approval: Option<bool>,
    /// What a run of the current version would rest on and get; absent for an invalid file and
    /// from a runtime that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eligibility: Option<Eligibility>,
    /// The command's own retention values, as `retention.show` reports them for it; none when
    /// the store holds none for it.
    pub retention: Option<crate::decisions::RetentionChoice>,
    /// After a re-trust, the approval the replaced chain recorded for a command whose file is
    /// unchanged since: reported to the app alone, absent otherwise, and never a grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_approval: Option<PriorApproval>,
}

string_enum! {
    /// Why the Raycast export leaves a command out, as its `raycast_refusal` names it.
    pub enum RaycastRefusalReason {
        Inputs = "inputs",
        Sensitive = "sensitive",
        Unavailable = "unavailable",
        Service = "service",
    }
}

/// Why `export.raycast` would refuse to export one command: the reason, and for `inputs` and
/// `sensitive` the parameters no argument can carry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RaycastRefusal {
    pub reason: RaycastRefusalReason,
    pub parameters: Vec<String>,
}

string_enum! {
    /// Why a Stream Deck key can't be given a command, as its `key_refusal` names it.
    pub enum KeyRefusalReason {
        Unavailable = "unavailable",
        Service = "service",
        Button = "button",
        Inputs = "inputs",
    }
}

/// Why a key can't be given one command: the reason, and for `inputs` every parameter with no
/// default, in declaration order (`spec/export/stream-deck.md`, what a key is).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyRefusal {
    pub reason: KeyRefusalReason,
    pub parameters: Vec<String>,
}

/// What an approval in force covers: `operations.schema.json`'s `approval`. It says what the
/// person decided and when, and grants nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub generation: u64,
    pub recorded_at: Time,
    pub full_file_revision: Revision,
    pub executable_digest: Revision,
    pub scope: Option<ApprovalScope>,
    pub target: Option<ApprovalTarget>,
    pub secret_grants: Vec<SecretGrant>,
    pub profiles: Vec<ProfileUse>,
    pub examples: Option<ExamplesBasis>,
    /// What a flow's approval adds; absent for every other command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<ApprovalFlow>,
}

/// What a flow's approval in force adds (`spec/protocol/operations.md`, approval and
/// provenance): its step grants, in the admission's order, and the verdict it recorded, the
/// record schema's `flow_verdict`, which no gate reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalFlow {
    pub step_grants: Vec<ApprovedStepGrant>,
    pub verdict: Map<String, Value>,
}

/// One step grant of a flow's approval in force. An `exact` member carries a sensitive input
/// as a mask, and a label target carries no text. `lies_within` says whether the grant lies
/// within its child's policy in force now, so that the step runs under it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedStepGrant {
    pub step: String,
    pub command_id: CommandId,
    pub policy: RunPolicy,
    pub target: Option<ApprovalTarget>,
    pub scope: Option<MixedScope>,
    pub lies_within: bool,
}

/// An `allow_scoped` step grant's scope: the inputs it fixes, and the parameters it lets take
/// any valid value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename = "mixed")]
pub struct MixedScope {
    pub exact: BoundInputs,
    pub any_valid: Vec<String>,
}

/// The scope in force with an approval. An `exact` scope's sensitive inputs are masks, never
/// commitments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum ApprovalScope {
    #[serde(rename = "any_valid")]
    AnyValid,
    #[serde(rename = "exact")]
    Exact { inputs: BoundInputs },
}

/// The target challenge in force with an approval. A label target carries its kind and never
/// its text, which the person re-enters to confirm a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum ApprovalTarget {
    #[serde(rename = "inputs")]
    Inputs { params: Vec<String> },
    #[serde(rename = "label")]
    Label,
}

/// What the replaced chain recorded for a command whose file is unchanged since a re-trust
/// (`spec/policy/chain.md`, unchanged commands after a re-trust): an offer for the person to
/// approve again with `decision.admit`'s `readmit`, never a grant. `policy`, `target` and `scope`
/// are the ones in force at the end of that chain; `target` and `scope` are the record schema's
/// objects, as an admission decision carries them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriorApproval {
    pub generation: u64,
    pub recorded_at: Time,
    pub policy: RunPolicy,
    pub target: Option<Map<String, Value>>,
    pub scope: Option<Map<String, Value>>,
    pub profiles: Vec<ProfileUse>,
    pub secret_grants: Vec<SecretGrant>,
}

/// A slot an admission grants to one variable: the record schema's `secret_grant`. A slot name
/// grants nothing here and is never a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretGrant {
    pub slot: String,
    pub variable: String,
}

string_enum! {
    /// The status the runtime held for an admitted digest and its examples revision.
    pub enum ExamplesStatus {
        Passed = "passed",
        Failed = "failed",
        Unverified = "unverified",
    }
}

/// What an admission recorded of the command's saved examples: the record schema's
/// `examples_basis`. It gates nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExamplesBasis {
    pub examples_revision: Revision,
    pub status: ExamplesStatus,
    pub verification_id: Option<VerificationId>,
    #[serde(rename = "override")]
    pub overridden: bool,
}

/// How a catalogue entry's current revision came to be, as `command.revisions` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentRevision {
    pub origin: RevisionOrigin,
    pub principal_id: Option<PrincipalId>,
    pub observed_at: Time,
}

/// The authored members a listing shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthoredSummary {
    pub title: String,
    pub risk: ReportedRisk,
}

/// One item of `command.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandEntry {
    #[serde(flatten)]
    pub core: CommandCore,
    pub authored: Option<AuthoredSummary>,
}

string_enum! {
    /// Where an authored `env` value comes from.
    pub enum EnvKind {
        Literal = "literal",
        Secret = "secret",
    }
}

/// An authored environment variable: its name and kind, never a literal's value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthoredEnv {
    pub name: String,
    pub kind: EnvKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
}

string_enum! {
    /// What a command's Run block runs: a program, a Bash script, or for a version 2 flow its
    /// steps.
    pub enum CommandRunner {
        Argv = "argv",
        Bash = "bash",
        Flow = "flow",
    }
}

impl From<Runner> for CommandRunner {
    fn from(runner: Runner) -> Self {
        match runner {
            Runner::Argv => Self::Argv,
            Runner::Bash => Self::Bash,
        }
    }
}

impl CommandRunner {
    /// The runner of the process it starts; none for a flow, which starts no process of its own.
    pub fn process(self) -> Option<Runner> {
        match self {
            Self::Argv => Some(Runner::Argv),
            Self::Bash => Some(Runner::Bash),
            Self::Flow => None,
        }
    }
}

/// Everything the author wrote that a person reviews. A flow has no working directory,
/// profiles, environment or exit codes of its own, and its `timeout_seconds` is its deadline.
/// The parameters are written as format version 2 declares them, so a `json` parameter carries
/// its `schema`; a version 1 command's read the same way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuthoredCommand {
    pub title: String,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub risk: ReportedRisk,
    pub runner: CommandRunner,
    pub cwd: Option<Cwd>,
    pub params: Vec<v2::Parameter>,
    pub profiles: Vec<String>,
    pub env: Vec<AuthoredEnv>,
    pub timeout_seconds: u64,
    pub success_exit_codes: Vec<i64>,
}

/// A command a write operation just created or changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrittenCommand {
    pub id: CommandId,
    pub root: String,
    pub name: String,
    pub source: Source,
    pub full_file_revision: Revision,
    pub review_state: ReviewState,
}

/// How much of one stream was kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamCapture {
    pub captured_bytes: u64,
    pub total_bytes: u64,
    pub truncated: bool,
}

/// What the process did: engine-observed facts only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessOutcome {
    pub exit_code: Option<i64>,
    pub signal: Option<String>,
    pub spawn_error: Option<String>,
    pub duration_ms: u64,
    pub stdout: StreamCapture,
    pub stderr: StreamCapture,
}

string_enum! {
    /// The routine's own verdict on its task.
    pub enum TaskStatus {
        Complete = "complete",
        Incomplete = "incomplete",
        Failed = "failed",
    }
}

string_enum! {
    /// What was at the result path, or for a flow's run, which writes no result file, that the
    /// engine composed its task outcome from its steps (`spec/results/flows.md`).
    pub enum ResultFileState {
        Valid = "valid",
        Invalid = "invalid",
        Missing = "missing",
        Composed = "composed",
    }
}

/// The task outcome, kept apart from the process outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskOutcome {
    pub status: Option<TaskStatus>,
    pub result_file: ResultFileState,
    /// For a run of a command that declares outputs, whether the engine accepted the outputs its
    /// result file reported; for a flow's run that declares outputs, whether every one is
    /// available. Absent for every other run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs_accepted: Option<bool>,
}

string_enum! {
    /// Who asked for a run: a principal, a schedule, a verification, or for a step run the
    /// flow-run caller, which no principal holds.
    pub enum RequesterKind {
        Principal = "principal",
        Schedule = "schedule",
        Verification = "verification",
        Flow = "flow",
    }
}

/// The requester, with the one identifier its kind uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestedBy {
    pub kind: RequesterKind,
    pub principal_id: Option<PrincipalId>,
    /// The name the principal's enrollment gave it, `app` for the app principal; none where no
    /// principal is named.
    pub principal_name: Option<String>,
    /// The client kind the principal's enrollment names, `app` for the app principal.
    pub principal_kind: Option<ClientKind>,
    pub schedule_id: Option<ScheduleId>,
    pub verification_id: Option<VerificationId>,
}

/// A cancellation someone asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cancellation {
    pub requested_at: Time,
    pub principal_id: Option<PrincipalId>,
    pub before_dispatch: bool,
}

string_enum! {
    /// The kind of scope that let a run through its dispatch boundary without a confirmation:
    /// `mixed` for a step run its step grant's scope let through.
    pub enum ScopeKind {
        Exact = "exact",
        AnyValid = "any_valid",
        Mixed = "mixed",
    }
}

string_enum! {
    /// What stopped a step run, or kept it from its boundary (`spec/protocol/operations.md`,
    /// where a run came from).
    pub enum StepStop {
        Cancellation = "cancellation",
        Timeout = "timeout",
        ReadinessTimeout = "readiness_timeout",
        FlowDeadline = "flow_deadline",
        ScopeEnd = "scope_end",
        FlowStopped = "flow_stopped",
        Restart = "restart",
    }
}

/// Where a step run, a detached run included, sits in the flow run it belongs to or that handed
/// it off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunParent {
    pub run_id: RunId,
    pub step: String,
    /// The instance's fan-out items, outermost first; empty for no fan-out.
    pub items: Vec<u16>,
    pub attempt: u64,
    pub claim: u64,
    pub detached: bool,
    pub stopped_by: Option<StepStop>,
}

/// The offer a run was taken from, and the flow run, step and item that made it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunOffer {
    pub offer_id: String,
    pub run_id: RunId,
    pub step: String,
    pub items: Vec<u16>,
}

/// What a flow's own run reports beside a run's members: its deadline, from its boundary on;
/// whether it went on past a failed step, once it ended; when the chain recorded the decision
/// that stopped it by withdrawing its requester, if one did; and its first stop, if anything
/// stopped it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunFlow {
    pub deadline_at: Option<Time>,
    pub continued_past_failure: Option<bool>,
    pub requester_withdrawn_at: Option<Time>,
    pub stop: Option<FlowStop>,
}

string_enum! {
    /// What stopped a flow's run (`spec/protocol/operations.md`, a flow's first stop), in the
    /// order that decides between two stops at the same instant.
    pub enum FlowStopCause {
        Cancellation = "cancellation",
        RequesterWithdrawn = "requester_withdrawn",
        Deadline = "deadline",
        Interrupted = "interrupted",
        NewGeneration = "new_generation",
        Revocation = "revocation",
        Disable = "disable",
        Lockdown = "lockdown",
    }
}

/// A flow's first stop: what it was, when it happened, and the command whose approval changed
/// for a new generation, a revocation or a disable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowStop {
    pub cause: FlowStopCause,
    pub at: Time,
    pub command_id: Option<String>,
}

string_enum! {
    /// Where a run's confirmation stands (`spec/policy/invocation.schema.json`).
    pub enum ConfirmationState {
        Pending = "pending",
        Used = "used",
        Declined = "declined",
        Expired = "expired",
        Invalidated = "invalidated",
    }
}

/// The admission generation a run's dispatch rested on, and when the chain recorded it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunAdmission {
    pub generation: u64,
    pub recorded_at: Time,
}

/// The confirmation a run waited for: never its target or its fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunConfirmation {
    pub policy: crate::decisions::ConfirmationPolicy,
    pub state: ConfirmationState,
    pub created_at: Time,
    pub expires_at: Time,
    /// When the person confirmed or declined it in the app; none while nobody answered and for a
    /// confirmation that ended without an answer.
    pub answered_at: Option<Time>,
}

/// What retention holds of a run's captured output and result document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunPayloads {
    /// When retention removed them; none while they are kept.
    pub removed_at: Option<Time>,
    /// The latest instant the age limit lets them stay, a bound and never a promise; none for a
    /// run that has not ended and once they are removed.
    pub kept_until: Option<Time>,
}

/// A run as `run.status` reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub run_id: RunId,
    pub command: CommandSummary,
    pub requested_by: RequestedBy,
    pub request_id: Option<RequestId>,
    pub state: RunState,
    pub requested_at: Time,
    pub started_at: Option<Time>,
    pub ended_at: Option<Time>,
    pub full_file_revision: Revision,
    pub executable_digest: Revision,
    pub inputs: BoundInputs,
    pub process_outcome: Option<ProcessOutcome>,
    pub task_outcome: Option<TaskOutcome>,
    pub rejection: Option<ProtocolError>,
    pub cancellation: Option<Cancellation>,
    pub last_output_seq: u64,
    pub bash_version: Option<String>,
    /// Whether an ordinary run that reached its spawn found its routine state absent and started
    /// from an empty directory; none for any other run.
    pub state_started_empty: Option<bool>,
    /// The variables the dispatch record's prepared invocation recorded, by name and source and
    /// never with a value; none before the dispatch boundary.
    pub environment: Option<Vec<ResolvedEnv>>,
    /// The run policy the dispatch used; none before the dispatch boundary.
    pub policy: Option<RunPolicy>,
    /// The directory the process started in, as the dispatch recorded it; none before the
    /// dispatch boundary.
    pub working_directory: Option<String>,
    /// The exit codes the command accepts as its process succeeding, ascending; none for a run
    /// whose process never started.
    pub accepted_exit_codes: Option<Vec<u8>>,
    /// The timeout the dispatch record's prepared invocation recorded; none before the dispatch
    /// boundary.
    pub timeout_seconds: Option<u64>,
    /// The admission the dispatch rested on; none before the boundary and for a case run of a
    /// proposal verification.
    pub admission: Option<RunAdmission>,
    /// What the run was given beyond the person's own session; null for a flow's own run and
    /// before the dispatch boundary, and absent for a run recorded before it was kept.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub access: Option<Option<RunAccess>>,
    /// The kind of scope that let the run through; none when a confirmation did, and before the
    /// boundary.
    pub scope_kind: Option<ScopeKind>,
    /// The confirmation the run waited for; none for a run that never needed one.
    pub confirmation: Option<RunConfirmation>,
    pub payloads: RunPayloads,
    /// A step run's place in its flow; absent for every other run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<RunParent>,
    /// The offer a run was taken from; absent for every other run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<RunOffer>,
    /// The label of the fan-out item a run was made for: a run taken from an offer, or a detached
    /// run; absent for every other run, and where the run's inputs hold nothing that labels it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_label: Option<String>,
    /// A flow's own run's deadline and end; absent for every other run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<RunFlow>,
}

string_enum! {
    /// How serious a doctor finding is.
    pub enum FindingSeverity {
        Ok = "ok",
        Warning = "warning",
        Error = "error",
    }
}

/// One doctor finding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub check: String,
    pub severity: FindingSeverity,
    pub summary: String,
    pub details: Map<String, Value>,
    pub next_step: Option<NextStep>,
}

/// `runtime.status` parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeStatusParams {
    /// Whether the status reads the helper's notification settings again or reports them as
    /// last read; absent is `read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications: Option<NotificationsRead>,
}

/// Parameters naming one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunParams {
    pub run_id: RunId,
}

/// Parameters for `run.preview` and `run.request`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvocationParams {
    pub command: String,
    pub inputs: Inputs,
    pub expected_schema_digest: Option<Revision>,
}

/// What every repair package result carries. `package` follows `spec/results/`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepairPackageCore {
    pub repair_package_id: RepairPackageId,
    pub run_id: RunId,
    pub command_id: CommandId,
    pub full_file_revision: Revision,
    pub created_at: Time,
    pub package: Map<String, Value>,
}

/// Parameters for a listing with nothing but a page.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

/// What every schedule listing carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleCore {
    pub schedule_id: ScheduleId,
    pub command_id: CommandId,
    pub revision: u64,
    pub state: ScheduleState,
    pub enabled: bool,
    pub next_due_at: Option<Time>,
    pub last_occurrence: Option<Occurrence>,
    /// The principal that proposed the schedule.
    pub proposed_by: Option<PrincipalId>,
    /// When the runtime stored the proposal.
    pub proposed_at: Time,
    /// When the current chain recorded the schedule's current `schedule_enablement` record;
    /// none while no record in it names the schedule.
    pub enablement_recorded_at: Option<Time>,
    /// For a schedule the scheduler does not evaluate, the first instant it would be due if
    /// enabled or resumed when the operation was served; none otherwise.
    pub due_if_enabled_at: Option<Time>,
}

/// The result of an operation that opens a subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionResult {
    pub subscription_id: SubscriptionId,
}

// Events.

string_enum! {
    /// Why a session is closing.
    pub enum ClosingReason {
        Shutdown = "shutdown",
        Update = "update",
        Logout = "logout",
        ClientRevoked = "client_revoked",
    }
}

/// `session.closing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionClosing {
    pub reason: ClosingReason,
}

string_enum! {
    /// Why a subscription ended.
    pub enum EndedReason {
        Completed = "completed",
        Cancelled = "cancelled",
        ClientTooSlow = "client_too_slow",
        EventTooLarge = "event_too_large",
        AccessLost = "access_lost",
        ShuttingDown = "shutting_down",
    }
}

/// `subscription.ended`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionEnded {
    pub reason: EndedReason,
}

/// `run.state`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunStateEvent {
    pub run_id: RunId,
    pub command_id: CommandId,
    pub state: RunState,
    pub at: Time,
    pub rejection: Option<ProtocolError>,
}

/// `run.output`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunOutputEvent {
    pub run_id: RunId,
    pub chunk: Chunk,
}

/// `run.ended`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunEndedEvent {
    pub run_id: RunId,
    pub state: RunState,
    pub process_outcome: Option<ProcessOutcome>,
    pub task_outcome: Option<TaskOutcome>,
}

/// `run.step`: a step row of a flow's run as the commit that changed it left it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStepEvent {
    pub run_id: RunId,
    pub row: StepRow,
}

string_enum! {
    /// What changed in the catalogue.
    pub enum CatalogueChange {
        Added = "added",
        Changed = "changed",
        Removed = "removed",
        StateChanged = "state_changed",
    }
}

/// `catalogue.changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogueChangedEvent {
    pub command_id: Option<CommandId>,
    pub root_id: RootId,
    pub change: CatalogueChange,
    pub catalogue_state: CatalogueState,
    pub review_state: Option<ReviewState>,
}

/// `schedule.changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleChangedEvent {
    pub schedule_id: ScheduleId,
    pub command_id: CommandId,
    pub state: ScheduleState,
    pub next_due_at: Option<Time>,
}

/// `attention.changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionChangedEvent {
    pub open_items: u64,
}

/// `runtime.changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeChangedEvent {
    pub state: RuntimeState,
    pub integrity: Integrity,
    /// Null when the chain verified.
    pub lockdown: Option<LockdownStatus>,
    pub full_disk_access: FullDiskAccess,
}

// Operations, in the schema's order.

/// The client `session.hello` describes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HelloClient {
    pub kind: ClientKind,
    pub name: Option<String>,
    pub version: String,
}

/// The caller's run context, sent unchanged from `OC_RUN_ID`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Caller {
    pub run_context: Option<String>,
}

/// `session.hello` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionHelloParams {
    /// Every version the client speaks, in ascending order.
    pub versions: Vec<u64>,
    pub client: HelloClient,
    pub caller: Caller,
}

/// The limits a session runs under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub max_frame_bytes: u64,
    pub max_in_flight: u64,
    pub max_subscriptions: u64,
    pub max_page_limit: u64,
}

/// `session.hello` result. `challenge` is single-use and never logged, so [`fmt::Debug`] hides it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHelloResult {
    pub selected_version: u64,
    pub session_id: SessionId,
    pub runtime_version: String,
    pub state: HelloState,
    pub challenge: Option<Key>,
    pub principal: Option<Principal>,
    pub operations: Vec<String>,
    pub limits: Limits,
}

impl fmt::Debug for SessionHelloResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionHelloResult")
            .field("selected_version", &self.selected_version)
            .field("session_id", &self.session_id)
            .field("runtime_version", &self.runtime_version)
            .field("state", &self.state)
            .field("challenge", &self.challenge.as_ref().map(|_| "[redacted]"))
            .field("principal", &self.principal)
            .field("operations", &self.operations)
            .field("limits", &self.limits)
            .finish()
    }
}

/// `session.authenticate` parameters. The proof is derived from the client's key, so
/// [`fmt::Debug`] hides it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionAuthenticateParams {
    pub principal_id: PrincipalId,
    pub proof: Key,
}

impl fmt::Debug for SessionAuthenticateParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionAuthenticateParams")
            .field("principal_id", &self.principal_id)
            .field("proof", &"[redacted]")
            .finish()
    }
}

/// `session.authenticate` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionAuthenticateResult {
    pub principal: Principal,
    pub operations: Vec<String>,
}

/// The fewest runs the person may let run at once (`spec/protocol/operations.schema.json`,
/// `running_limit`).
pub const RUNNING_LIMIT_MIN: u64 = 1;
/// The most runs the person may let run at once.
pub const RUNNING_LIMIT_MAX: u64 = 8;
/// How many runs run at once while the settings file gives no valid running cap (`ARCHITECTURE.md`
/// section 5.6).
pub const RUNNING_LIMIT_DEFAULT: u64 = 4;

/// How many runs the runtime has and may have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCounts {
    /// The runs that take a place in the running limit.
    pub running: u64,
    /// The services' runs past their boundary, which take no place in it. An earlier release's
    /// runtime, which an update drains, leaves it out and counts them in `running`.
    #[serde(default)]
    pub serving: u64,
    pub queued: u64,
    pub running_limit: u64,
    pub queue_limit: u64,
}

/// Whether the runtime keeps the Mac awake while something runs: the settings file's
/// `runs.keep_mac_awake` in force and whether it holds the power assertion now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeepAwakeStatus {
    pub on: bool,
    pub holding: bool,
}

string_enum! {
    /// Which finished runs post a notification: the settings file's
    /// `notifications.when_a_run_finishes` (`spec/storage/settings-file.md`).
    pub enum WhenARunFinishes {
        All = "all",
        Failures = "failures",
        Never = "none",
    }
}

string_enum! {
    /// Whether the app follows the Mac's appearance or always draws one: the settings file's
    /// `appearance`.
    #[derive(Default)]
    pub enum Appearance {
        #[default]
        System = "system",
        Light = "light",
        Dark = "dark",
    }
}

string_enum! {
    /// The agent the person prefers: the settings file's `agent.use`, which Fix with and every
    /// other hand-off of a run to an agent read (`spec/policy/fix-handoff.md`).
    pub enum AgentName {
        ClaudeCode = "claude-code",
        Codex = "codex",
    }
}

string_enum! {
    /// Where that agent opens: the settings file's `agent.open_in`, its program in a terminal or
    /// its desktop app.
    #[derive(Default)]
    pub enum AgentOpenIn {
        #[default]
        Terminal = "terminal",
        App = "app",
    }
}

string_enum! {
    /// The terminal the agent opens in: the settings file's `agent.terminal`.
    #[derive(Default)]
    pub enum AgentTerminal {
        #[default]
        Default = "default",
        Terminal = "terminal",
        Iterm = "iterm",
        Ghostty = "ghostty",
        Kitty = "kitty",
        Warp = "warp",
    }
}

string_enum! {
    /// Why the settings file, or one of its members, has a problem
    /// (`spec/protocol/operations.schema.json`, `settings_problem`).
    pub enum SettingsProblemReason {
        Unreadable = "unreadable",
        TooLarge = "too_large",
        NotYaml = "not_yaml",
        NotAMapping = "not_a_mapping",
        InvalidValue = "invalid_value",
        UnknownMember = "unknown_member",
        OutOfScope = "out_of_scope",
        UnknownEntry = "unknown_entry",
        TooManyEntries = "too_many_entries",
        LooserThanGlobal = "looser_than_global",
        NoEffect = "no_effect",
        BreaksRule = "breaks_rule",
        NeedsTheApp = "needs_the_app",
        NotWrittenBack = "not_written_back",
    }
}

/// The settings file's `notifications` in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotificationSettings {
    pub when_a_run_finishes: WhenARunFinishes,
    pub when_something_needs_you: bool,
}

impl NotificationSettings {
    /// Whether the person turned off both kinds of notification, so nothing counts or asks for
    /// the helper's permission to post them (`spec/storage/settings-file.md`).
    pub fn both_off(self) -> bool {
        self.when_a_run_finishes == WhenARunFinishes::Never && !self.when_something_needs_you
    }
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            when_a_run_finishes: WhenARunFinishes::Failures,
            when_something_needs_you: true,
        }
    }
}

/// The settings file's `menu_bar` in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuBarSettings {
    pub show: bool,
    pub open_at_login: bool,
    /// `menu_bar.shortcut`: the shortcut that opens and closes the menu, none while the file
    /// turns it off. An earlier release's runtime leaves it out, and the default applies.
    #[serde(
        default = "default_menu_shortcut",
        with = "crate::settings::shortcut_or_none"
    )]
    pub shortcut: Option<crate::settings::Shortcut>,
}

fn default_menu_shortcut() -> Option<crate::settings::Shortcut> {
    Some(crate::settings::MENU_SHORTCUT_DEFAULT)
}

impl Default for MenuBarSettings {
    fn default() -> Self {
        Self {
            show: true,
            open_at_login: true,
            shortcut: default_menu_shortcut(),
        }
    }
}

/// The settings file's `app` members the app acts on by itself, in force.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppSettings {
    /// `app.decision_window_opens_itself`: whether something new waiting opens the decision
    /// window without the person's click. False by default; `menu_bar.show` false opens it
    /// whatever this says.
    pub decision_window_opens_itself: bool,
}

/// The settings file's `agent` in force; `use` is none while the file names no valid agent, and
/// a hand-off then asks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSettings {
    #[serde(rename = "use")]
    pub agent: Option<AgentName>,
    pub open_in: AgentOpenIn,
    pub terminal: AgentTerminal,
}

/// The settings file's `connections` safety values the app acts on, in force on the signed
/// chain. Absent from an earlier release's runtime, and false whenever the chain can't be read
/// or is in lockdown, so the app never installs on a value it can't verify.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionSettings {
    pub install_missing_hosts: bool,
}

/// The approval settings in force everywhere, which decide what the app says of low-risk
/// commands (`spec/policy/approval.md`, the approval settings): each true while low-risk work of
/// its kind needs the person's approval. The default is the catalogue's, which asks for none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalSettings {
    /// `approval.needed_when.always`: every version.
    pub always: bool,
    /// `approval.needed_when.access`: one that uses a saved secret, a profile or a protected
    /// location, the person's one choice about the rule.
    pub access: bool,
    /// `approval.needed_when.secret`: one that uses a saved secret.
    pub secret: bool,
    /// Some other low-risk work the three above don't cover: a stricter value for one folder or
    /// client, or another of the approval settings in force everywhere.
    pub other: bool,
}

impl ApprovalSettings {
    /// What a runtime that reports none enforces: an earlier release's rules, under which a
    /// command that uses a saved secret, a profile or a protected location needs approval.
    pub fn earlier() -> Self {
        Self {
            always: false,
            access: true,
            secret: true,
            other: true,
        }
    }
}

/// The settings file's `fix_failed_runs` in force.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixFailedRuns {
    pub ask_each_time: bool,
}

/// One problem of the settings file: the member's dotted name, none for the whole file, and its
/// line from 1, none when no line is at fault; for an unknown member the nearest catalogue key;
/// and for a broken rule the other key of the rule, and for a connected client's capabilities
/// that only the app can change the capability it can. An earlier release's runtime leaves the
/// last two out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsProblem {
    pub member: Option<String>,
    pub line: Option<u64>,
    pub reason: SettingsProblemReason,
    #[serde(default)]
    pub nearest: Option<String>,
    #[serde(default)]
    pub other: Option<String>,
}

/// One read of the settings file: its number, one more than the read before it since the runtime
/// started, and when the runtime made it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsRead {
    pub number: u64,
    pub at: Time,
}

/// `runtime.status`'s `settings`: the members of the settings file it reports nowhere else, in
/// force, and the file's problems. The running cap is `runs.running_limit` and keeping the Mac
/// awake `keep_awake.on`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsStatus {
    pub notifications: NotificationSettings,
    pub menu_bar: MenuBarSettings,
    /// An earlier release's runtime leaves it out: nothing opens by itself then.
    #[serde(default)]
    pub app: AppSettings,
    pub appearance: Appearance,
    pub agent: AgentSettings,
    pub fix_failed_runs: FixFailedRuns,
    /// An earlier release's runtime leaves it out: nothing is installed then.
    #[serde(default)]
    pub connections: ConnectionSettings,
    pub problems: Vec<SettingsProblem>,
    /// The latest read; none for a runtime that reads no settings file. An earlier release's
    /// runtime leaves it out.
    #[serde(default)]
    pub read: Option<SettingsRead>,
    /// The read whose preferences are in force: the latest one unless it found the whole file
    /// broken, and none while no read since the runtime started was good. An earlier release's
    /// runtime leaves it out.
    #[serde(default)]
    pub in_force: Option<SettingsRead>,
    /// What the safety values in force ask of presence. An earlier release's runtime leaves it
    /// out, and the default is what it asked.
    #[serde(default)]
    pub presence: crate::presence::PresenceSettings,
    /// What the safety values in force ask approval of. An earlier release's runtime leaves it
    /// out, and its rules are what applies.
    #[serde(default = "ApprovalSettings::earlier")]
    pub approval: ApprovalSettings,
}

/// `runtime.status` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeStatusResult {
    pub runtime_version: String,
    pub protocol_versions: Vec<u64>,
    pub state: RuntimeState,
    pub started_at: Time,
    pub integrity: Integrity,
    /// Null when the chain verified.
    pub lockdown: Option<LockdownStatus>,
    pub full_disk_access: FullDiskAccess,
    /// Where the helper's notification settings stood when last read.
    pub notifications: Notifications,
    pub runs: RunCounts,
    /// An earlier release's runtime, which an update drains, leaves it out: it keeps nothing
    /// awake.
    #[serde(default)]
    pub keep_awake: KeepAwakeStatus,
    /// An earlier release's runtime, which an update drains, leaves it out: the defaults then.
    #[serde(default)]
    pub settings: SettingsStatus,
    pub attention_items: u64,
}

/// `client.enroll.begin` parameters. The key is the client's secret, so [`fmt::Debug`] hides it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientEnrollBeginParams {
    pub name: String,
    pub kind: ClientKind,
    pub display_name: String,
    pub client_version: String,
    pub claimed_info: Map<String, Value>,
    pub key: Key,
}

impl fmt::Debug for ClientEnrollBeginParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientEnrollBeginParams")
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("display_name", &self.display_name)
            .field("client_version", &self.client_version)
            .field("claimed_info", &self.claimed_info)
            .field("key", &"[redacted]")
            .finish()
    }
}

string_enum! {
    /// Where an enrollment stands with the person.
    pub enum EnrollmentProgress {
        AwaitingPerson = "awaiting_person",
        Approved = "approved",
        Rejected = "rejected",
        Expired = "expired",
    }
}

/// `client.enroll.begin` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientEnrollBeginResult {
    pub enrollment_id: EnrollmentId,
    pub principal_id: PrincipalId,
    pub pairing_code: String,
    pub expires_at: Time,
    pub state: EnrollmentProgress,
    pub proposed_capabilities: Vec<Capability>,
}

/// `client.enroll.status` parameters. The proof is derived from the client's key, so
/// [`fmt::Debug`] hides it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientEnrollStatusParams {
    pub enrollment_id: EnrollmentId,
    pub principal_id: PrincipalId,
    pub proof: Key,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
}

impl fmt::Debug for ClientEnrollStatusParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientEnrollStatusParams")
            .field("enrollment_id", &self.enrollment_id)
            .field("principal_id", &self.principal_id)
            .field("proof", &"[redacted]")
            .field("wait_ms", &self.wait_ms)
            .finish()
    }
}

/// `client.enroll.status` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientEnrollStatusResult {
    pub state: EnrollmentProgress,
    pub expires_at: Time,
    pub principal: Option<Principal>,
    pub note: Option<String>,
}

/// `client.list` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub states: Option<Vec<EnrollmentState>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

/// One item of `client.list`. `capabilities` holds the enrollment's set and, while the principal
/// is enrolled, every capability granted apart in force; `capability_grants` names each of
/// those with when the chain recorded its grant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientEntry {
    pub principal_id: PrincipalId,
    pub name: String,
    pub kind: ClientKind,
    pub display_name: String,
    pub state: EnrollmentState,
    pub capabilities: Vec<Capability>,
    pub capability_grants: Vec<CapabilityGrantEntry>,
    pub writable_roots: Vec<RootId>,
    pub created_at: Time,
    pub last_seen_at: Option<Time>,
    pub claimed_info: Map<String, Value>,
}

/// A capability granted apart that is in force for a principal, and when the chain recorded the
/// grant (`spec/policy/decisions.md`, capabilities granted apart).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityGrantEntry {
    pub capability: Capability,
    pub recorded_at: Time,
}

/// A page of items with the cursor for the next one, or null at the end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Listing<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

/// `client.list` result.
pub type ClientListResult = Listing<ClientEntry>;

/// `subscription.cancel` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscriptionCancelParams {
    pub subscription_id: SubscriptionId,
}

/// `subscription.cancel` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionCancelResult {
    pub subscription_id: SubscriptionId,
    pub ended: bool,
}

/// `command.list` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandListParams {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub root: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalogue_states: Option<Vec<CatalogueState>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_states: Option<Vec<ReviewState>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub query: Option<Option<String>>,
    /// Whether archived commands are listed; they are left out unless this is true or
    /// `review_states` names `archived`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

/// `command.list` result.
pub type CommandListResult = Listing<CommandEntry>;

/// Parameters naming one command by ID, `root/name` or an unambiguous name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandParams {
    pub command: String,
}

/// Whether the file changed since the person last reviewed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedSinceReview {
    pub behavior: bool,
    pub prose: bool,
}

/// `command.show` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandShowResult {
    #[serde(flatten)]
    pub core: CommandCore,
    pub authored: Option<AuthoredCommand>,
    pub examples_revision: Option<Revision>,
    pub changed_since_review: ChangedSinceReview,
    pub diagnostics: Vec<Diagnostic>,
    /// Static notes on the author's text (`spec/format/advisories.md`); none for an invalid file.
    pub advisories: Vec<Advisory>,
    /// How many diagnostics with each `code` the review's bound left out, absent when it left
    /// none out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics_omitted: Option<BTreeMap<String, u64>>,
    /// How many advisories of each `kind` the review's bound left out, absent when it left none
    /// out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisories_omitted: Option<BTreeMap<String, u64>>,
}

/// The most diagnostics with one `code`, and the most advisories of one `kind`, one review
/// carries (`spec/protocol/operations.md`, `command.show`).
pub const REVIEW_PER_CODE: usize = 100;

/// The most bytes of an advisory's `subject` one review carries (`spec/protocol/operations.md`,
/// `command.show`).
pub const REVIEW_SUBJECT_BYTES: usize = 256;

string_enum! {
    /// What a static advisory observed (`spec/format/advisories.json`, `kinds`).
    pub enum AdvisoryKind {
        RemoteHost = "remote_host",
        FileMove = "file_move",
        FileDelete = "file_delete",
        CredentialLiteral = "credential_literal",
        SecretPrint = "secret_print",
    }
}

/// One static advisory: a pattern matched the author's text. It grants and denies nothing, and a
/// credential-looking literal's `subject` is always null.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Advisory {
    pub kind: AdvisoryKind,
    pub detail: String,
    pub subject: Option<String>,
    /// True when the review's bound cut the subject; absent when it carries the subject whole.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub subject_truncated: bool,
    pub span: Span,
}

/// `command.dependents` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandDependentsParams {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

/// What a flow's approval in force pins of one child: the generation and executable digest it
/// names, and whether the pin holds now (`spec/policy/flows.md`, at the flow's boundary).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub generation: u64,
    pub executable_digest: Revision,
    pub holds: bool,
}

/// One step, service or scope of a flow's block, as `command.graph` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphStep {
    pub step: String,
    pub kind: StepKind,
    /// The scope around it; none at the top level.
    pub scope: Option<String>,
    /// Its child's ID; none for a scope.
    pub child: Option<CommandId>,
    /// The steps of its list it follows, by its `needs` or by default.
    pub follows: Vec<String>,
    /// Whether it is a clean-up step.
    pub always: bool,
    pub detached: bool,
}

string_enum! {
    /// The role a flow's steps give a child.
    pub enum ChildRole {
        Command = "command",
        Flow = "flow",
        Service = "service",
    }
}

/// One child a flow names, once. A child composition doesn't resolve has none of its own facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphChild {
    pub command_id: CommandId,
    pub kind: ChildRole,
    pub resolved: bool,
    pub name: Option<String>,
    pub title: Option<String>,
    pub risk: Option<ReportedRisk>,
    pub review_state: Option<ReviewState>,
    /// Whether it is an agent routine as `check` detects one, which is textual and best effort.
    pub agent_routine: Option<bool>,
    pub pin: Option<Pin>,
}

string_enum! {
    /// Where a flow's block reads a step's run.
    pub enum EdgeVia {
        Binding = "binding",
        Condition = "condition",
        ForEach = "for_each",
        DedupeKey = "dedupe_key",
        Output = "output",
    }
}

/// One place a flow's block reads a step's run: from the step read to the step that reads it,
/// none for one of the flow's own outputs, with the JSON Pointer of the reading member in the
/// block. `agent_fed` says an agent routine's run, or a sub-flow reaching one, is read; it never
/// says the edge is safe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphEdge {
    pub from: String,
    pub to: Option<String>,
    pub via: EdgeVia,
    pub field: String,
    pub agent_fed: bool,
}

/// `command.graph` result: a flow's graph from its current file and the catalogue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandGraphResult {
    pub command: CommandSummary,
    pub full_file_revision: Revision,
    pub executable_digest: Revision,
    /// The flow block as the file holds it (`spec/format/flow.schema.json`).
    pub flow: Map<String, Value>,
    pub steps: Vec<GraphStep>,
    pub children: Vec<GraphChild>,
    pub edges: Vec<GraphEdge>,
    /// The call steps and services whose runs receive the flow's scratch folder.
    pub scratch: Vec<String>,
}

/// One flow that uses a command: its review state, the steps and services of its current file
/// that name the command, what its approval in force pins of it, and its schedules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependent {
    pub flow: CommandSummary,
    pub review_state: Option<ReviewState>,
    pub steps: Vec<String>,
    pub pin: Option<Pin>,
    pub schedules: Vec<ScheduleId>,
}

/// `command.dependents` result: a page of the flows that use the command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandDependentsResult {
    pub command_id: CommandId,
    pub items: Vec<Dependent>,
    pub next_cursor: Option<String>,
}

/// `command.source` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSourceParams {
    pub command: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub revision: Option<Option<Revision>>,
}

/// `command.source` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSourceResult {
    /// None for a file that declares no ID, named by its path.
    pub command_id: Option<CommandId>,
    pub source: Source,
    pub full_file_revision: Revision,
    pub size: u64,
    pub encoding: Encoding,
    pub content: String,
}

/// `command.revisions` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandRevisionsParams {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

string_enum! {
    /// How a revision came to be observed.
    pub enum RevisionOrigin {
        ManagedWrite = "managed_write",
        ExternalEdit = "external_edit",
        Adoption = "adoption",
    }
}

/// One item of `command.revisions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionEntry {
    pub full_file_revision: Revision,
    pub observed_at: Time,
    pub origin: RevisionOrigin,
    pub principal_id: Option<PrincipalId>,
    pub executable_digest: Option<Revision>,
    pub approved: bool,
    /// When the current chain recorded the latest admission naming the revision; none when no
    /// admission does.
    pub approved_at: Option<Time>,
    pub source_retained: bool,
}

/// `command.revisions` result.
pub type CommandRevisionsResult = Listing<RevisionEntry>;

/// `proposal.create` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalCreateParams {
    pub root: String,
    pub path: String,
    pub content: String,
}

/// `proposal.create` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalCreateResult {
    pub command: WrittenCommand,
    pub diagnostics: Vec<Diagnostic>,
    /// Static notes on the author's text (`spec/format/advisories.md`), as `command.show`
    /// reports them for the written file.
    pub advisories: Vec<Advisory>,
    /// How many diagnostics with each `code` the review's bound left out, absent when it left
    /// none out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics_omitted: Option<BTreeMap<String, u64>>,
    /// How many advisories of each `kind` the review's bound left out, absent when it left none
    /// out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisories_omitted: Option<BTreeMap<String, u64>>,
}

/// `proposal.update` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalUpdateParams {
    pub command: String,
    pub expected_revision: Revision,
    /// The whole new content; exactly one of this and `edits`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    /// Replacements made in the file at `expected_revision`, in order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edits: Option<Vec<ProposalEdit>>,
}

/// One replacement of `proposal.update`'s `edits`: `old` occurs exactly once in the text the
/// edits before it leave, and becomes `new`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalEdit {
    pub old: String,
    pub new: String,
}

/// `proposal.update` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalUpdateResult {
    pub command: WrittenCommand,
    pub previous_revision: Revision,
    pub diagnostics: Vec<Diagnostic>,
    /// Static notes on the author's text (`spec/format/advisories.md`), as `command.show`
    /// reports them for the written file.
    pub advisories: Vec<Advisory>,
    /// How many diagnostics with each `code` the review's bound left out, absent when it left
    /// none out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics_omitted: Option<BTreeMap<String, u64>>,
    /// How many advisories of each `kind` the review's bound left out, absent when it left none
    /// out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisories_omitted: Option<BTreeMap<String, u64>>,
}

/// `proposal.adopt` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalAdoptParams {
    pub root: String,
    pub path: String,
    pub expected_revision: Revision,
}

/// `proposal.adopt` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalAdoptResult {
    pub command: WrittenCommand,
}

/// `proposal.archive` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalArchiveParams {
    pub command: String,
    pub expected_revision: Revision,
}

/// `proposal.archive` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalArchiveResult {
    pub command_id: CommandId,
    pub archived: bool,
    pub tombstone_revision: Revision,
}

/// `example.list` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExampleListParams {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_content: Option<bool>,
}

/// A file of a saved example case, with its content when asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExampleFile {
    pub path: String,
    pub size: u64,
    pub encoding: Encoding,
    pub content: String,
}

/// One saved example case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExampleCase {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<ExampleFile>>,
}

string_enum! {
    /// What a verification found for a digest and examples revision.
    pub enum VerificationStatus {
        Passed = "passed",
        Failed = "failed",
        Unverified = "unverified",
    }
}

/// What the examples say about one executable digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExampleVerification {
    pub executable_digest: Revision,
    pub examples_revision: Revision,
    pub status: VerificationStatus,
    pub verification_id: Option<VerificationId>,
}

/// `example.list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExampleListResult {
    pub command_id: CommandId,
    pub examples_revision: Option<Revision>,
    pub cases: Vec<ExampleCase>,
    pub verification: Vec<ExampleVerification>,
}

/// `example.put` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExamplePutParams {
    pub command: String,
    pub case: String,
    pub expected_examples_revision: Option<Revision>,
    pub files: Vec<FileEntry>,
}

/// `example.put` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExamplePutResult {
    pub command_id: CommandId,
    pub case: String,
    pub examples_revision: Revision,
    pub previous_examples_revision: Option<Revision>,
}

/// `example.remove` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExampleRemoveParams {
    pub command: String,
    pub case: String,
    pub expected_examples_revision: Revision,
}

/// `example.remove` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExampleRemoveResult {
    pub command_id: CommandId,
    pub case: String,
    pub examples_revision: Option<Revision>,
}

/// The command a preview resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewCommand {
    pub id: CommandId,
    pub root: String,
    pub name: String,
    pub full_file_revision: Revision,
    pub executable_digest: Revision,
    pub schema_digest: Revision,
}

/// One argument of a previewed argv, masked when it carries a sensitive value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgvItem {
    Text(String),
    Masked(Masked),
}

string_enum! {
    /// Where a run's variable comes from.
    pub enum EnvSource {
        Baseline = "baseline",
        Profile = "profile",
        Param = "param",
        Literal = "literal",
        Secret = "secret",
    }
}

/// A variable the run will receive. Secret and parameter values never appear.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedEnv {
    pub name: String,
    pub source: EnvSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// A profile with the revision in force.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileUse {
    pub name: String,
    pub revision: u64,
}

/// What the preview resolved without dispatching anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolved {
    /// What runs: a program, a Bash script, or a flow's steps.
    pub runner: CommandRunner,
    pub cwd: Option<String>,
    pub executable: Option<String>,
    pub argv: Vec<ArgvItem>,
    pub environment: Vec<ResolvedEnv>,
    pub profiles: Vec<ProfileUse>,
    pub timeout_seconds: u64,
}

string_enum! {
    /// A fact a preview couldn't resolve.
    pub enum UnresolvedFact {
        Cwd = "cwd",
        Executable = "executable",
        PathInput = "path_input",
        Secret = "secret",
        Profile = "profile",
        InputFile = "input_file",
    }
}

/// Why a fact stayed unresolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unresolved {
    pub fact: UnresolvedFact,
    pub field: Option<String>,
    pub reason: String,
}

string_enum! {
    /// What a preview knows about a gate.
    pub enum GateStatus {
        Pass = "pass",
        Fail = "fail",
        Unknown = "unknown",
    }
}

string_enum! {
    /// Whether a run the preview describes waits for the person's Touch ID before it starts.
    pub enum PreviewConfirmation {
        TouchId = "touch_id",
        None = "none",
    }
}

impl PreviewConfirmation {
    /// What `gates` say of the confirmation (`spec/protocol/operations.md`, `run.preview`): with
    /// the admission gate forecast to pass, `none` when the invocation gate passes, since a scope
    /// covers the inputs, and `touch_id` when it is unknown, since a confirmation decides it; none
    /// otherwise, since no run is known to start.
    pub fn of(gates: &[GateResult]) -> Option<Self> {
        let status = |name: &str| {
            gates
                .iter()
                .find(|gate| gate.gate == name)
                .map(|gate| gate.status)
        };
        match (status("admission"), status("invocation")) {
            (Some(GateStatus::Pass), Some(GateStatus::Pass)) => Some(Self::None),
            (Some(GateStatus::Pass), Some(GateStatus::Unknown)) => Some(Self::TouchId),
            _ => None,
        }
    }
}

/// One gate's standing in a preview. `gate` is a name from `spec/policy/gates.json`. A gate
/// forecast to fail carries the code and the details its refusal would carry, as
/// `spec/protocol/errors.json` defines them for that code; any other carries neither.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateResult {
    pub gate: String,
    pub status: GateStatus,
    pub code: Option<String>,
    pub details: Option<Map<String, Value>>,
}

/// What a preview shows of the command's own statements: its title and risk, and for a version 2
/// work command its `effects` and the `outputs` it declares. Each is the author's statement,
/// which Overcoil never checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreviewAuthored {
    pub title: String,
    pub risk: ReportedRisk,
    /// A work command's `effects`, `local` when it declares none; absent for any other command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<v2::Effects>,
    /// The value schema a work command declares as `outputs`; absent when it declares none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs: Option<Value>,
}

/// `run.preview` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunPreviewResult {
    pub simulated: bool,
    pub command: PreviewCommand,
    pub authored: PreviewAuthored,
    pub inputs: BoundInputs,
    pub resolved: Resolved,
    pub unresolved: Vec<Unresolved>,
    pub gates: Vec<GateResult>,
    /// The invocation fingerprint of what `run.request` would prepare from these inputs now;
    /// none when that preparation fails. It authorizes nothing.
    pub invocation_fingerprint: Option<String>,
    /// Whether the run waits for the person's Touch ID before it starts, as
    /// [`PreviewConfirmation::of`] reads `gates`; none when no run is known to start.
    #[serde(default)]
    pub confirmation: Option<PreviewConfirmation>,
    /// A flow's steps, services and scopes; absent for any other command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<FlowPreview>,
}

/// What a flow's preview shows of its own block, cut where it reaches its size bound
/// (`spec/protocol/operations.md`, `run.preview`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowPreview {
    pub steps: Vec<PreviewStep>,
    pub truncated: bool,
    /// How many entries the bound left out.
    pub omitted: u64,
}

/// One step, service or scope of a flow's own block in its preview, never a sub-flow's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewStep {
    pub step: String,
    pub kind: StepKind,
    /// The scope around it; none at the top level.
    pub scope: Option<String>,
    /// Its child; none for a scope.
    pub child: Option<PreviewChild>,
    /// The steps of its list it follows, by its `needs` or by default.
    pub follows: Vec<String>,
    /// Whether a condition guards it.
    pub conditional: bool,
    /// Whether it is a clean-up step.
    pub always: bool,
    pub person: Option<v2::Person>,
    pub for_each: Option<PreviewForEach>,
    pub poll: bool,
    pub retry: bool,
    pub detach: Option<PreviewDetach>,
    /// How long an offer it makes stays open, in seconds: its `offer_seconds`, or 86,400 when it
    /// leaves it out; none for a step that makes no offer.
    pub offer_seconds: Option<u64>,
    /// What each parameter of its child is bound to, by name.
    pub inputs: BTreeMap<String, PreviewInput>,
}

string_enum! {
    /// What a step's child is run as: a command, or a sub-flow.
    pub enum PreviewChildKind {
        Command = "command",
        Flow = "flow",
    }
}

/// A step's child by ID, with the name the catalogue resolves, none when it resolves none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewChild {
    pub command_id: CommandId,
    pub kind: PreviewChildKind,
    pub name: Option<String>,
}

/// A fan-out's bounds and the list it reads, never its items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewForEach {
    pub over: PreviewInput,
    pub max_items: u64,
    pub max_parallel: u64,
}

/// A hand-off's caps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewDetach {
    pub max_live: u64,
    pub max_per_day: u64,
}

string_enum! {
    /// What decides a value only a run knows.
    pub enum PreviewSource {
        Output = "output",
        Collect = "collect",
        Deliverable = "deliverable",
        Each = "each",
        Ready = "ready",
        Lease = "lease",
    }
}

/// How a flow's preview shows one value a step binds: known now, with the value, a sensitive one
/// masked; or decided at run time, with what decides it and a value schema of its type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "bound", rename_all = "snake_case")]
pub enum PreviewInput {
    Now {
        value: BoundValue,
    },
    RunTime {
        from: PreviewSource,
        /// The format area's value schema, or the empty schema when nothing types it.
        schema: Map<String, Value>,
    },
}

/// `run.request` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRequestResult {
    pub run_id: RunId,
    pub state: RunState,
    pub command: CommandSummary,
    pub requested_at: Time,
    pub confirmation_expires_at: Option<Time>,
}

/// `run.status` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunStatusResult {
    pub run: Run,
}

/// `run.output` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunOutputParams {
    pub run_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streams: Option<Vec<Stream>>,
}

/// `run.output` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunOutputResult {
    pub chunks: Vec<Chunk>,
    pub next_seq: u64,
    pub complete: bool,
}

/// `run.watch` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunWatchParams {
    pub run_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_output: Option<bool>,
}

/// `run.watch` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunWatchResult {
    pub subscription_id: SubscriptionId,
    pub state: RunState,
}

string_enum! {
    /// What `run.cancel` did.
    pub enum CancelOutcome {
        Requested = "requested",
        AlreadyRequested = "already_requested",
        NotNeeded = "not_needed",
    }
}

/// The highest index an items path holds (`spec/protocol/operations.schema.json`, `items_path`).
pub const ITEM_INDEX_MAX: u16 = 999;
/// The most indexes an items path holds: the fan-out scope's, then the step's own.
pub const ITEMS_PATH_MAX: usize = 2;

/// `run.cancel` parameters: the run, or with `step` the runs in flight of that step of the flow
/// run, and with `items` of one instance of it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunCancelParams {
    pub run_id: RunId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub step: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub items: Option<Option<Vec<u16>>>,
}

/// `run.cancel` result. `step_runs` is present only when the request named a step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCancelResult {
    pub run_id: RunId,
    pub state: RunState,
    pub cancel: CancelOutcome,
    pub before_dispatch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_runs: Option<Vec<StepRunCancel>>,
}

/// One run of a step in flight, with what a `run.cancel` naming the step did to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepRunCancel {
    pub run_id: RunId,
    pub state: RunState,
    pub cancel: CancelOutcome,
    pub before_dispatch: Option<bool>,
}

string_enum! {
    /// What a step row is: a call step, a service or a scope of a flow block.
    pub enum StepKind {
        Call = "call",
        Service = "service",
        Scope = "scope",
    }
}

string_enum! {
    /// Where a step's instance is (`spec/protocol/operations.md`, step rows).
    pub enum StepLane {
        Pending = "pending",
        Parked = "parked",
        Active = "active",
        Settled = "settled",
    }
}

string_enum! {
    /// What a pending, parked or active instance waits on.
    pub enum WaitingOn {
        Steps = "steps",
        Readiness = "readiness",
        MaxParallel = "max_parallel",
        Lease = "lease",
        Person = "person",
        NextAttempt = "next_attempt",
        Confirmation = "confirmation",
        RunAhead = "run_ahead",
        RunningLimit = "running_limit",
    }
}

string_enum! {
    /// How a step settled: the flow result's `settled`.
    pub enum StepSettled {
        Ran = "ran",
        Skipped = "skipped",
        Offered = "offered",
        HandedOff = "handed_off",
        Refused = "refused",
    }
}

string_enum! {
    /// Whether an offer is open, or how it closed.
    pub enum OfferState {
        Open = "open",
        Taken = "taken",
        Dismissed = "dismissed",
        Expired = "expired",
        ChildChanged = "child_changed",
    }
}

/// What an instance waits on, until when it ends on its own, and the runs it waits behind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepWaiting {
    pub on: WaitingOn,
    pub until: Option<Time>,
    pub run_ids: Vec<RunId>,
}

/// One dispatch of an instance: a run, or one attempt record of a poll's run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepAttempt {
    pub attempt: u64,
    pub claim: u64,
    pub run_id: RunId,
    pub state: RunState,
    pub started_at: Option<Time>,
    pub ended_at: Option<Time>,
    pub until_held: Option<bool>,
}

/// The run or the open offer that held a deduplicated hand-off's key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateOf {
    pub run_id: Option<RunId>,
    pub offer_id: Option<String>,
}

/// One instance of a step, service or scope of a flow's run. `reason` is a `skip_reason`,
/// `offer_reason` or `refusal_reason` of the schema, kept as its string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepRow {
    pub step: String,
    pub kind: StepKind,
    pub items: Vec<u16>,
    /// The label of the item the last index of `items` counts, read from its value.
    pub item_label: Option<String>,
    pub fans_out: bool,
    pub lane: StepLane,
    pub waiting: Option<StepWaiting>,
    pub settled: Option<StepSettled>,
    pub reason: Option<String>,
    pub failed: Option<bool>,
    pub run_id: Option<RunId>,
    pub run_state: Option<RunState>,
    pub task_status: Option<TaskStatus>,
    pub attempts: Vec<StepAttempt>,
    pub offer_id: Option<String>,
    pub offer_state: Option<OfferState>,
    pub handed_off_run_id: Option<RunId>,
    pub duplicate_of: Option<DuplicateOf>,
    pub began_at: Option<Time>,
    pub settled_at: Option<Time>,
}

/// `run.steps` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunStepsParams {
    pub run_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

/// `run.steps` result: a page of the flow's step rows, with the flow's run state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStepsResult {
    pub run_id: RunId,
    pub state: RunState,
    pub items: Vec<StepRow>,
    pub next_cursor: Option<String>,
}

/// `offer.list` parameters: a flow's run, to list only what it left for the person, or null
/// for every flow run the principal observes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferListParams {
    /// Absent and null alike list every flow run's; the outer `None` is an absent member.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub run_id: Option<Option<RunId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

string_enum! {
    /// What a flow left for the person: an open offer, or a waiting step parked on them.
    pub enum PendingPersonKind {
        Offer = "offer",
        WaitingStep = "waiting_step",
    }
}

string_enum! {
    /// Why a step made an offer, and why the offer needs the person.
    pub enum OfferReason {
        PersonOffer = "person_offer",
        LiveCap = "live_cap",
        DailyCap = "daily_cap",
    }
}

/// An open offer, or a waiting step parked on the person, as `offer.list` lists it. A waiting
/// step has no `offer_id`, `inputs` or `reason`: its run's inputs are bound only when the person
/// opens it. `item_label` labels the fan-out item an offer was made for, from what its inputs hold
/// of that item, and is none for a waiting step. `made_at` is when the offer was made or the step parked, and `expires_at` the
/// wall-clock instant recorded then for the end of its lifetime or its `wait_seconds`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingPerson {
    pub kind: PendingPersonKind,
    pub offer_id: Option<String>,
    pub run_id: RunId,
    pub flow: CommandSummary,
    pub step: String,
    pub items: Vec<u16>,
    pub item_label: Option<String>,
    pub child: CommandSummary,
    pub inputs: Option<BoundInputs>,
    pub reason: Option<OfferReason>,
    pub made_at: Time,
    pub expires_at: Time,
}

/// `offer.list` result: a page of what flows left for the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferListResult {
    pub items: Vec<PendingPerson>,
    pub next_cursor: Option<String>,
}

/// `result.get` result. `result` follows `spec/results/`. `flow_result` is present only for a
/// flow's run, null until it ends and then its flow result (`spec/results/flow-result.schema.json`),
/// which this crate carries as data, as it does `result`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResultGetResult {
    pub run_id: RunId,
    pub state: RunState,
    pub process_outcome: Option<ProcessOutcome>,
    pub task_outcome: Option<TaskOutcome>,
    pub result: Option<Map<String, Value>>,
    pub result_diagnostics: Vec<Diagnostic>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub flow_result: Option<Option<Map<String, Value>>>,
}

/// The last measurement of a command's routine state directory (`spec/results/run-directories.md`,
/// Routine state), counted up to the bound.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineState {
    pub size_bytes: u64,
    pub files: u64,
    pub over_limit: bool,
    pub measured_at: Time,
}

/// `artifact.list` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactListParams {
    pub run_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

string_enum! {
    /// Why an artifact's content is gone (`spec/storage/retention.md`).
    pub enum ArtifactRemovalReason {
        Expired = "expired",
        Person = "person",
        Missing = "missing",
        MetadataOnly = "metadata_only",
    }
}

/// One item of `artifact.list`: an admitted artifact, whose metadata stays after its content is
/// removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactEntry {
    pub name: String,
    pub size: u64,
    pub media_type: Option<String>,
    pub created_at: Time,
    pub expires_at: Option<Time>,
    /// When the content was removed, and none while it is kept.
    pub removed_at: Option<Time>,
    /// Why the content was removed, exactly when `removed_at` is set.
    pub removal_reason: Option<ArtifactRemovalReason>,
}

/// `artifact.list` result.
pub type ArtifactListResult = Listing<ArtifactEntry>;

/// `artifact.read` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactReadParams {
    pub run_id: RunId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u64>,
}

/// `artifact.read` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactReadResult {
    pub name: String,
    pub size: u64,
    pub offset: u64,
    pub length: u64,
    pub encoding: Encoding,
    pub data: String,
    pub eof: bool,
}

/// `state.list` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateListParams {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

/// One regular file of a command's routine state, by its path relative to the directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateFile {
    pub path: String,
    pub size: u64,
}

/// `state.list` result: a page of the directory's files and the command's last measurement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateListResult {
    pub command_id: CommandId,
    pub items: Vec<StateFile>,
    pub next_cursor: Option<String>,
    pub routine_state: Option<RoutineState>,
}

/// `state.read` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateReadParams {
    pub command: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u64>,
}

/// `state.read` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateReadResult {
    pub path: String,
    pub size: u64,
    pub offset: u64,
    pub length: u64,
    pub encoding: Encoding,
    pub data: String,
    pub eof: bool,
}

string_enum! {
    /// The decision a client's request asks the person for (`spec/policy/decisions.md`,
    /// requests).
    pub enum ClientRequestKind {
        ProfileSave = "profile_save",
        ProfileDelete = "profile_delete",
        GrantCapability = "grant_capability",
        Artifact = "artifact",
        StateReset = "state_reset",
        RegisterRoot = "register_root",
        Retention = "retention",
        SecretImport = "secret_import",
        SecretAdd = "secret_add",
    }
}

string_enum! {
    /// Where a client's request stands.
    pub enum ClientRequestState {
        Pending = "pending",
        Decided = "decided",
        Declined = "declined",
        Expired = "expired",
    }
}

/// `request.create` parameters: the kind, and the decision in the form the operation that
/// answers the kind takes it, without presence, which the runtime reads by the kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestCreateParams {
    pub kind: ClientRequestKind,
    pub decision: Map<String, Value>,
}

/// `secret.add` parameters: the slot and the value typed into the command line. `Debug`
/// withholds the value, which only the runtime's memory holds until the person decides.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretAddParams {
    pub slot: String,
    pub value: String,
}

impl std::fmt::Debug for SecretAddParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretAddParams")
            .field("slot", &self.slot)
            .field("value", &"withheld")
            .finish()
    }
}

/// `request.create` result: the request's own ID, which is not the envelope's `request_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestCreateResult {
    pub request_id: String,
    pub state: ClientRequestState,
}

/// `request.status` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestStatusParams {
    pub request_id: String,
}

/// One client's request, as `request.status` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientRequest {
    pub request_id: String,
    pub kind: ClientRequestKind,
    pub decision: Map<String, Value>,
    pub state: ClientRequestState,
    pub created_at: Time,
    pub expires_at: Time,
    pub ended_at: Option<Time>,
    pub note: Option<String>,
    /// For a decided `secret_import` request, each entry that gave no value; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failures: Option<Vec<crate::decisions::SecretImportFailure>>,
}

/// `verify.request` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyRequestParams {
    pub command: String,
    pub cases: Vec<String>,
    pub expected_revision: Option<Revision>,
}

string_enum! {
    /// Where a verification stands.
    pub enum VerifyState {
        InProgress = "in_progress",
        Passed = "passed",
        Failed = "failed",
        Incomplete = "incomplete",
        Rejected = "rejected",
    }
}

/// One run a verification started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyRun {
    pub case: String,
    pub repetition: u64,
    pub run_id: RunId,
    pub state: RunState,
}

/// `verify.request` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyRequestResult {
    pub verification_id: VerificationId,
    pub command_id: CommandId,
    pub full_file_revision: Revision,
    pub examples_revision: Revision,
    pub state: VerifyState,
    pub runs: Vec<VerifyRun>,
}

/// `verify.status` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyStatusParams {
    pub verification_id: VerificationId,
}

/// One repetition of a case in progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyRepetition {
    pub run_id: RunId,
    pub state: RunState,
    pub passed: Option<bool>,
}

/// One case of a verification in progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyCase {
    pub case: String,
    pub passed: Option<bool>,
    pub repetitions: Vec<VerifyRepetition>,
}

/// `verify.status` result. `record` follows `spec/results/` once the verification completes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerifyStatusResult {
    pub verification_id: VerificationId,
    pub command_id: CommandId,
    pub executable_digest: Revision,
    pub examples_revision: Revision,
    pub state: VerifyState,
    pub cases: Vec<VerifyCase>,
    pub record: Option<Map<String, Value>>,
    /// The refusal that rejected the whole verification; none for any other.
    pub rejection: Option<ProtocolError>,
}

/// `history.list` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<SubjectKind>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub command: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub since: Option<Option<Time>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub until: Option<Option<Time>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

/// One item of `history.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub entry_id: String,
    pub kind: SubjectKind,
    pub at: Time,
    pub command_id: Option<CommandId>,
    pub run_id: Option<RunId>,
    pub verification_id: Option<VerificationId>,
    pub schedule_id: Option<ScheduleId>,
    pub principal_id: Option<PrincipalId>,
    /// The principal's name and kind, as `run.status` names a run's requester.
    pub principal_name: Option<String>,
    pub principal_kind: Option<ClientKind>,
    pub state: String,
    pub summary: String,
    pub note: Option<String>,
    /// A run entry's task outcome and rejection code; none for every other kind.
    pub task_outcome: Option<TaskOutcome>,
    pub rejection_code: Option<String>,
}

/// `history.list` result.
pub type HistoryListResult = Listing<HistoryEntry>;

string_enum! {
    /// What a problem is (`spec/protocol/operations.md`, problems).
    pub enum ProblemKind {
        DecisionRefused = "decision_refused",
        RunRejected = "run_rejected",
        RunFailed = "run_failed",
        OccurrenceBlocked = "occurrence_blocked",
    }
}

string_enum! {
    /// Which problems `problem.list` lists by their resolution.
    pub enum ProblemState {
        Open = "open",
        Resolved = "resolved",
        All = "all",
    }
}

string_enum! {
    /// Whether a refused decision's challenge or the decision itself was refused.
    pub enum ProblemStage {
        Challenge = "challenge",
        Decision = "decision",
    }
}

string_enum! {
    /// What resolved a problem.
    pub enum ProblemResolution {
        LaterSuccess = "later_success",
        Approved = "approved",
        Archived = "archived",
        Decided = "decided",
    }
}

/// `problem.list` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProblemListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<ProblemKind>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub command: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<ProblemState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

/// A step run's flow run and step, which its problem names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemFlowStep {
    pub flow_run_id: RunId,
    pub step: String,
}

/// The occurrence an occurrence's problem names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemOccurrence {
    pub schedule_id: ScheduleId,
    pub revision: u64,
    pub due_at: Time,
}

/// A refused decision's own operation and the stage that refused it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemDecision {
    pub operation: String,
    pub stage: ProblemStage,
}

/// How a failed run's process ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemFailure {
    pub exit_code: Option<i64>,
    pub signal: Option<String>,
    pub spawn_error: Option<String>,
}

/// One entry of the problem log: what went wrong, why, about what, the next step, and whether the
/// runtime resolved it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    pub problem_id: String,
    pub kind: ProblemKind,
    pub recorded_at: Time,
    pub command: Option<CommandSummary>,
    pub run_id: Option<RunId>,
    pub flow_step: Option<ProblemFlowStep>,
    pub occurrence: Option<ProblemOccurrence>,
    pub decision: Option<ProblemDecision>,
    pub code: Option<String>,
    pub reason: Option<String>,
    pub message: String,
    pub field: Option<String>,
    pub details: Option<Map<String, Value>>,
    pub next_step: Option<NextStep>,
    pub failure: Option<ProblemFailure>,
    pub resolved_at: Option<Time>,
    pub resolved_by: Option<ProblemResolution>,
}

/// `problem.list` result.
pub type ProblemListResult = Listing<Problem>;

/// `problem.show` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProblemShowParams {
    pub problem_id: String,
}

/// `problem.show` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProblemShowResult {
    pub problem: Problem,
}

string_enum! {
    /// How much a runtime log entry matters (`spec/storage/runtime-log.md`).
    pub enum LogLevel {
        Info = "info",
        Warning = "warning",
        Error = "error",
    }
}

impl LogLevel {
    /// Whether an entry at this level is shown to a reader that asked for `min` or above.
    pub const fn at_least(self, min: Self) -> bool {
        const fn rank(level: LogLevel) -> u8 {
            match level {
                LogLevel::Info => 0,
                LogLevel::Warning => 1,
                LogLevel::Error => 2,
            }
        }
        rank(self) >= rank(min)
    }
}

string_enum! {
    /// What a runtime log entry records (`spec/storage/runtime-log.md`, entries).
    pub enum LogEvent {
        RuntimeStarted = "runtime_started",
        RuntimeStartFailed = "runtime_start_failed",
        StoreCreated = "store_created",
        StoreMigrated = "store_migrated",
        IntegrityLockdown = "integrity_lockdown",
        RuntimeDraining = "runtime_draining",
        RuntimeStopping = "runtime_stopping",
        RuntimeStopped = "runtime_stopped",
        RuntimeQuitRefused = "runtime_quit_refused",
        NotificationServiceLost = "notification_service_lost",
        SessionFailed = "session_failed",
        PeerRefused = "peer_refused",
        ProblemRecorded = "problem_recorded",
        Panic = "panic",
        ScheduleMissed = "schedule_missed",
        ScheduleUnreadable = "schedule_unreadable",
        SchedulerFailed = "scheduler_failed",
        SchedulesHeld = "schedules_held",
        PowerStateStuck = "power_state_stuck",
        ProcessesLeftRunning = "processes_left_running",
        RunRecordFailed = "run_record_failed",
        DispatchFailed = "dispatch_failed",
        StoreReadFailed = "store_read_failed",
        HousekeepingFailed = "housekeeping_failed",
        ProblemNotRecorded = "problem_not_recorded",
        CatalogueScanFailed = "catalogue_scan_failed",
        WatchFailed = "watch_failed",
        KeychainItemLeft = "keychain_item_left",
        KeychainRestoreFailed = "keychain_restore_failed",
        FileMoveFailed = "file_move_failed",
        RaycastExportFailed = "raycast_export_failed",
        UnapprovedBundleFailed = "unapproved_bundle_failed",
        KeepAwakeFailed = "keep_awake_failed",
        UpdateChecked = "update_checked",
        UpdateInstalled = "update_installed",
        UpdateRolledBack = "update_rolled_back",
    }
}

/// The problem or schedule a runtime log entry is about, each present only when it applies.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogIds {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_id: Option<ScheduleId>,
}

/// One line of the runtime log, as the file holds it and `log.read` returns it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub at: Time,
    pub level: LogLevel,
    pub event: LogEvent,
    pub message: String,
    pub code: Option<String>,
    pub ids: LogIds,
}

/// `log.read` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogReadParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_level: Option<LogLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<LogEvent>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub since: Option<Option<Time>>,
}

/// `log.read` result: the newest matching entries, oldest first, and whether older matching
/// entries were left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogReadResult {
    pub entries: Vec<LogEntry>,
    pub truncated: bool,
}

/// `repair.build` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepairBuildParams {
    pub run_id: RunId,
    pub note: Option<String>,
}

/// `repair.build` result.
pub type RepairBuildResult = RepairPackageCore;

/// The most bytes of each output stream a repair package carries; a longer stream keeps its
/// first and last halves (`spec/results/corrections.md`).
pub const REPAIR_OUTPUT_BOUND: usize = 65_536;

/// `repair.get` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepairGetParams {
    pub repair_package_id: RepairPackageId,
}

/// `repair.get` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepairGetResult {
    #[serde(flatten)]
    pub core: RepairPackageCore,
    pub created_by: Option<PrincipalId>,
    pub shared_with: Option<Vec<PrincipalId>>,
}

/// `schedule.list` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleListParams {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub command: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

/// `schedule.list` result.
pub type ScheduleListResult = Listing<ScheduleCore>;

/// `schedule.show` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleShowParams {
    pub schedule_id: ScheduleId,
}

/// `schedule.show` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduleShowResult {
    #[serde(flatten)]
    pub core: ScheduleCore,
    pub schedule: Schedule,
    pub recent_occurrences: Vec<Occurrence>,
    /// The command's approval in force: its current admission generation when no revocation
    /// covers it, null otherwise. An enabling decision names it.
    pub admission_generation: Option<u64>,
    /// The `schedule_refused` reason an enabling decision against `admission_generation` would
    /// get from the requirements other than state, or none. It forecasts and decides nothing.
    pub enable_refusal: Option<EnableRefusal>,
    /// For a schedule of a flow, what each call step and service does when the schedule requests
    /// the flow, in written order; absent for any other command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_forecasts: Option<Vec<crate::scheduling::StepForecast>>,
}

string_enum! {
    /// The enabling requirements other than state that `schedule.show` forecasts, by the
    /// `schedule_refused` reason each gives (`spec/scheduling/errors.json`).
    pub enum EnableRefusal {
        GenerationNotCurrent = "generation_not_current",
        ServiceOnly = "service_only",
        PolicyNotAllowScoped = "policy_not_allow_scoped",
        ScopeDoesNotCover = "scope_does_not_cover",
        FlowWaitsForPerson = "flow_waits_for_person",
        FlowNotUnattended = "flow_not_unattended",
    }
}

/// `app.open` parameters. `target`'s members depend on the view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppOpenParams {
    pub view: AppView,
    pub target: Map<String, Value>,
}

/// `app.open` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppOpenResult {
    pub view: AppView,
    pub opened: bool,
}

string_enum! {
    /// Whether a root's directory can be reached.
    pub enum RootState {
        Available = "available",
        Unavailable = "unavailable",
    }
}

/// One item of `root.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootEntry {
    pub root_id: RootId,
    pub name: String,
    pub path: String,
    pub state: RootState,
    pub registered_at: Time,
    pub writable: bool,
}

/// `root.list` result.
pub type RootListResult = Listing<RootEntry>;

/// One item of `profile.list`: a stored profile, or a shipped preset no stored profile of its
/// name holds, with `stored` false at the revision its first grant stores.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileEntry {
    pub name: String,
    pub revision: u64,
    pub preset: Option<String>,
    pub stored: bool,
    pub used_by: u64,
}

/// `profile.list` result.
pub type ProfileListResult = Listing<ProfileEntry>;

/// `profile.show` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileShowParams {
    pub name: String,
}

/// `profile.show` result. `profile` follows `spec/environment/`. `stored` is false for a shipped
/// preset no grant has stored, shown at the revision its first grant stores.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfileShowResult {
    pub name: String,
    pub revision: u64,
    pub preset: Option<String>,
    pub stored: bool,
    pub profile: Map<String, Value>,
    pub used_by: Vec<CommandId>,
}

/// A grant of one slot to one command's variable, by an approval in force, at the executable
/// digest it covers: `operations.schema.json`'s `secret_grant_use`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretGrantEntry {
    pub command_id: CommandId,
    pub variable: String,
    pub executable_digest: Revision,
}

/// A command whose current file names a slot for one variable, whether or not an approval grants
/// it: `operations.schema.json`'s `secret_reference_use`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretReferenceEntry {
    pub command_id: CommandId,
    pub variable: String,
}

/// One item of `secret.list`. A slot name grants nothing and is never a value, and
/// `value_set_at` is a time that says nothing about the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretEntry {
    pub slot: String,
    pub created_at: Time,
    /// When the slot's value was last set: its creation, or the latest replacement.
    pub value_set_at: Time,
    pub grants: Vec<SecretGrantEntry>,
    pub referenced_by: Vec<SecretReferenceEntry>,
}

/// `secret.list` result.
pub type SecretListResult = Listing<SecretEntry>;

string_enum! {
    /// The one export target.
    pub enum ExportTarget {
        Raycast = "raycast",
    }
}

/// `export.status` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportStatusParams {
    pub target: ExportTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
}

string_enum! {
    /// Whether an exported file matches what the runtime would generate.
    pub enum ExportState {
        Current = "current",
        Stale = "stale",
        UserEdited = "user_edited",
        Missing = "missing",
    }
}

/// One item of `export.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportEntry {
    pub command_id: CommandId,
    pub path: String,
    pub schema_revision: Revision,
    pub metadata_revision: Revision,
    pub generated_file_hash: Revision,
    /// When Overcoil last wrote the shim.
    pub generated_at: Time,
    pub state: ExportState,
}

/// `export.status` result: the export folder and a page of its manifest rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportStatusResult {
    /// The export folder's absolute path.
    pub folder: String,
    pub items: Vec<ExportEntry>,
    pub next_cursor: Option<String>,
}

/// `export.raycast` parameters, which name nothing: each file's `buttons` says which commands
/// are exported.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportRaycastParams {}

string_enum! {
    /// Whether an export added a shim or replaced its own unedited one.
    pub enum ExportChange {
        Added = "added",
        Changed = "changed",
    }
}

string_enum! {
    /// Why an export left a path alone.
    pub enum ExportConflictReason {
        UserEdited = "user_edited",
        NotOwned = "not_owned",
    }
}

/// One shim an export wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportWritten {
    pub command_id: CommandId,
    pub path: String,
    pub change: ExportChange,
}

/// One shim an export left unchanged or removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportFile {
    pub command_id: CommandId,
    pub path: String,
}

/// One path an export left alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportConflict {
    pub command_id: CommandId,
    pub path: String,
    pub reason: ExportConflictReason,
}

/// `export.raycast` result, each path relative to `folder`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportRaycastResult {
    pub folder: String,
    pub written: Vec<ExportWritten>,
    pub unchanged: Vec<ExportFile>,
    pub removed: Vec<ExportFile>,
    pub conflicts: Vec<ExportConflict>,
}

/// `key.record` parameters: the command a Stream Deck key names, which the runtime records
/// without looking it up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyRecordParams {
    pub command_id: CommandId,
}

/// `key.record` result: empty.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyRecordResult {}

/// `retention.show` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionShowParams {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub command: Option<Option<String>>,
    /// Whether to measure what the scope keeps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<bool>,
    /// Limits to preview: what the retention job would remove at once under them, removing
    /// nothing.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub preview: Option<Option<crate::decisions::RetentionChoice>>,
}

/// `retention.show` result: the global limits in force, never null, and the named command's
/// own values, each null where the global value applies; `usage` and `preview` exactly when the
/// parameters ask for them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionShowResult {
    pub global: crate::decisions::RetentionChoice,
    pub command: Option<crate::decisions::RetentionChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<RetentionUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<RetentionPreview>,
}

/// What the store keeps for a retention scope: `operations.schema.json`'s `retention_usage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RetentionUsage {
    /// Every run of the scope; retention never removes a run's row.
    pub runs: u64,
    /// The terminal runs whose output and result are still kept.
    pub runs_with_payloads: u64,
    /// The captured output bytes stored for those runs.
    pub output_bytes: u64,
    /// The artifacts whose content is kept, with the sizes they were admitted with.
    pub artifacts: u64,
    pub artifact_bytes: u64,
    /// The latest measurements of the scope's routine state directories.
    pub state_bytes: u64,
    pub state_files: u64,
}

/// What the retention job would remove at once under a preview's limits:
/// `operations.schema.json`'s `retention_preview`. Reading it removes nothing, and it never
/// counts artifact content, which keeps the expiry it was admitted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RetentionPreview {
    /// The runs whose output and result it would remove, and their stored output bytes.
    pub runs: u64,
    pub output_bytes: u64,
    pub repair_packages: u64,
    /// The source revisions whose bytes it would remove, and those bytes.
    pub source_revisions: u64,
    pub source_bytes: u64,
}

/// `doctor.report` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorReportParams {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nullable"
    )]
    pub checks: Option<Option<Vec<String>>>,
}

/// `doctor.report` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DoctorReportResult {
    pub generated_at: Time,
    pub findings: Vec<Finding>,
    pub probes_available: Vec<String>,
}

/// `doctor.probe` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorProbeParams {
    pub checks: Vec<String>,
}

/// What one probe did, and what it discloses about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Probe {
    pub check: String,
    pub ran: bool,
    pub disclosure: String,
}

/// `doctor.probe` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DoctorProbeResult {
    pub findings: Vec<Finding>,
    pub probes: Vec<Probe>,
}

string_enum! {
    /// The topics `events.watch` can subscribe to.
    pub enum Topic {
        Runs = "runs",
        Catalogue = "catalogue",
        Schedules = "schedules",
        Attention = "attention",
        Runtime = "runtime",
    }
}

/// `events.watch` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventsWatchParams {
    pub topics: Vec<Topic>,
}

/// `events.watch` result.
pub type EventsWatchResult = SubscriptionResult;

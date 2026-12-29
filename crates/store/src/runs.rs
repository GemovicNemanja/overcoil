//! The run transactions of `spec/storage/transactions.md`: request, confirm, decline, expire,
//! dispatch, started, output, cancel, finish and recover, and the reads the runtime serves
//! `run.status` and `run.output` from, the dispatch record's prepared invocation among them.
//!
//! Every transaction is one `BEGIN IMMEDIATE` on the writing connection. The runtime decides;
//! the store reads every fact the decision needs inside the transaction, hands them to the
//! runtime's closure, and writes what the closure decided before the commit, so no fact can
//! change between the check and the decision. The request, expire and dispatch transactions
//! verify the chain inside the transaction and hand the runtime its records with the integrity
//! they observed; in lockdown there are no records, and the runtime's integrity gate refuses.
//!
//! The request, confirm, expire, dispatch, started, output, cancel and finish transactions take a
//! `crash` argument, asked at each of their points in `spec/storage/crash-points.json`; when it
//! answers true the transaction stops there with [`StoreError::Crashed`], as a killed process
//! would, leaving an uncommitted transaction to roll back. The runtime always passes [`never`].
//!
//! Every transaction that changes a run's state or stores its output also records a
//! [`RunChange`] once its commit returns, which the runtime takes with
//! [`Store::take_run_changes`] and delivers to the clients watching the run. A change is never
//! recorded before the commit that holds it.

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use overcoil_protocol::ops::ClientKind;

use crate::chain::{ChainRecord, Integrity, StoreError, read_chain};
use crate::invocation::{ConfirmationPolicy, ConfirmationState, PreparedInvocation};
use crate::open::Store;
use crate::profiles::{ProfileRow, read_profiles};

/// The crash points of the run transactions, in `spec/storage/crash-points.json`'s words and
/// order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    /// The dedup row and the run row were inserted.
    RequestBeforeCommit,
    /// The request's commit returned.
    RequestAfterCommit,
    /// The run was set to `queued`.
    ConfirmBeforeCommit,
    /// The confirm's commit returned.
    ConfirmAfterCommit,
    /// The ended confirmations and their runs were written.
    ExpireBeforeCommit,
    /// The expire's commit returned.
    ExpireAfterCommit,
    /// Every gate fact was read and evaluated.
    DispatchAfterGateReads,
    /// The confirmation was set to `used`, or the scope use recorded.
    DispatchAfterConsumption,
    /// The dispatch record was inserted and the run set to `starting`.
    DispatchBeforeCommit,
    /// The refusal was written to the run.
    DispatchBlockedBeforeCommit,
    /// The refusal's commit returned.
    DispatchBlockedAfterCommit,
    /// The dispatch's commit returned, before the run directory exists.
    DispatchAfterCommit,
    /// The run was set to `running` with its process.
    StartedBeforeCommit,
    /// The started commit returned.
    StartedAfterCommit,
    /// A batch of chunks was inserted and `last_output_seq` moved.
    OutputBeforeCommit,
    /// The output commit returned.
    OutputAfterCommit,
    /// The cancellation was written.
    CancelBeforeCommit,
    /// The cancel commit returned.
    CancelAfterCommit,
    /// The terminal state and the process outcome were written.
    FinishBeforeCommit,
    /// The finish commit returned.
    FinishAfterCommit,
}

impl Point {
    pub const ALL: [Self; 20] = [
        Self::RequestBeforeCommit,
        Self::RequestAfterCommit,
        Self::ConfirmBeforeCommit,
        Self::ConfirmAfterCommit,
        Self::ExpireBeforeCommit,
        Self::ExpireAfterCommit,
        Self::DispatchAfterGateReads,
        Self::DispatchAfterConsumption,
        Self::DispatchBeforeCommit,
        Self::DispatchBlockedBeforeCommit,
        Self::DispatchBlockedAfterCommit,
        Self::DispatchAfterCommit,
        Self::StartedBeforeCommit,
        Self::StartedAfterCommit,
        Self::OutputBeforeCommit,
        Self::OutputAfterCommit,
        Self::CancelBeforeCommit,
        Self::CancelAfterCommit,
        Self::FinishBeforeCommit,
        Self::FinishAfterCommit,
    ];

    /// The registry's name for the point.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RequestBeforeCommit => "request.before_commit",
            Self::RequestAfterCommit => "request.after_commit",
            Self::ConfirmBeforeCommit => "confirm.before_commit",
            Self::ConfirmAfterCommit => "confirm.after_commit",
            Self::ExpireBeforeCommit => "expire.before_commit",
            Self::ExpireAfterCommit => "expire.after_commit",
            Self::DispatchAfterGateReads => "dispatch.after_gate_reads",
            Self::DispatchAfterConsumption => "dispatch.after_consumption",
            Self::DispatchBeforeCommit => "dispatch.before_commit",
            Self::DispatchBlockedBeforeCommit => "dispatch.blocked_before_commit",
            Self::DispatchBlockedAfterCommit => "dispatch.blocked_after_commit",
            Self::DispatchAfterCommit => "dispatch.after_commit",
            Self::StartedBeforeCommit => "started.before_commit",
            Self::StartedAfterCommit => "started.after_commit",
            Self::OutputBeforeCommit => "output.before_commit",
            Self::OutputAfterCommit => "output.after_commit",
            Self::CancelBeforeCommit => "cancel.before_commit",
            Self::CancelAfterCommit => "cancel.after_commit",
            Self::FinishBeforeCommit => "finish.before_commit",
            Self::FinishAfterCommit => "finish.after_commit",
        }
    }
}

/// The `crash` argument that never stops a transaction, which is what the runtime passes.
pub fn never(_: Point) -> bool {
    false
}

/// The crash points of the startup recover transaction, in `spec/storage/crash-points.json`'s
/// words and order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoverPoint {
    /// Every settlement was written; the transaction has not committed.
    BeforeCommit,
    /// The recover's commit returned.
    AfterCommit,
}

impl RecoverPoint {
    pub const ALL: [Self; 2] = [Self::BeforeCommit, Self::AfterCommit];

    /// The registry's name for the point.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BeforeCommit => "recover.before_commit",
            Self::AfterCommit => "recover.after_commit",
        }
    }
}

/// The schedule pause cause the recover transaction records when a run of the schedule ends
/// `interrupted_unknown`: the `paused` state's cause in `spec/scheduling/states.json`.
pub const INTERRUPTED_RUN_CAUSE: &str = "interrupted_run";

/// The occurrence reason the recover transaction records for a scheduled run it finds queued
/// (`spec/scheduling/reasons.json`).
pub const RUNTIME_RESTARTED_REASON: &str = "runtime_restarted";

/// Stops the recover transaction at `point` when `crash` asks for it.
fn stop_recover_at(
    crash: &mut dyn FnMut(RecoverPoint) -> bool,
    point: RecoverPoint,
) -> Result<(), StoreError> {
    if crash(point) {
        Err(StoreError::RecoverCrashed(point))
    } else {
        Ok(())
    }
}

/// Stops the transaction at `point` when `crash` asks for it.
fn stop_at(crash: &mut dyn FnMut(Point) -> bool, point: Point) -> Result<(), StoreError> {
    if crash(point) {
        Err(StoreError::Crashed(point))
    } else {
        Ok(())
    }
}

/// The run states that hold a queue slot or a running slot.
pub const ACTIVE_STATES: [&str; 4] = ["awaiting_confirmation", "queued", "starting", "running"];

/// The states a run ends in (`ARCHITECTURE.md` section 5.5).
pub const TERMINAL_STATES: [&str; 6] = [
    "succeeded",
    "failed",
    "cancelled",
    "timed_out",
    "interrupted_unknown",
    "rejected",
];

/// Whether `state` is one a run ends in.
pub fn is_terminal(state: &str) -> bool {
    TERMINAL_STATES.contains(&state)
}

/// A change to a run that a commit made durable, in the order the commits returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunChange {
    /// The run moved to `state`. `at` is the instant the transaction recorded for the change,
    /// or none when it recorded none, as for a confirmation. `rejection_json` is the run's
    /// rejection once it is `rejected`.
    State {
        run_id: String,
        command_id: String,
        state: String,
        at: Option<i64>,
        rejection_json: Option<String>,
    },
    /// Output chunks through `last_seq` are stored.
    Output { run_id: String, last_seq: u64 },
    /// A flow transaction changed what the step rows of the flow's run `flow_run_id` are read
    /// from: its instances, its step runs' parentage, readiness and attempt records, or its
    /// offers. A step row also reads the state of the runs it names and of the runs a queued step
    /// waits behind, so a `State` change can change one too.
    Steps { flow_run_id: String },
}

/// What the cancel transaction did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelOutcome {
    /// No run has the ID.
    NotFound,
    /// The run was before the dispatch boundary: it is `cancelled` now, and nothing starts.
    Cancelled(Box<RunRow>),
    /// The run was past the boundary: the cancellation is recorded, and the process is the
    /// runtime's to stop.
    Recorded(Box<RunRow>),
    /// A cancellation was already recorded; nothing was written.
    AlreadyRequested(Box<RunRow>),
    /// The run had ended; nothing was written.
    NotNeeded(Box<RunRow>),
}

/// What the `principals` table holds about a principal: the key, the claims and the creation
/// time. Whether it is enrolled is the chain's fact.
#[derive(Clone, PartialEq, Eq)]
pub struct PrincipalRow {
    pub principal_id: String,
    pub name: String,
    pub kind: ClientKind,
    pub display_name: String,
    pub client_version: String,
    pub claimed_info_json: String,
    pub key: [u8; 32],
    pub created_at: i64,
}

impl std::fmt::Debug for PrincipalRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrincipalRow")
            .field("principal_id", &self.principal_id)
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("display_name", &self.display_name)
            .field("client_version", &self.client_version)
            .field("key", &"[redacted]")
            .field("created_at", &self.created_at)
            .finish()
    }
}

/// The columns [`RawPrincipal::read`] reads, in its order.
pub(crate) const PRINCIPAL_COLUMNS: &str =
    "principal_id, name, kind, display_name, client_version, claimed_info_json, key, created_at";

/// A `principals` row as SQLite hands it back, before its kind and key are checked.
pub(crate) struct RawPrincipal {
    principal_id: String,
    name: String,
    kind: String,
    display_name: String,
    client_version: String,
    claimed_info_json: String,
    key: Vec<u8>,
    created_at: i64,
}

impl RawPrincipal {
    /// Reads [`PRINCIPAL_COLUMNS`] from the start of a row.
    pub(crate) fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            principal_id: row.get(0)?,
            name: row.get(1)?,
            kind: row.get(2)?,
            display_name: row.get(3)?,
            client_version: row.get(4)?,
            claimed_info_json: row.get(5)?,
            key: row.get(6)?,
            created_at: row.get(7)?,
        })
    }

    pub(crate) fn into_row(self) -> Result<PrincipalRow, StoreError> {
        let kind = ClientKind::ALL
            .iter()
            .copied()
            .find(|k| k.as_str() == self.kind)
            .ok_or_else(|| StoreError::Invalid {
                what: format!("principal kind {}", self.kind),
            })?;
        let key: [u8; 32] = self.key.try_into().map_err(|_| StoreError::Invalid {
            what: "a principal key is not 32 bytes".to_owned(),
        })?;
        Ok(PrincipalRow {
            principal_id: self.principal_id,
            name: self.name,
            kind,
            display_name: self.display_name,
            client_version: self.client_version,
            claimed_info_json: self.claimed_info_json,
            key,
            created_at: self.created_at,
        })
    }
}

/// A submission by principal and request ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub principal_id: String,
    pub request_id: String,
    pub op: String,
    /// The SHA-256 of the parameters as sent, in canonical form.
    pub params_digest: String,
    pub submitted_at: i64,
}

/// The `runs` row the request transaction inserts in state `requested`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRun {
    pub run_id: String,
    pub command_id: String,
    pub root_id: String,
    pub path: String,
    pub name: String,
    /// The title the command's file declares at `full_file_revision`, as the catalogue read it.
    pub title: Option<String>,
    pub principal_id: String,
    pub request_id: String,
    pub requested_at: i64,
    pub full_file_revision: String,
    pub executable_digest: String,
    pub schema_digest: String,
    /// The bound inputs with sensitive values masked, as `run.status` shows them.
    pub inputs_json: String,
    /// Whether the run is a flow's own run, recorded with it so that what its record reports never
    /// rests on the file that holds its command later.
    pub flow: bool,
}

/// The `confirmations` row a run under a confirming policy waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewConfirmation {
    pub confirmation_id: String,
    pub fingerprint: String,
    pub policy: ConfirmationPolicy,
    pub target_json: String,
    pub created_at: i64,
    pub expires_at: i64,
}

/// What the runtime decided about a run inside the request transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestDecision {
    /// A gate refused: the run is `rejected` with this error object.
    Rejected { error_json: String },
    /// The invocation needs the person: the run is `awaiting_confirmation`.
    AwaitingConfirmation(NewConfirmation),
    /// A scope covers it: the run is `queued`.
    Queued,
}

/// The facts a request decision reads, all from inside the transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestFacts {
    /// The current chain's records, verified in this transaction; none in lockdown.
    pub records: Vec<ChainRecord>,
    /// What verifying the chain in this transaction observed.
    pub integrity: Integrity,
    /// Every stored profile at its current revision.
    pub profiles: Vec<ProfileRow>,
    /// Every other run of the same command in an active state, which the conflict check counts
    /// unless the chain's `command_settings` record allows the command parallel runs.
    pub active_runs: Vec<String>,
    pub running: u64,
    pub queued: u64,
    /// Every command the Raycast export manifest has a row for, which a run without approval
    /// reads (`spec/policy/approval.md`, commands that need no approval).
    pub exported: std::collections::BTreeSet<String>,
    /// Every command a Stream Deck key record names, which a run without approval reads too.
    pub keyed: std::collections::BTreeSet<String>,
    /// Every command and full-file revision a rejection note is on, which never runs without
    /// approval.
    pub declined: std::collections::BTreeSet<(String, String)>,
}

/// What the request transaction did.
#[derive(Debug, Clone, PartialEq)]
pub enum RequestOutcome {
    Created {
        state: String,
    },
    /// The request ID was already used with an equal payload: the earlier run is replayed.
    Replayed(Box<RunRow>),
    /// The request ID was already used with another payload.
    Conflict {
        op: String,
    },
}

/// One `confirmations` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmationRow {
    pub confirmation_id: String,
    pub run_id: String,
    pub fingerprint: String,
    pub policy: String,
    pub target_json: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub state: String,
    /// When the confirm or the decline transaction recorded the person's answer; none while
    /// nobody has answered, for a confirmation that ended without an answer, and for an answer
    /// recorded before store schema version 9.
    pub answered_at: Option<i64>,
}

/// The facts the expire transaction reads once, from inside it, for every confirmation it judges.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpireFacts {
    /// The current chain's records, verified in this transaction; none in lockdown.
    pub records: Vec<ChainRecord>,
    /// What verifying the chain in this transaction observed.
    pub integrity: Integrity,
    /// Every stored profile at its current revision.
    pub profiles: Vec<ProfileRow>,
    /// Every command the Raycast export manifest has a row for, which a run without approval
    /// reads (`spec/policy/approval.md`, commands that need no approval).
    pub exported: std::collections::BTreeSet<String>,
    /// Every command a Stream Deck key record names, which a run without approval reads too.
    pub keyed: std::collections::BTreeSet<String>,
    /// Every command and full-file revision a rejection note is on, which never runs without
    /// approval.
    pub declined: std::collections::BTreeSet<(String, String)>,
}

/// What the runtime decides about one pending confirmation in the expire transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpireDecision {
    /// The confirmation can still be used.
    Keep,
    /// The confirmation ends in `state`, `expired` or `invalidated`, and its run is `rejected`
    /// with `error_json`.
    End {
        state: ConfirmationState,
        error_json: String,
    },
    /// The run is cancelled before dispatch with no principal, and its confirmation invalidated:
    /// the requester's enrollment was withdrawn, or for a step run, its flow was stopped, which
    /// `stopped_by` records on its parentage row.
    Cancel {
        stopped_by: Option<crate::flows::StoppedBy>,
    },
}

/// A run the expire transaction ended, with its state afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub run_id: String,
    pub state: String,
}

/// The facts a dispatch decision reads, all from inside the transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct DispatchFacts {
    pub run: RunRow,
    pub confirmation: Option<ConfirmationRow>,
    /// The current chain's records, verified against the key and the keychain head in this
    /// transaction; none in lockdown.
    pub records: Vec<ChainRecord>,
    /// What verifying the chain in this transaction observed.
    pub integrity: Integrity,
    /// Every stored profile at its current revision.
    pub profiles: Vec<ProfileRow>,
    /// Every other run of the same command ahead of this one: past the boundary, or waiting and
    /// requested before it. The conflict check counts them unless the chain's `command_settings`
    /// record allows the command parallel runs.
    pub active_runs: Vec<String>,
    /// Every other run ahead of it, of any command, each with its revision's bytes, which the
    /// runtime reads the `exclusive` names of (`crate::flows::RunAhead`).
    pub others_ahead: Vec<crate::flows::RunAhead>,
    /// The requesting principal and its occupied slots, when that principal holds
    /// any. Kept separate from the caller identity used for authorization.
    pub client_slots: Option<(String, u64)>,
    /// Runs in `starting` or `running`, this one excluded.
    pub running: u64,
    pub queued: u64,
    /// The occurrence a scheduled run belongs to, with its schedule as it is now; none for a run
    /// no schedule requested.
    pub occurrence: Option<crate::schedules::OccurrenceFacts>,
    /// Every command the Raycast export manifest has a row for, which a run without approval
    /// reads (`spec/policy/approval.md`, commands that need no approval).
    pub exported: std::collections::BTreeSet<String>,
    /// Every command a Stream Deck key record names, which a run without approval reads too.
    pub keyed: std::collections::BTreeSet<String>,
    /// Every command and full-file revision a rejection note is on, which never runs without
    /// approval.
    pub declined: std::collections::BTreeSet<(String, String)>,
}

/// The dispatch record and the prepared invocation the boundary commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dispatch {
    pub fingerprint: String,
    pub decided_at: i64,
    pub basis_json: String,
    /// The confirmation moved to `used`, or none when a scope covered the run.
    pub confirmation_id: Option<String>,
    pub invocation_json: String,
}

/// What the runtime decided at the dispatch boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchDecision {
    /// A gate or a boundary check refused: the run is `rejected` with this error object, and a
    /// pending confirmation ends in `confirmation`, `invalidated` or `expired`.
    Refuse {
        error_json: String,
        confirmation: ConfirmationState,
    },
    /// The requester's enrollment is no longer current: the run is `cancelled` before dispatch
    /// with no principal named, and a pending confirmation is `invalidated`
    /// (`spec/policy/gates.md`).
    Cancel,
    /// The running limit leaves no room, or another run ahead of it holds an `exclusive` name
    /// its command declares: the run stays `queued`.
    Wait,
    /// A scheduled run the scheduler's own facts or the caller gate stop: the run is `cancelled`
    /// before dispatch with no principal named, and its occurrence `blocked` with the reason and
    /// cause (`spec/scheduling/occurrences.md`).
    Block {
        reason: String,
        cause: Option<String>,
    },
    Dispatch(Dispatch),
}

/// What the dispatch transaction did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchOutcome {
    /// The run was no longer `queued`, so nothing was written.
    NotQueued,
    Refused,
    Cancelled,
    /// A scheduled run was cancelled and its occurrence blocked.
    Blocked,
    Waiting,
    Dispatched,
}

/// What the confirm or decline transaction did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerOutcome {
    /// The run was waiting and the answer was recorded.
    Recorded,
    /// The run was not in `awaiting_confirmation`, so nothing was written.
    NotWaiting,
}

/// One `output_chunks` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputRow {
    pub seq: u64,
    pub stream: String,
    pub kind: String,
    pub offset: u64,
    pub length: u64,
    pub data: Option<Vec<u8>>,
    pub redacted: Option<bool>,
}

/// How much of one stream was kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamCapture {
    pub captured_bytes: u64,
    pub total_bytes: u64,
    pub truncated: bool,
}

/// What the started transaction records about the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Started<'a> {
    pub started_at: i64,
    pub process_id: i64,
    /// The kernel's start time of the process, or the runtime's clock when it gives none.
    pub process_started_at: i64,
    /// The bundled Bash's version, for a run that started one.
    pub bash_version: Option<&'a str>,
    /// Whether the run found its routine state directory absent before the runtime created it.
    pub state_started_empty: Option<bool>,
    /// The exit codes the command accepts as its process succeeding, ascending.
    pub accepted_exit_codes: &'a [u8],
    /// The flow's clock read with `started_at`: the boot session and the continuous clock, which
    /// a poll's attempt record keeps so the poll's `max_seconds` is measured on it.
    pub flow_clock: Option<(&'a str, i64)>,
}

/// What the finish transaction records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finish {
    pub state: String,
    pub ended_at: i64,
    pub exit_code: Option<i64>,
    pub signal: Option<String>,
    pub spawn_error: Option<String>,
    pub duration_ms: Option<u64>,
    pub stdout: Option<StreamCapture>,
    pub stderr: Option<StreamCapture>,
    pub result_file: Option<String>,
    /// The valid result file's `status`, the routine's own verdict; none for any other file.
    pub result_status: Option<String>,
    /// For a run of a command that declares outputs whose result file was read, whether the
    /// engine accepted them; none for every other run.
    pub outputs_accepted: Option<bool>,
    /// The `run_results` row, for a run whose result file was read.
    pub result: Option<ResultRecord>,
    /// What the run reported for its flow, for a run whose result file was read; written only
    /// for a step run that isn't detached.
    pub reported: Option<Reported>,
    /// Present exactly when `state` is `rejected`.
    pub rejection_json: Option<String>,
    /// One row per artifact the admission decided to keep, in byte order of their paths.
    pub artifacts: Vec<AdmittedArtifact>,
    /// The command keeps metadata only: every artifact row is written already removed with
    /// reason `metadata_only`, the result as expired, and the run's payloads as expired.
    pub metadata_only: bool,
}

/// What a step run reported for its flow, which its flow's later steps and its outputs read
/// whatever its command's retention, until its flow's run ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reported {
    /// The accepted outputs as JSON, or none when the run has none.
    pub outputs_json: Option<String>,
    /// The deliverables its result reported, as a JSON array.
    pub deliverables_json: String,
}

/// One artifact the finish transaction records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmittedArtifact {
    /// The path relative to the run's `artifacts` directory, `/`-separated.
    pub path: String,
    pub size_bytes: u64,
    pub media_type: Option<String>,
    pub admitted_at: i64,
    /// None for an artifact kept until a person removes it.
    pub expires_at: Option<i64>,
}

/// What reading a run's result file left, as `run_results` holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultRecord {
    /// The normalized, redacted result of a valid file, as JSON, and JSON `null` for a missing
    /// or invalid one: SQL NULL means only that retention removed the result.
    pub result_json: String,
    /// The results diagnostics, as a JSON array.
    pub diagnostics_json: String,
    pub read_at: i64,
}

/// A `run_results` row as it stands: the result may since have been removed by retention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredResult {
    pub result_json: Option<String>,
    pub diagnostics_json: String,
    pub read_at: i64,
    /// When retention removed the result, which leaves the diagnostics.
    pub result_expired_at: Option<i64>,
}

/// A run in `queued`, or a poll's run whose next attempt record is, as [`Store::queued_runs`]
/// lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedRun {
    pub run_id: String,
    /// A step run's parentage row; none for a run outside a flow.
    pub step_run: Option<crate::flows::StepRunRow>,
}

/// A `runs` row, with the columns `run.status` reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRow {
    pub run_id: String,
    pub command_id: String,
    pub root_id: String,
    pub path: String,
    pub name: String,
    /// `principal`, `schedule`, `verification`, or `flow` for a step run.
    pub requested_by: String,
    pub principal_id: Option<String>,
    pub schedule_id: Option<String>,
    pub verification_id: Option<String>,
    pub request_id: Option<String>,
    pub state: String,
    pub requested_at: i64,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub full_file_revision: String,
    pub executable_digest: String,
    pub schema_digest: String,
    pub inputs_json: String,
    pub exit_code: Option<i64>,
    pub signal: Option<String>,
    pub spawn_error: Option<String>,
    pub duration_ms: Option<u64>,
    pub stdout: Option<StreamCapture>,
    pub stderr: Option<StreamCapture>,
    pub result_file: Option<String>,
    /// The routine's `status`, from a valid result file.
    pub result_status: Option<String>,
    pub rejection_json: Option<String>,
    pub cancel_requested_at: Option<i64>,
    pub cancel_principal_id: Option<String>,
    pub cancel_before_dispatch: Option<bool>,
    pub last_output_seq: u64,
    /// The bundled Bash's version, for a run that started one.
    pub bash_version: Option<String>,
    /// When the run's output and result were both removed: by retention, or at the finish of a
    /// command that keeps metadata only.
    pub payloads_expired_at: Option<i64>,
    /// Whether an ordinary run that reached its spawn found its routine state absent.
    pub state_started_empty: Option<bool>,
    /// For a run a verification requested: the case, and which repetition of it.
    pub verification_case: Option<String>,
    pub verification_repetition: Option<u64>,
    /// The principal that requested the verification, which the caller gate judges its runs
    /// against; none for any other run.
    pub verification_principal_id: Option<String>,
    /// Whether the run is a case run of a proposal verification, which rests on the person's
    /// decision instead of an admission; false for any other run, a verifier run included.
    pub verification_proposal: bool,
    /// The exit codes the command accepts, recorded when the process started; none for a run
    /// whose process never started.
    pub accepted_exit_codes: Option<Vec<u8>>,
    /// Whether the run is a flow's own run, as its request recorded it.
    pub flow: bool,
    /// For a run of a command that declares outputs, once its result was read, whether the
    /// engine accepted them; for a flow's run that declares outputs, once it ended, whether every
    /// one is available. None for every other run.
    pub outputs_accepted: Option<bool>,
    /// The title the command's file declared at the run's revision, recorded with the run; none
    /// where the catalogue knew none, as for most runs recorded before schema version 25.
    pub title: Option<String>,
}

impl RunRow {
    /// The principal a run acts for: the one that requested it, or the one that requested the
    /// verification that did. None for a scheduled run.
    pub fn requester(&self) -> Option<&str> {
        self.principal_id
            .as_deref()
            .or(self.verification_principal_id.as_deref())
    }
}

/// Which runs a read of runs selects. The runtime decides which a principal may see; this only
/// selects rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunsOf<'a> {
    /// Every run.
    All,
    /// The runs one principal requested.
    Principal(&'a str),
    /// The runs one principal requested, and every run a schedule requested.
    PrincipalAndScheduled(&'a str),
}

impl<'a> RunsOf<'a> {
    /// The principal a read is limited to, none for every run, and whether scheduled runs are
    /// selected besides.
    pub(crate) const fn params(self) -> (Option<&'a str>, bool) {
        match self {
            Self::All => (None, false),
            Self::Principal(principal_id) => (Some(principal_id), false),
            Self::PrincipalAndScheduled(principal_id) => (Some(principal_id), true),
        }
    }
}

/// A run's dispatch record, as `run.status` reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedDispatch {
    /// The chain whose head the dispatch transaction verified, which the basis's sequence
    /// numbers name records of.
    pub chain_id: i64,
    /// Whether a scope let the run through, rather than a confirmation.
    pub scope_used: bool,
    pub invocation: PreparedInvocation,
}

/// What the recover transaction settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Recovered {
    pub rejected: u64,
    pub cancelled: u64,
    pub interrupted: u64,
    /// Occurrences of cancelled scheduled runs, blocked with reason `runtime_restarted`.
    pub occurrences_blocked: u64,
    /// Enabled schedules paused because a run of theirs became `interrupted_unknown`.
    pub schedules_paused: u64,
    /// Presence challenges no record consumed, which no longer answer anything.
    pub challenges_removed: u64,
    /// Enrollment requests past their expiry, settled as expired.
    pub enrollments_expired: u64,
    /// Flows' runs ended because a step run, or a sub-flow, under them became
    /// `interrupted_unknown`.
    pub flows_ended: u64,
    /// Deadlines, parks' ends and offers' ends of an earlier boot session, re-anchored.
    pub readings_reanchored: u64,
}

/// The process a run left when a runtime stopped without recording its end: the identity the
/// started transaction stored, which lets a later runtime recognize the process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftProcess {
    pub run_id: String,
    pub process_id: i64,
    pub process_started_at: i64,
}

pub(crate) const RUN_COLUMNS: &str =
    "run_id, command_id, root_id, path, name, principal_id, request_id, state,
    requested_at, started_at, ended_at, full_file_revision, executable_digest, schema_digest,
    inputs_json, exit_code, signal, spawn_error, duration_ms, stdout_captured_bytes,
    stdout_total_bytes, stdout_truncated, stderr_captured_bytes, stderr_total_bytes,
    stderr_truncated, result_file, rejection_json, cancel_requested_at, cancel_principal_id,
    cancel_before_dispatch, last_output_seq, bash_version, requested_by, schedule_id,
    verification_id, result_status, payloads_expired_at, verification_case,
    verification_repetition,
    (SELECT v.principal_id FROM verifications v WHERE v.verification_id = runs.verification_id),
    state_started_empty,
    (SELECT v.proposal FROM verifications v
     WHERE v.verification_id = runs.verification_id AND v.command_id = runs.command_id),
    accepted_exit_codes_json, flow, outputs_accepted, title";

fn count(value: i64) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|_| StoreError::Invalid {
        what: format!("a count read back as {value}"),
    })
}

fn optional_count(value: Option<i64>) -> Result<Option<u64>, StoreError> {
    value.map(count).transpose()
}

fn stream_capture(
    captured: Option<i64>,
    total: Option<i64>,
    truncated: Option<i64>,
) -> Result<Option<StreamCapture>, StoreError> {
    match (captured, total, truncated) {
        (Some(captured), Some(total), Some(truncated)) => Ok(Some(StreamCapture {
            captured_bytes: count(captured)?,
            total_bytes: count(total)?,
            truncated: truncated != 0,
        })),
        _ => Ok(None),
    }
}

/// Lifts a crate error into the row-reading error rusqlite expects.
fn convert<T>(result: Result<T, StoreError>) -> rusqlite::Result<T> {
    result.map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Integer,
            Box::new(error),
        )
    })
}

pub(crate) fn read_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunRow> {
    Ok(RunRow {
        run_id: row.get(0)?,
        command_id: row.get(1)?,
        root_id: row.get(2)?,
        path: row.get(3)?,
        name: row.get(4)?,
        principal_id: row.get(5)?,
        request_id: row.get(6)?,
        state: row.get(7)?,
        requested_at: row.get(8)?,
        started_at: row.get(9)?,
        ended_at: row.get(10)?,
        full_file_revision: row.get(11)?,
        executable_digest: row.get(12)?,
        schema_digest: row.get(13)?,
        inputs_json: row.get(14)?,
        exit_code: row.get(15)?,
        signal: row.get(16)?,
        spawn_error: row.get(17)?,
        duration_ms: convert(optional_count(row.get(18)?))?,
        stdout: convert(stream_capture(row.get(19)?, row.get(20)?, row.get(21)?))?,
        stderr: convert(stream_capture(row.get(22)?, row.get(23)?, row.get(24)?))?,
        result_file: row.get(25)?,
        rejection_json: row.get(26)?,
        cancel_requested_at: row.get(27)?,
        cancel_principal_id: row.get(28)?,
        cancel_before_dispatch: row.get::<_, Option<i64>>(29)?.map(|flag| flag != 0),
        last_output_seq: convert(count(row.get(30)?))?,
        bash_version: row.get(31)?,
        requested_by: row.get(32)?,
        schedule_id: row.get(33)?,
        verification_id: row.get(34)?,
        result_status: row.get(35)?,
        payloads_expired_at: row.get(36)?,
        verification_case: row.get(37)?,
        verification_repetition: convert(optional_count(row.get(38)?))?,
        verification_principal_id: row.get(39)?,
        state_started_empty: row.get::<_, Option<i64>>(40)?.map(|flag| flag != 0),
        verification_proposal: row.get::<_, Option<i64>>(41)? == Some(1),
        accepted_exit_codes: row
            .get::<_, Option<String>>(42)?
            .map(|json| {
                serde_json::from_str::<Vec<u8>>(&json).map_err(|error| StoreError::Invalid {
                    what: format!("accepted exit codes: {error}"),
                })
            })
            .map_or(Ok(None), |parsed| convert(parsed).map(Some))?,
        flow: row.get::<_, i64>(43)? != 0,
        outputs_accepted: row.get::<_, Option<i64>>(44)?.map(|flag| flag != 0),
        title: row.get(45)?,
    })
}

pub(crate) fn select_run(
    tx: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<RunRow>, StoreError> {
    Ok(tx
        .query_row(
            &format!("SELECT {RUN_COLUMNS} FROM runs WHERE run_id = ?1"),
            [run_id],
            read_run,
        )
        .optional()?)
}

/// The command's active runs other than `except`, in recorded order.
pub(crate) fn active_runs(
    tx: &rusqlite::Connection,
    command_id: &str,
    except: &str,
) -> Result<Vec<String>, StoreError> {
    let mut statement = tx.prepare(
        "SELECT run_id FROM runs
         WHERE command_id = ?1 AND run_id <> ?2
           AND state IN ('awaiting_confirmation', 'queued', 'starting', 'running')
         ORDER BY requested_at, run_id",
    )?;
    let rows = statement
        .query_map([command_id, except], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(rows)
}

/// The other runs of the command ahead of `run_id` at its boundary: those past the boundary,
/// and those waiting that were requested before it, in the order the executor attempts them.
pub(crate) fn active_runs_ahead(
    tx: &rusqlite::Connection,
    command_id: &str,
    run_id: &str,
) -> Result<Vec<String>, StoreError> {
    let mut statement = tx.prepare(
        "SELECT o.run_id FROM runs o, runs r
         WHERE r.run_id = ?2 AND o.command_id = ?1 AND o.run_id <> ?2
           AND (o.state IN ('starting', 'running')
                OR (o.state IN ('awaiting_confirmation', 'queued')
                    AND (o.requested_at, o.rowid) < (r.requested_at, r.rowid)))
         ORDER BY o.requested_at, o.rowid",
    )?;
    let rows = statement
        .query_map([command_id, run_id], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(rows)
}

/// Follow only the active processes and, for dispatch, the candidate (?1) up to
/// their original requester. A step keeps its own command but shares the outer
/// run's client or schedule, including through a nested flow. This is bookkeeping
/// for preferences only: no caller gate or access check uses these identities.
pub(crate) const PROCESSES: &str = "
    WITH RECURSIVE active AS (
        SELECT run_id, command_id, full_file_revision, rowid AS position FROM runs r
         WHERE state IN ('starting', 'running') AND flow = 0 AND run_id <> ?1
           AND (NOT EXISTS (SELECT 1 FROM poll_attempts p WHERE p.run_id = r.run_id)
                OR EXISTS (SELECT 1 FROM poll_attempts p WHERE p.run_id = r.run_id
                              AND p.state IN ('starting', 'running')))
    ), ancestors(subject, ancestor) AS (
        SELECT run_id, run_id FROM active
        UNION SELECT ?1, ?1 WHERE ?1 <> ''
        UNION SELECT a.subject, s.flow_run_id FROM ancestors a
              JOIN flow_step_runs s ON s.run_id = a.ancestor
    ), origins AS (
        SELECT a.subject, COALESCE(r.principal_id, v.principal_id) AS principal_id, r.schedule_id
          FROM ancestors a JOIN runs r ON r.run_id = a.ancestor
          LEFT JOIN verifications v ON v.verification_id = r.verification_id
         WHERE NOT EXISTS (SELECT 1 FROM flow_step_runs s WHERE s.run_id = a.ancestor)
    )";

#[derive(Default)]
struct Slots {
    running: u64,
    serving: u64,
    client: Option<(String, u64)>,
}

/// Count global and per-principal slots by the same rules. Only an attached
/// step can be a service. Read its pinned revision once for all instances.
/// A missing revision cannot exempt a process from a limit.
fn slots(tx: &rusqlite::Connection, except: &str) -> Result<Slots, StoreError> {
    let mut stmt = tx.prepare_cached(&format!(
        "{PROCESSES}
        SELECT c.source, count(*), candidate.principal_id,
               count(CASE WHEN origin.principal_id = candidate.principal_id THEN 1 END)
          FROM active r
          LEFT JOIN origins origin ON origin.subject = r.run_id
          LEFT JOIN origins candidate ON candidate.subject = ?1
          LEFT JOIN flow_step_runs s ON s.run_id = r.run_id AND s.detached = 0
          LEFT JOIN command_revisions c ON s.run_id IS NOT NULL
                AND c.command_id = r.command_id AND c.full_file_revision = r.full_file_revision
         GROUP BY c.command_id, c.full_file_revision, candidate.principal_id"
    ))?;
    let mut rows = stmt.query([except])?;
    let mut slots = Slots::default();
    while let Some(row) = rows.next()? {
        let total = count(row.get(1)?)?;
        if row
            .get::<_, Option<Vec<u8>>>(0)?
            .is_some_and(|source| is_service(&source))
        {
            slots.serving += total;
            continue;
        }
        slots.running += total;
        let held = count(row.get(3)?)?;
        if held > 0 {
            slots.client.get_or_insert((row.get(2)?, 0)).1 += held;
        }
    }
    Ok(slots)
}

fn queued_count(tx: &rusqlite::Connection, except: &str) -> Result<u64, StoreError> {
    count(tx.query_row(
        "SELECT count(*) FROM runs WHERE state = 'queued' AND run_id <> ?1",
        [except],
        |row| row.get(0),
    )?)
}

/// Occupied slots and queued requests, leaving out the candidate.
pub(crate) fn counts(tx: &rusqlite::Connection, except: &str) -> Result<(u64, u64), StoreError> {
    Ok((slots(tx, except)?.running, queued_count(tx, except)?))
}

/// Whether a revision's bytes are a service's: a version 2 command declaring
/// `lifetime: service`.
fn is_service(source: &[u8]) -> bool {
    matches!(
        overcoil_format::parse_document(source).document,
        Some(overcoil_format::Document::V2(command))
            if command.kind == overcoil_format::v2::Kind::Service
    )
}

fn select_confirmation(
    tx: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<ConfirmationRow>, StoreError> {
    Ok(tx
        .query_row(
            "SELECT confirmation_id, run_id, fingerprint, policy, target_json, created_at,
                    expires_at, state, answered_at
             FROM confirmations WHERE run_id = ?1",
            [run_id],
            |row| {
                Ok(ConfirmationRow {
                    confirmation_id: row.get(0)?,
                    run_id: row.get(1)?,
                    fingerprint: row.get(2)?,
                    policy: row.get(3)?,
                    target_json: row.get(4)?,
                    created_at: row.get(5)?,
                    expires_at: row.get(6)?,
                    state: row.get(7)?,
                    answered_at: row.get(8)?,
                })
            },
        )
        .optional()?)
}

fn invalidate_confirmation(tx: &Transaction<'_>, run_id: &str) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE confirmations SET state = 'invalidated' WHERE run_id = ?1 AND state = 'pending'",
        [run_id],
    )?;
    Ok(())
}

/// Ends a pending confirmation in `state` when a dispatch refuses its run; one in any other state
/// keeps it.
fn end_confirmation(
    tx: &Transaction<'_>,
    run_id: &str,
    state: ConfirmationState,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE confirmations SET state = ?2 WHERE run_id = ?1 AND state = 'pending'",
        params![run_id, state.as_str()],
    )?;
    Ok(())
}

/// The command a run belongs to, read inside the transaction that changes it.
fn command_of(tx: &rusqlite::Connection, run_id: &str) -> Result<String, StoreError> {
    Ok(tx.query_row(
        "SELECT command_id FROM runs WHERE run_id = ?1",
        [run_id],
        |row| row.get(0),
    )?)
}

fn seq_param(seq: u64) -> Result<i64, StoreError> {
    i64::try_from(seq).map_err(|_| StoreError::Invalid {
        what: format!("sequence number {seq} does not fit the column"),
    })
}

/// The run changes a transaction made, recorded on the store once its commit returns.
pub(crate) fn state_change(
    run_id: &str,
    command_id: &str,
    state: &str,
    at: Option<i64>,
    rejection_json: Option<String>,
) -> RunChange {
    RunChange::State {
        run_id: run_id.to_owned(),
        command_id: command_id.to_owned(),
        state: state.to_owned(),
        at,
        rejection_json,
    }
}

/// Verifies the chain inside `tx` and reads the facts a request decision reads for the run
/// `run_id` of `command_id`, with `active_runs` the conflict check counts. A lockdown the
/// verification observes is kept in `lockdown`.
pub(crate) fn request_facts(
    tx: &rusqlite::Connection,
    keys: &dyn crate::keys::KeyStore,
    lockdown: &mut Option<crate::chain::Lockdown>,
    run_id: &str,
    active_runs: Vec<String>,
) -> Result<RequestFacts, StoreError> {
    let (running, queued) = counts(tx, run_id)?;
    let chain = read_chain(tx, keys, *lockdown)?;
    if let Some(observed) = chain.integrity.lockdown() {
        lockdown.get_or_insert(observed);
    }
    Ok(RequestFacts {
        records: chain.records,
        integrity: chain.integrity,
        profiles: read_profiles(tx)?,
        active_runs,
        running,
        queued,
        exported: crate::exports::exported_commands(tx)?,
        keyed: crate::key_records::keyed_commands(tx)?,
        declined: crate::reviews::declined_revisions(tx)?,
    })
}

/// Writes the request decision on the run `run_id`, in `requested`: a refusal ends it at
/// `at`. Answers the run's state and its rejection.
pub(crate) fn apply_request_decision(
    tx: &rusqlite::Connection,
    run_id: &str,
    at: i64,
    decision: RequestDecision,
) -> Result<(&'static str, Option<String>), StoreError> {
    Ok(match decision {
        RequestDecision::Rejected { error_json } => {
            tx.execute(
                "UPDATE runs SET state = 'rejected', rejection_json = ?2, ended_at = ?3
                 WHERE run_id = ?1",
                params![run_id, error_json, at],
            )?;
            crate::problems::run_ended(tx, run_id, at)?;
            ("rejected", Some(error_json))
        }
        RequestDecision::AwaitingConfirmation(confirmation) => {
            tx.execute(
                "INSERT INTO confirmations (confirmation_id, run_id, fingerprint, policy,
                    target_json, created_at, expires_at, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending')",
                params![
                    confirmation.confirmation_id,
                    run_id,
                    confirmation.fingerprint,
                    confirmation.policy.as_str(),
                    confirmation.target_json,
                    confirmation.created_at,
                    confirmation.expires_at,
                ],
            )?;
            tx.execute(
                "UPDATE runs SET state = 'awaiting_confirmation' WHERE run_id = ?1",
                [run_id],
            )?;
            ("awaiting_confirmation", None)
        }
        RequestDecision::Queued => {
            tx.execute(
                "UPDATE runs SET state = 'queued' WHERE run_id = ?1",
                [run_id],
            )?;
            ("queued", None)
        }
    })
}

/// The chain head a dispatch record names: the verified tip and its chain.
pub(crate) type VerifiedTip = Option<(crate::chain::Tip, i64)>;

/// Verifies the chain inside `tx` and reads every fact a dispatch decision reads for `run`, with
/// `active_runs` the runs ahead of it that the conflict check counts. Answers the facts and the
/// verified tip a dispatch record names.
pub(crate) fn boundary_facts(
    tx: &rusqlite::Connection,
    keys: &dyn crate::keys::KeyStore,
    lockdown: &mut Option<crate::chain::Lockdown>,
    run: RunRow,
    active_runs: Vec<String>,
) -> Result<(DispatchFacts, VerifiedTip), StoreError> {
    let occupied = slots(tx, &run.run_id)?;
    let queued = queued_count(tx, &run.run_id)?;
    let chain = read_chain(tx, keys, *lockdown)?;
    if let Some(observed) = chain.integrity.lockdown() {
        lockdown.get_or_insert(observed);
    }
    let tip = chain
        .verified
        .as_ref()
        .and_then(|(tip, _)| tip.clone())
        .zip(chain.chain_id);
    let facts = DispatchFacts {
        confirmation: select_confirmation(tx, &run.run_id)?,
        records: chain.records,
        integrity: chain.integrity,
        profiles: read_profiles(tx)?,
        active_runs,
        others_ahead: crate::flows::other_runs_ahead(tx, &run.run_id)?,
        running: occupied.running,
        client_slots: occupied.client,
        queued,
        occurrence: crate::schedules::occurrence_facts(tx, &run.run_id)?,
        exported: crate::exports::exported_commands(tx)?,
        keyed: crate::key_records::keyed_commands(tx)?,
        declined: crate::reviews::declined_revisions(tx)?,
        run,
    };
    Ok((facts, tip))
}

/// A boundary decision that kept a run from dispatching, as written: the outcome, the run's
/// state and its rejection.
pub(crate) type Refused = (DispatchOutcome, &'static str, Option<String>);

/// Writes a boundary decision that keeps the run from dispatching: a refusal, a cancellation or
/// a schedule's block, each ending the run at `at` with its pending confirmation and its
/// occurrence. Answers the outcome, the run's state and its rejection, or none for a decision
/// that dispatches or waits.
pub(crate) fn write_refusal(
    tx: &rusqlite::Connection,
    run_id: &str,
    at: i64,
    decision: &DispatchDecision,
) -> Result<Option<Refused>, StoreError> {
    let cancel = |reason: &str, cause: Option<&str>| -> Result<(), StoreError> {
        tx.execute(
            "UPDATE runs SET state = 'cancelled', cancel_requested_at = ?2,
                cancel_before_dispatch = 1, ended_at = ?2
             WHERE run_id = ?1",
            params![run_id, at],
        )?;
        tx.execute(
            "UPDATE confirmations SET state = 'invalidated' WHERE run_id = ?1 AND state = 'pending'",
            [run_id],
        )?;
        crate::schedules::settle_occurrence(tx, run_id, "blocked", Some(reason), cause, at)
    };
    Ok(match decision {
        DispatchDecision::Refuse {
            error_json,
            confirmation,
        } => {
            tx.execute(
                "UPDATE runs SET state = 'rejected', rejection_json = ?2, ended_at = ?3
                 WHERE run_id = ?1",
                params![run_id, error_json, at],
            )?;
            tx.execute(
                "UPDATE confirmations SET state = ?2 WHERE run_id = ?1 AND state = 'pending'",
                params![run_id, confirmation.as_str()],
            )?;
            let code = serde_json::from_str::<serde_json::Value>(error_json)
                .ok()
                .and_then(|error| error["code"].as_str().map(str::to_owned));
            crate::schedules::settle_occurrence(
                tx,
                run_id,
                "blocked",
                Some(code.as_deref().unwrap_or("internal_error")),
                None,
                at,
            )?;
            crate::problems::run_ended(tx, run_id, at)?;
            Some((
                DispatchOutcome::Refused,
                "rejected",
                Some(error_json.clone()),
            ))
        }
        DispatchDecision::Cancel => {
            cancel("cancelled", None)?;
            Some((DispatchOutcome::Cancelled, "cancelled", None))
        }
        DispatchDecision::Block { reason, cause } => {
            cancel(reason, cause.as_deref())?;
            Some((DispatchOutcome::Blocked, "cancelled", None))
        }
        DispatchDecision::Wait | DispatchDecision::Dispatch(_) => None,
    })
}

/// Moves the confirmation a dispatch names to `used`; it must be the run's and `pending`.
pub(crate) fn use_confirmation(
    tx: &rusqlite::Connection,
    run_id: &str,
    dispatch: &Dispatch,
) -> Result<(), StoreError> {
    if let Some(confirmation_id) = &dispatch.confirmation_id {
        let used = tx.execute(
            "UPDATE confirmations SET state = 'used'
             WHERE confirmation_id = ?1 AND run_id = ?2 AND state = 'pending'",
            [confirmation_id, run_id],
        )?;
        if used != 1 {
            return Err(StoreError::Invalid {
                what: format!("confirmation {confirmation_id} is not pending"),
            });
        }
    }
    Ok(())
}

/// Inserts the dispatch record numbered `number` of the run, naming the head this transaction
/// verified against the keychain.
pub(crate) fn insert_dispatch_record(
    tx: &rusqlite::Connection,
    run_id: &str,
    dispatch: &Dispatch,
    tip: VerifiedTip,
    number: i64,
) -> Result<(), StoreError> {
    let (tip, chain_id) = tip.ok_or_else(|| StoreError::Invalid {
        what: "a dispatch needs a verified chain with at least one record".to_owned(),
    })?;
    tx.execute(
        "INSERT INTO dispatch_records (run_id, fingerprint, decided_at, basis_json,
            confirmation_id, scope_used, chain_id, chain_head_seq, chain_head_hash,
            invocation_json, dispatch)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            run_id,
            dispatch.fingerprint,
            dispatch.decided_at,
            dispatch.basis_json,
            dispatch.confirmation_id,
            i64::from(dispatch.confirmation_id.is_none()),
            chain_id,
            seq_param(tip.seq)?,
            tip.hash,
            dispatch.invocation_json,
            number,
        ],
    )?;
    Ok(())
}

/// Writes the finish transaction's steps 1 to 3 for a run in `starting` or `running`, answering
/// whether it was in one.
pub(crate) fn write_finish(
    tx: &rusqlite::Connection,
    run_id: &str,
    finish: &Finish,
) -> Result<bool, StoreError> {
    let changed = tx.execute(
        "UPDATE runs SET state = ?2, ended_at = ?3, exit_code = ?4, signal = ?5,
            spawn_error = ?6, duration_ms = ?7, stdout_captured_bytes = ?8,
            stdout_total_bytes = ?9, stdout_truncated = ?10, stderr_captured_bytes = ?11,
            stderr_total_bytes = ?12, stderr_truncated = ?13, result_file = ?14,
            rejection_json = ?15, result_status = ?16, outputs_accepted = ?17
         WHERE run_id = ?1 AND state IN ('starting', 'running')",
        params![
            run_id,
            finish.state,
            finish.ended_at,
            finish.exit_code,
            finish.signal,
            finish.spawn_error,
            finish.duration_ms.map(seq_param).transpose()?,
            finish
                .stdout
                .map(|s| seq_param(s.captured_bytes))
                .transpose()?,
            finish
                .stdout
                .map(|s| seq_param(s.total_bytes))
                .transpose()?,
            finish.stdout.map(|s| i64::from(s.truncated)),
            finish
                .stderr
                .map(|s| seq_param(s.captured_bytes))
                .transpose()?,
            finish
                .stderr
                .map(|s| seq_param(s.total_bytes))
                .transpose()?,
            finish.stderr.map(|s| i64::from(s.truncated)),
            finish.result_file,
            finish.rejection_json,
            finish.result_status,
            finish.outputs_accepted.map(i64::from),
        ],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    if let Some(reported) = &finish.reported {
        tx.execute(
            "UPDATE flow_step_runs SET outputs_json = ?2, deliverables_json = ?3
             WHERE run_id = ?1 AND detached = 0",
            params![run_id, reported.outputs_json, reported.deliverables_json],
        )?;
    }
    if let Some(record) = &finish.result {
        // Metadata only: the result is written already expired, and its diagnostics stay.
        let (result_json, expired_at) = if finish.metadata_only {
            (None, Some(finish.ended_at))
        } else {
            (Some(record.result_json.as_str()), None)
        };
        tx.execute(
            "INSERT INTO run_results (run_id, result_json, diagnostics_json, read_at,
                result_expired_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                run_id,
                result_json,
                record.diagnostics_json,
                record.read_at,
                expired_at
            ],
        )?;
    }
    for artifact in &finish.artifacts {
        let removed_at = finish.metadata_only.then_some(finish.ended_at);
        tx.execute(
            "INSERT INTO artifacts (run_id, path, size_bytes, media_type, admitted_at,
                expires_at, removed_at, removal_reason)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                run_id,
                artifact.path,
                seq_param(artifact.size_bytes)?,
                artifact.media_type,
                artifact.admitted_at,
                artifact.expires_at,
                removed_at,
                removed_at.map(|_| "metadata_only"),
            ],
        )?;
    }
    if finish.metadata_only {
        tx.execute(
            "DELETE FROM output_chunks WHERE run_id = ?1",
            params![run_id],
        )?;
        tx.execute(
            "UPDATE runs SET payloads_expired_at = ?2 WHERE run_id = ?1",
            params![run_id, finish.ended_at],
        )?;
    }
    crate::problems::run_ended(tx, run_id, finish.ended_at)?;
    Ok(true)
}

/// The request transaction's writes inside `tx`: a request ID already used by the principal
/// replays the earlier submission or conflicts, writing nothing; otherwise the run row, the
/// decision and the deduplication row. Answers the outcome and the change to record once the
/// transaction commits, none when nothing was written. `decide` may answer none, for a request
/// that is to leave nothing behind: the answer is then none, and the caller drops the
/// transaction, which holds a run row without a decision.
pub(crate) fn request_in(
    tx: &rusqlite::Connection,
    keys: &dyn crate::keys::KeyStore,
    lockdown: &mut Option<crate::chain::Lockdown>,
    request: &Request,
    run: &NewRun,
    decide: impl FnOnce(&RequestFacts) -> Option<RequestDecision>,
) -> Result<Option<(RequestOutcome, Option<RunChange>)>, StoreError> {
    let earlier: Option<(String, String, Option<String>)> = tx
        .query_row(
            "SELECT op, params_digest, run_id FROM request_dedup
             WHERE principal_id = ?1 AND request_id = ?2",
            [&request.principal_id, &request.request_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    if let Some((op, digest, run_id)) = earlier {
        if op != request.op || digest != request.params_digest {
            return Ok(Some((
                RequestOutcome::Conflict {
                    op: request.op.clone(),
                },
                None,
            )));
        }
        let run_id = run_id.ok_or_else(|| StoreError::Invalid {
            what: "a run request\u{2019}s deduplication row names no run".to_owned(),
        })?;
        let earlier = select_run(tx, &run_id)?.ok_or_else(|| StoreError::Invalid {
            what: format!("deduplication names the missing run {run_id}"),
        })?;
        return Ok(Some((RequestOutcome::Replayed(Box::new(earlier)), None)));
    }
    tx.execute(
        "INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
            principal_id, request_id, state, requested_at, full_file_revision,
            executable_digest, schema_digest, inputs_json, last_output_seq, flow, title)
         VALUES (?1, ?2, ?3, ?4, ?5, 'principal', ?6, ?7, 'requested', ?8, ?9, ?10, ?11,
            ?12, 0, ?13, ?14)",
        params![
            run.run_id,
            run.command_id,
            run.root_id,
            run.path,
            run.name,
            run.principal_id,
            run.request_id,
            run.requested_at,
            run.full_file_revision,
            run.executable_digest,
            run.schema_digest,
            run.inputs_json,
            run.flow,
            run.title,
        ],
    )?;
    let active = active_runs(tx, &run.command_id, &run.run_id)?;
    let facts = request_facts(tx, keys, lockdown, &run.run_id, active)?;
    let Some(decision) = decide(&facts) else {
        return Ok(None);
    };
    let (state, rejection) =
        apply_request_decision(tx, &run.run_id, request.submitted_at, decision)?;
    tx.execute(
        "INSERT INTO request_dedup (principal_id, request_id, op, params_digest,
            submitted_at, run_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            request.principal_id,
            request.request_id,
            request.op,
            request.params_digest,
            request.submitted_at,
            run.run_id,
        ],
    )?;
    let change = state_change(
        &run.run_id,
        &run.command_id,
        state,
        Some(request.submitted_at),
        rejection,
    );
    Ok(Some((
        RequestOutcome::Created {
            state: state.to_owned(),
        },
        Some(change),
    )))
}

impl Store {
    /// Inserts the principal's row when none has its ID. The chain, not this row, says whether
    /// it is enrolled.
    pub fn ensure_principal(&mut self, principal: &PrincipalRow) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO principals (principal_id, name, kind, display_name,
                client_version, claimed_info_json, key, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                principal.principal_id,
                principal.name,
                principal.kind.as_str(),
                principal.display_name,
                principal.client_version,
                principal.claimed_info_json,
                principal.key.as_slice(),
                principal.created_at,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The principal's row, with its key.
    pub fn principal(&self, principal_id: &str) -> Result<Option<PrincipalRow>, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {PRINCIPAL_COLUMNS} FROM principals WHERE principal_id = ?1"),
                [principal_id],
                RawPrincipal::read,
            )
            .optional()?
            .map(RawPrincipal::into_row)
            .transpose()
    }

    /// The request transaction. A request ID already used by the principal replays the earlier
    /// submission or conflicts; otherwise the run row is inserted, the runtime decides from the
    /// facts read inside the transaction, and the decision is committed with the request ID.
    pub fn request_run(
        &mut self,
        request: &Request,
        run: &NewRun,
        decide: impl FnOnce(&RequestFacts) -> RequestDecision,
        crash: &mut dyn FnMut(Point) -> bool,
    ) -> Result<RequestOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let requested = request_in(
            &tx,
            &*self.keys,
            &mut self.lockdown,
            request,
            run,
            |facts| Some(decide(facts)),
        )?;
        let (outcome, change) = requested.ok_or_else(|| StoreError::Invalid {
            what: "a run request without a decision".to_owned(),
        })?;
        let Some(change) = change else {
            return Ok(outcome);
        };
        stop_at(crash, Point::RequestBeforeCommit)?;
        tx.commit()?;
        self.run_changes.push(change);
        stop_at(crash, Point::RequestAfterCommit)?;
        Ok(outcome)
    }

    /// The confirm transaction: a run in `awaiting_confirmation` becomes `queued`, and its
    /// confirmation records the answer at `answered_at`. The confirmation stays `pending`; only
    /// the dispatch transaction moves it to `used`.
    pub fn confirm_run(
        &mut self,
        run_id: &str,
        answered_at: i64,
        crash: &mut dyn FnMut(Point) -> bool,
    ) -> Result<AnswerOutcome, StoreError> {
        self.confirm_run_consuming(run_id, answered_at, None, crash)
    }

    /// [`Store::confirm_run`], consuming in the same transaction the presence challenge the
    /// answer's assertion carried, when it carried one (`spec/policy/decisions.md`,
    /// `decision.confirm_run`). A challenge the store never issued, or one already consumed, is
    /// refused with [`StoreError::ChallengeUnavailable`] and changes nothing.
    pub fn confirm_run_consuming(
        &mut self,
        run_id: &str,
        answered_at: i64,
        challenge: Option<&str>,
        crash: &mut dyn FnMut(Point) -> bool,
    ) -> Result<AnswerOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE runs SET state = 'queued'
             WHERE run_id = ?1 AND state = 'awaiting_confirmation'",
            [run_id],
        )?;
        if changed == 0 {
            return Ok(AnswerOutcome::NotWaiting);
        }
        if let Some(challenge) = challenge {
            Store::consume_without_record(&tx, challenge, answered_at)?;
        }
        tx.execute(
            "UPDATE confirmations SET answered_at = ?2 WHERE run_id = ?1 AND state = 'pending'",
            params![run_id, answered_at],
        )?;
        let command_id = command_of(&tx, run_id)?;
        stop_at(crash, Point::ConfirmBeforeCommit)?;
        tx.commit()?;
        self.run_changes.push(RunChange::State {
            run_id: run_id.to_owned(),
            command_id,
            state: "queued".to_owned(),
            at: None,
            rejection_json: None,
        });
        stop_at(crash, Point::ConfirmAfterCommit)?;
        Ok(AnswerOutcome::Recorded)
    }

    /// The decline transaction: the pending
    /// confirmation becomes `declined`, answered at `ended_at`, and the run `rejected` with
    /// `error_json`, the `confirmation_declined` error object, at `ended_at`.
    pub fn decline_run(
        &mut self,
        run_id: &str,
        error_json: &str,
        ended_at: i64,
    ) -> Result<AnswerOutcome, StoreError> {
        self.decline_run_consuming(run_id, error_json, ended_at, None)
    }

    /// [`Store::decline_run`], consuming in the same transaction the presence challenge a
    /// decline's assertion carried, when it carried one, as [`Store::confirm_run_consuming`]
    /// consumes a confirmation's.
    pub fn decline_run_consuming(
        &mut self,
        run_id: &str,
        error_json: &str,
        ended_at: i64,
        challenge: Option<&str>,
    ) -> Result<AnswerOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE runs SET state = 'rejected', rejection_json = ?2, ended_at = ?3
             WHERE run_id = ?1 AND state = 'awaiting_confirmation'",
            params![run_id, error_json, ended_at],
        )?;
        if changed == 0 {
            return Ok(AnswerOutcome::NotWaiting);
        }
        if let Some(challenge) = challenge {
            Store::consume_without_record(&tx, challenge, ended_at)?;
        }
        tx.execute(
            "UPDATE confirmations SET state = 'declined', answered_at = ?2
             WHERE run_id = ?1 AND state = 'pending'",
            params![run_id, ended_at],
        )?;
        crate::flows::after_run_ended(&tx, run_id, crate::flows::RunEnded::Failed, ended_at)?;
        crate::problems::run_ended(&tx, run_id, ended_at)?;
        let command_id = command_of(&tx, run_id)?;
        tx.commit()?;
        self.run_changes.push(RunChange::State {
            run_id: run_id.to_owned(),
            command_id,
            state: "rejected".to_owned(),
            at: Some(ended_at),
            rejection_json: Some(error_json.to_owned()),
        });
        Ok(AnswerOutcome::Recorded)
    }

    /// The expire transaction: every run in `awaiting_confirmation`, or `queued` with a `pending`
    /// confirmation, oldest request first, is handed to `decide` with its confirmation and the
    /// facts read here; a confirmation that can no longer be used ends with its run at `at`. The
    /// transaction commits only when it ended something, and answers what it ended.
    pub fn expire_confirmations(
        &mut self,
        at: i64,
        mut decide: impl FnMut(&ExpireFacts, &RunRow, &ConfirmationRow) -> ExpireDecision,
        crash: &mut dyn FnMut(Point) -> bool,
    ) -> Result<Vec<Ended>, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let run_ids: Vec<String> = {
            let mut statement = tx.prepare(
                "SELECT r.run_id FROM runs r JOIN confirmations c ON c.run_id = r.run_id
                 WHERE c.state = 'pending' AND r.state IN ('awaiting_confirmation', 'queued')
                 ORDER BY r.requested_at, r.run_id",
            )?;
            statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?
        };
        if run_ids.is_empty() {
            return Ok(Vec::new());
        }
        let chain = read_chain(&tx, &*self.keys, self.lockdown)?;
        if let Some(lockdown) = chain.integrity.lockdown() {
            self.lockdown.get_or_insert(lockdown);
        }
        let facts = ExpireFacts {
            records: chain.records,
            integrity: chain.integrity,
            profiles: read_profiles(&tx)?,
            exported: crate::exports::exported_commands(&tx)?,
            keyed: crate::key_records::keyed_commands(&tx)?,
            declined: crate::reviews::declined_revisions(&tx)?,
        };
        let mut ended = Vec::new();
        let mut changes = Vec::new();
        for run_id in run_ids {
            let (Some(run), Some(confirmation)) = (
                select_run(&tx, &run_id)?,
                select_confirmation(&tx, &run_id)?,
            ) else {
                continue;
            };
            match decide(&facts, &run, &confirmation) {
                ExpireDecision::Keep => {}
                ExpireDecision::End { state, error_json } => {
                    tx.execute(
                        "UPDATE runs SET state = 'rejected', rejection_json = ?2, ended_at = ?3
                         WHERE run_id = ?1",
                        params![run_id, error_json, at],
                    )?;
                    end_confirmation(&tx, &run_id, state)?;
                    crate::flows::after_run_ended(
                        &tx,
                        &run_id,
                        crate::flows::RunEnded::ConfirmationEnded,
                        at,
                    )?;
                    crate::problems::run_ended(&tx, &run_id, at)?;
                    changes.push(RunChange::State {
                        run_id: run_id.clone(),
                        command_id: run.command_id.clone(),
                        state: "rejected".to_owned(),
                        at: Some(at),
                        rejection_json: Some(error_json),
                    });
                    ended.push(Ended {
                        run_id,
                        state: "rejected".to_owned(),
                    });
                }
                ExpireDecision::Cancel { stopped_by } => {
                    if let Some(by) = stopped_by {
                        crate::flows::stopped_by(&tx, &run_id, by)?;
                    }
                    tx.execute(
                        "UPDATE runs SET state = 'cancelled', cancel_requested_at = ?2,
                            cancel_before_dispatch = 1, ended_at = ?2
                         WHERE run_id = ?1",
                        params![run_id, at],
                    )?;
                    invalidate_confirmation(&tx, &run_id)?;
                    crate::flows::after_run_ended(
                        &tx,
                        &run_id,
                        crate::flows::RunEnded::ConfirmationEnded,
                        at,
                    )?;
                    changes.push(RunChange::State {
                        run_id: run_id.clone(),
                        command_id: run.command_id.clone(),
                        state: "cancelled".to_owned(),
                        at: Some(at),
                        rejection_json: None,
                    });
                    ended.push(Ended {
                        run_id,
                        state: "cancelled".to_owned(),
                    });
                }
            }
        }
        if ended.is_empty() {
            return Ok(ended);
        }
        stop_at(crash, Point::ExpireBeforeCommit)?;
        tx.commit()?;
        self.run_changes.extend(changes);
        stop_at(crash, Point::ExpireAfterCommit)?;
        Ok(ended)
    }

    /// The run's confirmation, whatever its state, or none for a run that never waited for one.
    pub fn confirmation(&self, run_id: &str) -> Result<Option<ConfirmationRow>, StoreError> {
        select_confirmation(&self.conn, run_id)
    }

    /// The dispatch transaction: the boundary. The runtime re-evaluates every gate from the
    /// facts read here, and the decision is committed before anything spawns. `at` is the instant
    /// of the decision, which a refused or cancelled run ends at. A step run, a sub-flow's
    /// included, answers [`DispatchOutcome::NotQueued`] with nothing written: it crosses its
    /// boundary by [`Store::dispatch_step`] or [`Store::dispatch_flow`], which read what the
    /// flow-run caller gate needs inside the transaction.
    pub fn dispatch_run(
        &mut self,
        run_id: &str,
        at: i64,
        decide: impl FnOnce(&DispatchFacts) -> DispatchDecision,
        crash: &mut dyn FnMut(Point) -> bool,
    ) -> Result<DispatchOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(run) = select_run(&tx, run_id)? else {
            return Ok(DispatchOutcome::NotQueued);
        };
        if run.state != "queued" || crate::flows::select_step_run(&tx, run_id)?.is_some() {
            return Ok(DispatchOutcome::NotQueued);
        }
        let command_id = run.command_id.clone();
        let ahead = active_runs_ahead(&tx, &run.command_id, run_id)?;
        let (facts, tip) = boundary_facts(&tx, &*self.keys, &mut self.lockdown, run, ahead)?;
        let decision = decide(&facts);
        stop_at(crash, Point::DispatchAfterGateReads)?;
        let (outcome, change) = match decision {
            DispatchDecision::Wait => return Ok(DispatchOutcome::Waiting),
            DispatchDecision::Dispatch(dispatch) => {
                use_confirmation(&tx, run_id, &dispatch)?;
                stop_at(crash, Point::DispatchAfterConsumption)?;
                insert_dispatch_record(&tx, run_id, &dispatch, tip, 1)?;
                tx.execute(
                    "UPDATE runs SET state = 'starting' WHERE run_id = ?1",
                    [run_id],
                )?;
                crate::schedules::settle_occurrence(&tx, run_id, "dispatched", None, None, at)?;
                (
                    DispatchOutcome::Dispatched,
                    state_change(run_id, &command_id, "starting", Some(at), None),
                )
            }
            refusal => {
                let (outcome, state, rejection) = write_refusal(&tx, run_id, at, &refusal)?
                    .ok_or_else(|| StoreError::Invalid {
                        what: "a refusal wrote nothing".to_owned(),
                    })?;
                (
                    outcome,
                    state_change(run_id, &command_id, state, Some(at), rejection),
                )
            }
        };
        let dispatched = outcome == DispatchOutcome::Dispatched;
        stop_at(
            crash,
            if dispatched {
                Point::DispatchBeforeCommit
            } else {
                Point::DispatchBlockedBeforeCommit
            },
        )?;
        tx.commit()?;
        self.run_changes.push(change);
        stop_at(
            crash,
            if dispatched {
                Point::DispatchAfterCommit
            } else {
                Point::DispatchBlockedAfterCommit
            },
        )?;
        Ok(outcome)
    }

    /// The started transaction: the process exists. A `bash` run records the bundled Bash's
    /// version with it, so the version is kept for exactly the runs that started a Bash. Only a
    /// run in `starting` moves; the answer says whether this one did.
    pub fn run_started(
        &mut self,
        run_id: &str,
        started: &Started<'_>,
        crash: &mut dyn FnMut(Point) -> bool,
    ) -> Result<bool, StoreError> {
        let Started {
            started_at,
            process_id,
            process_started_at,
            bash_version,
            state_started_empty,
            accepted_exit_codes,
            flow_clock,
        } = *started;
        let mut accepted = accepted_exit_codes.to_vec();
        accepted.sort_unstable();
        accepted.dedup();
        let accepted_json =
            serde_json::to_string(&accepted).map_err(|error| StoreError::Invalid {
                what: format!("accepted exit codes: {error}"),
            })?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // A poll's attempt record must be in `starting`, and records its start on the flow's
        // clock too; an attempt after the first sets only the process of the run, which is
        // already `running`.
        let attempt = tx.execute(
            "UPDATE poll_attempts SET state = 'running', started_at = ?2, started_boot = ?3,
                started_continuous_ms = ?4
             WHERE run_id = ?1 AND state = 'starting'",
            params![
                run_id,
                started_at,
                flow_clock.map(|(boot, _)| boot),
                flow_clock.map(|(_, continuous)| continuous)
            ],
        )?;
        let later = attempt == 1
            && tx.execute(
                "UPDATE runs SET process_id = ?2, process_started_at = ?3
                 WHERE run_id = ?1 AND state = 'running'",
                params![run_id, process_id, process_started_at],
            )? == 1;
        if later {
            stop_at(crash, Point::StartedBeforeCommit)?;
            tx.commit()?;
            stop_at(crash, Point::StartedAfterCommit)?;
            return Ok(true);
        }
        let changed = tx.execute(
            "UPDATE runs SET state = 'running', started_at = ?2, process_id = ?3,
                process_started_at = ?4, bash_version = ?5, state_started_empty = ?6,
                accepted_exit_codes_json = ?7
             WHERE run_id = ?1 AND state = 'starting'",
            params![
                run_id,
                started_at,
                process_id,
                process_started_at,
                bash_version,
                state_started_empty.map(i64::from),
                accepted_json
            ],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        let command_id = command_of(&tx, run_id)?;
        stop_at(crash, Point::StartedBeforeCommit)?;
        tx.commit()?;
        self.run_changes.push(RunChange::State {
            run_id: run_id.to_owned(),
            command_id,
            state: "running".to_owned(),
            at: Some(started_at),
            rejection_json: None,
        });
        stop_at(crash, Point::StartedAfterCommit)?;
        Ok(true)
    }

    /// The output transaction: one batch of chunks, and `last_output_seq` moved to the last.
    pub fn append_output(
        &mut self,
        run_id: &str,
        rows: &[OutputRow],
        captured_at: i64,
        crash: &mut dyn FnMut(Point) -> bool,
    ) -> Result<(), StoreError> {
        let Some(last) = rows.last() else {
            return Ok(());
        };
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for row in rows {
            tx.execute(
                "INSERT INTO output_chunks (run_id, seq, stream, kind, offset, length, data,
                    redacted, captured_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    run_id,
                    seq_param(row.seq)?,
                    row.stream,
                    row.kind,
                    seq_param(row.offset)?,
                    seq_param(row.length)?,
                    row.data,
                    row.redacted.map(i64::from),
                    captured_at,
                ],
            )?;
        }
        tx.execute(
            "UPDATE runs SET last_output_seq = ?2 WHERE run_id = ?1",
            params![run_id, seq_param(last.seq)?],
        )?;
        stop_at(crash, Point::OutputBeforeCommit)?;
        tx.commit()?;
        self.run_changes.push(RunChange::Output {
            run_id: run_id.to_owned(),
            last_seq: last.seq,
        });
        stop_at(crash, Point::OutputAfterCommit)?;
        Ok(())
    }

    /// The cancel transaction (`spec/storage/transactions.md`). A run before the dispatch
    /// boundary, in `requested`, `awaiting_confirmation` or `queued`, becomes `cancelled` with
    /// `cancel_before_dispatch` 1 and `principal_id` recorded as the requester, its pending
    /// confirmation `invalidated` and its occurrence `blocked` with reason `cancelled`, a poll's
    /// `queued` attempt record `cancelled`, and nothing starts. A run past it, in `starting` or `running`, gets the cancellation recorded
    /// with `cancel_before_dispatch` 0; stopping the process and settling the run are the
    /// runtime's and the finish transaction's. A run with a cancellation already recorded, or
    /// one that ended, is left as it is.
    pub fn cancel_run(
        &mut self,
        run_id: &str,
        principal_id: Option<&str>,
        at: i64,
        crash: &mut dyn FnMut(Point) -> bool,
    ) -> Result<CancelOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(run) = select_run(&tx, run_id)? else {
            return Ok(CancelOutcome::NotFound);
        };
        if run.cancel_requested_at.is_some() {
            return Ok(CancelOutcome::AlreadyRequested(Box::new(run)));
        }
        if is_terminal(&run.state) {
            return Ok(CancelOutcome::NotNeeded(Box::new(run)));
        }
        let before = matches!(
            run.state.as_str(),
            "requested" | "awaiting_confirmation" | "queued"
        );
        if before {
            tx.execute(
                "UPDATE runs SET state = 'cancelled', cancel_requested_at = ?2,
                    cancel_principal_id = ?3, cancel_before_dispatch = 1, ended_at = ?2
                 WHERE run_id = ?1",
                params![run_id, at, principal_id],
            )?;
            invalidate_confirmation(&tx, run_id)?;
            tx.execute(
                "UPDATE occurrences SET outcome = 'blocked', reason = 'cancelled'
                 WHERE run_id = ?1 AND outcome = 'queued'",
                [run_id],
            )?;
            tx.execute(
                "UPDATE poll_attempts SET state = 'cancelled', ended_at = ?2
                 WHERE run_id = ?1 AND state = 'queued'",
                params![run_id, at],
            )?;
            crate::flows::stopped_by(&tx, run_id, crate::flows::StoppedBy::Cancellation)?;
            crate::flows::after_run_ended(&tx, run_id, crate::flows::RunEnded::Failed, at)?;
        } else {
            tx.execute(
                "UPDATE runs SET cancel_requested_at = ?2, cancel_principal_id = ?3,
                    cancel_before_dispatch = 0
                 WHERE run_id = ?1",
                params![run_id, at, principal_id],
            )?;
        }
        let after = select_run(&tx, run_id)?.ok_or_else(|| StoreError::Invalid {
            what: format!("run {run_id} vanished inside its cancel transaction"),
        })?;
        stop_at(crash, Point::CancelBeforeCommit)?;
        tx.commit()?;
        if before {
            self.run_changes.push(RunChange::State {
                run_id: run_id.to_owned(),
                command_id: after.command_id.clone(),
                state: "cancelled".to_owned(),
                at: Some(at),
                rejection_json: None,
            });
        }
        stop_at(crash, Point::CancelAfterCommit)?;
        Ok(if before {
            CancelOutcome::Cancelled(Box::new(after))
        } else {
            CancelOutcome::Recorded(Box::new(after))
        })
    }

    /// The finish transaction: the terminal state and the process outcome, for a run in
    /// `starting` or `running`. A run in any other state is left as it is, and the answer says
    /// whether this one moved.
    pub fn finish_run(
        &mut self,
        run_id: &str,
        finish: &Finish,
        crash: &mut dyn FnMut(Point) -> bool,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !write_finish(&tx, run_id, finish)? {
            return Ok(false);
        }
        let command_id = command_of(&tx, run_id)?;
        stop_at(crash, Point::FinishBeforeCommit)?;
        tx.commit()?;
        self.run_changes.push(RunChange::State {
            run_id: run_id.to_owned(),
            command_id,
            state: finish.state.clone(),
            at: Some(finish.ended_at),
            rejection_json: finish.rejection_json.clone(),
        });
        stop_at(crash, Point::FinishAfterCommit)?;
        Ok(true)
    }

    /// The `run_results` row of a run, or none when its result file was never read.
    pub fn run_result(&self, run_id: &str) -> Result<Option<StoredResult>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT result_json, diagnostics_json, read_at, result_expired_at
                 FROM run_results WHERE run_id = ?1",
                params![run_id],
                |row| {
                    Ok(StoredResult {
                        result_json: row.get(0)?,
                        diagnostics_json: row.get(1)?,
                        read_at: row.get(2)?,
                        result_expired_at: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// The run changes committed since the last call, oldest first. The runtime takes them after
    /// every store operation; nothing else reads them.
    pub fn take_run_changes(&mut self) -> Vec<RunChange> {
        std::mem::take(&mut self.run_changes)
    }

    /// The recover transaction (`spec/storage/transactions.md`) with no flow recovery: for a
    /// store that holds no running flow's run, parked instance or open offer, which
    /// [`StoreError::FlowRecoveryNeeded`] refuses, writing nothing.
    pub fn recover(&mut self, now_ms: i64) -> Result<Recovered, StoreError> {
        self.recover_with(now_ms, None, &mut |_| false)
    }

    /// [`Self::recover`], asking `crash` at each of the transaction's points in
    /// `spec/storage/crash-points.json` and stopping there with [`StoreError::RecoverCrashed`]
    /// where it answers true, as a killed process would stop.
    pub fn recover_stopping(
        &mut self,
        now_ms: i64,
        crash: &mut dyn FnMut(RecoverPoint) -> bool,
    ) -> Result<Recovered, StoreError> {
        self.recover_with(now_ms, None, crash)
    }

    /// The recover transaction (`spec/storage/transactions.md`): every run that is not terminal
    /// is settled without replaying anything, with the scheduling consequences, and the
    /// challenges and enrollment requests nobody can answer any more are ended. A flow's run and
    /// a poll's run between its attempts are left running; a step run settles as any run, with
    /// `stopped_by` `restart`, and its instance follows; a flow with a step run, or a sub-flow,
    /// that this recovery ended `interrupted_unknown` ends, composed by `flows`; and the
    /// readings of an earlier boot session are re-anchored on `flows`' clock. Without `flows`,
    /// a store holding a running flow's run, a parked instance or an open offer is refused with
    /// [`StoreError::FlowRecoveryNeeded`], writing nothing.
    pub fn recover_with(
        &mut self,
        now_ms: i64,
        flows: Option<&mut crate::flows::FlowRecovery<'_>>,
        crash: &mut dyn FnMut(RecoverPoint) -> bool,
    ) -> Result<Recovered, StoreError> {
        // How many interrupted runs in a row pause a command's schedule is the chain's; in
        // lockdown, where it holds nothing, the first one does.
        let limits = match self.limits() {
            Ok(limits) => Some(limits),
            Err(StoreError::Lockdown(_)) => None,
            Err(other) => return Err(other),
        };
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if flows.is_none() && crate::flows::recover::needs_flow_recovery(&tx)? {
            return Err(StoreError::FlowRecoveryNeeded);
        }
        let expired = serde_json::json!({
            "code": "confirmation_expired",
            "message": "The runtime restarted before the run was confirmed.",
            "field": null,
            "spans": [],
            "diagnostics": [],
            "retryable": false,
            "next_step": null,
            "details": {}
        })
        .to_string();
        // What the restart settles is read first, while the runs still carry the states that
        // select them.
        let interrupted = crate::flows::recover::interrupted_runs(&tx)?;
        let reopened = crate::flows::recover::reopened_runs(&tx)?;
        crate::flows::recover::stopped_by_restart(&tx, &interrupted)?;
        let restarted: Vec<(String, i64, i64)> = {
            let mut statement = tx.prepare(
                "SELECT schedule_id, revision, due_at FROM occurrences
                 WHERE outcome = 'queued'
                   AND run_id IN (SELECT run_id FROM runs WHERE state = 'queued')",
            )?;
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<Result<_, _>>()?
        };
        let occurrences_blocked = tx.execute(
            "UPDATE occurrences SET outcome = 'blocked', reason = ?1
             WHERE outcome = 'queued'
               AND run_id IN (SELECT run_id FROM runs WHERE state = 'queued')",
            [RUNTIME_RESTARTED_REASON],
        )?;
        let rejected = tx.execute(
            "UPDATE runs SET state = 'rejected', rejection_json = ?1, ended_at = ?2
             WHERE state IN ('requested', 'awaiting_confirmation')",
            params![expired, now_ms],
        )?;
        let cancelled = tx.execute(
            "UPDATE runs SET state = 'cancelled', cancel_requested_at = ?1,
                cancel_before_dispatch = 1, ended_at = ?1
             WHERE state = 'queued'",
            [now_ms],
        )?;
        let mut interrupted_count = 0;
        for run_id in &interrupted {
            interrupted_count += tx.execute(
                "UPDATE runs SET state = 'interrupted_unknown', ended_at = ?2 WHERE run_id = ?1",
                params![run_id, now_ms],
            )?;
        }
        crate::flows::recover::settle_attempts(&tx, now_ms)?;
        let (ended, readings_reanchored) =
            crate::flows::recover_flows(&tx, &reopened, &interrupted, flows, now_ms)?;
        // Every run this recovery ended, step runs and flows' runs included, ended at `now_ms`.
        crate::problems::runs_ended_at(&tx, now_ms)?;
        for (schedule_id, revision, due_at) in &restarted {
            crate::problems::occurrence_settled(&tx, schedule_id, *revision, *due_at, now_ms)?;
        }
        let mut schedules_paused = 0;
        for run_id in interrupted.iter().chain(&ended.interrupted) {
            let needed = limits.as_ref().map_or(1, |limits| {
                let command_id: Option<String> = tx
                    .query_row(
                        "SELECT command_id FROM runs WHERE run_id = ?1",
                        [run_id],
                        |row| row.get(0),
                    )
                    .optional()
                    .ok()
                    .flatten();
                command_id.map_or(1, |command_id| {
                    limits.for_command(&command_id, crate::limits::Limit::PauseAfterInterrupted)
                })
            });
            if !interrupted_in_a_row(&tx, run_id, needed)? {
                continue;
            }
            schedules_paused += tx.execute(
                "UPDATE schedules SET state = 'paused', pause_reason = ?1, updated_at = ?2
                 WHERE state = 'enabled'
                   AND schedule_id IN (SELECT schedule_id FROM occurrences WHERE run_id = ?3)",
                params![INTERRUPTED_RUN_CAUSE, now_ms, run_id],
            )?;
        }
        tx.execute(
            "UPDATE confirmations SET state = 'invalidated' WHERE state = 'pending'",
            [],
        )?;
        let challenges_removed = tx.execute(
            "DELETE FROM presence_challenges WHERE consumed_by_seq IS NULL AND consumed_at IS NULL",
            [],
        )?;
        let enrollments_expired = crate::enrollments::settle_expired(&tx, now_ms)?;
        stop_recover_at(crash, RecoverPoint::BeforeCommit)?;
        tx.commit()?;
        stop_recover_at(crash, RecoverPoint::AfterCommit)?;
        Ok(Recovered {
            rejected: rejected as u64,
            cancelled: cancelled as u64,
            interrupted: interrupted_count as u64,
            occurrences_blocked: occurrences_blocked as u64,
            schedules_paused: schedules_paused as u64,
            challenges_removed: challenges_removed as u64,
            enrollments_expired: enrollments_expired as u64,
            flows_ended: ended.ended,
            readings_reanchored,
        })
    }

    /// Every run that ended `interrupted_unknown` with a process identity recorded: the
    /// processes an earlier runtime left, which the runtime checks at startup for one still
    /// alive. A run whose process was never recorded is not here, because nothing identifies it.
    pub fn left_processes(&self) -> Result<Vec<LeftProcess>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT run_id, process_id, process_started_at FROM runs
             WHERE state = 'interrupted_unknown' AND process_id IS NOT NULL
             ORDER BY requested_at, run_id",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok(LeftProcess {
                    run_id: row.get(0)?,
                    process_id: row.get(1)?,
                    process_started_at: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// One run.
    pub fn run(&self, run_id: &str) -> Result<Option<RunRow>, StoreError> {
        select_run(&self.conn, run_id)
    }

    /// The dispatch record of a run, with the prepared invocation it holds, or none for a run
    /// that never passed the dispatch boundary.
    pub fn dispatch_record(&self, run_id: &str) -> Result<Option<RecordedDispatch>, StoreError> {
        let row: Option<(i64, i64, String)> = self
            .conn
            .query_row(
                "SELECT chain_id, scope_used, invocation_json FROM dispatch_records
                 WHERE run_id = ?1",
                [run_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        row.map(|(chain_id, scope_used, json)| {
            Ok(RecordedDispatch {
                chain_id,
                scope_used: scope_used != 0,
                invocation: serde_json::from_str(&json).map_err(StoreError::Json)?,
            })
        })
        .transpose()
    }

    /// The prepared invocation the dispatch record of a run holds, or none for a run that never
    /// passed the dispatch boundary.
    pub fn prepared_invocation(
        &self,
        run_id: &str,
    ) -> Result<Option<PreparedInvocation>, StoreError> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT invocation_json FROM dispatch_records WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?;
        json.map(|json| serde_json::from_str(&json).map_err(StoreError::Json))
            .transpose()
    }

    /// Output chunks after `after_seq`, in sequence order, at most `limit` rows and stopping
    /// before the decoded bytes would exceed `byte_budget`. The flag says whether a chunk the
    /// bounds excluded follows.
    pub fn output(
        &self,
        run_id: &str,
        after_seq: u64,
        limit: usize,
        streams: Option<&[String]>,
        byte_budget: u64,
    ) -> Result<(Vec<OutputRow>, bool), StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT seq, stream, kind, offset, length, data, redacted FROM output_chunks
             WHERE run_id = ?1 AND seq > ?2 ORDER BY seq",
        )?;
        let rows = statement.query_map(params![run_id, seq_param(after_seq)?], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<Vec<u8>>>(5)?,
                row.get::<_, Option<i64>>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        let mut bytes = 0u64;
        for row in rows {
            let (seq, stream, kind, offset, length, data, redacted) = row?;
            if streams.is_some_and(|wanted| !wanted.contains(&stream)) {
                continue;
            }
            let length = count(length)?;
            let decoded = if kind == "data" { length } else { 0 };
            if out.len() >= limit || bytes + decoded > byte_budget {
                return Ok((out, true));
            }
            bytes += decoded;
            out.push(OutputRow {
                seq: count(seq)?,
                stream,
                kind,
                offset: count(offset)?,
                length,
                data,
                redacted: redacted.map(|flag| flag != 0),
            });
        }
        Ok((out, false))
    }

    /// The command's active runs with no cancellation recorded, in the order they were requested.
    pub fn uncancelled_runs(&self, command_id: &str) -> Result<Vec<String>, StoreError> {
        let mut active = Vec::new();
        for run_id in active_runs(&self.conn, command_id, "")? {
            if select_run(&self.conn, &run_id)?.is_some_and(|run| run.cancel_requested_at.is_none())
            {
                active.push(run_id);
            }
        }
        Ok(active)
    }

    /// Runs in `queued`, oldest request first, then in the order they were recorded, which the
    /// dispatch transactions take: runs outside flows and flows' step runs alike, each step run
    /// with its parentage row, since it crosses its boundary by its flow's transactions. A poll's
    /// run past its first dispatch whose next attempt record is `queued` takes its turn among them
    /// by when that record was claimed, after the runs requested at the same instant. A run a
    /// verification requested is left out while a run of the same verification recorded before
    /// it has not ended, so a verification's runs go one after another.
    pub fn queued_runs(&self) -> Result<Vec<QueuedRun>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT run_id, step FROM (
               SELECT r.run_id,
                      EXISTS (SELECT 1 FROM flow_step_runs s WHERE s.run_id = r.run_id) AS step,
                      r.requested_at AS turn, 0 AS kind, r.rowid AS seq
               FROM runs r WHERE r.state = 'queued'
                 AND NOT EXISTS (
                   SELECT 1 FROM runs o
                   WHERE r.verification_id IS NOT NULL AND o.verification_id = r.verification_id
                     AND o.rowid < r.rowid
                     AND o.state IN ('requested', 'awaiting_confirmation', 'queued', 'starting',
                       'running'))
               UNION ALL
               SELECT p.run_id, 1, p.claimed_at, 1, p.rowid
               FROM poll_attempts p JOIN runs r ON r.run_id = p.run_id
               WHERE p.state = 'queued' AND r.state = 'running')
             ORDER BY turn, kind, seq",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(run_id, step)| {
                let step_run = if step {
                    crate::flows::select_step_run(&self.conn, &run_id)?
                } else {
                    None
                };
                Ok(QueuedRun { run_id, step_run })
            })
            .collect()
    }

    /// The other runs of `run_id`'s command ahead of it at its boundary: those past the
    /// boundary, and those waiting that were requested before it, in the order the executor
    /// attempts them; empty for a run the store doesn't hold.
    pub fn runs_ahead(&self, run_id: &str) -> Result<Vec<String>, StoreError> {
        match select_run(&self.conn, run_id)? {
            Some(run) => active_runs_ahead(&self.conn, &run.command_id, run_id),
            None => Ok(Vec::new()),
        }
    }

    /// How many runs take a place in the running limit, and how many are in `queued`.
    pub fn run_counts(&self) -> Result<(u64, u64), StoreError> {
        counts(&self.conn, "")
    }

    /// How many services' runs are in `starting` or `running`, which take no place in the
    /// running limit.
    pub fn serving_count(&self) -> Result<u64, StoreError> {
        Ok(slots(&self.conn, "")?.serving)
    }

    /// How many runs wait for a person's confirmation, each its own attention item, leaving out
    /// a flow's step runs, which the item of their flow's origin covers
    /// (`spec/design/core-screens.md`, notifications).
    pub fn awaiting_confirmation_count(&self) -> Result<u64, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM runs
             WHERE state = 'awaiting_confirmation' AND requested_by <> 'flow'",
            [],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Whether a step run's confirmation is pending: the one kind of waiting run the expire
    /// transaction can only judge from its flow's rows, so the runtime reads those rows only then.
    pub fn step_run_awaits_confirmation(&self) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM runs r JOIN confirmations c ON c.run_id = r.run_id
                            WHERE c.state = 'pending'
                              AND r.state IN ('awaiting_confirmation', 'queued')
                              AND r.requested_by = 'flow')",
            [],
            |row| row.get(0),
        )?)
    }

    /// The process ID and process start time the started transaction recorded for every run
    /// that has not ended, which the nested-run check compares a connecting process's ancestry
    /// against (`spec/protocol/principals.md`). A run whose process has not been recorded yet
    /// has none.
    pub fn active_run_processes(&self) -> Result<Vec<(i64, i64)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT r.process_id, r.process_started_at FROM runs r
             WHERE r.state IN ('starting', 'running')
               AND r.process_id IS NOT NULL AND r.process_started_at IS NOT NULL
               AND NOT (EXISTS (SELECT 1 FROM poll_attempts p WHERE p.run_id = r.run_id)
                        AND NOT EXISTS (SELECT 1 FROM poll_attempts p WHERE p.run_id = r.run_id
                                          AND p.state IN ('starting', 'running')))
             ORDER BY r.run_id",
        )?;
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(i64, i64)>, _>>()?;
        Ok(rows)
    }

    /// The runs the recover transaction at `recovered_at` ended `interrupted_unknown`, oldest
    /// first.
    pub fn interrupted_at(&self, recovered_at: i64) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT run_id FROM runs
             WHERE state = 'interrupted_unknown' AND ended_at = ?1
             ORDER BY requested_at, run_id",
        )?;
        let rows = statement
            .query_map([recovered_at], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(rows)
    }

    /// The latest run of a command among the runs `of` selects.
    pub fn last_run(&self, command_id: &str, of: RunsOf<'_>) -> Result<Option<RunRow>, StoreError> {
        let (principal_id, scheduled) = of.params();
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {RUN_COLUMNS} FROM runs
                     WHERE command_id = ?1
                       AND (?2 IS NULL OR principal_id = ?2 OR (?3 AND requested_by = 'schedule'))
                     ORDER BY requested_at DESC, run_id DESC LIMIT 1"
                ),
                params![command_id, principal_id, scheduled],
                read_run,
            )
            .optional()?)
    }
}

/// Whether `run_id`'s command, whose run the recovery just ended `interrupted_unknown`, ended its
/// latest `needed` runs that way: the runs that ended after they were dispatched, newest first. A run of the
/// command that ended any other way starts the count again (`spec/scheduling/schedules.md`).
fn interrupted_in_a_row(
    tx: &rusqlite::Connection,
    run_id: &str,
    needed: u64,
) -> Result<bool, StoreError> {
    let needed = i64::try_from(needed.max(1)).unwrap_or(i64::MAX);
    let mut statement = tx.prepare(
        "SELECT state FROM runs
         WHERE command_id = (SELECT command_id FROM runs WHERE run_id = ?1)
           AND ended_at IS NOT NULL AND state <> 'rejected'
           AND NOT (state = 'cancelled' AND COALESCE(cancel_before_dispatch, 0) = 1)
         ORDER BY ended_at DESC, run_id DESC
         LIMIT ?2",
    )?;
    let latest = statement
        .query_map(params![run_id, needed], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(i64::try_from(latest.len()).unwrap_or(i64::MAX) == needed
        && latest.iter().all(|state| state == "interrupted_unknown"))
}

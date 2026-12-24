//! The gates of `spec/policy/gates.md` and the preparation of `spec/policy/dispatch.md`, in the
//! registry's order, evaluated once when a run is requested and again inside the dispatch
//! transaction from the facts that transaction read.
//!
//! What each gate establishes:
//! - **valid definition**: the current source is read again and parsed, and the catalogue's
//!   identity check applies.
//! - **integrity**: the transaction that read the facts verified the whole chain against the key
//!   and the keychain head (`spec/policy/chain.md`), so the records named in the basis are
//!   verified with it. A store in lockdown hands over no record and its lockdown, and the gate
//!   refuses with `integrity_lockdown`, naming the cause in the message.
//! - **admission**: the current generation names this digest, schema digest and root, is not
//!   revoked, was recorded after the root registration in force, names every secret slot the
//!   file's `env` would inject, carries no run policy that widens it, and names every profile the
//!   command lists at the revision the chain holds now; a profile changed since is
//!   `needs_acknowledgment`, naming the first such profile in the file's order. The run composes each profile's content at that revision, and
//!   nothing else.
//! - **enabled** and **caller**: as the contract states, from the chain.
//! - **invocation**: [`evaluate`] reports whether a scope covers the inputs, and [`confirmation`]
//!   decides the confirmation half at the boundary, against the row the dispatch transaction
//!   read. The boundary checks the registry marks `in_transaction` follow it in [`boundary`].
//! - **full disk access**, the boundary check of `spec/policy/gates.md`: preparation reads the
//!   file system only where the evaluation's own check allows (`crate::access::reach`), and
//!   without the grant [`evaluate`] records the first protected location the invocation names,
//!   which [`full_disk_access`] refuses after [`boundary`]. A search for the executable that
//!   would look inside one is refused where the executable check stands.
//!
//! [`forecast`] reports the same gates for `run.preview` (`spec/policy/gates.md`): each one
//! read from the same state, a fact the preview can't establish reported as `unknown`, and
//! nothing authorized by it.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use overcoil_engine::argv;
use overcoil_engine::bash;
use overcoil_engine::bind::{BindError, Bound, Value as InputValue, binding_name};
use overcoil_engine::environment::{
    self, Granted, Grants, INVOCATION_LIMIT, Layers, LoginUser, Origin,
};
use overcoil_engine::inputs;
use overcoil_engine::locations::{self, Location, Protection, Reach, Volume};
use overcoil_engine::paths;
use overcoil_engine::profile::Profile;
use overcoil_engine::protected;
use overcoil_format::v2::{self, Kind, ValueSchema};
use overcoil_format::{
    Button, Command, Document, EnvValue, Parameter, RunSetting, Runner, Severity, parse,
    parse_document,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    BoundInputs as ProtocolInputs, BoundValue as ProtocolValue, ClientKind, FullDiskAccess, Masked,
};
use overcoil_store::chain::{ChainRecord, Integrity, Lockdown};
use overcoil_store::flows::StoppedBy;
use overcoil_store::invocation::MixedScope;
use overcoil_store::invocation::{
    Basis, BoundInputs, BoundValue, Commitment, ConfirmationState, Eligibility, EligibilityBasis,
    EnvEntry, EnvSource, INVOCATION_CANONICALIZATION_VERSION, PreparedCommand, PreparedInvocation,
    Responsibility, Scope,
};
use overcoil_store::policy::{
    Admission, Policy, ProfileUse, RootRegistration, RunPolicyRecord, StepGrant, Target,
};
use overcoil_store::profiles::ProfileRow;
use overcoil_store::runs::ConfirmationRow;

use crate::auth;
use crate::chain::{ChainView, Current};
use crate::digests;
use crate::error;
use crate::profiles;
use crate::session::APP_PRINCIPAL_ID;
use crate::spans;
use crate::unapproved::Program;
use overcoil_catalogue::Entry;

/// The gate registry, read for the names and order a forecast reports and for the gate a refusal
/// code belongs to.
const GATES_JSON: &str = include_str!("../../../spec/policy/gates.json");

/// The run-policy registry, read for the strictness order.
const POLICIES_JSON: &str = include_str!("../../../spec/policy/policies.json");

/// The global limits of `ARCHITECTURE.md` §5.6 while the person has set none: the running cap and the
/// queue's bound.
pub const RUNNING_LIMIT: u64 = overcoil_protocol::ops::RUNNING_LIMIT_DEFAULT;
pub const QUEUE_LIMIT: u64 = 64;

/// The global limits on runs (`ARCHITECTURE.md` section 5.6): how many run at once and how many wait.
/// The runtime takes [`Limits::default`], [`RUNNING_LIMIT`] and [`QUEUE_LIMIT`]; a test may
/// choose others for a world it builds. Each is the limit in force while the settings file gives
/// none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub running: u64,
    pub queued: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            running: RUNNING_LIMIT,
            queued: QUEUE_LIMIT,
        }
    }
}

/// The limits a serving runtime holds, the running cap and the queue's bound, which the person
/// sets in the settings file (`spec/storage/settings-file.md`). The dispatch boundary reads the
/// cap and an admission the bound with the store held, and a changed file sets both with the
/// store held, so neither decides between two reads of the file.
#[derive(Debug)]
pub struct HeldLimits {
    running: AtomicU64,
    queued: AtomicU64,
}

impl HeldLimits {
    pub fn new(limits: Limits) -> Self {
        Self {
            running: AtomicU64::new(limits.running),
            queued: AtomicU64::new(limits.queued),
        }
    }

    /// How many runs may run at once now.
    pub fn running(&self) -> u64 {
        self.running.load(Ordering::SeqCst)
    }

    /// How many runs may wait in the queue now.
    pub fn queued(&self) -> u64 {
        self.queued.load(Ordering::SeqCst)
    }

    /// Holds the limits the settings file now gives.
    pub fn set(&self, limits: Limits) {
        self.running.store(limits.running, Ordering::SeqCst);
        self.queued.store(limits.queued, Ordering::SeqCst);
    }
}

/// The facts a gate evaluation reads.
pub struct Facts<'a> {
    pub entry: &'a Entry,
    /// Every entry that claims the command's identity, including `entry`, when more than one does.
    pub conflict: &'a [&'a Entry],
    pub records: &'a [ChainRecord],
    /// What verifying the chain observed when `records` were read.
    pub integrity: Integrity,
    /// The principal that requested the run, or for a flow's step the one that requested the
    /// flow, whose stricter settings reach every step; empty for a schedule's.
    pub principal_id: &'a str,
    /// The schedule that requested the run, whose enablement the caller gate reads instead of a
    /// principal's enrollment; none for a run a principal requested.
    pub schedule_id: Option<&'a str>,
    pub bound: &'a Bound,
    pub active_runs: &'a [String],
    pub queued: u64,
    pub commitment_key: &'a [u8],
    pub user: &'a LoginUser,
    pub bash_dir: Option<&'a Path>,
    /// Every stored profile at its current revision, read with `records`.
    pub profiles: &'a [ProfileRow],
    /// The login-session snapshot a granted profile's `pass` copies from.
    pub session: &'a BTreeMap<String, String>,
    /// The digest the request captured, which the boundary compares the current source with.
    pub captured_digest: Option<&'a str>,
    /// What the Full Disk Access check made for this evaluation found.
    pub full_disk_access: FullDiskAccess,
    /// How many runs may wait, which a request's queue check ([`at_request`]) compares the others
    /// waiting with.
    pub queue_limit: u64,
    /// What a run waiting for its boundary was requested on, which its dispatch never switches;
    /// none where the evaluation decides it: a request, a preview, a step's own boundary, whose
    /// flow captured its child, and a schedule's run, which only an approval lets run. A step of an
    /// approved flow whose changed child the flow's boundary found to need no approval rests on
    /// none: it never runs under an approval of the child instead.
    pub basis: Option<EligibilityBasis>,
    /// Whether the run is a case run of a proposal verification the person requested in the
    /// app, which the admission gate judges under the proposal basis instead of an admission
    /// (`spec/policy/decisions.md`, `decision.verify_proposal`). Only that decision's runs set it.
    pub proposal: bool,
    /// What a flow's step run adds: the child's captured source, its pin, the step grant and
    /// the flow-run caller gate (`spec/policy/flows.md`, at each step's boundary). None for every
    /// other run.
    pub step: Option<StepFacts<'a>>,
    /// The run's directory, where a version 2 command's `json` values are written as files that
    /// their bindings and `argv` references name (`spec/results/run-directories.md`, the input
    /// directory). None where no run exists yet to have one, as for a preview.
    pub run_dir: Option<&'a Path>,
    /// What a run without approval reads, where this evaluation may admit one
    /// (`spec/policy/approval.md`, commands that need no approval). None admits none: a runtime
    /// that can't start a run disclaimed.
    pub unapproved: Option<crate::unapproved::Unapproved<'a>>,
}

/// What the gates read of a flow's step run besides what any run of its child reads.
#[derive(Debug, Clone, Copy)]
pub struct StepFacts<'a> {
    /// The child's source the flow's boundary captured, which the step runs instead of whatever
    /// its file holds now.
    pub source: &'a [u8],
    /// What the flow's approval holds for the step; none for a step of a flow that runs without
    /// approval, which is decided for its child alone: a run without approval when the child
    /// qualifies, and otherwise a run under the child's own approval
    /// (`spec/policy/flows.md`, a flow without approval). None too for a step of an approved flow
    /// whose changed child runs without approval, which [`Facts::basis`] says.
    pub pin: Option<StepPin<'a>>,
    /// What stopped the flow, when something did: the flow-run caller gate holds only while
    /// nothing has (`spec/policy/flows.md`, the flow-run caller).
    pub stopped: Option<StoppedBy>,
    /// The run is a detached hand-off, which never receives its flow's scratch folder
    /// (`spec/results/run-directories.md`, a flow's scratch folder).
    pub detached: bool,
}

/// What a flow's approval holds for one of its steps.
#[derive(Debug, Clone, Copy)]
pub struct StepPin<'a> {
    /// The child's admission generation the flow pinned.
    pub generation: u64,
    /// The sequence number of the flow's admission, which holds the step grant.
    pub flow_admission: u64,
    /// The step's grant, or none when the flow's admission holds none for the step, which the
    /// admission gate refuses.
    pub grant: Option<&'a StepGrant>,
}

/// Everything the dispatch decision and the spawn rely on.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub invocation: PreparedInvocation,
    pub fingerprint: String,
    pub policy: Policy,
    pub scope: Option<Scope>,
    pub target: Option<Target>,
    /// Whether the bound inputs fall inside the current scope.
    pub covered: bool,
    pub executable: PathBuf,
    /// The arguments after the executable. A `bash` block's are empty here: the executor adds the
    /// flags and the script file once it has written the file into the run directory.
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env_literals: BTreeMap<String, String>,
    /// Authored `env` entries that name a secret slot, as variable and slot.
    pub secret_slots: Vec<(String, String)>,
    /// The granted profiles in the order the command lists them, each with the content of the
    /// revision the admission names.
    pub profiles: Vec<(String, Profile)>,
    pub success_exit_codes: Vec<u8>,
    pub command: Command,
    pub full_file_revision: String,
    pub executable_digest: String,
    pub schema_digest: String,
    /// The first protected location the invocation names, when the evaluation's check did not
    /// find Full Disk Access; [`full_disk_access`] refuses the run for it.
    pub protected: Option<Named>,
    /// The first volume the invocation names that isn't mounted or can't be read, checked with
    /// the grant; [`volume`] refuses the run for it.
    pub volume: Option<(Volume, NamedBy)>,
    /// What a version 2 work command adds, for a run of one; none for a version 1 command.
    pub version_2: Option<Version2>,
    /// A run without approval, which rests on no admission (`spec/policy/approval.md`, commands
    /// that need no approval).
    pub without_approval: bool,
    /// How the run's process starts (`spec/policy/eligibility.md`, what a run without approval
    /// gets): under Overcoil's responsibility for every run but one without approval whose file
    /// fixes nothing that calls for it.
    pub responsibility: Responsibility,
}

impl Prepared {
    /// The run setting this preparation proceeds under: [`run_setting`] over the policy and scope
    /// in force and whether the scope covers the bound inputs.
    pub fn run_setting(&self) -> RunSetting {
        run_setting(self.policy, self.scope.as_ref(), self.covered)
    }
}

/// A protected location the invocation names, and what names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub location: Location,
    pub by: NamedBy,
    /// Without the grant, whether the check found it missing or could not be made.
    pub found: FullDiskAccess,
}

/// What names a protected location: the `named_by` detail of `full_disk_access_missing`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamedBy {
    WorkingDirectory,
    Executable,
    /// A path input, by its parameter's name.
    Input(String),
}

/// The command's current definition, read again from its source for this evaluation.
pub struct Definition {
    /// The command as version 1 writes it. A version 2 work command's reads the same members,
    /// with every parameter of a type version 1 has; [`Definition::version_2`] holds the rest.
    pub command: Command,
    pub params: Vec<Parameter>,
    pub full_file_revision: String,
    /// The revision of the file without its signature lines, which the eligibility evidence binds.
    pub content_revision: String,
    pub executable_digest: String,
    pub schema_digest: String,
    pub version_2: Option<Version2>,
}

/// What a version 2 work command adds to its definition, whether a client requested its run or
/// a flow's step did.
#[derive(Debug, Clone, PartialEq)]
pub struct Version2 {
    /// Its declarations as written: `json` parameters and `within` included.
    pub params: Vec<v2::Parameter>,
    /// The outputs its result file reports, which the result is read against.
    pub outputs: Option<ValueSchema>,
    /// Its `effects`, `local` when it declares none: the author's statement, which a preview
    /// shows and nothing checks.
    pub effects: v2::Effects,
    /// The `exclusive` names it declares, which its run holds from its boundary
    /// (`spec/policy/flows.md`, conflicts and `exclusive`).
    pub exclusive: std::collections::BTreeSet<String>,
    /// What a service declares of its readiness; none for a work command.
    pub service: Option<Service>,
}

/// What a service declares of its readiness (`spec/results/flows.md`, readiness).
#[derive(Debug, Clone, PartialEq)]
pub struct Service {
    /// What its readiness file must hold.
    pub ready: ValueSchema,
    /// How long it may take to report ready.
    pub ready_timeout_seconds: u32,
    /// How long its process group has between `SIGTERM` and `SIGKILL` when its run is stopped
    /// (`spec/environment/baseline.md`, Stopping a run).
    pub stop_grace_seconds: u32,
}

impl Version2 {
    /// The file each `json` parameter's value reaches the command through, in the run
    /// directory `run_dir` (`spec/results/run-directories.md`, the input directory).
    pub fn input_files(&self, run_dir: &Path) -> BTreeMap<String, PathBuf> {
        self.params
            .iter()
            .filter(|param| matches!(param, v2::Parameter::Json { .. }))
            .map(|param| {
                (
                    param.name().to_owned(),
                    inputs::file_of(run_dir, param.name()),
                )
            })
            .collect()
    }
}

/// What the admission gate established.
pub(crate) struct Admitted {
    pub root: Current<RootRegistration>,
    /// The admission the run rests on; none under the proposal basis.
    pub admission: Option<Current<Admission>>,
    /// Each granted profile in the command's order: the sequence number of the record that
    /// defines its current revision, and that revision's content.
    pub profiles: Vec<(ProfileUse, u64, Profile)>,
}

/// The valid-definition gate: one file claims the identity, its current source parses, and it
/// still holds the command. The captured digest, when the request holds one, must still be the
/// source's.
fn valid_definition(facts: &Facts<'_>) -> Result<Definition, Box<ProtocolError>> {
    let entry = facts.entry;
    let command_id = entry.id.clone().unwrap_or_default();
    // A step runs the source its flow's boundary captured and checked against its pin, which no
    // edit or claim of its identity since reaches (`spec/policy/flows.md`, at each step's
    // boundary).
    if let Some(step) = &facts.step {
        return definition_of(entry, &command_id, step.source, facts.captured_digest);
    }
    // A service runs only as a step run of a flow's scope (`spec/format/runners.md`).
    if entry
        .version_2
        .as_deref()
        .is_some_and(|command| command.kind == Kind::Service)
    {
        return Err(error::error(
            "unsupported_format_version",
            "A version 2 service runs only in a flow\u{2019}s scope.",
            None,
            json!({"version": v2::FORMAT_VERSION}),
        ));
    }
    if facts.conflict.len() > 1 {
        let sources: Vec<Value> = facts
            .conflict
            .iter()
            .map(|e| json!({"root": e.root.name, "path": e.path}))
            .collect();
        return Err(error::error(
            "identity_conflict",
            "More than one file claims this command\u{2019}s identity.",
            None,
            json!({"sources": sources}),
        ));
    }
    let bytes = read_source(entry, facts.full_disk_access, facts.user)?;
    definition_of(entry, &command_id, &bytes, facts.captured_digest)
}

/// A command file's bytes as they are now, read only where the evaluation's Full Disk Access
/// check lets the runtime read: a file that is gone or can't be read is `command_unavailable`
/// with the reason.
pub(crate) fn read_source(
    entry: &Entry,
    full_disk_access: FullDiskAccess,
    user: &LoginUser,
) -> Result<Vec<u8>, Box<ProtocolError>> {
    // A command file in a protected location is read only with the grant: without it the
    // command is unavailable for the same reason its root is. Reading the file is the runtime's
    // own, so the registry's locations decide it, as they decide its root's.
    let reach = crate::access::reach(full_disk_access, Protection::builtin(&user.home));
    if !reach.may_read(&entry.absolute) {
        return Err(error::error(
            "command_unavailable",
            "The command file is in a protected location Overcoil reads only with Full Disk Access.",
            None,
            json!({"reason": "full_disk_access"}),
        ));
    }
    let bytes = match fs::read(&entry.absolute) {
        Ok(bytes) => bytes,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Err(error::error(
                "command_unavailable",
                "The command file is no longer there.",
                None,
                json!({"reason": "missing"}),
            ));
        }
        Err(_) => {
            return Err(error::error(
                "command_unavailable",
                "The command file cannot be read.",
                None,
                json!({"reason": "offline"}),
            ));
        }
    };
    Ok(bytes)
}

/// The valid-definition gate over a version 1 command's bytes: they parse as format version 1,
/// still hold the command, set no protected variable, and, when the request captured a digest,
/// still have it.
fn version_1_definition(
    entry: &Entry,
    command_id: &str,
    bytes: &[u8],
    captured_digest: Option<&str>,
) -> Result<Definition, Box<ProtocolError>> {
    let parsed = parse(bytes);
    let Some(command) = parsed.command else {
        if parsed.diagnostics.iter().any(|d| {
            d.code == overcoil_format::DiagnosticCode::FormatVersionUnsupported
                && d.severity == Severity::Error
        }) {
            return Err(error::error(
                "unsupported_format_version",
                "The command file uses a format version this runtime doesn\u{2019}t read.",
                None,
                json!({"version": format_version(bytes)}),
            ));
        }
        let mut refusal = error::simple("command_invalid", "The command file is invalid.");
        let source = entry.source_name();
        refusal.diagnostics = parsed
            .diagnostics
            .iter()
            .map(|d| spans::diagnostic(&source, bytes, d))
            .collect();
        return Err(refusal);
    };
    if command.frontmatter.id != command_id {
        return Err(error::error(
            "command_unavailable",
            "The file at this path now holds another command.",
            None,
            json!({"reason": "missing"}),
        ));
    }
    refuse_protected_env(&command)?;
    let full_file_revision = overcoil_format::full_file_revision(bytes);
    let executable_digest = overcoil_format::executable_digest(&command);
    let params = command.frontmatter.params.clone().unwrap_or_default();
    let schema_digest = overcoil_format::schema_digest(&command);
    if captured_digest.is_some_and(|captured| captured != executable_digest) {
        return Err(error::error(
            "not_approved",
            "The command file changed after the run was requested.",
            None,
            json!({"reason": "changed_since_approval"}),
        ));
    }
    Ok(Definition {
        command,
        params,
        full_file_revision,
        content_revision: overcoil_format::content_revision(bytes),
        executable_digest,
        schema_digest,
        version_2: None,
    })
}

/// What a version 2 command declares of its readiness: none for a work command. A valid service
/// declares `ready` (`spec/format/runners.md`), so one that doesn't is refused as invalid.
fn service_of(command: &v2::Command) -> Result<Option<Service>, Box<ProtocolError>> {
    let frontmatter = &command.frontmatter;
    match (command.kind, &frontmatter.ready) {
        (Kind::Service, Some(ready)) => Ok(Some(Service {
            ready: ready.clone(),
            ready_timeout_seconds: frontmatter
                .ready_timeout_seconds
                .unwrap_or(v2::DEFAULT_READY_TIMEOUT_SECONDS),
            stop_grace_seconds: command.stop_grace_seconds(),
        })),
        (Kind::Service, None) => Err(error::simple(
            "command_invalid",
            "The service declares no ready.",
        )),
        _ => Ok(None),
    }
}

/// The valid-definition gate over a command's bytes, a version 1 command's or a version 2 work
/// command's, which runs through every gate a version 1 command's run passes. A version 2 work
/// command is read as version 1 writes its members, with what version 2 adds beside it, and so
/// is a service, which [`valid_definition`] lets run only as a step run of a flow's scope; a
/// flow, whose run the coordinator decides, is refused here with `unsupported_format_version`.
pub(crate) fn definition_of(
    entry: &Entry,
    command_id: &str,
    bytes: &[u8],
    captured_digest: Option<&str>,
) -> Result<Definition, Box<ProtocolError>> {
    let Some(Document::V2(command)) = parse_document(bytes).document else {
        return version_1_definition(entry, command_id, bytes, captured_digest);
    };
    if command.kind == Kind::Flow {
        return Err(error::error(
            "unsupported_format_version",
            format!(
                "A version 2 {} doesn\u{2019}t run as a command does.",
                command.kind
            ),
            None,
            json!({"version": v2::FORMAT_VERSION}),
        ));
    }
    if !matches!(command.run, v2::Run::Process(_)) {
        return Err(error::simple(
            "command_invalid",
            "The command runs no process.",
        ));
    }
    let document = Document::V2(command.clone());
    let frontmatter = &command.frontmatter;
    let service = service_of(&command)?;
    // A valid work command declares its working directory (`spec/format/runners.md`).
    let view = command
        .version_1()
        .ok_or_else(|| error::simple("command_invalid", "The command declares no cwd."))?;
    let params_v2 = frontmatter.params.clone().unwrap_or_default();
    if view.frontmatter.id != command_id {
        return Err(error::error(
            "command_unavailable",
            "The file at this path now holds another command.",
            None,
            json!({"reason": "missing"}),
        ));
    }
    refuse_protected_env(&view)?;
    let executable_digest = document.executable_digest();
    if captured_digest.is_some_and(|captured| captured != executable_digest) {
        return Err(error::error(
            "not_approved",
            "The command file changed after the run was requested.",
            None,
            json!({"reason": "changed_since_approval"}),
        ));
    }
    Ok(Definition {
        params: view.frontmatter.params.clone().unwrap_or_default(),
        command: view,
        full_file_revision: overcoil_format::full_file_revision(bytes),
        content_revision: overcoil_format::content_revision(bytes),
        executable_digest,
        schema_digest: document.schema_digest(),
        version_2: Some(Version2 {
            params: params_v2,
            outputs: frontmatter.outputs.clone(),
            effects: frontmatter.effects.unwrap_or(v2::Effects::Local),
            exclusive: frontmatter
                .exclusive
                .clone()
                .unwrap_or_default()
                .into_iter()
                .collect(),
            service,
        }),
    })
}

/// The first protected location the invocation names when `reach` keeps preparation outside
/// them: the working directory, then each path input in declaration order
/// (`spec/environment/baseline.md`, Protected locations). None under [`Reach::Everywhere`].
fn named_location(
    reach: &Reach,
    found: FullDiskAccess,
    cwd: &Path,
    params: &[Parameter],
    bound: &Bound,
) -> Result<Option<Named>, Box<ProtocolError>> {
    let Reach::Unprotected(protection) = reach else {
        return Ok(None);
    };
    let place = |path: &Path| {
        locations::place(path, protection)
            .map(|placed| placed.location)
            .map_err(|error| error::simple("internal_error", error.to_string()))
    };
    if let Some(location) = place(cwd)? {
        return Ok(Some(Named {
            location,
            by: NamedBy::WorkingDirectory,
            found,
        }));
    }
    for param in params {
        if !matches!(param, Parameter::Path { .. }) {
            continue;
        }
        let Some(InputValue::Text(value)) = bound.get(param.name()).map(|input| &input.value)
        else {
            continue;
        };
        if let Some(location) = place(&paths::resolve_input(cwd, value))? {
            return Ok(Some(Named {
                location,
                by: NamedBy::Input(param.name().to_owned()),
                found,
            }));
        }
    }
    Ok(None)
}

/// The first volume the invocation names that isn't mounted or can't be read: the working
/// directory's, the executable's, then each path input's in declaration order
/// (`spec/environment/baseline.md`, Volumes). Only a mount point under `/Volumes` is read.
fn named_volume(
    cwd: &Path,
    executable: &Path,
    params: &[Parameter],
    bound: &Bound,
) -> Option<(Volume, NamedBy)> {
    let unreachable = |path: &Path| {
        locations::volume_of(path)
            .map(|mount_point| locations::volume_state(&mount_point))
            .filter(|state| *state != Volume::Mounted)
    };
    if let Some(state) = unreachable(cwd) {
        return Some((state, NamedBy::WorkingDirectory));
    }
    if let Some(state) = unreachable(executable) {
        return Some((state, NamedBy::Executable));
    }
    params
        .iter()
        .filter(|param| matches!(param, Parameter::Path { .. }))
        .find_map(|param| {
            let Some(InputValue::Text(value)) = bound.get(param.name()).map(|input| &input.value)
            else {
                return None;
            };
            unreachable(&paths::resolve_input(cwd, value))
                .map(|state| (state, NamedBy::Input(param.name().to_owned())))
        })
}

/// The volume boundary check, after [`full_disk_access`]: a run that names a path on a volume
/// that isn't mounted, or whose top folder can't be read, is refused with
/// `volume_unavailable`. The details name the reason and what names the path, an input by its
/// parameter's name, never a value or the volume's name, which a value may hold.
pub fn volume(prepared: &Prepared) -> Result<(), Box<ProtocolError>> {
    let Some((state, by)) = &prepared.volume else {
        return Ok(());
    };
    let (named_by, input) = named_by(by);
    let reason = state.reason().unwrap_or("volume_not_mounted");
    let mut details = json!({"reason": reason, "named_by": named_by});
    if let (Some(input), Some(map)) = (input, details.as_object_mut()) {
        map.insert("input".to_owned(), Value::String(input));
    }
    let why = match state {
        Volume::Unreadable => "is on a volume whose top folder can\u{2019}t be read",
        _ => "is on a volume that isn\u{2019}t mounted",
    };
    Err(error::error(
        "volume_unavailable",
        format!("A path {} names {why}.", prepared.command.frontmatter.name),
        None,
        details,
    ))
}

/// The `named_by` detail, and the input's name for an input.
fn named_by(by: &NamedBy) -> (&'static str, Option<String>) {
    match by {
        NamedBy::WorkingDirectory => ("working_directory", None),
        NamedBy::Executable => ("executable", None),
        NamedBy::Input(param) => ("input", Some(param.clone())),
    }
}

/// The admission gate's refusal of a run without approval for a protected location its invocation
/// names (`spec/policy/approval.md`, what the file fixes): where its command's file fixes the
/// location (`fixed`) and a setting in force asks for approval of that, `refusal`, the reason its
/// admission state gives, so the person is offered its approval; for a location the file doesn't
/// fix, `not_approved` with the reason `protected_location`, since nothing offers an approval for
/// a file that needs none. Both name the location and what names it.
fn protected_refusal(
    refusal: &ProtocolError,
    name: &str,
    location: &Location,
    by: &NamedBy,
    fixed: bool,
) -> Box<ProtocolError> {
    let mut error = if fixed {
        Box::new(refusal.clone())
    } else {
        error::error(
            "not_approved",
            format!(
                "{name} needs no approval as written, but this run names a path in the protected location {}, which its file doesn\u{2019}t name. Use a path outside it, or write the folder into the command\u{2019}s file, as its cwd or a path parameter\u{2019}s default.",
                location.location
            ),
            None,
            json!({"reason": "protected_location"}),
        )
    };
    let (named_by, input) = named_by(by);
    let details = &mut error.details;
    details.insert(
        "location".to_owned(),
        Value::String(location.location.clone()),
    );
    details.insert("named_by".to_owned(), Value::String(named_by.to_owned()));
    if let Some(input) = input {
        details.insert("input".to_owned(), Value::String(input));
    }
    error
}

/// The Full Disk Access boundary check, after [`boundary`]: a run whose invocation names a
/// protected location, prepared without the grant, is refused with `full_disk_access_missing`.
pub fn full_disk_access(prepared: &Prepared) -> Result<(), Box<ProtocolError>> {
    match &prepared.protected {
        Some(named) => Err(missing_access(&prepared.command.frontmatter.name, named)),
        None => Ok(()),
    }
}

/// `full_disk_access_missing` for a protected location the invocation names. The details name
/// the location and what names it, an input by its parameter's name, never a value.
fn missing_access(name: &str, named: &Named) -> Box<ProtocolError> {
    let (by, input) = named_by(&named.by);
    let why = match named.found {
        FullDiskAccess::Missing => "Overcoil doesn\u{2019}t have Full Disk Access",
        _ => "Overcoil couldn\u{2019}t check its Full Disk Access",
    };
    let mut details = json!({"location": named.location.location, "named_by": by});
    if let (Some(input), Some(map)) = (input, details.as_object_mut()) {
        map.insert("input".to_owned(), Value::String(input));
    }
    error::error(
        "full_disk_access_missing",
        format!(
            "{name} names a path in the protected location {}, which Overcoil reaches only with Full Disk Access, and {why}.",
            named.location.location
        ),
        None,
        details,
    )
}

/// A command's `env` that names a protected variable can't run (`spec/environment/profiles.md`):
/// preparation refuses it with `command_invalid` while the name is there, whatever the gates would
/// say.
fn refuse_protected_env(command: &Command) -> Result<(), Box<ProtocolError>> {
    for name in command.frontmatter.env.clone().unwrap_or_default().keys() {
        let entry = protected::protecting(name)
            .map_err(|error| error::simple("internal_error", error.to_string()))?;
        if entry.is_some() {
            return Err(error::simple(
                "command_invalid",
                format!("env names {name}, which no command may set."),
            ));
        }
    }
    Ok(())
}

/// The admission gate: the root is registered, the current generation names this executable
/// digest, schema digest and root, it is not revoked, and it names each profile the command
/// lists at the revision the chain holds now (`spec/policy/admission.md`).
pub(crate) fn admission(
    chain: &ChainView<'_>,
    entry: &Entry,
    definition: &Definition,
    rows: &[ProfileRow],
) -> Result<Admitted, Box<ProtocolError>> {
    let command_id = entry.id.clone().unwrap_or_default();
    let name = &definition.command.frontmatter.name;
    let root = chain.root(&entry.root.root_id).ok_or_else(|| {
        error::error(
            "not_approved",
            "The command\u{2019}s root is no longer registered.",
            None,
            json!({"reason": "revoked"}),
        )
    })?;
    let admission = chain.admission(&command_id).ok_or_else(|| {
        error::error(
            "not_approved",
            format!("{name} has never been approved."),
            None,
            json!({"reason": "never_approved"}),
        )
    })?;
    if chain.admission_revoked(&command_id, admission.payload.generation) {
        return Err(error::error(
            "not_approved",
            format!("The approval of {name} was revoked."),
            None,
            json!({"reason": "revoked"}),
        ));
    }
    let admitted = &admission.payload;
    let changed = || {
        error::error(
            "not_approved",
            format!("This version of {name} hasn\u{2019}t been approved."),
            None,
            json!({"reason": "changed_since_approval"}),
        )
    };
    if admitted.executable_digest != definition.executable_digest
        || admitted.schema_digest != definition.schema_digest
        || admitted.root != entry.root.root_id
    {
        return Err(changed());
    }
    // An admission relies on the root registration in force when it was recorded; one that
    // superseded it since needs a new approval (`spec/policy/policies.json`,
    // `root_registration_changed`).
    if root.seq > admission.seq {
        return Err(changed());
    }
    // Every slot the file's `env` would inject must be one the admission grants to that variable
    // (`secret_grant_added`).
    for (variable, value) in definition.command.frontmatter.env.iter().flatten() {
        if let EnvValue::Secret(reference) = value
            && !admitted
                .secret_grants
                .iter()
                .any(|grant| grant.variable == *variable && grant.slot == reference.secret)
        {
            return Err(changed());
        }
    }
    // A run policy only makes things stricter inside its generation; one that would cover an
    // invocation the admission does not is a widening, which takes a new admission
    // (`scope_widened`). The runtime never writes one, so meeting one fails closed.
    if chain
        .run_policy(&command_id, admitted.generation)
        .is_some_and(|record| widens(admitted, &record.payload))
    {
        return Err(changed());
    }
    if !records_buttons(chain, &admission, &definition.command.frontmatter.buttons()) {
        return Err(button_not_approved(name));
    }
    let listed = definition
        .command
        .frontmatter
        .profiles
        .clone()
        .unwrap_or_default();
    // The executable digest covers `profiles`, so an admission of this digest names the same
    // profiles in the same order; anything else is a record the runtime never writes.
    let named: Vec<&str> = admitted.profiles.iter().map(|p| p.name.as_str()).collect();
    if named != listed.iter().map(String::as_str).collect::<Vec<_>>() {
        return Err(error::error(
            "not_approved",
            format!("The approval of {name} doesn\u{2019}t name the profiles the file lists."),
            None,
            json!({"reason": "changed_since_approval"}),
        ));
    }
    let mut profiles = Vec::with_capacity(admitted.profiles.len());
    for used in &admitted.profiles {
        let needs_acknowledgment = || {
            error::error(
                "not_approved",
                format!(
                    "The profile {} changed since {name} was approved, so the change needs the person\u{2019}s acknowledgment.",
                    used.name
                ),
                None,
                json!({"reason": "needs_acknowledgment", "profile": used.name}),
            )
        };
        let current = chain.profile(&used.name).ok_or_else(needs_acknowledgment)?;
        if current.payload.revision != used.revision {
            return Err(needs_acknowledgment());
        }
        // The content composed is the stored row of that revision, and it must be the definition
        // the record fingerprints; a row that differs is refused rather than run.
        let row = rows
            .iter()
            .find(|row| row.name == used.name && row.revision == used.revision)
            .ok_or_else(needs_acknowledgment)?;
        let content = profiles::stored_profile(row).map_err(|detail| {
            error::error(
                "internal_error",
                "A stored profile no longer passes the contract.",
                None,
                json!({"incident": detail}),
            )
        })?;
        if profiles::definition_digest(&content) != current.payload.definition_digest {
            return Err(error::error(
                "internal_error",
                "A stored profile differs from the definition its record names.",
                None,
                json!({"incident": format!("profile {} revision {}", used.name, used.revision)}),
            ));
        }
        profiles.push((used.clone(), current.seq, content));
    }
    Ok(Admitted {
        root,
        admission: Some(admission),
        profiles,
    })
}

/// The safety key that decides whether adding a button to an approved command needs that
/// version's approval.
pub const BUTTON_ADD_NEEDS_APPROVAL: &str = "approval.button_add_needs_approval";

/// Whether an admission records every button a file lists, so it covers the file
/// (`spec/policy/approval.md`, buttons): adding a button needs an approval that records it, and
/// taking one away keeps the approval (`button_added`). While `approval.button_add_needs_approval`
/// is false in force for the command on `chain`, the admission covers whatever buttons the file
/// lists. The buttons are read through `chain`, so an admission the move of the Raycast exports
/// carries over records `raycast`.
pub(crate) fn records_buttons(
    chain: &ChainView<'_>,
    admission: &Current<Admission>,
    listed: &[Button],
) -> bool {
    let recorded = chain.recorded_buttons(admission);
    listed.iter().all(|button| recorded.contains(button))
        || !crate::settings_file::safety::in_force_bool(
            chain.records(),
            BUTTON_ADD_NEEDS_APPROVAL,
            &crate::settings_file::resolve::Context {
                command: Some(&admission.payload.command_id),
                ..Default::default()
            },
        )
        .unwrap_or(true)
}

/// `not_approved` with reason `button_not_approved`: the file lists a button the admission in
/// force doesn't record.
pub(crate) fn button_not_approved(name: &str) -> Box<ProtocolError> {
    error::error(
        "not_approved",
        format!(
            "{name} is on a button its approval doesn\u{2019}t cover, so it needs approval again."
        ),
        None,
        json!({"reason": "button_not_approved"}),
    )
}

/// The admission gate for a case run of a proposal verification: the proposal basis of
/// `spec/policy/decisions.md` (`decision.verify_proposal`). The root must be registered; the file
/// may name no secret slot, since only an admission grants one; and each profile it lists is
/// composed at its stored current revision, a profile the store doesn't hold needing the
/// person's acknowledgment through an admission. The policy is decided in [`proposal_policy`].
fn proposal(
    chain: &ChainView<'_>,
    entry: &Entry,
    definition: &Definition,
    rows: &[ProfileRow],
) -> Result<Admitted, Box<ProtocolError>> {
    let name = &definition.command.frontmatter.name;
    let root = chain.root(&entry.root.root_id).ok_or_else(|| {
        error::error(
            "not_approved",
            "The command\u{2019}s root is no longer registered.",
            None,
            json!({"reason": "revoked"}),
        )
    })?;
    if definition
        .command
        .frontmatter
        .env
        .iter()
        .flatten()
        .any(|(_, value)| matches!(value, EnvValue::Secret(_)))
    {
        return Err(error::error(
            "not_approved",
            format!("{name} names a secret slot, which only an approval grants."),
            None,
            json!({"reason": "secret_not_granted"}),
        ));
    }
    Ok(Admitted {
        root,
        admission: None,
        profiles: current_profiles(chain, definition, rows, false)?,
    })
}

/// Each profile a command lists, in the file's order, at the revision the chain holds now, for a
/// run that rests on no admission. A name the store doesn't hold is refused, except that a
/// `forecast` reads a shipped preset as the run's request will store it, under the sequence
/// number 0, which no record has.
fn current_profiles(
    chain: &ChainView<'_>,
    definition: &Definition,
    rows: &[ProfileRow],
    forecast: bool,
) -> Result<Vec<(ProfileUse, u64, Profile)>, Box<ProtocolError>> {
    let name = &definition.command.frontmatter.name;
    let unreadable = |detail: String| {
        error::error(
            "internal_error",
            "A stored profile no longer passes the contract.",
            None,
            json!({"incident": detail}),
        )
    };
    let mut profiles = Vec::new();
    for listed in definition.command.frontmatter.profiles.iter().flatten() {
        let missing = || {
            error::error(
                "not_approved",
                format!("{name} names the profile {listed}, which isn\u{2019}t saved."),
                None,
                json!({"reason": "needs_acknowledgment", "profile": listed}),
            )
        };
        let resolved = profiles::resolve(listed, rows, chain)
            .map_err(unreadable)?
            .ok_or_else(missing)?;
        let seq = match chain.profile(listed) {
            Some(current) if resolved.stored => {
                if resolved.revision != current.payload.revision
                    || profiles::definition_digest(&resolved.profile)
                        != current.payload.definition_digest
                {
                    return Err(unreadable(format!(
                        "profile {listed} revision {} differs from its record",
                        resolved.revision
                    )));
                }
                current.seq
            }
            _ if forecast && !resolved.stored => 0,
            _ => return Err(missing()),
        };
        profiles.push((
            ProfileUse {
                name: listed.clone(),
                revision: resolved.revision,
            },
            seq,
            resolved.profile,
        ));
    }
    Ok(profiles)
}

/// The policy and target of the proposal basis: the registry's `proposed` policy for the
/// command's risk, which is never `allow_scoped`, so every run waits for the person; for
/// `confirm_target`, a target naming every declared parameter, or the command's name for one
/// that declares none. A version 2 work command's declarations are read as written, since its
/// version 1 view leaves out every `json` parameter. An unreadable registry gives the strictest
/// policy.
fn proposal_policy(command: &Command, version_2: Option<&Version2>) -> (Policy, Option<Target>) {
    static REGISTRY: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    let registry =
        REGISTRY.get_or_init(|| serde_json::from_str(POLICIES_JSON).unwrap_or(Value::Null));
    let risk = serde_json::to_value(command.frontmatter.risk).unwrap_or(Value::Null);
    let proposed = registry["risk"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["risk"] == risk)
        .and_then(|entry| serde_json::from_value::<Policy>(entry["proposed"].clone()).ok());
    match proposed {
        Some(Policy::Confirm) => (Policy::Confirm, None),
        _ => {
            let params: Vec<String> = match version_2 {
                Some(version_2) => version_2
                    .params
                    .iter()
                    .map(|param| param.name().to_owned())
                    .collect(),
                None => command
                    .frontmatter
                    .params
                    .iter()
                    .flatten()
                    .map(|param| param.name().to_owned())
                    .collect(),
            };
            let target = if params.is_empty() {
                Target::Label {
                    text: command.frontmatter.name.clone(),
                }
            } else {
                Target::Inputs { params }
            };
            (Policy::ConfirmTarget, Some(target))
        }
    }
}

/// The enabled gate: no current disable record, and no `enabled: false` in the file.
pub(crate) fn enabled(
    chain: &ChainView<'_>,
    entry: &Entry,
    definition: &Definition,
) -> Result<(), Box<ProtocolError>> {
    let command_id = entry.id.clone().unwrap_or_default();
    let name = &definition.command.frontmatter.name;
    if chain.disabled(&command_id) {
        return Err(error::error(
            "command_disabled",
            format!("{name} is disabled."),
            None,
            json!({"by": "person"}),
        ));
    }
    if definition.command.frontmatter.enabled == Some(false) {
        return Err(error::error(
            "command_disabled",
            format!("{name} sets enabled: false."),
            None,
            json!({"by": "file"}),
        ));
    }
    Ok(())
}

/// The caller gate for a scheduled run: the approval in force, or the version's running without
/// one, is the schedule's enablement, so the gate holds unless the schedule's latest enablement
/// record pauses it or names another command (`spec/policy/gates.md`). Whether that approval admits the file is the admission
/// gate's, and a schedule enabled apart from its file whose enablement names a superseded
/// generation is blocked before every gate. A refusal cancels the run before dispatch.
pub(crate) fn schedule_caller(
    chain: &ChainView<'_>,
    schedule_id: &str,
    command_id: &str,
) -> Result<(), Box<ProtocolError>> {
    match chain.schedule_enablement(schedule_id) {
        Some(enablement)
            if !enablement.payload.enabled || enablement.payload.command_id != command_id =>
        {
            Err(error::error(
                "capability_denied",
                "The schedule is paused, so it requests no run.",
                None,
                json!({"capability": "runs.request"}),
            ))
        }
        _ => Ok(()),
    }
}

/// The caller gate: an enrolled, unrevoked principal holding `runs.request`. The app principal
/// has no enrollment record; the approval endpoint verified it by its code signature, so the gate
/// holds for it as if it were enrolled with `runs.request` (`spec/policy/gates.md`).
///
/// A principal of a button's kind may run only the commands whose current file lists its
/// button, and every other is refused as one that doesn't exist, `command_not_found`
/// (`spec/protocol/principals.md`, capabilities): `listed` is what the command's file lists now.
pub(crate) fn caller(
    chain: &ChainView<'_>,
    principal_id: &str,
    command_id: &str,
    listed: &[Button],
) -> Result<(), Box<ProtocolError>> {
    if let Some(kind) = enrolled_caller(chain, principal_id)?
        && let Some(button) = button_of(kind)
        && !listed.contains(&button)
    {
        return Err(off_button(command_id));
    }
    Ok(())
}

/// The caller gate's reading of the chain alone: the principal is enrolled, unrevoked and holds
/// `runs.request`. Answers its kind, none for the app principal. A flow's step reads its flow's
/// requester this way: the flow's own boundary read its file's buttons
/// (`spec/policy/flows.md`, the flow-run caller).
pub(crate) fn enrolled_caller(
    chain: &ChainView<'_>,
    principal_id: &str,
) -> Result<Option<ClientKind>, Box<ProtocolError>> {
    if principal_id == APP_PRINCIPAL_ID {
        return Ok(None);
    }
    if chain.principal_revoked(principal_id) {
        return Err(error::simple(
            "client_revoked",
            "This client\u{2019}s enrollment was revoked.",
        ));
    }
    let enrollment = chain.enrollment(principal_id).ok_or_else(|| {
        error::error(
            "capability_denied",
            "This client isn\u{2019}t enrolled to request runs.",
            None,
            json!({"capability": "runs.request"}),
        )
    })?;
    if !enrollment
        .payload
        .capabilities
        .contains(&overcoil_protocol::ops::Capability::RunsRequest)
    {
        return Err(error::error(
            "capability_denied",
            "This client may not request runs.",
            None,
            json!({"capability": "runs.request"}),
        ));
    }
    Ok(Some(enrollment.payload.client_kind))
}

/// The button a principal of this kind is, which limits what it reaches, or none for a kind
/// that isn't one (`spec/protocol/principals.md`, capabilities).
pub(crate) const fn button_of(kind: ClientKind) -> Option<Button> {
    match kind {
        ClientKind::Raycast => Some(Button::Raycast),
        ClientKind::StreamDeck => Some(Button::StreamDeck),
        ClientKind::App | ClientKind::Cli | ClientKind::Mcp => None,
    }
}

/// `command_not_found` for a command a button client can't reach: to it, the command doesn't
/// exist.
pub(crate) fn off_button(command_id: &str) -> Box<ProtocolError> {
    error::error(
        "command_not_found",
        format!("No command matches {command_id}."),
        None,
        json!({"reference": command_id}),
    )
}

/// The policy in force for the admitted generation, its scope and target, the sequence number
/// of the run-policy record when one exists, and whether the scope covers the bound inputs.
pub(crate) fn invocation(
    chain: &ChainView<'_>,
    command_id: &str,
    admitted: &Admission,
    bound: &Bound,
    commitment_key: &[u8],
) -> InForce {
    let admission_covers = admitted.policy == Policy::AllowScoped
        && admitted
            .scope
            .as_ref()
            .is_some_and(|scope| covers(scope, bound, command_id, commitment_key));
    match chain.run_policy(command_id, admitted.generation) {
        // The run policy governs inside the generation, and it only narrows: a run it lets
        // through must be one the admission lets through too.
        Some(record) => {
            let RunPolicyRecord {
                policy,
                scope,
                target,
                ..
            } = record.payload;
            let covered = admission_covers
                && policy == Policy::AllowScoped
                && scope
                    .as_ref()
                    .is_some_and(|scope| covers(scope, bound, command_id, commitment_key));
            (policy, scope, target, Some(record.seq), covered)
        }
        None => (
            admitted.policy,
            admitted.scope.clone(),
            admitted.target.clone(),
            None,
            admission_covers,
        ),
    }
}

/// The admission gate's reading of a step's pin and grant: the child's current generation is
/// the one the flow pinned, or the step is `not_approved` with reason `child_changed`; and the
/// flow's admission holds the step's grant, or the person never approved the step and it is
/// `not_approved` with reason `never_approved` (`spec/policy/flows.md`, what a flow's approval
/// binds). Every other admission failure carries the reason it would for a run of the child
/// (`spec/policy/flows.md`, at each step's boundary).
fn pinned(
    chain: &ChainView<'_>,
    command_id: &str,
    pin: &StepPin<'_>,
) -> Result<(), Box<ProtocolError>> {
    pinned_with(chain, command_id, pin.generation, pin.grant.is_some())
}

/// [`pinned`]'s reading from the pinned generation and whether the flow's admission holds a
/// grant for the step, which a sub-flow's own boundary reads too.
pub(crate) fn pinned_with(
    chain: &ChainView<'_>,
    command_id: &str,
    pinned_generation: u64,
    granted: bool,
) -> Result<(), Box<ProtocolError>> {
    match chain.admission(command_id) {
        Some(current) if current.payload.generation == pinned_generation => {}
        _ => return Err(child_changed()),
    }
    if !granted {
        return Err(error::error(
            "not_approved",
            "The flow\u{2019}s approval holds no grant for this step.",
            None,
            json!({"reason": "never_approved"}),
        ));
    }
    Ok(())
}

/// `not_approved` with reason `child_changed`: a child's generation is no longer the one the
/// flow pinned, or its file no longer has the pinned digest.
pub(crate) fn child_changed() -> Box<ProtocolError> {
    error::error(
        "not_approved",
        "A command the flow runs changed since the flow was approved.",
        None,
        json!({"reason": "child_changed"}),
    )
}

/// The flow-run caller gate: it holds while nothing has stopped the step's flow
/// (`spec/policy/flows.md`, the flow-run caller). A refusal cancels the step run before its
/// boundary, recording what stopped the flow.
pub(crate) fn flow_run_caller(stopped: Option<StoppedBy>) -> Result<(), Box<ProtocolError>> {
    match stopped {
        None => Ok(()),
        Some(by) => Err(error::error(
            "capability_denied",
            format!("The flow this step belongs to was stopped ({by})."),
            None,
            json!({"capability": "runs.request"}),
        )),
    }
}

/// The rule of `spec/policy/flows.md` (a grant never exceeds its child) a step grant fails,
/// which `step_grant_exceeds_child` names as its reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exceeds {
    /// Its policy is less strict than the child's.
    Policy,
    /// Both are `allow_scoped`, and its scope covers what the child's does not.
    Scope,
    /// The child asks for a target challenge the grant doesn't repeat.
    Target,
}

impl Exceeds {
    /// The reason `spec/policy/errors.json` gives `step_grant_exceeds_child` for this rule.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Policy => "policy",
            Self::Scope => "scope",
            Self::Target => "target",
        }
    }
}

/// The first rule a step grant fails against its child's policy in force
/// (`spec/policy/flows.md`, a grant never exceeds its child), in order: its policy is the
/// child's or stricter, an `allow_scoped` grant's scope covers nothing the child's does not,
/// and a `confirm_target` child's target is the grant's too. None when it lies within.
pub fn exceeds(
    grant: &StepGrant,
    policy: &Policy,
    scope: Option<&Scope>,
    target: Option<&Target>,
) -> Option<Exceeds> {
    if strictness(grant.policy) < strictness(*policy) {
        return Some(Exceeds::Policy);
    }
    if grant.policy == Policy::AllowScoped && *policy == Policy::AllowScoped {
        let within = grant.scope.as_ref().is_some_and(|mixed| match scope {
            Some(Scope::AnyValid) => true,
            Some(Scope::Exact { inputs }) => mixed.any_valid.is_empty() && mixed.exact == *inputs,
            None => false,
        });
        if !within {
            return Some(Exceeds::Scope);
        }
    }
    (*policy == Policy::ConfirmTarget && grant.target.as_ref() != target).then_some(Exceeds::Target)
}

/// Whether a step grant lies within its child's policy in force: [`exceeds`] finds no rule it
/// fails.
pub fn lies_within(
    grant: &StepGrant,
    policy: &Policy,
    scope: Option<&Scope>,
    target: Option<&Target>,
) -> bool {
    exceeds(grant, policy, scope, target).is_none()
}

/// An invocation's policy, its scope and target, the sequence number of the run policy that set
/// them when one did, and whether the scope covers the bound inputs.
pub type InForce = (Policy, Option<Scope>, Option<Target>, Option<u64>, bool);

/// A step run's invocation (`spec/policy/flows.md`, at dispatch): its grant while the grant lies
/// within the child's policy in force, covered when the grant's mixed scope covers the bound
/// inputs; the child's policy in force, `in_force`, otherwise, and for a run with no grant.
pub fn under_grant(
    grant: Option<&StepGrant>,
    in_force: InForce,
    bound: &Bound,
    command_id: &str,
    key: &[u8],
) -> InForce {
    match grant {
        Some(grant)
            if lies_within(grant, &in_force.0, in_force.1.as_ref(), in_force.2.as_ref()) =>
        {
            (
                grant.policy,
                None,
                grant.target.clone(),
                in_force.3,
                grant.policy == Policy::AllowScoped
                    && grant
                        .scope
                        .as_ref()
                        .is_some_and(|scope| covers_mixed(scope, bound, command_id, key)),
            )
        }
        _ => in_force,
    }
}

/// Whether a step grant's mixed scope covers the bound inputs (`spec/policy/flows.md`, step
/// grants): every `exact` member equals the bound value on its string form, a sensitive one by
/// its commitment, every `any_valid` member is bound, and every bound parameter is one of them.
/// A bound value is valid against the child's declaration, since binding checked it.
pub fn covers_mixed(scope: &MixedScope, bound: &Bound, command_id: &str, key: &[u8]) -> bool {
    let exact = Scope::Exact {
        inputs: scope.exact.clone(),
    };
    let exact_part: Bound = bound
        .iter()
        .filter(|(name, _)| scope.exact.contains_key(*name))
        .map(|(name, input)| (name.clone(), input.clone()))
        .collect();
    covers(&exact, &exact_part, command_id, key)
        && scope.any_valid.iter().all(|name| bound.contains_key(name))
        && bound
            .keys()
            .all(|name| scope.exact.contains_key(name) || scope.any_valid.contains(name))
}

/// The run setting a run proceeds under (`spec/policy/approval.md`, admissions recorded under
/// the run policies): the row of `spec/policy/policies.json`'s `recorded` table for the policy
/// and the kind of scope in force, its `inside_scope` when that scope covers the bound inputs and
/// its `outside_scope` otherwise. A step grant's mixed scope isn't carried in force, so an
/// `allow_scoped` policy with no scope reads as `mixed`. A row the registry lacks, or a setting it
/// leaves null, reads as `touch_id`, which asks the person with presence and never loosens
/// anything.
pub(crate) fn run_setting(policy: Policy, scope: Option<&Scope>, covered: bool) -> RunSetting {
    let kind = match (policy, scope) {
        (Policy::AllowScoped, Some(Scope::AnyValid)) => Value::from("any_valid"),
        (Policy::AllowScoped, Some(Scope::Exact { .. })) => Value::from("exact"),
        (Policy::AllowScoped, None) => Value::from("mixed"),
        _ => Value::Null,
    };
    static REGISTRY: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    let registry =
        REGISTRY.get_or_init(|| serde_json::from_str(POLICIES_JSON).unwrap_or(Value::Null));
    let member = if covered {
        "inside_scope"
    } else {
        "outside_scope"
    };
    registry["recorded"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["policy"] == policy.as_str() && row["scope"] == kind)
        .and_then(|row| row[member].as_str())
        .and_then(|setting| {
            RunSetting::ALL
                .iter()
                .copied()
                .find(|known| known.as_str() == setting)
        })
        .unwrap_or(RunSetting::TouchId)
}

/// A policy's place in the registry's strictness order, least strict first; a name the registry
/// does not list ranks as the strictest, so an unknown policy never loosens anything.
pub(crate) fn strictness(policy: Policy) -> usize {
    static ORDER: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let order = ORDER.get_or_init(|| {
        serde_json::from_str::<Value>(POLICIES_JSON)
            .ok()
            .and_then(|registry| registry.get("strictness").cloned())
            .and_then(|order| serde_json::from_value(order).ok())
            .unwrap_or_default()
    });
    order
        .iter()
        .position(|name| name == policy.as_str())
        .unwrap_or(usize::MAX)
}

/// Whether a run policy would let through an invocation the admission it sits under does not
/// (`spec/policy/admission.md`): a less strict policy, a scope that covers more, or a target
/// challenge the admission asks for and the run policy drops or changes.
pub fn widens(admitted: &Admission, run_policy: &RunPolicyRecord) -> bool {
    if strictness(run_policy.policy) < strictness(admitted.policy) {
        return true;
    }
    if run_policy.policy == Policy::AllowScoped {
        let narrower = match (&admitted.scope, &run_policy.scope) {
            (Some(Scope::AnyValid), Some(_)) => true,
            (Some(Scope::Exact { inputs: wide }), Some(Scope::Exact { inputs: narrow })) => narrow
                .iter()
                .all(|(name, value)| wide.get(name) == Some(value)),
            _ => false,
        };
        if !narrower {
            return true;
        }
    }
    run_policy.policy == Policy::ConfirmTarget
        && admitted.policy == Policy::ConfirmTarget
        && admitted.target.is_some()
        && run_policy.target != admitted.target
}

/// The gate of `spec/policy/gates.json` whose codes include `code`, or none for a code no gate
/// gives, such as a boundary check's.
pub fn gate_of(code: &str) -> Option<String> {
    serde_json::from_str::<Value>(GATES_JSON)
        .ok()?
        .get("gates")?
        .as_array()?
        .iter()
        .find(|gate| {
            gate.get("codes")
                .and_then(Value::as_array)
                .is_some_and(|codes| codes.iter().any(|c| c.as_str() == Some(code)))
        })
        .and_then(|gate| gate.get("gate"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Whether a refusal at the boundary cancels the run rather than rejecting it: the caller gate
/// refused, and the requester's enrollment is no longer current, because the person withdrew it
/// (`spec/policy/gates.md`).
pub fn cancels_at_boundary(
    error: &ProtocolError,
    records: &[ChainRecord],
    principal_id: &str,
) -> bool {
    gate_of(&error.code).as_deref() == Some("caller")
        && ChainView::new(records).enrollment(principal_id).is_none()
}

/// The invocation gate's refusal of a confirmation at the boundary, with the state the run's
/// own pending confirmation ends in.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfirmationRefusal {
    pub error: Box<ProtocolError>,
    pub end: ConfirmationState,
}

/// The confirmation half of the invocation gate (`spec/policy/dispatch.md`): the confirmation
/// authorizes this dispatch only when it is `pending`, was raised for this run, is live at `now`
/// (through its expiry instant) and binds the fingerprint recomputed from current state. On
/// success the answer is the confirmation's ID, which the dispatch moves to `used`.
pub fn confirmation(
    row: Option<&ConfirmationRow>,
    run_id: &str,
    fingerprint: &str,
    now: i64,
) -> Result<String, ConfirmationRefusal> {
    let expired = |message: &str, end: ConfirmationState| ConfirmationRefusal {
        error: error::simple("confirmation_expired", message),
        end,
    };
    let Some(row) = row else {
        return Err(expired(
            "No current confirmation or scope covers this invocation.",
            ConfirmationState::Invalidated,
        ));
    };
    match row.state.as_str() {
        "pending" => {}
        "declined" => {
            return Err(ConfirmationRefusal {
                error: error::simple("confirmation_declined", "The person declined this run."),
                end: ConfirmationState::Declined,
            });
        }
        _ => {
            return Err(expired(
                "The confirmation was already used or is no longer current.",
                ConfirmationState::Invalidated,
            ));
        }
    }
    if row.run_id != run_id {
        return Err(expired(
            "The confirmation was raised for another run.",
            ConfirmationState::Invalidated,
        ));
    }
    if now > row.expires_at {
        return Err(expired(
            "The confirmation expired before the run reached the boundary.",
            ConfirmationState::Expired,
        ));
    }
    if !auth::constant_time_eq(row.fingerprint.as_bytes(), fingerprint.as_bytes()) {
        return Err(expired(
            "The invocation changed after it was confirmed.",
            ConfirmationState::Invalidated,
        ));
    }
    Ok(row.confirmation_id.clone())
}

/// The conflict check the registry marks `in_transaction`, which follows the gates: the command
/// has no other active run unless its current `command_settings` record allows parallel runs. The
/// queue's bound is not read here: it was checked when the run was admitted ([`at_request`]), and
/// a lower one never evicts what was accepted (`spec/policy/decisions.md`, the running cap). The
/// executable check is part of preparation, because the fingerprint the invocation gate compares
/// names the resolved executable.
pub fn boundary(facts: &Facts<'_>, name: &str) -> Result<(), Box<ProtocolError>> {
    let parallel = facts
        .entry
        .id
        .as_deref()
        .is_some_and(|id| ChainView::new(facts.records).parallel_runs(id));
    if let Some(active) = facts.active_runs.first().filter(|_| !parallel) {
        return Err(error::error(
            "already_running",
            format!("{name} already has an active run."),
            None,
            json!({"active_run_id": active}),
        ));
    }
    Ok(())
}

/// The checks a new run's request passes after its gates: the conflict check its boundary makes
/// again ([`boundary`]), then room in the queue, which only the request checks.
pub fn at_request(facts: &Facts<'_>, name: &str) -> Result<(), Box<ProtocolError>> {
    boundary(facts, name)?;
    queue_room(facts.queued, facts.queue_limit)
}

/// Whether the queue, holding `queued` other runs, has room for a new one under `limit`.
pub fn queue_room(queued: u64, limit: u64) -> Result<(), Box<ProtocolError>> {
    if queued < limit {
        return Ok(());
    }
    Err(error::error(
        "queue_full",
        "The run queue is full.",
        None,
        json!({"limit": limit}),
    ))
}

/// A binding failure as the `protocol` area's error: `missing_input`, `unknown_input` or
/// `invalid_input`, naming the first input by pointer and never echoing a value.
pub fn bind_error(error: BindError) -> Box<ProtocolError> {
    match error {
        BindError::Missing { names } => error::error(
            "missing_input",
            "The request leaves a parameter without a value.",
            Some(&format!("/params/inputs/{}", names[0])),
            json!({"missing": names}),
        ),
        BindError::Unknown { names } => error::error(
            "unknown_input",
            "The request names a parameter the command doesn\u{2019}t declare.",
            Some(&format!("/params/inputs/{}", names[0])),
            json!({"unknown": names}),
        ),
        BindError::Invalid { name, constraint } => error::error(
            "invalid_input",
            format!("The value for {name} breaks its {constraint} constraint."),
            Some(&format!("/params/inputs/{name}")),
            json!({"constraint": constraint}),
        ),
    }
}

/// The `invocation_too_large` refusal for a size past the bound.
pub fn too_large(size: u64) -> Box<ProtocolError> {
    error::error(
        "invocation_too_large",
        "The arguments and environment together exceed the size a run may have.",
        None,
        json!({"limit": INVOCATION_LIMIT, "size": size}),
    )
}

/// What a forecast knows about one gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateForecast {
    /// A gate name from `spec/policy/gates.json`.
    pub gate: String,
    pub status: ForecastStatus,
    pub code: Option<String>,
    /// The details the refusal would carry, for a gate forecast to fail.
    pub details: Option<serde_json::Map<String, Value>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForecastStatus {
    Pass,
    Fail,
    Unknown,
}

/// A preview's forecast: the definition it read and every gate's standing.
pub struct Forecast {
    pub definition: Definition,
    pub gates: Vec<GateForecast>,
}

/// The gate names in the registry's order.
pub(crate) fn gate_names() -> Vec<String> {
    serde_json::from_str::<Value>(GATES_JSON)
        .ok()
        .and_then(|registry| registry.get("gates").cloned())
        .and_then(|gates| gates.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|gate| gate.get("gate").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

/// The integrity gate: the chain verified in the transaction that read the facts, or the store
/// is in lockdown and nothing dispatches until a person recovers (`spec/policy/chain.md`).
pub fn integrity(integrity: Integrity) -> Result<(), Box<ProtocolError>> {
    match integrity {
        Integrity::Verified => Ok(()),
        Integrity::Lockdown(lockdown) => Err(lockdown_refusal(lockdown)),
    }
}

/// `integrity_lockdown`, naming the cause in its details and the record in its message: what
/// the integrity gate, every refused human decision and, in lockdown, every protocol operation
/// but `runtime.status` answer.
pub fn lockdown_refusal(lockdown: Lockdown) -> Box<ProtocolError> {
    error::error(
        "integrity_lockdown",
        format!(
            "Overcoil is in integrity lockdown ({lockdown}); nothing runs until a person recovers in the app."
        ),
        None,
        serde_json::json!({"cause": lockdown.cause.as_str()}),
    )
}

/// Forecasts every gate from the state the boundary reads, without a run, a confirmation or a
/// keychain lookup. Without a valid definition there is nothing to describe, so that gate's
/// refusal is the error; every other gate is reported. Integrity fails when the store has
/// observed a lockdown and is otherwise `unknown`, since verifying needs the keychain head. The
/// invocation gate passes only when a
/// scope covers the inputs, and is `unknown` when a confirmation would decide it. A gate forecast
/// to fail carries its refusal's code and details.
pub fn forecast(facts: &Facts<'_>) -> Result<Forecast, Box<ProtocolError>> {
    let definition = valid_definition(facts)?;
    let chain = ChainView::new(facts.records);
    let entry = facts.entry;
    let command_id = entry.id.clone().unwrap_or_default();
    let admitted = admission(&chain, entry, &definition, facts.profiles);
    let enabled = enabled(&chain, entry, &definition);
    let caller = caller(
        &chain,
        facts.principal_id,
        &command_id,
        &definition.command.frontmatter.buttons(),
    );
    let mut invocation = admitted.as_ref().ok().and_then(|admitted| {
        admitted.admission.as_ref().map(|admission| {
            invocation(
                &chain,
                &command_id,
                &admission.payload,
                facts.bound,
                facts.commitment_key,
            )
            .4
        })
    });
    // A command no admission covers passes the admission gate when it runs without approval,
    // which only its prepared invocation settles, and its file's run setting decides the
    // invocation gate.
    let admitted = match admitted {
        Err(refusal) if facts.unapproved.is_some() => match evaluate(facts) {
            Ok(prepared) if prepared.without_approval => {
                invocation = Some(prepared.covered);
                Ok(())
            }
            // The run's own refusal says which condition stops it, or what it waits for.
            Err(error) if error.code == "not_approved" => Err(error),
            Ok(_) => Err(refusal),
            // Another gate stops the run, which says nothing about whether the version needs
            // approval: the conditions its file and the records settle do.
            Err(_) => {
                unapproved_admission(facts, &chain, entry, &definition, refusal).and_then(|_| {
                    if crate::unapproved::requester_allowed(&chain, facts.principal_id) {
                        Ok(())
                    } else {
                        Err(crate::unapproved::client_not_allowed(
                            &definition.command.frontmatter.name,
                        ))
                    }
                })
            }
        },
        admitted => admitted.map(|_| ()),
    };
    let of = |result: &Result<(), Box<ProtocolError>>| match result {
        Ok(()) => (ForecastStatus::Pass, None, None),
        Err(error) => (
            ForecastStatus::Fail,
            Some(error.code.clone()),
            Some(error.details.clone()),
        ),
    };
    let gates = gate_names()
        .into_iter()
        .map(|gate| {
            let (status, code, details) = match gate.as_str() {
                "valid_definition" => (ForecastStatus::Pass, None, None),
                "integrity" => match integrity(facts.integrity) {
                    Ok(()) => (ForecastStatus::Unknown, None, None),
                    Err(error) => of(&Err(error)),
                },
                "admission" => of(&admitted.clone()),
                "enabled" => of(&enabled.as_ref().map(|_| ()).map_err(Clone::clone)),
                "caller" => of(&caller.as_ref().map(|_| ()).map_err(Clone::clone)),
                "invocation" => match invocation {
                    Some(true) => (ForecastStatus::Pass, None, None),
                    _ => (ForecastStatus::Unknown, None, None),
                },
                _ => (ForecastStatus::Unknown, None, None),
            };
            GateForecast {
                gate,
                status,
                code,
                details,
            }
        })
        .collect();
    Ok(Forecast { definition, gates })
}

/// The valid-definition, integrity and admission gates for the command's current file, judged as
/// for any run of it now, with nothing bound or prepared: what a decision resting on the approval
/// in force still admitting the file checks (`spec/policy/decisions.md`, allowing the saved
/// inputs). The answer is the definition the gates read.
pub fn admits(facts: &Facts<'_>) -> Result<Definition, Box<ProtocolError>> {
    let definition = valid_definition(facts)?;
    integrity(facts.integrity)?;
    admission(
        &ChainView::new(facts.records),
        facts.entry,
        &definition,
        facts.profiles,
    )?;
    Ok(definition)
}

/// Evaluates the gates up to the caller gate, prepares the invocation (resolving the top-level
/// executable, the working directory and the path inputs, and measuring the known size), and
/// reports whether a scope covers it. The caller finishes the invocation gate, a covering scope
/// or [`confirmation`], and then runs [`boundary`].
///
/// A step of a flow that runs without approval is decided for its child
/// (`spec/policy/flows.md`, a flow without approval): without approval when the child qualifies,
/// its prepared invocation included, whatever approval it also has, and otherwise under the
/// child's own approval, as an ordinary request for it would be. With neither, the refusal is the
/// one its run without approval gave, which carries the child's admission state. A step of an
/// approved flow whose changed child runs without approval has no second way.
pub fn evaluate(facts: &Facts<'_>) -> Result<Prepared, Box<ProtocolError>> {
    let step_without_pin = facts.step.as_ref().is_some_and(|step| step.pin.is_none());
    if !step_without_pin {
        return evaluate_as(
            facts,
            match facts.basis {
                None => Resting::ApprovalFirst,
                Some(EligibilityBasis::Ordinary) => Resting::NoApproval,
                Some(EligibilityBasis::Admitted) => Resting::ApprovalAlone,
            },
        );
    }
    match evaluate_as(facts, Resting::NoApproval) {
        Err(refusal)
            if refusal.code == "not_approved"
                && facts.basis != Some(EligibilityBasis::Ordinary) =>
        {
            evaluate_as(facts, Resting::ApprovalAlone).map_err(|approved| {
                if approved.code == "not_approved" {
                    refusal
                } else {
                    approved
                }
            })
        }
        decided => decided,
    }
}

/// What one evaluation may rest a run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resting {
    /// The approval in force, and a run without approval only where that refuses.
    ApprovalFirst,
    NoApproval,
    ApprovalAlone,
}

fn evaluate_as(facts: &Facts<'_>, resting: Resting) -> Result<Prepared, Box<ProtocolError>> {
    let entry = facts.entry;
    let chain = ChainView::new(facts.records);
    let command_id = entry.id.clone().unwrap_or_default();

    let definition = valid_definition(facts)?;
    integrity(facts.integrity)?;
    let pin = facts.step.as_ref().and_then(|step| step.pin);
    if let Some(pin) = &pin {
        pinned(&chain, &command_id, pin)?;
    }
    // A command no admission covers may still run without approval; the admission gate's refusal
    // stands whenever a condition doesn't hold, the run's prepared invocation's included.
    let mut without_approval: Option<Ordinary<'_>> = None;
    let Admitted {
        root,
        admission,
        profiles: granted_profiles,
    } = if facts.proposal {
        proposal(&chain, entry, &definition, facts.profiles)?
    } else {
        let approved = admission(&chain, entry, &definition, facts.profiles);
        match (resting, approved) {
            (Resting::ApprovalFirst | Resting::ApprovalAlone, Ok(admitted)) => admitted,
            (Resting::ApprovalAlone, Err(refusal)) => return Err(refusal),
            (_, approved) => {
                let refusal = match approved {
                    Ok(_) if facts.step.is_some() => {
                        step_needs_approval(&definition.command.frontmatter.name)
                    }
                    Ok(_) => request_again(&definition.command.frontmatter.name),
                    Err(refusal) => refusal,
                };
                let (admitted, ordinary) =
                    unapproved_admission(facts, &chain, entry, &definition, refusal)?;
                without_approval = Some(ordinary);
                admitted
            }
        }
    };
    let refused = || {
        without_approval
            .as_ref()
            .map(|ordinary| ordinary.refusal.clone())
    };
    enabled(&chain, entry, &definition)?;
    // The caller's own enrollment record stays out of the basis, so the fingerprint is the same
    // whoever asks (`spec/policy/dispatch.md`); the boundary reads it again inside its transaction.
    match (&facts.step, facts.schedule_id) {
        (Some(step), _) => flow_run_caller(step.stopped)?,
        (None, Some(schedule_id)) => schedule_caller(&chain, schedule_id, &command_id)?,
        (None, None) => caller(
            &chain,
            facts.principal_id,
            &command_id,
            &definition.command.frontmatter.buttons(),
        )?,
    }
    let Definition {
        command,
        params,
        full_file_revision,
        content_revision,
        executable_digest,
        schema_digest,
        version_2,
    } = definition;
    // A version 2 command's `json` values reach it as files in its run directory, which their
    // bindings and `argv` references name (`spec/format/parameters.md`, environment bindings).
    // Before a run exists, as for a preview, no file has a path: each is named by nothing, so
    // the known size counts none of it, and the run's `OC_INPUT_DIR` is still named.
    let input_files = match &version_2 {
        Some(version_2) => version_2.input_files(facts.run_dir.unwrap_or(Path::new(""))),
        None => BTreeMap::new(),
    };
    let named: Bound = facts
        .bound
        .iter()
        .map(|(name, input)| {
            let mut input = input.clone();
            if let Some(file) = input_files.get(name) {
                input.value = InputValue::Text(match facts.run_dir {
                    Some(_) => file.to_string_lossy().into_owned(),
                    None => String::new(),
                });
            }
            (name.clone(), input)
        })
        .collect();
    let home = facts.user.home.to_string_lossy().into_owned();
    // The protected locations in force for this evaluation: the registry's and the folders the
    // chain's value of `protected_locations.extra` adds, placed alike by every check below.
    let protection = crate::access::protection(facts.records, facts.integrity, &facts.user.home);
    // What a run without approval gets is its file's to say (`spec/policy/eligibility.md`, what a
    // run without approval gets): a protected location the file fixes starts the run under
    // Overcoil's responsibility, unless the settings in force ask for approval of that.
    let fixes = without_approval.as_ref().map(|ordinary| {
        crate::unapproved::fixed_by_file(
            &command,
            version_2
                .as_ref()
                .map(|version_2| version_2.params.as_slice()),
            &protection,
            ordinary.unapproved.starter,
        )
    });
    // A location the invocation names that the file doesn't fix is refused, naming it.
    let refuse_at = |refusal: &ProtocolError, location: &Location, by: NamedBy| {
        protected_refusal(
            refusal,
            &command.frontmatter.name,
            location,
            &by,
            fixes.as_ref().is_some_and(|fixes| fixes.holds(location)),
        )
    };
    if let (Some(ordinary), Some(fixes)) = (&without_approval, &fixes) {
        if fixes.unplaced {
            return Err(ordinary.refusal.clone());
        }
        if ordinary.needs.access
            && let Some(first) = fixes.overcoil.first()
        {
            return Err(match first {
                crate::unapproved::Fixed::Location { location, by } => {
                    refuse_at(&ordinary.refusal, location, by.clone())
                }
                crate::unapproved::Fixed::OtherCommand(program) => {
                    other_commands_bundle(&ordinary.refusal, &command.frontmatter.name, program)
                }
                crate::unapproved::Fixed::Bundle => ordinary.refusal.clone(),
            });
        }
    }
    let mut responsibility = fixes
        .as_ref()
        .map_or(Responsibility::Overcoil, |fixes| fixes.responsibility());
    // A run that starts disclaimed never reads inside a protected location, whatever the grant.
    let reach = match responsibility {
        Responsibility::Disclaimed => Reach::Unprotected(protection.clone()),
        Responsibility::Overcoil => {
            crate::access::reach(facts.full_disk_access, protection.clone())
        }
    };
    let granted: Vec<Granted<'_>> = granted_profiles
        .iter()
        .map(|(used, _, profile)| Granted {
            name: &used.name,
            profile,
        })
        .collect();
    // The executable and the arguments known before a run exists. A `bash` block's script file is
    // written by the executor once the run directory exists, so its arguments are completed there.
    let (executable, args, argv_strings) = match command.run.runner {
        Runner::Argv => {
            let arguments = argv::arguments(&command.run.argv, &named).map_err(|_| {
                error::simple(
                    "command_invalid",
                    "The argv block references an unbound parameter.",
                )
            })?;
            let path = environment::composed_path(facts.bash_dir, &granted, &home)
                .map_err(|e| error::simple("internal_error", e.to_string()))?;
            let found = argv::find_executable(&arguments.program, &path, &reach).map_err(
                |protected| match (refused(), protected) {
                    (Some(refusal), argv::Protected::Location(location))
                        if !fixes.as_ref().is_some_and(|fixes| fixes.holds(&location)) =>
                    {
                        refuse_at(&refusal, &location, NamedBy::Executable)
                    }
                    (_, protected) => match protected {
                        argv::Protected::Location(location) => missing_access(
                            &command.frontmatter.name,
                            &Named {
                                location,
                                by: NamedBy::Executable,
                                found: facts.full_disk_access,
                            },
                        ),
                        argv::Protected::Unreadable(error) => {
                            error::simple("internal_error", error.to_string())
                        }
                    },
                },
            )?;
            let executable = found.ok_or_else(|| {
                error::error(
                    "executable_not_found",
                    format!(
                        "{} isn\u{2019}t an executable this runtime can find.",
                        arguments.program
                    ),
                    None,
                    json!({"executable": arguments.program}),
                )
            })?;
            let mut strings = vec![arguments.program.clone()];
            strings.extend(arguments.args.iter().cloned());
            (executable, arguments.args, strings)
        }
        Runner::Bash => {
            // The bundled Bash is part of the installation, so its absence is a defect, not an
            // executable the command named (`spec/environment/baseline.md`).
            let executable = bash::executable(facts.bash_dir).map_err(|e| {
                error::simple(
                    "internal_error",
                    format!("The bundled Bash is unusable: {e}."),
                )
            })?;
            // A run that starts disclaimed starts the Bash in its command's own bundle, outside
            // Overcoil's, once it is the one the runtime signs (decisions 0025, 0028 and 0065).
            let executable = match &without_approval {
                Some(ordinary) if responsibility == Responsibility::Disclaimed => ordinary
                    .unapproved
                    .starter
                    .command_bash(&command_id, &command.frontmatter.name)
                    .ok_or_else(|| {
                        unstartable_bundle(
                            &ordinary.refusal,
                            ordinary.unapproved.starter,
                            &command.frontmatter.name,
                        )
                    })?,
                _ => executable,
            };
            let mut strings = vec![executable.to_string_lossy().into_owned()];
            strings.extend(bash::FLAGS.iter().map(|flag| (*flag).to_owned()));
            (executable, Vec::new(), strings)
        }
    };
    let cwd = paths::resolve_cwd(&command.frontmatter.cwd, facts.user, &reach).map_err(|_| {
        error::simple(
            "command_invalid",
            "cwd names a workspace this Mac hasn\u{2019}t configured.",
        )
    })?;
    // An input that names a protected location the file doesn't fix is refused before anything
    // there is read, since only the file adds access.
    if let (Some(ordinary), Some(fixes)) = (&without_approval, &fixes)
        && let Some((location, by)) = unfixed(fixes, &protection, &cwd, &params, facts.bound)?
    {
        return Err(refuse_at(&ordinary.refusal, &location, by));
    }
    // Path inputs are checked at preparation and again at dispatch, against the resolved
    // working directory; one inside a protected location is checked only with the grant.
    paths::check_inputs(&params, facts.bound, &cwd, &reach).map_err(bind_error)?;
    if let Some(version_2) = &version_2 {
        paths::check_within(&version_2.params, facts.bound, &cwd, facts.user, &reach)
            .map_err(bind_error)?;
    }
    let protected = named_location(&reach, facts.full_disk_access, &cwd, &params, facts.bound)?;
    let executable = match (&without_approval, command.run.runner) {
        (Some(ordinary), Runner::Argv) => {
            let starter = ordinary.unapproved.starter;
            let refusal = &ordinary.refusal;
            let name = &command.frontmatter.name;
            let may_read = matches!(reach, Reach::Everywhere);
            // An executable a `PATH` search found in a protected location the file doesn't fix.
            if let Ok(locations::Placed {
                location: Some(location),
                ..
            }) = locations::place(&executable, &protection)
                && !fixes.as_ref().is_some_and(|fixes| fixes.holds(&location))
            {
                return Err(refuse_at(refusal, &location, NamedBy::Executable));
            }
            match starter.program(&command_id, &executable, &protection, &cwd, may_read) {
                Program::Outside => executable,
                Program::BundledBash if responsibility == Responsibility::Overcoil => executable,
                Program::BundledBash => starter
                    .command_bash(&command_id, name)
                    .ok_or_else(|| unstartable_bundle(refusal, starter, name))?,
                // macOS would judge the run by a bundle that isn't its command's, so it starts
                // under Overcoil's responsibility, as the settings in force let it.
                Program::Overcoil | Program::OtherCommand if !ordinary.needs.access => {
                    responsibility = Responsibility::Overcoil;
                    executable
                }
                Program::Overcoil => return Err(refusal.clone()),
                Program::OtherCommand | Program::Apart => {
                    return Err(other_commands_bundle(refusal, name, &executable));
                }
                Program::Refused => return Err(unsigned_bundle(refusal, name)),
                Program::Protected(location)
                    if fixes.as_ref().is_some_and(|fixes| fixes.holds(&location)) =>
                {
                    executable
                }
                Program::Protected(location) => {
                    return Err(refuse_at(refusal, &location, NamedBy::Executable));
                }
                // A program that can't be placed or read needs approval.
                Program::Unreadable => return Err(refusal.clone()),
            }
        }
        _ => executable,
    };
    let volume = match reach {
        Reach::Everywhere => named_volume(&cwd, &executable, &params, facts.bound),
        Reach::Unprotected(_) => None,
    };

    // Invocation: the policy in force and whether a scope covers the inputs. The proposal basis
    // has no scope, so every one of its runs waits for the person; a step runs under its grant
    // while the grant lies within the child's policy in force.
    let (policy, scope, target, policy_seq, covered) = match &admission {
        Some(admission) => {
            let in_force = invocation(
                &chain,
                &command_id,
                &admission.payload,
                facts.bound,
                facts.commitment_key,
            );
            under_grant(
                pin.and_then(|pin| pin.grant),
                in_force,
                facts.bound,
                &command_id,
                facts.commitment_key,
            )
        }
        // A run without approval proceeds under its file's run setting, as an approval would
        // record it (`spec/policy/policies.json`, `run_settings`): `automatic` covers every
        // valid input, and `touch_id` waits for the person.
        None if without_approval.is_some() => {
            match crate::decisions::recorded_policy(command.frontmatter.run_setting()) {
                Some((policy, scope)) => {
                    let covered = scope.is_some();
                    (policy, scope, None, None, covered)
                }
                None => (Policy::Confirm, None, None, None, false),
            }
        }
        None => {
            let (policy, target) = proposal_policy(&command, version_2.as_ref());
            (policy, None, target, None, false)
        }
    };

    let authored_env = command.frontmatter.env.clone().unwrap_or_default();
    let mut env_literals = BTreeMap::new();
    let mut secret_slots = Vec::new();
    for (name, value) in &authored_env {
        match value {
            EnvValue::Literal(text) => {
                env_literals.insert(name.clone(), text.clone());
            }
            EnvValue::Secret(reference) => {
                secret_slots.push((name.clone(), reference.secret.clone()))
            }
        }
    }
    // The composed environment's names and sources, which the prepared invocation records; the
    // values that exist before a run does are measured with the arguments. The spawn composes
    // again and measures the whole environment.
    let mut baseline: BTreeMap<String, Option<String>> = [
        "HOME",
        "USER",
        "LOGNAME",
        "TMPDIR",
        "LANG",
        "OC_RUN_ID",
        "OC_RESULT",
        "OC_ARTIFACT_DIR",
        "OC_STATE_DIR",
    ]
    .iter()
    .map(|name| ((*name).to_owned(), None))
    .collect();
    // A run of a version 2 command with a `json` parameter also receives its input directory,
    // a step run of one its flow's run ID, and its flow's scratch folder unless it is detached
    // (`spec/results/run-directories.md`, bindings).
    if version_2.is_some() {
        let mut names = Vec::new();
        match &facts.step {
            Some(step) if step.detached => names.push("OC_PARENT_RUN_ID"),
            Some(_) => {
                names.extend(["OC_FLOW_DIR", "OC_PARENT_RUN_ID"]);
                if version_2.as_ref().is_some_and(|v2| v2.service.is_some()) {
                    names.push("OC_READY");
                }
            }
            None => {}
        }
        if !input_files.is_empty() {
            names.push("OC_INPUT_DIR");
        }
        baseline.extend(names.into_iter().map(|name| (name.to_owned(), None)));
    }
    let composed = environment::compose(&Layers {
        baseline: &baseline,
        bash_dir: facts.bash_dir,
        home: &home,
        grants: Grants {
            session: facts.session,
            profiles: &granted,
        },
        env: &authored_env,
    })
    .map_err(|e| error::simple("command_invalid", e.to_string()))?;
    let mut known: BTreeMap<String, String> = composed
        .iter()
        .filter(|(name, composed)| *name != "PATH" && composed.origin != Origin::Baseline)
        .filter_map(|(name, composed)| composed.value.clone().map(|value| (name.clone(), value)))
        .collect();
    known.extend(
        named
            .iter()
            .map(|(name, input)| (binding_name(name), input.value.string_form())),
    );
    let known_size = environment::invocation_size(&argv_strings, &known);
    if known_size > INVOCATION_LIMIT {
        return Err(too_large(known_size));
    }
    let mut env: Vec<EnvEntry> = composed
        .into_iter()
        .map(|(name, composed)| {
            let (source, profile, slot) = match composed.origin {
                Origin::Baseline => (EnvSource::Baseline, None, None),
                Origin::Profile(profile) => (EnvSource::Profile, Some(profile), None),
                Origin::Literal => (EnvSource::Literal, None, None),
                Origin::Secret(slot) => (EnvSource::Secret, None, Some(slot)),
            };
            EnvEntry {
                name,
                param: None,
                profile,
                slot,
                source,
            }
        })
        .collect();
    env.extend(facts.bound.keys().map(|param| EnvEntry {
        name: binding_name(param),
        param: Some(param.clone()),
        profile: None,
        slot: None,
        source: EnvSource::Param,
    }));
    env.sort_by(|a, b| a.name.cmp(&b.name));

    let invocation = PreparedInvocation {
        basis: Basis {
            admission: admission.as_ref().map(|admission| admission.seq),
            children: None,
            // A proposal verification rests on the person's decision and on no eligibility.
            eligibility: (!facts.proposal).then(|| {
                vec![Eligibility {
                    basis: if without_approval.is_some() {
                        EligibilityBasis::Ordinary
                    } else {
                        EligibilityBasis::Admitted
                    },
                    command_id: command_id.clone(),
                    content_revision: content_revision.clone(),
                    dependency_revision: None,
                    responsibility: Some(responsibility),
                    review: None,
                }]
            }),
            flow: pin.map(|pin| pin.flow_admission),
            policy: policy_seq,
            profiles: granted_profiles.iter().map(|(_, seq, _)| *seq).collect(),
            root: root.seq,
        },
        canonicalization: INVOCATION_CANONICALIZATION_VERSION,
        command: PreparedCommand {
            executable_digest: executable_digest.clone(),
            full_file_revision: full_file_revision.clone(),
            id: command_id.clone(),
            path: entry.path.clone(),
            root: entry.root.name.clone(),
            schema_digest: schema_digest.clone(),
        },
        children: None,
        cwd: Some(cwd.to_string_lossy().into_owned()),
        env: Some(env),
        executable: Some(executable.to_string_lossy().into_owned()),
        generation: admission
            .as_ref()
            .map(|admission| admission.payload.generation),
        inputs: committed_inputs(facts.bound, &command_id, facts.commitment_key),
        policy,
        profiles: Some(
            granted_profiles
                .iter()
                .map(|(used, _, _)| used.clone())
                .collect(),
        ),
        runner: command.run.runner.into(),
        timeout_seconds: command.frontmatter.timeout_seconds.unwrap_or(60),
    };
    // Condition 8 is read last, so a run that needs approval for any other reason says that
    // reason: only a run every other condition lets start without approval is refused for its
    // requester.
    if without_approval.is_some()
        && facts.step.is_none()
        && !crate::unapproved::requester_allowed(&chain, facts.principal_id)
    {
        return Err(crate::unapproved::client_not_allowed(
            &command.frontmatter.name,
        ));
    }
    let fingerprint = fingerprint(&invocation);
    Ok(Prepared {
        invocation,
        fingerprint,
        policy,
        scope,
        target,
        covered,
        executable,
        args,
        cwd,
        env_literals,
        secret_slots,
        profiles: granted_profiles
            .into_iter()
            .map(|(used, _, profile)| (used.name, profile))
            .collect(),
        success_exit_codes: command
            .frontmatter
            .success_exit_codes
            .clone()
            .unwrap_or_else(|| vec![0]),
        command,
        full_file_revision,
        executable_digest,
        schema_digest,
        protected,
        volume,
        version_2,
        without_approval: without_approval.is_some(),
        responsibility,
    })
}

/// Whether no saved path input names a protected location that the file of the command it runs
/// doesn't fix, which its run without approval would be refused for; true for a flow, which
/// reaches no file itself. False where a path can't be placed.
pub(crate) fn inputs_stay_outside(
    entry: &Entry,
    bound: &Bound,
    protection: &Protection,
    starter: &crate::unapproved::Starter,
) -> bool {
    let Some(command) = crate::ops::process_command(entry) else {
        return true;
    };
    let version_2 = entry
        .version_2
        .as_deref()
        .and_then(|command| command.frontmatter.params.as_deref());
    let fixes = crate::unapproved::fixed_by_file(&command, version_2, protection, starter);
    let Some(cwd) = crate::unapproved::workspace_path(&command.frontmatter.cwd, protection.home())
    else {
        return false;
    };
    let params = command.frontmatter.params.clone().unwrap_or_default();
    matches!(unfixed(&fixes, protection, &cwd, &params, bound), Ok(None))
}

/// The first path input that names a protected location `fixes` doesn't hold, in declaration
/// order, with what names it. Nothing inside one is read.
fn unfixed(
    fixes: &crate::unapproved::FileFixes,
    protection: &Protection,
    cwd: &Path,
    params: &[Parameter],
    bound: &Bound,
) -> Result<Option<(Location, NamedBy)>, Box<ProtocolError>> {
    for param in params {
        if !matches!(param, Parameter::Path { .. }) {
            continue;
        }
        let Some(InputValue::Text(value)) = bound.get(param.name()).map(|input| &input.value)
        else {
            continue;
        };
        let placed = locations::place(&paths::resolve_input(cwd, value), protection)
            .map_err(|error| error::simple("internal_error", error.to_string()))?;
        if let Some(location) = placed.location
            && !fixes.holds(&location)
        {
            return Ok(Some((location, NamedBy::Input(param.name().to_owned()))));
        }
    }
    Ok(None)
}

/// A run without approval as the admission gate let it through: the refusal its admission state
/// gives, which stands when its prepared invocation fails a condition, what the runtime starts it
/// with, and the settings in force for it.
struct Ordinary<'a> {
    refusal: Box<ProtocolError>,
    unapproved: crate::unapproved::Unapproved<'a>,
    needs: crate::unapproved::Needs,
}

/// The admission gate's answer for a run without approval, when the admission gate refused with
/// `not_approved` (`spec/policy/approval.md`, commands that need no approval): the root
/// registration in force, no admission and the current revision of each profile the file names,
/// while the evaluation may admit such a run, the root is registered, and the version meets
/// conditions 1 to 4 and 7 as its file, the records and the settings in force say. Condition 6 is
/// read once the invocation is prepared. For a step of a flow that runs
/// without approval the requester's button is left out, since the button names the flow. A flow's
/// own run is never one here: its boundary is the flows'. Otherwise the admission gate's
/// `refusal` stands, a withdrawn approval's of this very version included, except for a version the person declined, which is refused with the reason
/// `rejected`: their decline wins until the file changes.
fn unapproved_admission<'a>(
    facts: &Facts<'a>,
    chain: &ChainView<'_>,
    entry: &Entry,
    definition: &Definition,
    refusal: Box<ProtocolError>,
) -> Result<(Admitted, Ordinary<'a>), Box<ProtocolError>> {
    let Some(unapproved) = facts.unapproved else {
        return Err(refusal);
    };
    // A step run of an approved flow runs under its pin and grant or not at all.
    let step_without_pin = facts.step.as_ref().is_some_and(|step| step.pin.is_none());
    if refusal.code != "not_approved" || (facts.step.is_some() && !step_without_pin) {
        return Err(refusal);
    }
    let Some(root) = chain.root(&entry.root.root_id) else {
        return Err(refusal);
    };
    let Some(command_id) = entry.id.as_deref() else {
        return Err(refusal);
    };
    if crate::unapproved::withdrawn(chain, command_id, Some(&definition.executable_digest)) {
        return Err(refusal);
    }
    // The approval keys in force for the command in its folder, for the run's requester, read
    // from the records this evaluation verified.
    let needs =
        crate::unapproved::Needs::of_entry(chain, entry, Some(facts.principal_id), &unapproved);
    if crate::unapproved::command_needs_approval(&definition.command, &unapproved, &needs)
        || (!step_without_pin
            && crate::unapproved::button_requester(chain, facts.principal_id, &needs))
    {
        return Err(refusal);
    }
    if crate::unapproved::declined(
        &unapproved,
        command_id,
        &[&definition.full_file_revision, &definition.content_revision],
        &needs,
    ) {
        return Err(crate::unapproved::rejected(
            &definition.command.frontmatter.name,
        ));
    }
    let profiles = current_profiles(chain, definition, facts.profiles, facts.run_dir.is_none())?;
    Ok((
        Admitted {
            root,
            admission: None,
            profiles,
        },
        Ordinary {
            refusal,
            unapproved,
            needs,
        },
    ))
}

/// The admission gate's refusal of a run requested without approval whose version no longer runs
/// so but has an approval since: the run rests on what it was requested on or not at all
/// (`spec/policy/eligibility.md`, never switch the basis of a queued request).
pub(crate) fn request_again(name: &str) -> Box<ProtocolError> {
    error::error(
        "not_approved",
        format!("What {name} needs changed after this run was requested. Request it again."),
        None,
        json!({"reason": "changed_since_approval"}),
    )
}

/// The admission gate's refusal of a step run or a sub-flow of a flow that runs without approval,
/// when its child needs approval and nothing more particular says why: `not_approved` with the
/// reason `never_approved`.
pub(crate) fn step_needs_approval(name: &str) -> Box<ProtocolError> {
    error::error(
        "not_approved",
        format!("{name} needs its own approval before a flow can run it."),
        None,
        json!({"reason": "never_approved"}),
    )
}

/// The admission gate's refusal of a run without approval of `name` whose program, `executable`,
/// or the interpreter its `#!` line names, lies in another command's bundle, where the settings in
/// force ask for approval of that or the bundle waits to be removed: the admission state's own
/// refusal, `not_approved` with its reason, saying so (`spec/policy/approval.md`, condition 6,
/// and decision 0028).
fn other_commands_bundle(
    refusal: &ProtocolError,
    name: &str,
    executable: &Path,
) -> Box<ProtocolError> {
    let mut refused = Box::new(refusal.clone());
    refused.message = format!(
        "{name} needs approval to run: {} starts from another command\u{2019}s own bundle.",
        executable.display()
    );
    refused
}

/// The admission gate's refusal of a run without approval of `name` whose command's bundle
/// couldn't be made the one it starts from: the admission state's own refusal, `not_approved`
/// with its reason, saying so when no bundle can be signed (`spec/policy/approval.md`, and
/// decision 0065).
fn unstartable_bundle(
    refusal: &ProtocolError,
    starter: &crate::unapproved::Starter,
    name: &str,
) -> Box<ProtocolError> {
    if starter.bundles_refused() {
        unsigned_bundle(refusal, name)
    } else {
        Box::new(refusal.clone())
    }
}

/// The admission gate's refusal of a run without approval of `name` that would start from a
/// command's bundle whose signature doesn't seal it, which macOS may refuse to start: the admission
/// state's own refusal, saying why (`spec/policy/approval.md`, and decision 0065).
fn unsigned_bundle(refusal: &ProtocolError, name: &str) -> Box<ProtocolError> {
    let mut refused = Box::new(refusal.clone());
    refused.message = format!(
        "{name} needs approval to run. Overcoil couldn\u{2019}t sign the command\u{2019}s own copy of Bash or verify its signature, and macOS may refuse to start it."
    );
    refused
}

/// The invocation fingerprint: the SHA-256 of the canonical bytes, which for this document are
/// compact JSON with members sorted by name.
pub fn fingerprint(invocation: &PreparedInvocation) -> String {
    let value = serde_json::to_value(invocation).unwrap_or(Value::Null);
    digests::sha256_hex(value.to_string().as_bytes())
}

/// The bound inputs as a prepared invocation, a scope or a dispatch record holds them: a
/// commitment for every sensitive value, and a `json` value by its string form
/// (`spec/policy/dispatch.md`, preparation).
pub fn committed_inputs(bound: &Bound, command_id: &str, key: &[u8]) -> BoundInputs {
    bound
        .iter()
        .map(|(name, input)| {
            let value = if input.sensitive {
                BoundValue::Commitment(Commitment {
                    commitment: auth::commitment(key, command_id, name, &input.value.string_form()),
                })
            } else {
                match &input.value {
                    InputValue::Text(text) => BoundValue::Text(text.clone()),
                    InputValue::Integer(n) => BoundValue::Integer(*n),
                    InputValue::Boolean(b) => BoundValue::Boolean(*b),
                    InputValue::Json(_) => BoundValue::Text(input.value.string_form()),
                }
            };
            (name.clone(), value)
        })
        .collect()
}

/// The bound inputs as `run.status` shows them: a mask for every sensitive value, and a `json`
/// value as itself (`spec/protocol/operations.md`, `run.request`).
pub fn masked_inputs(bound: &Bound) -> ProtocolInputs {
    bound
        .iter()
        .map(|(name, input)| {
            let value = if input.sensitive {
                ProtocolValue::Masked(Masked {
                    masked: true,
                    param: Some(name.clone()),
                })
            } else {
                match &input.value {
                    InputValue::Text(text) => ProtocolValue::Text(text.clone()),
                    InputValue::Integer(n) => ProtocolValue::Integer(*n),
                    InputValue::Boolean(b) => ProtocolValue::Boolean(*b),
                    InputValue::Json(value) => ProtocolValue::Json(value.clone()),
                }
            };
            (name.clone(), value)
        })
        .collect()
}

/// Whether a scope covers the bound inputs (`spec/policy/admission.md`). An exact scope covers
/// an invocation when every saved input is supplied and equal byte for byte in string form,
/// with a sensitive value recognized through its commitment.
pub fn covers(scope: &Scope, bound: &Bound, command_id: &str, key: &[u8]) -> bool {
    match scope {
        Scope::AnyValid => true,
        Scope::Exact { inputs } => {
            inputs.iter().all(|(name, saved)| {
                let Some(input) = bound.get(name) else {
                    return false;
                };
                match saved {
                    BoundValue::Commitment(commitment) => {
                        input.sensitive
                            && auth::constant_time_eq(
                                commitment.commitment.as_bytes(),
                                auth::commitment(key, command_id, name, &input.value.string_form())
                                    .as_bytes(),
                            )
                    }
                    BoundValue::Text(text) => {
                        !input.sensitive && *text == input.value.string_form()
                    }
                    BoundValue::Integer(n) => {
                        !input.sensitive && n.to_string() == input.value.string_form()
                    }
                    BoundValue::Boolean(b) => {
                        !input.sensitive && b.to_string() == input.value.string_form()
                    }
                }
            }) && bound.keys().all(|name| inputs.contains_key(name))
        }
    }
}

/// The `overcoil` member's value in a file the parser refused for its version, for the error's
/// details. The frontmatter is the first document, so the first such line is the member.
fn format_version(bytes: &[u8]) -> u64 {
    String::from_utf8_lossy(bytes)
        .lines()
        .find_map(|line| line.strip_prefix("overcoil:"))
        .and_then(|rest| rest.split('#').next())
        .and_then(|rest| rest.trim().parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICE: &str = "---\novercoil: 2\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0601\"\n\
        name: serve\ntitle: A service\nrisk: low\ncwd: /tmp\nlifetime: service\n\
        timeout_seconds: 30\nready:\n  type: object\n---\n\n# A service\n\nServes.\n\n\
        ## Run\n\n```argv\n[\"/bin/sleep\", \"30\"]\n```\n";

    fn parsed(text: &str) -> v2::Command {
        match overcoil_format::parse_document(text.as_bytes()).document {
            Some(Document::V2(command)) => *command,
            other => panic!("not a version 2 command: {other:?}"),
        }
    }

    /// A service's readiness, with the default `ready_timeout_seconds` and `stop_grace_seconds`
    /// when it leaves them out and its own when it declares one; a work command has none; and a
    /// service with no `ready`, which no valid file is, is refused as invalid rather than run
    /// without one.
    #[test]
    fn a_service_declares_its_readiness() {
        let service = parsed(SERVICE);
        let declared = service_of(&service).unwrap().unwrap();
        assert_eq!(
            declared.ready_timeout_seconds,
            v2::DEFAULT_READY_TIMEOUT_SECONDS
        );
        assert_eq!(declared.stop_grace_seconds, v2::DEFAULT_STOP_GRACE_SECONDS);
        let graced = parsed(&SERVICE.replace(
            "timeout_seconds: 30\n",
            "timeout_seconds: 30\nstop_grace_seconds: 45\n",
        ));
        assert_eq!(service_of(&graced).unwrap().unwrap().stop_grace_seconds, 45);
        let mut work = service.clone();
        work.kind = Kind::Work;
        assert_eq!(service_of(&work).unwrap(), None);
        let mut unready = service;
        unready.frontmatter.ready = None;
        assert_eq!(service_of(&unready).unwrap_err().code, "command_invalid");
    }
}

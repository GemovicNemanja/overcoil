//! The prepared invocation, the scope, the confirmation and the dispatch record:
//! `spec/policy/invocation.schema.json`.
//!
//! The prepared invocation's members are declared in the byte order of their names, which is the
//! order the canonical bytes behind the invocation fingerprint serialize them in.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use overcoil_format::{Runner, string_enum};
use overcoil_protocol::{CommandId, Revision, RunId, Time};

use crate::policy::{ChildPin, Hash, Head, Policy, ProfileUse, Target};

/// The one canonical form version this crate produces, carried in `canonicalization`.
pub const INVOCATION_CANONICALIZATION_VERSION: u32 = 1;

/// A keyed commitment to a sensitive value. It never carries the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Commitment {
    pub commitment: String,
}

/// A bound input: the value, or a commitment for a sensitive one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BoundValue {
    Text(String),
    Integer(i64),
    Boolean(bool),
    Commitment(Commitment),
}

/// Bound inputs by parameter name.
pub type BoundInputs = BTreeMap<String, BoundValue>;

/// What an `allow_scoped` policy covers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Scope {
    #[serde(rename = "any_valid")]
    AnyValid,
    #[serde(rename = "exact")]
    Exact { inputs: BoundInputs },
}

string_enum! {
    /// The one kind a step grant's scope has.
    pub enum MixedKind {
        Mixed = "mixed",
    }
}

/// A step grant's scope (`spec/policy/flows.md`, step grants): `exact` holds each child
/// parameter the step binds to a literal or leaves at its default, and `any_valid` names each one
/// it binds from anything else.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MixedScope {
    pub any_valid: Vec<String>,
    pub exact: BoundInputs,
    pub kind: MixedKind,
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

/// A variable the run will receive. Values are pinned elsewhere and never appear here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvEntry {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    pub source: EnvSource,
}

string_enum! {
    /// What let an evaluated command run (`spec/policy/eligibility.md`): `ordinary` for a run
    /// without approval, `admitted` for one under the command's approval.
    pub enum EligibilityBasis {
        Ordinary = "ordinary",
        Admitted = "admitted",
    }
}

string_enum! {
    /// How a run's process starts (`spec/policy/eligibility.md`, what a run without approval
    /// gets): under Overcoil's responsibility, and so with its Full Disk Access, or as its own.
    pub enum Responsibility {
        Disclaimed = "disclaimed",
        Overcoil = "overcoil",
    }
}

/// The evidence of one evaluated command (`spec/policy/dispatch.md`, eligibility evidence).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Eligibility {
    pub basis: EligibilityBasis,
    pub command_id: CommandId,
    /// The version evaluated, its signature lines left out.
    pub content_revision: Revision,
    /// The scripts a review read, none while nothing reviews them.
    pub dependency_revision: Option<Hash>,
    /// None for a flow, which has no process.
    pub responsibility: Option<Responsibility>,
    /// The record of the review relied on, none while nothing reviews scripts.
    pub review: Option<u64>,
}

/// Every policy record sequence number the preparation relied on, except the requester's own
/// record, which the caller gate reads at the boundary: the fingerprint is the same whoever asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Basis {
    /// None for a case run of a proposal verification, which rests on the person's decision
    /// instead of an admission (`spec/policy/decisions.md`, `decision.verify_proposal`).
    pub admission: Option<u64>,
    /// For a flow's run, the admission of each child it pins, in the order of its pins; absent
    /// for every other run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<u64>>,
    /// What each evaluated command ran on, ordered by command ID, captured children included;
    /// absent for an invocation recorded before it was kept, and for a case run of a proposal
    /// verification, which no eligibility decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eligibility: Option<Vec<Eligibility>>,
    /// For a flow's step run, the flow's admission, which holds the step grant; absent for every
    /// other run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<u64>,
    pub policy: Option<u64>,
    pub profiles: Vec<u64>,
    pub root: u64,
}

/// The command a preparation captured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedCommand {
    pub executable_digest: Revision,
    pub full_file_revision: Revision,
    pub id: CommandId,
    pub path: String,
    pub root: String,
    pub schema_digest: Revision,
}

string_enum! {
    /// What a prepared invocation runs: a process from an `argv` or `bash` block, or a flow,
    /// which runs no process.
    pub enum InvocationRunner {
        Argv = "argv",
        Bash = "bash",
        Flow = "flow",
    }
}

impl From<Runner> for InvocationRunner {
    fn from(runner: Runner) -> Self {
        match runner {
            Runner::Argv => Self::Argv,
            Runner::Bash => Self::Bash,
        }
    }
}

/// The canonical form whose bytes give the invocation fingerprint. A run of a process has a
/// working directory, an environment, an executable and profiles; a flow's run has none of them
/// and names its child pins instead (`spec/policy/dispatch.md`, preparation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedInvocation {
    pub basis: Basis,
    pub canonicalization: u32,
    /// A flow's child pins; absent for a run of a process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<ChildPin>>,
    pub command: PreparedCommand,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<Vec<EnvEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
    /// None for a case run of a proposal verification.
    pub generation: Option<u64>,
    pub inputs: BoundInputs,
    pub policy: Policy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profiles: Option<Vec<ProfileUse>>,
    pub runner: InvocationRunner,
    /// The process's timeout, or a flow's deadline.
    pub timeout_seconds: u32,
}

string_enum! {
    /// A confirmation's state.
    pub enum ConfirmationState {
        Pending = "pending",
        Used = "used",
        Declined = "declined",
        Expired = "expired",
        Invalidated = "invalidated",
    }
}

string_enum! {
    /// The policies a confirmation can be for.
    pub enum ConfirmationPolicy {
        Confirm = "confirm",
        ConfirmTarget = "confirm_target",
    }
}

/// The runtime's record that a person accepted one prepared invocation for one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Confirmation {
    pub confirmation_id: String,
    pub run_id: RunId,
    pub fingerprint: Hash,
    pub policy: ConfirmationPolicy,
    pub target: Option<Target>,
    pub created_at: Time,
    pub expires_at: Time,
    pub state: ConfirmationState,
}

/// What the dispatch transaction commits before anything is spawned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchRecord {
    pub run_id: RunId,
    pub fingerprint: Hash,
    pub decided_at: Time,
    pub basis: Basis,
    pub confirmation_id: Option<String>,
    pub scope_used: bool,
    pub chain_head: Head,
}

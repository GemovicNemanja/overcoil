//! What the core needs from the approval channel: a human decision goes out with the presence
//! assertion it needs, and a result comes back. The approval-channel client implements
//! [`ApprovalChannel`]; the core never sees the endpoint.
//!
//! The decision shapes mirror what the person decides: the members of the `admission` payload
//! of `spec/policy/record.schema.json` a version's tap settles, the resolution of a recovery from
//! integrity lockdown, a client's enrollment, rejection or revocation, a capability granted apart
//! withdrawn, a change to a command's lifecycle, a secret set or removed, the buttons a file lists,
//! and a client's request answered or declined (`spec/policy/decisions.md`). The runtime fills the
//! generation, the revision, the principal, the sequence and the lockdown a recovery names. The
//! per-run confirmation travels in the protocol's own shapes, since the person answers exactly the
//! run and fingerprint `run.pending` showed, and so do a decision about a schedule and the
//! decisions about a running flow: opening or skipping a waiting step, and taking or dismissing an
//! offer.

use std::collections::BTreeMap;
use std::fmt;

use overcoil_protocol::decisions::{
    AdmissionDecision, AdmissionForecastParams, AdmissionForecastResult, AnswerWaitDecision,
    ConfirmRunChoice, DecisionAnswerWaitParams, DecisionAnswerWaitResult, DecisionChallengeResult,
    DecisionConfirmRunParams, DecisionConfirmRunResult, DecisionDismissOfferResult,
    DecisionRegisterRootResult, DecisionSkipCleanupResult, DecisionTakeOfferResult,
    DecisionWriteRepairFileResult, PendingEnrollment, PendingRequest, Reacknowledgment,
    RecoveryResolution, RootDecision, RunPendingResult, RunningFlows, ScheduleChoice,
    ScheduleDecision, SettingChange, SettingsAnswer, SkipCleanupDecision, TakeOfferChoice,
    WaitAnswer,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    BoundInputs, Capability, ClientEnrollBeginParams, ClientEnrollBeginResult, ClientRequestKind,
    Notifications, ProfileUse, RunPolicy, Source,
};
use overcoil_protocol::presence::{
    PresenceAssertion, PresenceChallenge, PresenceDecision, PresenceSettings,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

/// A human decision the app's surfaces produce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Admission(Admission),
    Rejection(Rejection),
    EnrollClient(EnrollClient),
    RejectClient(RejectClient),
    RevokeClient(RevokeClient),
    Recovery(Recovery),
    Lifecycle(LifecycleDecision),
    /// A decision about a schedule, in the protocol's own shape: the person decides about the
    /// schedule and the generation or revision the schedules screen showed.
    Schedule(ScheduleChoice),
    /// Unchanged commands approved again together after a re-trust, each repeating its prior
    /// approval (`decision.admit` with `readmit`). Its presence follows a version's approval.
    Reapproval(Reapproval),
    /// A capability granted apart to an enrolled client with no request
    /// (`decision.grant_capability`), as Allow in the Connections window grants an agent host's
    /// runs without approval. It always needs presence, but for `runs.observe_scheduled`, whose
    /// presence the settings file decides.
    GrantCapability(CapabilityChoice),
    /// Such a grant withdrawn (`decision.withdraw_capability`).
    WithdrawCapability(CapabilityChoice),
    /// A secret saved under a name, or its value replaced (`decision.secret_set`), named by the
    /// slot alone for its challenge: the value travels only in [`ApprovalChannel::set_secret`].
    SecretSet(SecretSlot),
    /// A secret deleted (`decision.secret_remove`).
    SecretRemove(SecretSlot),
    /// The confirmation of one waiting run, named for its challenge by the run and the
    /// invocation fingerprint the person saw; the answer travels in
    /// [`ApprovalChannel::answer_run`].
    ConfirmRun(ConfirmRunChoice),
    /// A client's request answered with exactly the decision it holds
    /// (`spec/policy/decisions.md`, requests).
    AnswerRequest(RequestAnswer),
    /// The buttons a command's file lists, set from the Commands window's switches
    /// (`decision.set_buttons`). Turning one on over an approval that covers the file needs
    /// presence; every other change needs none.
    SetButtons(overcoil_protocol::decisions::SetButtonsDecision),
    /// A schedule's new timing, set from the Schedules window
    /// (`decision.set_schedule_timing`): the runtime rewrites the entry and the one presence
    /// assertion approves the version it writes.
    SetScheduleTiming(overcoil_protocol::decisions::SetScheduleTimingDecision),
    /// A client's request declined, with the person's note (`decision.decline_request`). It
    /// needs no presence.
    DeclineRequest(RequestDecline),
    /// A registered folder Overcoil stops reading, its files left where they are
    /// (`decision.remove_root`).
    RemoveRoot(RemoveRoot),
    /// A flow's waiting step answered, named for its challenge as `decision.answer_wait`
    /// carries it; the answer travels in [`ApprovalChannel::answer_wait`].
    AnswerWait(AnswerWaitDecision),
    /// An offer taken, named for its challenge by its ID alone, so no sensitive input reaches
    /// a challenge; the answer travels in [`ApprovalChannel::take_offer`].
    TakeOffer(TakeOfferChoice),
    /// A flow stopped with its clean-up steps skipped, named for its challenge; the decision
    /// travels in [`ApprovalChannel::skip_cleanup`].
    SkipCleanup(SkipCleanupDecision),
    /// A page of safety values the settings file asks for, approved with presence or declined
    /// (`decision.settings`).
    Settings(SettingsDecision),
}

/// The person's answer to a settings page: approving takes presence, declining none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsDecision {
    pub page_id: String,
    pub answer: overcoil_protocol::decisions::SettingsAnswer,
}

/// A root, by its ID, for `decision.remove_root`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveRoot {
    pub root_id: String,
}

/// A secret slot, by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretSlot {
    pub slot: String,
}

/// A client's request and the decision it holds, in the form the operation that answers its
/// kind takes it, which the answer carries back unchanged with the request's ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestAnswer {
    pub request_id: String,
    pub kind: ClientRequestKind,
    pub decision: Map<String, Json>,
    /// For a folder's registration, the root ID its challenge drew, which the registration
    /// carries back (`spec/policy/decisions.md`, `decision.register_root`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_id: Option<String>,
}

impl RequestAnswer {
    /// Whether the decision the request holds needs presence while the settings file changes
    /// nothing of it: a profile change, a granted capability, a folder's registration, a change
    /// to retention and a secret's import or save do; an artifact's deletion or protection and a
    /// state reset don't.
    pub fn requires_presence(&self) -> bool {
        self.asks_presence(&PresenceSettings::default())
    }

    /// Whether the decision the request holds needs presence under `settings`: retention and a
    /// capability other than `runs.observe_scheduled` always, an artifact's and a state reset's
    /// never, and every other by the decision the settings file names for it.
    pub fn asks_presence(&self, settings: &PresenceSettings) -> bool {
        match self.kind {
            ClientRequestKind::Artifact | ClientRequestKind::StateReset => false,
            ClientRequestKind::Retention => true,
            ClientRequestKind::ProfileSave | ClientRequestKind::ProfileDelete => {
                settings.asks(PresenceDecision::ProfileInUse)
            }
            ClientRequestKind::GrantCapability => {
                let observe = self.decision.get("capability").and_then(Json::as_str)
                    == Some(Capability::RunsObserveScheduled.as_str());
                !observe || settings.asks(PresenceDecision::ObserveScheduled)
            }
            ClientRequestKind::RegisterRoot => settings.asks(PresenceDecision::AddFolder),
            ClientRequestKind::SecretImport | ClientRequestKind::SecretAdd => {
                settings.asks(PresenceDecision::Secrets)
            }
        }
    }
}

/// A client's request declined, with the note the requester reads when the person left one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestDecline {
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Decision {
    /// The command the decision is about, or none for a client, secret, root or request
    /// decision.
    pub fn command_id(&self) -> Option<&str> {
        match self {
            Self::Admission(admission) => Some(&admission.command_id),
            Self::Rejection(rejection) => Some(&rejection.command_id),
            Self::Lifecycle(decision) => Some(decision.command_id()),
            Self::SetScheduleTiming(decision) => Some(&decision.command_id),
            Self::Recovery(_)
            | Self::EnrollClient(_)
            | Self::RejectClient(_)
            | Self::RevokeClient(_)
            | Self::Schedule(_)
            | Self::Reapproval(_)
            | Self::GrantCapability(_)
            | Self::WithdrawCapability(_)
            | Self::SecretSet(_)
            | Self::SecretRemove(_)
            | Self::SetButtons(_)
            | Self::ConfirmRun(_)
            | Self::AnswerRequest(_)
            | Self::DeclineRequest(_)
            | Self::RemoveRoot(_)
            | Self::AnswerWait(_)
            | Self::TakeOffer(_)
            | Self::SkipCleanup(_)
            | Self::Settings(_) => None,
        }
    }

    /// Whether the decision takes the person's presence under the safety values in force
    /// (`spec/policy/presence.md`, what the settings file changes), as the runtime judges it:
    /// the recovery, a settings page's approval and a capability other than
    /// `runs.observe_scheduled` always; a rejection, a decline and the changes no settings key
    /// names never; every other by the [`PresenceDecision`] it is. A run's confirmation follows
    /// its run setting, which the caller reads, and turning a button on takes presence only
    /// over an approval that covers the file, which the caller checks beside this.
    pub fn asks_presence(&self, settings: &PresenceSettings) -> bool {
        let asks = |decision| settings.asks(decision);
        match self {
            Self::Admission(_) | Self::Reapproval(_) | Self::SetScheduleTiming(_) => {
                asks(PresenceDecision::ApproveVersion)
            }
            Self::Rejection(_) | Self::RejectClient(_) | Self::DeclineRequest(_) => false,
            Self::EnrollClient(enroll) => {
                let observe = Capability::RunsObserveScheduled;
                // A grant of anything but scheduled runs' observation always takes presence,
                // whatever the settings file says of connecting.
                enroll.grants.iter().any(|grant| *grant != observe)
                    || (enroll.grants.contains(&observe)
                        && asks(PresenceDecision::ObserveScheduled))
                    || asks(PresenceDecision::ConnectClient)
            }
            Self::RevokeClient(_) => asks(PresenceDecision::Disconnect),
            Self::Recovery(_) | Self::ConfirmRun(_) => true,
            Self::Lifecycle(LifecycleDecision::Disable { disabled, .. }) => asks(if *disabled {
                PresenceDecision::Disable
            } else {
                PresenceDecision::EnableOrRestore
            }),
            Self::Lifecycle(LifecycleDecision::Restore { .. }) => {
                asks(PresenceDecision::EnableOrRestore)
            }
            Self::Lifecycle(LifecycleDecision::Archive { .. }) => asks(PresenceDecision::Archive),
            Self::Lifecycle(
                LifecycleDecision::Settings { .. } | LifecycleDecision::RevokeApproval { .. },
            ) => false,
            Self::Schedule(choice) => match choice.decision {
                ScheduleDecision::Pause { .. } => asks(PresenceDecision::PauseSchedules),
                ScheduleDecision::Resume { .. } => false,
            },
            Self::GrantCapability(choice) => {
                choice.capability != Capability::RunsObserveScheduled
                    || asks(PresenceDecision::ObserveScheduled)
            }
            Self::WithdrawCapability(_) => asks(PresenceDecision::WithdrawCapability),
            Self::SecretSet(_) | Self::SecretRemove(_) => asks(PresenceDecision::Secrets),
            Self::AnswerRequest(answer) => answer.asks_presence(settings),
            Self::SetButtons(_) => asks(PresenceDecision::ButtonOn),
            Self::RemoveRoot(_) => asks(PresenceDecision::RemoveFolder),
            Self::Settings(settings_decision) => {
                settings_decision.answer == SettingsAnswer::Approve
            }
            Self::AnswerWait(answer) => {
                answer.answer == WaitAnswer::Open && asks(PresenceDecision::OpenWaitingStep)
            }
            Self::TakeOffer(_) => asks(PresenceDecision::TakeOffer),
            Self::SkipCleanup(_) => asks(PresenceDecision::SkipCleanup),
        }
    }
}

/// Several unchanged commands approved again together, in the protocol's own shape: each is the
/// decision that repeats the prior approval the page showed, in the order shown, with the
/// schedules the person left checked (`spec/policy/decisions.md`, re-approving unchanged
/// commands together). The first goes as `decision` and the rest as `readmit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reapproval {
    pub commands: Vec<AdmissionDecision>,
}

/// A change to a command's lifecycle (`spec/policy/decisions.md`, a command's lifecycle).
/// Enabling and restoring take presence by default, disabling and archiving when the settings
/// file asks it ([`Decision::asks_presence`]), and a restore appends nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum LifecycleDecision {
    /// The command disabled, or enabled again when `disabled` is false.
    Disable { command_id: String, disabled: bool },
    /// The command allowed parallel runs, or returned to one run at a time when
    /// `allow_parallel_runs` is false.
    Settings {
        command_id: String,
        allow_parallel_runs: bool,
    },
    /// The approval in force withdrawn.
    RevokeApproval { command_id: String },
    /// The file at the revision the person saw taken out of its folder into a tombstone.
    Archive {
        command_id: String,
        full_file_revision: String,
    },
    /// The latest archive put back where it was.
    Restore { command_id: String },
}

impl LifecycleDecision {
    pub fn command_id(&self) -> &str {
        match self {
            Self::Disable { command_id, .. }
            | Self::Settings { command_id, .. }
            | Self::RevokeApproval { command_id }
            | Self::Archive { command_id, .. }
            | Self::Restore { command_id } => command_id,
        }
    }
}

/// A pending client enrolled under the name the person approved, the requested one or another,
/// with the capabilities and writable roots the person chose. It requires presence by default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollClient {
    pub enrollment_id: String,
    pub name: String,
    pub capabilities: Vec<Capability>,
    pub writable_roots: Vec<String>,
    /// The capabilities granted apart the same decision grants: `runs.without_approval` for an
    /// agent host whose switch the person turned on (`spec/policy/approval.md`, agents the
    /// person allows).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<Capability>,
}

/// A pending enrollment rejected, with the note the person leaves for the client when they
/// leave one. It appends no record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectClient {
    pub enrollment_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// An enrolled principal withdrawn, with the person's choice for the flows it started that are
/// running when the dialog asked about them (`spec/policy/decisions.md`,
/// `decision.revoke_client`); none means `stop`. It needs presence only when the settings file
/// asks it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokeClient {
    pub principal_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_flows: Option<RunningFlows>,
}

/// An enrolled client and a capability no enrollment grants, which the person grants it or
/// withdraws (`spec/policy/decisions.md`, capabilities granted apart).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityChoice {
    pub principal_id: String,
    pub capability: Capability,
}

/// A recovery from integrity lockdown with the resolution the person chose. It always needs
/// presence (`spec/policy/chain.md`, recovery).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recovery {
    pub resolution: RecoveryResolution,
}

/// The scope an `allow_scoped` admission grants (`spec/policy/admission.md`, scopes): every
/// schema-valid invocation, or exactly the bound inputs given. The review offers an exact scope
/// only over the inputs an exact scope in force allowed, and never over a masked value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Scope {
    AnyValid,
    Exact { inputs: BoundInputs },
}

/// One slot the person grants to one variable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretGrant {
    pub slot: String,
    pub variable: String,
}

/// Approval of one command's current content with the grants and policy the person chose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Admission {
    pub command_id: String,
    pub source: Source,
    pub full_file_revision: String,
    pub executable_digest: String,
    pub schema_digest: String,
    pub policy: RunPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    pub profiles: Vec<ProfileUse>,
    pub secret_grants: Vec<SecretGrant>,
    /// The root registration the admission names, when the app resolved it from `root.list`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_id: Option<String>,
    /// The person approves although the saved examples failed on this version; the runtime
    /// records it (`spec/policy/decisions.md`, `decision.admit`).
    #[serde(default)]
    pub examples_override: bool,
    /// What a flow's approval adds; none for any other command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<Box<FlowDecision>>,
    /// The flows the decision re-acknowledges with this command's new generation, each after
    /// every flow it pins that this list names (`spec/policy/decisions.md`, re-acknowledging
    /// flows).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reacknowledge: Vec<Reacknowledgment>,
}

impl Admission {
    /// Whether `spec/policy/presence.md`'s `allow_scoped_or_secret_grant` condition holds for
    /// the grants as chosen. A grant the current generation already names would not require
    /// presence; the core doesn't know the current generation's grants, so every chosen grant
    /// counts. For a flow, rule 7 of approving a flow adds any step grant that runs on its own,
    /// and any re-acknowledgment (`spec/policy/decisions.md`, approving a flow and
    /// re-acknowledging flows).
    pub fn requires_presence(&self) -> bool {
        let flow = self
            .flow
            .as_ref()
            .is_some_and(|flow| flow.requires_presence());
        presence_needed(self.policy, !self.secret_grants.is_empty())
            || flow
            || !self.reacknowledge.is_empty()
    }
}

/// What a flow's approval adds to its admission (`spec/policy/decisions.md`, approving a flow):
/// the pin of each child the person reviewed, ordered by command ID; each step's grant, in the
/// record schema's `step_grant` shape exactly as `admission.forecast` derived it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowDecision {
    pub children: Vec<ChildPin>,
    pub step_grants: Vec<Map<String, Json>>,
    /// The children that need no approval the same tap approves with the flow, as
    /// `admission.forecast` listed them, ordered by command ID; each one's pin names the
    /// generation its admission records (`spec/policy/flows.md`, children approved with the flow).
    #[serde(default)]
    pub approve_children: Vec<overcoil_protocol::decisions::ChildApproval>,
}

impl FlowDecision {
    /// Whether a grant runs on its own.
    pub fn requires_presence(&self) -> bool {
        self.step_grants.iter().any(|grant| {
            grant.get("policy").and_then(Json::as_str) == Some(RunPolicy::AllowScoped.as_str())
        })
    }
}

/// A child a flow's approval pins: the generation of its approval in force and its current
/// file's executable digest (`spec/policy/record.schema.json`, `child_pin`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildPin {
    pub command_id: String,
    pub executable_digest: String,
    pub generation: u64,
}

/// The one condition an admission's presence follows, so a page's reason for Touch ID and
/// the decision it sends can't disagree: Run on its own, or a grant.
pub fn presence_needed(policy: RunPolicy, grants: bool) -> bool {
    policy == RunPolicy::AllowScoped || grants
}

/// A rejection with the note the proposing agent reads. It appends no record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rejection {
    pub command_id: String,
    pub full_file_revision: String,
    pub note: String,
}

/// What the runtime answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionOutcome {
    /// The record's sequence number in the chain, for a decision that appends one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    /// The commands a profile decision leaves needing the person's acknowledgment.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs_acknowledgment: Vec<String>,
    /// How many records a recovery carried from the replaced chain into the new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carried: Option<u64>,
    /// The verification a `decision.verify_proposal` created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_id: Option<String>,
    /// Each entry of a secret import that gave no value, which saved the others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<overcoil_protocol::decisions::SecretImportFailure>,
}

/// A secret slot's value on its way from the person's secure field to the keychain
/// (`spec/policy/decisions.md`, secret slots). It is never serialized, never part of an
/// [`Action`](super::Action), a [`Decision`] or a [`State`](super::State), and `Debug` withholds
/// it; the approval channel reads it once, to send `decision.secret_set`.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretInput(String);

impl SecretInput {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    /// The value, for the one frame that carries it.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretInput(..)")
    }
}

/// Why a decision wasn't recorded.
#[derive(Debug, Clone, PartialEq)]
pub enum ChannelError {
    /// The runtime refused, with `presence_required` or another registered code.
    Refused(Box<ProtocolError>),
    /// The approval endpoint can't be reached, or it rejected the connecting process.
    Unavailable(String),
    /// The decision has no wire form, or the channel was asked for what it can't carry.
    Encoding(String),
}

impl fmt::Display for ChannelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(error) => write!(f, "{}: {}", error.code, error.message),
            Self::Unavailable(reason) => write!(f, "approval channel unavailable: {reason}"),
            Self::Encoding(reason) => write!(f, "the decision could not be sent: {reason}"),
        }
    }
}

impl std::error::Error for ChannelError {}

/// The approval channel as the core uses it, in the order `spec/policy/presence.md` states.
pub trait ApprovalChannel {
    /// Asks the runtime for the challenge that binds `decision`, with the payloads it binds.
    /// Called only for decisions that require presence, before the person authenticates.
    fn challenge(&mut self, decision: &Decision) -> Result<DecisionChallengeResult, ChannelError>;

    /// Sends the decision, with the assertion when the decision requires presence.
    fn send(
        &mut self,
        decision: &Decision,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionOutcome, ChannelError>;

    /// The enrollments waiting for the person, from `client.pending`, which only the approval
    /// endpoint serves.
    fn pending_enrollments(&mut self) -> Result<Vec<PendingEnrollment>, ChannelError>;

    /// Begins Raycast's enrollment on the approval endpoint (`client.enroll.begin`), the one
    /// enrollment the app begins (`spec/protocol/principals.md`, connecting Raycast in the app).
    /// It creates a pending request and grants nothing. The parameters carry the key: the
    /// channel sends them once and keeps nothing of them.
    fn begin_enrollment(
        &mut self,
        params: &ClientEnrollBeginParams,
    ) -> Result<ClientEnrollBeginResult, ChannelError>;

    /// Reads the runs waiting for the person's answer, oldest request first (`run.pending`).
    fn pending(&mut self) -> Result<RunPendingResult, ChannelError>;

    /// Sends the person's answer to one waiting run (`decision.confirm_run`).
    fn answer_run(
        &mut self,
        answer: &DecisionConfirmRunParams,
    ) -> Result<DecisionConfirmRunResult, ChannelError>;

    /// Creates a secret slot with the value, or replaces its value (`decision.secret_set`), with
    /// the assertion a challenge for [`Decision::SecretSet`] bound.
    fn set_secret(
        &mut self,
        slot: &str,
        value: &SecretInput,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<(), ChannelError>;

    /// Reads the clients' requests waiting for the person, oldest first (`request.pending`),
    /// which only the approval endpoint serves.
    fn pending_requests(&mut self) -> Result<Vec<PendingRequest>, ChannelError>;

    /// Reads what the updater left for the app (`update.status`), which only the approval
    /// endpoint serves.
    fn update_status(
        &mut self,
    ) -> Result<overcoil_protocol::decisions::UpdateStatusResult, ChannelError>;

    /// Asks the updater for the check the app's opening makes (`decision.check_for_update` with
    /// `opened`), which only the approval endpoint serves: whether one starts, and otherwise
    /// why not.
    fn check_on_open(
        &mut self,
    ) -> Result<overcoil_protocol::decisions::DecisionCheckForUpdateResult, ChannelError>;

    /// Reads the pages of safety values the settings file asks for that wait for the person,
    /// oldest read first (`settings.pending`), which only the approval endpoint serves.
    fn pending_settings(
        &mut self,
    ) -> Result<Vec<overcoil_protocol::decisions::SettingsPage>, ChannelError>;

    /// Asks for the challenge that binds a root's registration, and the root ID the runtime
    /// drew for it, which the registration carries back (`decision.challenge`'s
    /// `register_root`).
    fn challenge_root(&mut self, root: &RootDecision) -> Result<RootChallenge, ChannelError>;

    /// Registers the root the challenge named, with the assertion when the settings file asks
    /// presence for a folder, and asks for the shipped example when `example`
    /// (`decision.register_root`).
    fn register_root(
        &mut self,
        root_id: &str,
        root: &RootDecision,
        example: bool,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionRegisterRootResult, ChannelError>;

    /// Asks for the challenge that binds first-run setup's decision: every record it would
    /// append, the folder's registration first (`decision.challenge`'s `setup`).
    fn challenge_setup(
        &mut self,
        decision: &overcoil_protocol::decisions::SetupDecision,
    ) -> Result<PresenceChallenge, ChannelError>;

    /// Sends first-run setup's decision with the one assertion its challenge bound, when the
    /// settings file asks presence of any part of it, and asks for the shipped example when
    /// `example` (`decision.setup`).
    fn setup(
        &mut self,
        decision: &overcoil_protocol::decisions::SetupDecision,
        example: bool,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<overcoil_protocol::decisions::DecisionSetupResult, ChannelError>;

    /// Starts the helper's one notification request while nobody has answered it, and answers
    /// where the settings stand (`decision.request_notifications`).
    fn request_notifications(&mut self) -> Result<Notifications, ChannelError>;

    /// Reads what a `decision.admit` with these choices would derive and whom it could
    /// re-acknowledge (`admission.forecast`), which only the approval endpoint serves. It decides
    /// nothing.
    fn forecast(
        &mut self,
        params: &AdmissionForecastParams,
    ) -> Result<AdmissionForecastResult, ChannelError>;

    /// Opens a flow's waiting step, which requests its run and raises that run's ordinary
    /// confirmation, or skips it (`decision.answer_wait`), with the assertion `answer` carries
    /// when the settings file asks presence for opening one.
    fn answer_wait(
        &mut self,
        answer: &DecisionAnswerWaitParams,
    ) -> Result<DecisionAnswerWaitResult, ChannelError>;

    /// Takes an open offer: a run of its child, requested as the app, with the string form of
    /// each sensitive input the offer holds entered again by the person
    /// (`decision.take_offer`). The values are read once, for the frame that carries them. It
    /// carries the assertion when the settings file asks presence for taking an offer.
    fn take_offer(
        &mut self,
        offer_id: &str,
        sensitive_inputs: &BTreeMap<String, SecretInput>,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionTakeOfferResult, ChannelError>;

    /// Dismisses an open offer, so nothing runs from it (`decision.dismiss_offer`). It needs no
    /// presence.
    fn dismiss_offer(&mut self, offer_id: &str)
    -> Result<DecisionDismissOfferResult, ChannelError>;

    /// Stops a flow's run and skips its clean-up steps that haven't been claimed, in one
    /// decision (`decision.skip_cleanup`), with the assertion when the settings file asks
    /// presence for skipping them.
    fn skip_cleanup(
        &mut self,
        run_id: &str,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionSkipCleanupResult, ChannelError>;

    /// Changes one line of the settings file, from the app's own controls (`settings.set`),
    /// answering the line as written. It decides nothing about policy and needs no presence.
    fn set_setting(&mut self, change: SettingChange) -> Result<SettingChange, ChannelError>;

    /// Has the runtime write a repair package to its owner-only file for Fix with, answering
    /// the file's path (`decision.write_repair_file`). It shares the package with no client and
    /// needs no presence.
    fn write_repair_file(
        &mut self,
        repair_package_id: &str,
    ) -> Result<DecisionWriteRepairFileResult, ChannelError>;
}

/// The challenge for a root's registration and the root ID it binds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootChallenge {
    pub challenge: PresenceChallenge,
    pub root_id: String,
}

impl<T: ApprovalChannel + ?Sized> ApprovalChannel for Box<T> {
    fn challenge(&mut self, decision: &Decision) -> Result<DecisionChallengeResult, ChannelError> {
        (**self).challenge(decision)
    }

    fn send(
        &mut self,
        decision: &Decision,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionOutcome, ChannelError> {
        (**self).send(decision, assertion)
    }

    fn pending_enrollments(&mut self) -> Result<Vec<PendingEnrollment>, ChannelError> {
        (**self).pending_enrollments()
    }

    fn begin_enrollment(
        &mut self,
        params: &ClientEnrollBeginParams,
    ) -> Result<ClientEnrollBeginResult, ChannelError> {
        (**self).begin_enrollment(params)
    }

    fn pending(&mut self) -> Result<RunPendingResult, ChannelError> {
        (**self).pending()
    }

    fn answer_run(
        &mut self,
        answer: &DecisionConfirmRunParams,
    ) -> Result<DecisionConfirmRunResult, ChannelError> {
        (**self).answer_run(answer)
    }

    fn set_secret(
        &mut self,
        slot: &str,
        value: &SecretInput,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<(), ChannelError> {
        (**self).set_secret(slot, value, assertion)
    }

    fn pending_requests(&mut self) -> Result<Vec<PendingRequest>, ChannelError> {
        (**self).pending_requests()
    }

    fn pending_settings(
        &mut self,
    ) -> Result<Vec<overcoil_protocol::decisions::SettingsPage>, ChannelError> {
        (**self).pending_settings()
    }

    fn update_status(
        &mut self,
    ) -> Result<overcoil_protocol::decisions::UpdateStatusResult, ChannelError> {
        (**self).update_status()
    }

    fn check_on_open(
        &mut self,
    ) -> Result<overcoil_protocol::decisions::DecisionCheckForUpdateResult, ChannelError> {
        (**self).check_on_open()
    }

    fn challenge_root(&mut self, root: &RootDecision) -> Result<RootChallenge, ChannelError> {
        (**self).challenge_root(root)
    }

    fn register_root(
        &mut self,
        root_id: &str,
        root: &RootDecision,
        example: bool,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionRegisterRootResult, ChannelError> {
        (**self).register_root(root_id, root, example, assertion)
    }

    fn challenge_setup(
        &mut self,
        decision: &overcoil_protocol::decisions::SetupDecision,
    ) -> Result<PresenceChallenge, ChannelError> {
        (**self).challenge_setup(decision)
    }

    fn setup(
        &mut self,
        decision: &overcoil_protocol::decisions::SetupDecision,
        example: bool,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<overcoil_protocol::decisions::DecisionSetupResult, ChannelError> {
        (**self).setup(decision, example, assertion)
    }

    fn request_notifications(&mut self) -> Result<Notifications, ChannelError> {
        (**self).request_notifications()
    }

    fn forecast(
        &mut self,
        params: &AdmissionForecastParams,
    ) -> Result<AdmissionForecastResult, ChannelError> {
        (**self).forecast(params)
    }

    fn answer_wait(
        &mut self,
        answer: &DecisionAnswerWaitParams,
    ) -> Result<DecisionAnswerWaitResult, ChannelError> {
        (**self).answer_wait(answer)
    }

    fn take_offer(
        &mut self,
        offer_id: &str,
        sensitive_inputs: &BTreeMap<String, SecretInput>,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionTakeOfferResult, ChannelError> {
        (**self).take_offer(offer_id, sensitive_inputs, assertion)
    }

    fn dismiss_offer(
        &mut self,
        offer_id: &str,
    ) -> Result<DecisionDismissOfferResult, ChannelError> {
        (**self).dismiss_offer(offer_id)
    }

    fn skip_cleanup(
        &mut self,
        run_id: &str,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionSkipCleanupResult, ChannelError> {
        (**self).skip_cleanup(run_id, assertion)
    }

    fn set_setting(&mut self, change: SettingChange) -> Result<SettingChange, ChannelError> {
        (**self).set_setting(change)
    }

    fn write_repair_file(
        &mut self,
        repair_package_id: &str,
    ) -> Result<DecisionWriteRepairFileResult, ChannelError> {
        (**self).write_repair_file(repair_package_id)
    }
}

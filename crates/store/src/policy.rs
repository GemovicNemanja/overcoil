//! The policy record and every payload kind: `spec/policy/record.schema.json`.
//!
//! Members are declared in the byte order of their names, which is the order the canonical bytes
//! of `spec/policy/chain.md` serialize them in.

use serde::{Deserialize, Serialize};

use overcoil_format::{Button, string_enum};
use overcoil_protocol::ops::{Capability, ClientKind, Source};
use overcoil_protocol::{CommandId, EnrollmentId, PrincipalId, Revision, RootId, ScheduleId, Time};

use crate::invocation::{MixedScope, Scope};

/// The one policy record version this crate reads, carried in `policy_record`.
pub const POLICY_RECORD_VERSION: u32 = 1;

/// 64 lowercase hexadecimal digits.
pub type Hash = String;
/// A message authentication code as base64url without padding.
pub type Mac = String;

/// Why verification put Overcoil into lockdown, and how a person recovers from it: the record
/// schema's `lockdown_cause` and `recovery_resolution`, which the protocol reports and the
/// approval channel carries, so the one definition is the protocol crate's.
pub use overcoil_protocol::decisions::RecoveryResolution;
use overcoil_protocol::decisions::{RootDecision, RunningFlows};
pub use overcoil_protocol::ops::LockdownCause;

string_enum! {
    /// The three run policies.
    pub enum Policy {
        Confirm = "confirm",
        AllowScoped = "allow_scoped",
        ConfirmTarget = "confirm_target",
    }
}

/// The challenge a `confirm_target` policy asks for, or null for the other policies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Target {
    #[serde(rename = "inputs")]
    Inputs { params: Vec<String> },
    #[serde(rename = "label")]
    Label { text: String },
}

/// A profile with the revision an admission names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileUse {
    pub name: String,
    pub revision: u64,
}

/// A slot granted to one variable. A slot name grants nothing and is never a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretGrant {
    pub slot: String,
    pub variable: String,
}

/// One record of the append-only signed chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyRecord {
    pub mac: Mac,
    pub payload: Payload,
    pub policy_record: u32,
    /// The record hash of record `seq - 1`; 64 zero digits for the first record.
    pub previous_hash: Hash,
    /// The runtime's wall clock when the record was appended. Data, never order.
    pub recorded_at: Time,
    pub seq: u64,
}

/// The record with its `mac` removed: what the code signs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SigningInput {
    pub payload: Payload,
    pub policy_record: u32,
    pub previous_hash: Hash,
    pub recorded_at: Time,
    pub seq: u64,
}

/// The value the keychain holds beside the chain key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Head {
    pub hash: Hash,
    pub policy_record: u32,
    pub seq: u64,
}

/// Every payload kind, told apart by `kind`. `spec/policy/records.json` is the registry of what
/// each one decides, supersedes and needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Payload {
    #[serde(rename = "admission")]
    Admission(Admission),
    #[serde(rename = "run_policy")]
    RunPolicy(RunPolicyRecord),
    #[serde(rename = "command_disable")]
    CommandDisable(CommandDisable),
    #[serde(rename = "command_settings")]
    CommandSettings(CommandSettings),
    #[serde(rename = "finish_notification")]
    FinishNotification(FinishNotification),
    #[serde(rename = "retention_settings")]
    RetentionSettings(RetentionSettings),
    #[serde(rename = "setting_change")]
    SettingChange(SettingChange),
    #[serde(rename = "revocation")]
    Revocation(Revocation),
    #[serde(rename = "client_enrollment")]
    ClientEnrollment(ClientEnrollment),
    #[serde(rename = "capability_grant")]
    CapabilityGrant(CapabilityGrant),
    #[serde(rename = "root_registration")]
    RootRegistration(RootRegistration),
    #[serde(rename = "output_folder_registration")]
    OutputFolderRegistration(OutputFolderRegistration),
    #[serde(rename = "profile_definition")]
    ProfileDefinition(ProfileDefinition),
    #[serde(rename = "profile_deletion")]
    ProfileDeletion(ProfileDeletion),
    #[serde(rename = "schedule_enablement")]
    ScheduleEnablement(ScheduleEnablement),
    #[serde(rename = "file_move")]
    FileMove(FileMove),
    #[serde(rename = "integrity_recovery")]
    IntegrityRecovery(IntegrityRecovery),
}

string_enum! {
    /// The kind of every payload, as the registry names them.
    pub enum PayloadKind {
        Admission = "admission",
        RunPolicy = "run_policy",
        CommandDisable = "command_disable",
        CommandSettings = "command_settings",
        FinishNotification = "finish_notification",
        RetentionSettings = "retention_settings",
        SettingChange = "setting_change",
        Revocation = "revocation",
        ClientEnrollment = "client_enrollment",
        CapabilityGrant = "capability_grant",
        RootRegistration = "root_registration",
        OutputFolderRegistration = "output_folder_registration",
        ProfileDefinition = "profile_definition",
        ProfileDeletion = "profile_deletion",
        ScheduleEnablement = "schedule_enablement",
        FileMove = "file_move",
        IntegrityRecovery = "integrity_recovery",
    }
}

impl Payload {
    /// The `kind` member.
    pub const fn kind(&self) -> PayloadKind {
        match self {
            Self::Admission(_) => PayloadKind::Admission,
            Self::RunPolicy(_) => PayloadKind::RunPolicy,
            Self::CommandDisable(_) => PayloadKind::CommandDisable,
            Self::CommandSettings(_) => PayloadKind::CommandSettings,
            Self::FinishNotification(_) => PayloadKind::FinishNotification,
            Self::RetentionSettings(_) => PayloadKind::RetentionSettings,
            Self::SettingChange(_) => PayloadKind::SettingChange,
            Self::Revocation(_) => PayloadKind::Revocation,
            Self::ClientEnrollment(_) => PayloadKind::ClientEnrollment,
            Self::CapabilityGrant(_) => PayloadKind::CapabilityGrant,
            Self::RootRegistration(_) => PayloadKind::RootRegistration,
            Self::OutputFolderRegistration(_) => PayloadKind::OutputFolderRegistration,
            Self::ProfileDefinition(_) => PayloadKind::ProfileDefinition,
            Self::ProfileDeletion(_) => PayloadKind::ProfileDeletion,
            Self::ScheduleEnablement(_) => PayloadKind::ScheduleEnablement,
            Self::FileMove(_) => PayloadKind::FileMove,
            Self::IntegrityRecovery(_) => PayloadKind::IntegrityRecovery,
        }
    }

    /// What a presence assertion covers of the payload (`spec/policy/presence.md`): the whole
    /// payload, except that an output folder's registration is covered by its `review`, since a
    /// folder the decision creates has no identity to show the person first.
    pub fn presence_value(&self) -> Result<serde_json::Value, serde_json::Error> {
        match self {
            Self::OutputFolderRegistration(registration) => {
                serde_json::to_value(&registration.review)
            }
            _ => serde_json::to_value(self),
        }
    }
}

/// A person approves a command's current executable content together with everything it relies
/// on. A flow's admission adds `flow` and grants no profile or secret, which parsing enforces,
/// since chain verification's schema check is this parse.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
// `remote = "Self"` turns the derives into inherent functions the trait impls below wrap.
#[serde(deny_unknown_fields, remote = "Self")]
pub struct Admission {
    pub command_id: CommandId,
    pub executable_digest: Revision,
    pub full_file_revision: Revision,
    pub generation: u64,
    pub policy: Policy,
    pub profiles: Vec<ProfileUse>,
    pub root: RootId,
    pub schema_digest: Revision,
    pub scope: Option<Scope>,
    pub secret_grants: Vec<SecretGrant>,
    pub source: Source,
    pub target: Option<Target>,
    /// What the command's saved examples said of the admitted digest, when it had any. Absent
    /// from records written before it existed and from commands without examples, so their
    /// canonical bytes are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub examples: Option<Box<ExamplesBasis>>,
    /// The buttons the admitted file listed, in `Button::ALL`'s order (`spec/policy/approval.md`,
    /// buttons): none when it listed none, so records written before the member, which record
    /// none, keep their canonical bytes. [`Admission::recorded_buttons`] reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buttons: Option<Box<[Button]>>,
    /// What a flow's approval adds (`spec/policy/flows.md`, what a flow's approval binds); absent
    /// for every other command, so its canonical bytes are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<Box<FlowAdmission>>,
}

impl Admission {
    /// The buttons the admission records, empty when it records none.
    pub fn recorded_buttons(&self) -> &[Button] {
        self.buttons.as_deref().unwrap_or_default()
    }

    /// The `buttons` member an admission of a file listing `listed` holds: none for no button.
    pub fn buttons_of(listed: Vec<Button>) -> Option<Box<[Button]>> {
        (!listed.is_empty()).then(|| listed.into_boxed_slice())
    }
}

impl Serialize for Admission {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for Admission {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let admission = Self::deserialize(deserializer)?;
        if admission.flow.is_some()
            && (!admission.profiles.is_empty() || !admission.secret_grants.is_empty())
        {
            return Err(serde::de::Error::custom(
                "a flow\u{2019}s admission grants a profile or a secret",
            ));
        }
        // The schema's `buttons` is one or two distinct values when present.
        if let Some(buttons) = &admission.buttons
            && (buttons.is_empty()
                || buttons
                    .iter()
                    .enumerate()
                    .any(|(index, button)| buttons[..index].contains(button)))
        {
            return Err(serde::de::Error::custom(
                "an admission records each button once, and at least one when it records buttons",
            ));
        }
        Ok(admission)
    }
}

/// A child a flow's approval pins: the generation of the child's admission in force, and the
/// executable digest it names, when the person approved the flow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildPin {
    pub command_id: CommandId,
    pub executable_digest: Revision,
    pub generation: u64,
}

/// How one call step's or service's child may run inside the flow (`spec/policy/flows.md`, step
/// grants). Only an `allow_scoped` grant has a scope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepGrant {
    pub command_id: CommandId,
    pub policy: Policy,
    pub scope: Option<MixedScope>,
    pub step: String,
    pub target: Option<Target>,
}

string_enum! {
    /// Why a flow can't run unattended (`spec/policy/flows.md`, effective risk and unattended
    /// runs).
    pub enum UnattendedReasonKind {
        StepGrant = "step_grant",
        SensitiveParameter = "sensitive_parameter",
        SubFlow = "sub_flow",
        WaitingStep = "waiting_step",
        ChildChanged = "child_changed",
    }
}

/// One reason a flow can't run unattended, naming the step it is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnattendedReason {
    pub reason: UnattendedReasonKind,
    pub step: String,
}

/// Whether a flow can run unattended, with every reason it can't, in written order of the steps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnattendedVerdict {
    pub eligible: bool,
    pub reasons: Vec<UnattendedReason>,
}

/// What a flow's approval adds to its admission: a pin for each child, once, ordered by command
/// ID; a step grant for each call step and service but a step whose `person` is `offer`; and the
/// engine's verdict when the person approved, which no gate reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowAdmission {
    pub children: Vec<ChildPin>,
    pub effective_risk: overcoil_format::Risk,
    pub step_grants: Vec<StepGrant>,
    pub unattended: UnattendedVerdict,
}

string_enum! {
    /// The status the runtime held for the admitted digest and the examples revision.
    pub enum ExamplesStatus {
        Passed = "passed",
        Failed = "failed",
        Unverified = "unverified",
    }
}

/// What an admission records of the command's saved examples (`spec/policy/decisions.md`,
/// `decision.admit`): never read by a gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExamplesBasis {
    pub examples_revision: Revision,
    pub status: ExamplesStatus,
    pub verification_id: Option<String>,
    #[serde(rename = "override")]
    pub overridden: bool,
}

/// A person makes the run policy, target challenge or scope stricter inside the current
/// admission generation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunPolicyRecord {
    pub command_id: CommandId,
    pub generation: u64,
    pub policy: Policy,
    pub scope: Option<Scope>,
    pub target: Option<Target>,
}

/// A person disables or re-enables a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandDisable {
    pub command_id: CommandId,
    pub disabled: bool,
}

/// A person allows a command parallel runs, or returns it to one run at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSettings {
    pub allow_parallel_runs: bool,
    pub command_id: CommandId,
}

/// A person turns on or off the notification posted each time a run of a command ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishNotification {
    pub command_id: CommandId,
    pub notify: bool,
}

/// A person reduces what is kept for one scope: the protocol's decision, as the record carries
/// it (`spec/policy/record.schema.json`, `retention_settings`).
pub use overcoil_protocol::decisions::RetentionChoice as RetentionSettings;

/// Where a safety value is in force, as the record names it: the protocol's scope.
pub use overcoil_protocol::decisions::SettingScope;

/// A safety key of the settings file takes a value in force for one scope
/// (`spec/policy/record.schema.json`, `setting_change`): a stricter value its file asked for,
/// recorded on read with no page, or a value the person approved on a page. Each value is one
/// the record schema's `setting_value` allows, which parsing enforces, since chain verification's
/// schema check is this parse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingChange {
    /// For a command's value looser than its previous, the command's admission generation in
    /// force when the person approved it, `Some(None)` when it had none; absent otherwise.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "absent_or_null"
    )]
    pub generation: Option<Option<u64>>,
    pub key: String,
    pub page_id: Option<String>,
    #[serde(deserialize_with = "setting_value")]
    pub previous: serde_json::Value,
    pub read: u64,
    pub scope: SettingScope,
    #[serde(deserialize_with = "setting_value")]
    pub value: serde_json::Value,
}

/// A member that may be absent, null or a value: the outer `Option` is presence, the inner one
/// the value.
mod absent_or_null {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(deserializer).map(Some)
    }

    pub fn serialize<S: Serializer, T: Serialize>(
        value: &Option<Option<T>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(inner) => inner.serialize(serializer),
            None => serializer.serialize_none(),
        }
    }
}

/// The most items a list value holds, and the most characters a text holds
/// (`spec/policy/record.schema.json`, `setting_value`).
const SETTING_VALUE_ITEMS: usize = 256;
const SETTING_VALUE_BYTES: usize = 4096;

/// A `setting_value`: a boolean, a whole number, a text or a list of texts, within its bounds.
fn setting_value<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<serde_json::Value, D::Error> {
    use serde::de::Error;
    let value = serde_json::Value::deserialize(deserializer)?;
    let text = |text: &str| text.chars().count() <= SETTING_VALUE_BYTES;
    let allowed = match &value {
        serde_json::Value::Bool(_) => true,
        serde_json::Value::Number(number) => number.is_i64() || number.is_u64(),
        serde_json::Value::String(string) => text(string),
        serde_json::Value::Array(items) => {
            items.len() <= SETTING_VALUE_ITEMS
                && items.iter().all(|item| item.as_str().is_some_and(text))
        }
        serde_json::Value::Null | serde_json::Value::Object(_) => false,
    };
    if allowed {
        Ok(value)
    } else {
        Err(D::Error::custom("not a setting value"))
    }
}

string_enum! {
    /// What a revocation withdraws.
    pub enum RevocationSubject {
        Admission = "admission",
        ClientEnrollment = "client_enrollment",
        CapabilityGrant = "capability_grant",
        RootRegistration = "root_registration",
        OutputFolderRegistration = "output_folder_registration",
        ScheduleEnablement = "schedule_enablement",
    }
}

string_enum! {
    /// A decision that withdrew a flow's requester let the flows it started that were running
    /// then finish (`spec/policy/flows.md`, a withdrawn requester). A record carries it only for
    /// that choice; absent, those flows stopped.
    pub enum RunningFlowsFinish {
        Finish = "finish",
    }
}

impl RunningFlowsFinish {
    /// What a record carries for the person's choice: a member for `finish`, none for `stop`
    /// or no choice.
    pub fn recorded(choice: Option<RunningFlows>) -> Option<Self> {
        (choice == Some(RunningFlows::Finish)).then_some(Self::Finish)
    }
}

/// A person withdraws something already granted. The members present depend on `subject`;
/// `running_flows` only on a revocation of a client enrollment or a schedule enablement, and
/// `output_folder_id` on an output folder's and on no other, which then names nothing else.
/// Parsing enforces both, since chain verification's schema check is this parse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
// `remote = "Self"` turns the derives into inherent functions the trait impls below wrap.
#[serde(deny_unknown_fields, remote = "Self")]
pub struct Revocation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<Capability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_id: Option<CommandId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_folder_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal_id: Option<PrincipalId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_id: Option<RootId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_flows: Option<RunningFlowsFinish>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_id: Option<ScheduleId>,
    pub subject: RevocationSubject,
}

impl Serialize for Revocation {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for Revocation {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let revocation = Self::deserialize(deserializer)?;
        let withdraws_a_requester = matches!(
            revocation.subject,
            RevocationSubject::ClientEnrollment | RevocationSubject::ScheduleEnablement
        );
        if revocation.running_flows.is_some() && !withdraws_a_requester {
            return Err(serde::de::Error::custom(
                "running_flows on a revocation that withdraws no requester",
            ));
        }
        let names_an_output = revocation
            .output_folder_id
            .as_deref()
            .is_some_and(is_output_folder_id);
        let names_another = revocation.capability.is_some()
            || revocation.command_id.is_some()
            || revocation.generation.is_some()
            || revocation.principal_id.is_some()
            || revocation.root_id.is_some()
            || revocation.schedule_id.is_some();
        let fits = match revocation.subject {
            RevocationSubject::OutputFolderRegistration => names_an_output && !names_another,
            _ => revocation.output_folder_id.is_none(),
        };
        if !fits {
            return Err(serde::de::Error::custom(
                "an output folder\u{2019}s revocation names its ID alone, and no other names one",
            ));
        }
        Ok(revocation)
    }
}

/// A person enrolls a client as a principal with a capability set and writable roots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientEnrollment {
    pub capabilities: Vec<Capability>,
    pub client_kind: ClientKind,
    pub enrollment_id: EnrollmentId,
    pub name: String,
    pub principal_id: PrincipalId,
    pub writable_roots: Vec<RootId>,
}

/// A person grants an enrolled principal a capability no enrollment grants. Which capabilities
/// and client kinds qualify is `spec/protocol/capabilities.json`'s `granted_by_decision`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityGrant {
    pub capability: Capability,
    pub principal_id: PrincipalId,
}

/// A person registers a directory as a root Overcoil reads commands from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootRegistration {
    pub name: String,
    pub path: String,
    pub root_id: RootId,
}

/// The most missing folders a review may cover: the output folder, and in setup the command
/// folder it goes in.
const OUTPUT_FOLDER_MISSING_MAX: u8 = 2;

fn is_output_folder_id(text: &str) -> bool {
    crate::ids::is_id(text, "out_")
}

fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What the person reviewed before an output folder was registered, and what their presence
/// assertion covers: the choice, and the identity of the nearest directory that existed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputFolderReview {
    /// The identity of the folder itself when nothing is missing, and otherwise of the
    /// directory the first missing one goes in.
    pub anchor: Hash,
    pub decision: RootDecision,
    /// How many directories of the path were absent.
    pub missing: u8,
    pub output_folder_id: String,
    /// The client's request the decision answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// A person permits new results to link to files in one folder (`spec/storage/output-folders.md`).
/// The runtime alone supplies `identity`, the directory it witnessed. The shape is the record
/// schema's, which parsing enforces, since chain verification's schema check is this parse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
// `remote = "Self"` turns the derives into inherent functions the trait impls below wrap.
#[serde(deny_unknown_fields, remote = "Self")]
pub struct OutputFolderRegistration {
    pub identity: Hash,
    pub review: OutputFolderReview,
}

impl OutputFolderRegistration {
    /// What the record schema refuses in the registration, or none.
    pub(crate) fn schema_fault(&self) -> Option<&'static str> {
        let review = &self.review;
        let decision = &review.decision;
        if !is_output_folder_id(&review.output_folder_id) {
            Some("no output folder ID")
        } else if !is_hash(&review.anchor) || !is_hash(&self.identity) {
            Some("an identity that is not a hash")
        } else if !(1..=128).contains(&decision.name.chars().count()) || decision.name.contains('/')
        {
            Some("a name a folder can\u{2019}t have")
        } else if !decision.path.starts_with('/') {
            Some("a path that is not absolute")
        } else if review.missing > OUTPUT_FOLDER_MISSING_MAX {
            Some("too many missing folders")
        } else if review.missing > 0 && !decision.create {
            Some("a missing folder the decision does not create")
        } else if review
            .request_id
            .as_deref()
            .is_some_and(|id| !crate::ids::is_id(id, "req_"))
        {
            Some("a request ID of another shape")
        } else {
            None
        }
    }
}

impl Serialize for OutputFolderRegistration {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for OutputFolderRegistration {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let registration = Self::deserialize(deserializer)?;
        match registration.schema_fault() {
            None => Ok(registration),
            Some(fault) => Err(serde::de::Error::custom(format!(
                "an output folder registration with {fault}"
            ))),
        }
    }
}

/// A person creates or edits a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileDefinition {
    pub definition_digest: Hash,
    pub name: String,
    pub revision: u64,
}

/// A person deletes a profile at its current revision. The name's revisions continue after it:
/// a profile stored under the name again takes the next one, so no revision is ever reused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileDeletion {
    pub name: String,
    pub revision: u64,
}

/// A person enables a schedule against one admission generation, reconnects it, or pauses it;
/// only a pause may carry `running_flows`, which parsing enforces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
// `remote = "Self"` turns the derives into inherent functions the trait impls below wrap.
#[serde(deny_unknown_fields, remote = "Self")]
pub struct ScheduleEnablement {
    pub command_id: CommandId,
    pub enabled: bool,
    /// The generation of the command's approval; none for a command that runs without one. The
    /// member is always there, null for none.
    #[serde(deserialize_with = "Option::deserialize")]
    pub generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_flows: Option<RunningFlowsFinish>,
    pub schedule_id: ScheduleId,
}

impl Serialize for ScheduleEnablement {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for ScheduleEnablement {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let enablement = Self::deserialize(deserializer)?;
        if enablement.enabled && enablement.running_flows.is_some() {
            return Err(serde::de::Error::custom(
                "running_flows on a schedule enablement that enables",
            ));
        }
        Ok(enablement)
    }
}

string_enum! {
    /// The member a one-time move into a command file wrote: `raycast` added to `buttons`, or
    /// the `schedule` member.
    pub enum Moved {
        Raycast = "raycast",
        Schedule = "schedule",
    }
}

/// The runtime carries a command's approval in force over to the member its one-time move into
/// the file wrote (`spec/policy/approval.md`, buttons; `spec/scheduling/schedules.md`, moving
/// existing schedules into the files). A schedule move names its schedules and the executable
/// digest of the file as written, and a Raycast move names neither, which parsing enforces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
// `remote = "Self"` turns the derives into inherent functions the trait impls below wrap.
#[serde(deny_unknown_fields, remote = "Self")]
pub struct FileMove {
    pub command_id: CommandId,
    pub executable_digest: Revision,
    pub full_file_revision: Revision,
    pub generation: u64,
    pub moved: Moved,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_ids: Option<Vec<ScheduleId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written_executable_digest: Option<Revision>,
}

impl Serialize for FileMove {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for FileMove {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let moved = Self::deserialize(deserializer)?;
        let schedule = moved.moved == Moved::Schedule;
        let ids_fit = moved.schedule_ids.as_ref().is_none_or(|ids| {
            (1..=16).contains(&ids.len())
                && ids
                    .iter()
                    .enumerate()
                    .all(|(index, id)| !ids[..index].contains(id))
        });
        if schedule != moved.schedule_ids.is_some()
            || schedule != moved.written_executable_digest.is_some()
            || !ids_fit
        {
            return Err(serde::de::Error::custom(
                "a schedule move names its schedules and written digest, and a Raycast move neither",
            ));
        }
        Ok(moved)
    }
}

/// A person recovers from integrity lockdown, starting a chain that names the one it replaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntegrityRecovery {
    pub cause: LockdownCause,
    pub replaced_head: Hash,
    pub replaced_seq: u64,
    pub resolution: RecoveryResolution,
}

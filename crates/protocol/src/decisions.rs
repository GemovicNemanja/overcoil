//! The operations only the approval endpoint serves: the human decisions (the admission of a
//! command, the rejection of a proposal with a note, the creation, edit and deletion of a
//! profile, the answer to one pending run, the recovery from integrity lockdown, the enrollment,
//! rejection and revocation of a client, the grant and withdrawal of a capability no enrollment
//! grants, the disabling, settings, revocation, archive and restoration of a
//! command, the buttons a command's file lists, the setting and removal of a secret slot, the
//! sharing of a repair package with a client, a decision about a schedule, a schedule's new
//! timing, and the presence challenge a decision may need), the
//! reads of the runs, the enrollments and the clients' requests waiting for an answer, the
//! decline of a request, and the forecast of an approval
//! (`spec/policy/decisions.md`, `spec/policy/decisions.schema.json`).
//!
//! This module is the one Rust definition of those wire shapes, which the runtime serves and the
//! app's trusted backend sends. The record payloads themselves are the `policy` area's: the
//! payload a decision appends is one of `record.schema.json`'s, built by the runtime from the
//! decision below and the current state it reads.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::ops::{
    AgentName, AgentOpenIn, Appearance, Capability, ClientKind, CommandSummary, Inputs, Principal,
    ProfileUse, ResolvedEnv, ReviewState, RunPolicy, RunState, SecretGrantEntry, Source,
};
use crate::presence::{PresenceAssertion, PresenceChallenge};
use crate::scheduling::{Schedule, Timing};
use crate::{
    CommandId, EnrollmentId, PrincipalId, RepairPackageId, Revision, RootId, RunId, ScheduleId,
    Time, string_enum,
};
use overcoil_format::{Button, Runner};

/// `decision.challenge`: the runtime fingerprints the payload a decision would append and issues a
/// presence challenge for it.
pub const DECISION_CHALLENGE: &str = "decision.challenge";
/// `decision.admit`: a person approves a command's current content, with a presence assertion
/// when the decision needs one.
pub const DECISION_ADMIT: &str = "decision.admit";
/// `decision.reject`: a person rejects a proposal and leaves a note for the agent.
pub const DECISION_REJECT: &str = "decision.reject";
/// `decision.profile_save`: a person creates a profile or edits one, with a presence assertion
/// when an admitted command names it.
pub const DECISION_PROFILE_SAVE: &str = "decision.profile_save";
/// `decision.profile_delete`: a person deletes a profile, with a presence assertion when an
/// admitted command names it.
pub const DECISION_PROFILE_DELETE: &str = "decision.profile_delete";

/// `decision.confirm_run`: a person confirms or declines one pending run, re-entering its target
/// when its policy asks for one.
pub const DECISION_CONFIRM_RUN: &str = "decision.confirm_run";
/// `decision.recover`: a person recovers from integrity lockdown by re-trusting the store or
/// resetting the chain, always with a presence assertion.
pub const DECISION_RECOVER: &str = "decision.recover";
/// `decision.enroll_client`: a person enrolls a pending client as a principal, with presence.
pub const DECISION_ENROLL_CLIENT: &str = "decision.enroll_client";
/// `decision.reject_client`: a person rejects a pending enrollment.
pub const DECISION_REJECT_CLIENT: &str = "decision.reject_client";
/// `decision.revoke_client`: a person withdraws an enrolled principal.
pub const DECISION_REVOKE_CLIENT: &str = "decision.revoke_client";
/// `decision.grant_capability`: a person grants an enrolled principal a capability no
/// enrollment grants, with presence.
pub const DECISION_GRANT_CAPABILITY: &str = "decision.grant_capability";
/// `decision.withdraw_capability`: a person withdraws such a grant.
pub const DECISION_WITHDRAW_CAPABILITY: &str = "decision.withdraw_capability";
/// `decision.disable_command`: a person disables a command, or enables it again.
pub const DECISION_DISABLE_COMMAND: &str = "decision.disable_command";
/// `decision.command_settings`: a person allows a command parallel runs, or returns it to one
/// run at a time.
pub const DECISION_COMMAND_SETTINGS: &str = "decision.command_settings";
/// `decision.revoke_admission`: a person withdraws a command's approval in force.
pub const DECISION_REVOKE_ADMISSION: &str = "decision.revoke_admission";
/// `decision.archive_command`: a person takes a command's file out of its folder into a
/// tombstone, withdrawing any approval in force.
pub const DECISION_ARCHIVE_COMMAND: &str = "decision.archive_command";
/// `decision.restore_command`: a person puts an archived command's file back where it was.
pub const DECISION_RESTORE_COMMAND: &str = "decision.restore_command";
/// `decision.set_buttons`: a person sets the buttons a command's file lists, with the Commands
/// window's switches.
pub const DECISION_SET_BUTTONS: &str = "decision.set_buttons";
/// `decision.set_schedule_timing`: a person changes when one schedule of a command's file is
/// due, from the Schedules window, and approves the version that writes with one Touch ID.
pub const DECISION_SET_SCHEDULE_TIMING: &str = "decision.set_schedule_timing";
/// `decision.secret_set`: a person creates a secret slot with a value, or replaces its value.
pub const DECISION_SECRET_SET: &str = "decision.secret_set";
/// `decision.secret_remove`: a person removes a secret slot and its value.
pub const DECISION_SECRET_REMOVE: &str = "decision.secret_remove";
/// `decision.secret_import`: a person saves the values a client's request names in a file as
/// secret slots, with one presence assertion for every entry.
pub const DECISION_SECRET_IMPORT: &str = "decision.secret_import";
/// `decision.secret_add`: a person saves the value a client typed into the command line under
/// the slot its request names, with presence.
pub const DECISION_SECRET_ADD: &str = "decision.secret_add";
/// `decision.share_repair_package`: a person lets one client read a repair package they read.
pub const DECISION_SHARE_REPAIR_PACKAGE: &str = "decision.share_repair_package";
/// `decision.write_repair_file`: a person hands a failed run's repair package to their own agent
/// with Fix with, through an owner-only file the runtime writes under the support folder.
pub const DECISION_WRITE_REPAIR_FILE: &str = "decision.write_repair_file";
/// `decision.schedule`: a person pauses or resumes a schedule.
pub const DECISION_SCHEDULE: &str = "decision.schedule";
/// `decision.retention`: a person reduces what Overcoil keeps, globally or for one command.
pub const DECISION_RETENTION: &str = "decision.retention";
/// `decision.artifact`: a person deletes an artifact's content or protects it from expiry.
pub const DECISION_ARTIFACT: &str = "decision.artifact";
/// `decision.state_reset`: a person empties a command's routine state, keeping one backup.
pub const DECISION_STATE_RESET: &str = "decision.state_reset";
/// `decision.verify_proposal`: a person verifies a command's saved examples on its current
/// content before approving it, confirming each run.
pub const DECISION_VERIFY_PROPOSAL: &str = "decision.verify_proposal";
/// `decision.drain`: a person about to uninstall or update Overcoil stops the runtime taking
/// runs, so the ones running can end before the helper is stopped.
pub const DECISION_DRAIN: &str = "decision.drain";
/// `decision.undrain`: an update that drained the runtime and changed nothing has it take runs
/// again (`spec/policy/decisions.md`).
pub const DECISION_UNDRAIN: &str = "decision.undrain";
/// `decision.check_for_update`: the person has the updater check now, from the app's own
/// executable; refused while `auto_update` reads off (`spec/policy/decisions.md`).
pub const DECISION_CHECK_FOR_UPDATE: &str = "decision.check_for_update";
/// `decision.register_root`: a person registers a folder as a root Overcoil reads commands from,
/// creating it when asked, and optionally has the shipped example written into it.
pub const DECISION_REGISTER_ROOT: &str = "decision.register_root";
/// `decision.remove_root`: a person stops Overcoil reading a root; its files stay.
pub const DECISION_REMOVE_ROOT: &str = "decision.remove_root";
/// `decision.setup`: what first-run setup decides under one presence assertion, the first
/// folder's registration and the connections the person chose, while no folder is registered.
pub const DECISION_SETUP: &str = "decision.setup";
/// `decision.request_notifications`: a person asks, once, to allow the helper's notifications.
pub const DECISION_REQUEST_NOTIFICATIONS: &str = "decision.request_notifications";
/// `decision.skip_cleanup`: a person stops a flow and skips its clean-up steps in one decision.
pub const DECISION_SKIP_CLEANUP: &str = "decision.skip_cleanup";
/// `decision.answer_wait`: a person opens a flow's waiting step, or skips it.
pub const DECISION_ANSWER_WAIT: &str = "decision.answer_wait";
/// `decision.take_offer`: a person runs the child an offer names, with its inputs.
pub const DECISION_TAKE_OFFER: &str = "decision.take_offer";
/// `decision.dismiss_offer`: a person dismisses an offer.
pub const DECISION_DISMISS_OFFER: &str = "decision.dismiss_offer";
/// `run.pending`: the runs waiting for the person's answer, each with the invocation prepared
/// from current state. It decides nothing, and only the approval endpoint serves it.
pub const RUN_PENDING: &str = "run.pending";
/// `client.pending`: the enrollments waiting for the person's answer, with their pairing codes.
/// It decides nothing, and only the approval endpoint serves it.
pub const CLIENT_PENDING: &str = "client.pending";
/// `request.pending`: the clients' requests waiting for the person's answer. It decides
/// nothing, and only the approval endpoint serves it.
pub const REQUEST_PENDING: &str = "request.pending";
/// `decision.decline_request`: a person declines a client's request, with an optional note.
pub const DECISION_DECLINE_REQUEST: &str = "decision.decline_request";
/// `settings.pending`: the pages of safety values the settings file asks for that wait for the
/// person. It decides nothing, and only the approval endpoint serves it.
pub const SETTINGS_PENDING: &str = "settings.pending";
/// `decision.settings`: a person approves, with presence, or declines a page of safety values the
/// settings file asks for.
pub const DECISION_SETTINGS: &str = "decision.settings";

/// `settings.set`: a person changes one line of the settings file from the app, which the
/// runtime writes as a managed edit. It decides nothing about policy, appends nothing and needs
/// no presence, and only the approval endpoint serves it.
pub const SETTINGS_SET: &str = "settings.set";

/// `admission.forecast`: what a `decision.admit` would derive from the person's choices so far,
/// and which flows it could re-acknowledge. It decides nothing, and only the approval endpoint
/// serves it.
pub const ADMISSION_FORECAST: &str = "admission.forecast";

/// `update.status`: what the updater left for the app, its staged release and its failure
/// (`spec/scheduling/auto-update.md`). It decides nothing, and only the approval endpoint serves
/// it.
pub const UPDATE_STATUS: &str = "update.status";

/// Every human-decision operation.
pub const HUMAN_DECISIONS: [&str; 43] = [
    DECISION_CHALLENGE,
    DECISION_ADMIT,
    DECISION_REJECT,
    DECISION_PROFILE_SAVE,
    DECISION_PROFILE_DELETE,
    DECISION_CONFIRM_RUN,
    DECISION_RECOVER,
    DECISION_ENROLL_CLIENT,
    DECISION_REJECT_CLIENT,
    DECISION_REVOKE_CLIENT,
    DECISION_GRANT_CAPABILITY,
    DECISION_WITHDRAW_CAPABILITY,
    DECISION_DISABLE_COMMAND,
    DECISION_COMMAND_SETTINGS,
    DECISION_REVOKE_ADMISSION,
    DECISION_ARCHIVE_COMMAND,
    DECISION_RESTORE_COMMAND,
    DECISION_SET_BUTTONS,
    DECISION_SET_SCHEDULE_TIMING,
    DECISION_SECRET_SET,
    DECISION_SECRET_REMOVE,
    DECISION_SECRET_IMPORT,
    DECISION_SECRET_ADD,
    DECISION_SHARE_REPAIR_PACKAGE,
    DECISION_WRITE_REPAIR_FILE,
    DECISION_SCHEDULE,
    DECISION_RETENTION,
    DECISION_ARTIFACT,
    DECISION_STATE_RESET,
    DECISION_VERIFY_PROPOSAL,
    DECISION_DRAIN,
    DECISION_UNDRAIN,
    DECISION_CHECK_FOR_UPDATE,
    DECISION_REGISTER_ROOT,
    DECISION_REMOVE_ROOT,
    DECISION_SETUP,
    DECISION_REQUEST_NOTIFICATIONS,
    DECISION_SKIP_CLEANUP,
    DECISION_ANSWER_WAIT,
    DECISION_TAKE_OFFER,
    DECISION_DISMISS_OFFER,
    DECISION_DECLINE_REQUEST,
    DECISION_SETTINGS,
];

/// The reads only the approval endpoint serves, which decide nothing.
pub const PENDING_READS: [&str; 5] = [
    RUN_PENDING,
    CLIENT_PENDING,
    REQUEST_PENDING,
    SETTINGS_PENDING,
    UPDATE_STATUS,
];

/// Every operation only the approval endpoint serves: the human decisions, the pending reads, the
/// forecast of an approval and the app's write of a settings-file line. The protocol endpoint
/// answers each with `approval_channel_required`.
pub const APPROVAL_ONLY: [&str; 50] = [
    DECISION_CHALLENGE,
    DECISION_ADMIT,
    DECISION_REJECT,
    DECISION_PROFILE_SAVE,
    DECISION_PROFILE_DELETE,
    DECISION_CONFIRM_RUN,
    DECISION_RECOVER,
    DECISION_ENROLL_CLIENT,
    DECISION_REJECT_CLIENT,
    DECISION_REVOKE_CLIENT,
    DECISION_GRANT_CAPABILITY,
    DECISION_WITHDRAW_CAPABILITY,
    DECISION_DISABLE_COMMAND,
    DECISION_COMMAND_SETTINGS,
    DECISION_REVOKE_ADMISSION,
    DECISION_ARCHIVE_COMMAND,
    DECISION_RESTORE_COMMAND,
    DECISION_SET_BUTTONS,
    DECISION_SET_SCHEDULE_TIMING,
    DECISION_SECRET_SET,
    DECISION_SECRET_REMOVE,
    DECISION_SECRET_IMPORT,
    DECISION_SECRET_ADD,
    DECISION_SHARE_REPAIR_PACKAGE,
    DECISION_WRITE_REPAIR_FILE,
    DECISION_SCHEDULE,
    DECISION_RETENTION,
    DECISION_ARTIFACT,
    DECISION_STATE_RESET,
    DECISION_VERIFY_PROPOSAL,
    DECISION_DRAIN,
    DECISION_UNDRAIN,
    DECISION_CHECK_FOR_UPDATE,
    DECISION_REGISTER_ROOT,
    DECISION_REMOVE_ROOT,
    DECISION_SETUP,
    DECISION_REQUEST_NOTIFICATIONS,
    DECISION_SKIP_CLEANUP,
    DECISION_ANSWER_WAIT,
    DECISION_TAKE_OFFER,
    DECISION_DISMISS_OFFER,
    DECISION_DECLINE_REQUEST,
    DECISION_SETTINGS,
    RUN_PENDING,
    CLIENT_PENDING,
    REQUEST_PENDING,
    SETTINGS_PENDING,
    UPDATE_STATUS,
    ADMISSION_FORECAST,
    SETTINGS_SET,
];

/// The longest note a rejection carries, in bytes, which is the bound `history.list` reports it
/// under.
pub const MAX_NOTE_BYTES: usize = 16_384;

/// What a person decides when admitting a command. The runtime supplies the generation, the
/// source, the full-file revision and the root from the command's current state; the digests
/// here must equal the ones it currently computes, so the decision covers exactly the file on
/// disk. `policy`, `scope`, `target`, `profiles` and `secret_grants` are the admission payload's
/// members of the same names (`spec/policy/record.schema.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdmissionDecision {
    pub command_id: CommandId,
    pub executable_digest: Revision,
    pub schema_digest: Revision,
    pub policy: RunPolicy,
    pub scope: Option<Map<String, Value>>,
    pub target: Option<Map<String, Value>>,
    pub profiles: Vec<Map<String, Value>>,
    pub secret_grants: Vec<Map<String, Value>>,
    /// The person approves although the saved examples failed on this digest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub examples_override: bool,
    /// For a flow, the pin of each child the person reviewed, ordered by command ID, each the
    /// record schema's `child_pin`; absent for any other command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<Map<String, Value>>>,
    /// For a flow, the grant of each call step and service but an offering one, in written
    /// order, each the record schema's `step_grant`; absent for any other command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_grants: Option<Vec<Map<String, Value>>>,
    /// For a flow, the children that need no approval that its tap approves with it, ordered by
    /// command ID (`spec/policy/flows.md`, children approved with the flow); empty for any other
    /// command.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approve_children: Vec<ChildApproval>,
    /// The flows the decision re-acknowledges with the generation it gives each command they
    /// pin, each after every flow it pins that this list names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reacknowledge: Vec<Reacknowledgment>,
}

/// A child a flow's decision approves with it, by its command ID and the digests of its current
/// file (the schema's `child_approval`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildApproval {
    pub command_id: CommandId,
    pub executable_digest: Revision,
    pub schema_digest: Revision,
}

/// A child `admission.forecast` says a flow's decision would approve with it, with the generation
/// its admission would record and its saved examples' status (the schema's
/// `child_approval_forecast`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildApprovalForecast {
    pub command_id: CommandId,
    pub executable_digest: Revision,
    pub schema_digest: Revision,
    pub generation: u64,
    /// The status of its saved examples on its current file; none when it has none.
    pub examples: Option<crate::ops::ExamplesStatus>,
}

/// One flow a decision re-acknowledges (`spec/policy/decisions.md`, re-acknowledging flows).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reacknowledgment {
    pub command_id: CommandId,
}

/// What a person decides when creating or editing a profile. `base_revision` is null for a
/// profile the store doesn't hold and the current revision for one it does, so an edit covers
/// exactly the revision the person saw. `profile` is the `environment` area's profile object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileSaveDecision {
    pub name: String,
    /// Required, and null or a revision: `Option::deserialize` keeps an absent member an error.
    #[serde(deserialize_with = "Option::deserialize")]
    pub base_revision: Option<u64>,
    pub profile: Map<String, Value>,
}

/// What a person decides when deleting a profile: its name and the current revision they saw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileDeleteDecision {
    pub name: String,
    pub revision: u64,
}

string_enum! {
    /// How a person recovers from integrity lockdown: `spec/policy/record.schema.json`'s
    /// `recovery_resolution`. `retrust` carries the replaced chain's records into the new chain,
    /// `reset` carries none (`spec/policy/chain.md`).
    pub enum RecoveryResolution {
        Retrust = "retrust",
        Reset = "reset",
    }
}

/// What a person decides when recovering from integrity lockdown. The runtime builds the
/// `integrity_recovery` payload from the lockdown it observed and this resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryDecision {
    pub resolution: RecoveryResolution,
}

/// What a person decides when enrolling a pending client: the enrollment, the name the principal
/// takes (the requested one, or another the person gives), and the capabilities and writable
/// roots they grant. The runtime supplies the principal and the kind from the pending enrollment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrollmentDecision {
    pub enrollment_id: EnrollmentId,
    pub name: String,
    pub capabilities: Vec<Capability>,
    pub writable_roots: Vec<RootId>,
    /// The capabilities granted apart the person grants with the enrollment, under its one
    /// presence assertion (`spec/policy/decisions.md`, `decision.enroll_client`); empty grants
    /// none and is left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<Capability>,
}

/// `decision.challenge` parameters: exactly one of the members that name a decision, naming the
/// decision the challenge is for in the form its own operation takes; `readmit` only beside
/// `decision`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionChallengeParams {
    /// An admission, as `decision.admit` carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<AdmissionDecision>,
    /// A profile's creation or edit, as `decision.profile_save` carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_save: Option<ProfileSaveDecision>,
    /// A profile's deletion, as `decision.profile_delete` carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_delete: Option<ProfileDeleteDecision>,
    /// A recovery from integrity lockdown, as `decision.recover` carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recover: Option<RecoveryDecision>,
    /// A client's enrollment, as `decision.enroll_client` carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enroll_client: Option<EnrollmentDecision>,
    /// A decision about a schedule, as `decision.schedule` carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<ScheduleChoice>,
    /// A root's registration, as `decision.register_root` carries it; the runtime draws the
    /// root's ID and the payload it answers names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub register_root: Option<RootDecision>,
    /// What first-run setup decides, as `decision.setup` carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<SetupDecision>,
    /// A capability granted apart, as `decision.grant_capability` carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_capability: Option<CapabilityDecision>,
    /// The limits of one retention scope, as `decision.retention` carries them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<RetentionChoice>,
    /// The slot `decision.secret_set` saves a value under, without the value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_set: Option<SecretDecision>,
    /// The slot `decision.secret_remove` deletes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_remove: Option<SecretDecision>,
    /// A client's request to import secrets and the decision it holds, as
    /// `decision.secret_import` carries them, without a value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_import: Option<SecretImportChallenge>,
    /// A client's request to save a value it typed and the slot it names, as
    /// `decision.secret_add` carries them, without the value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_add: Option<SecretAddChallenge>,
    /// A confirmation of one waiting run, as `decision.confirm_run` names it: the run and the
    /// invocation fingerprint the person saw, which is the challenge's decision fingerprint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_run: Option<ConfirmRunChoice>,
    /// A command disabled or enabled, as `decision.disable_command` carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disable_command: Option<DisableCommandDecision>,
    /// An archived command restored, as `decision.restore_command` names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_command: Option<RestoreCommandDecision>,
    /// The buttons a command's file should list, as `decision.set_buttons` carries them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_buttons: Option<SetButtonsDecision>,
    /// A schedule's new timing, as `decision.set_schedule_timing` carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_schedule_timing: Option<SetScheduleTimingDecision>,
    /// A page of safety values the settings file asks for, which `decision.settings` approves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<SettingsPageChoice>,
    /// A command archived, as `decision.archive_command` carries it, when the settings file's
    /// `presence.also_ask_for` lists `archive`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_command: Option<ArchiveCommandDecision>,
    /// A client disconnected, as `decision.revoke_client` carries it, when
    /// `presence.also_ask_for` lists `disconnect`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoke_client: Option<RevokeClientDecision>,
    /// A capability's grant withdrawn, as `decision.withdraw_capability` carries it, when
    /// `presence.also_ask_for` lists `withdraw_capability`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdraw_capability: Option<CapabilityDecision>,
    /// A folder Overcoil stops reading, as `decision.remove_root` carries it, when
    /// `presence.also_ask_for` lists `remove_folder`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove_root: Option<RemoveRootDecision>,
    /// A flow stopped with its clean-up steps skipped, as `decision.skip_cleanup` carries it,
    /// when `presence.also_ask_for` lists `skip_cleanup`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_cleanup: Option<SkipCleanupDecision>,
    /// A waiting step answered, as `decision.answer_wait` carries it, when
    /// `presence.also_ask_for` lists `open_waiting_step` and the answer opens it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_wait: Option<AnswerWaitDecision>,
    /// An offer taken, named by its ID alone, never by the sensitive inputs
    /// `decision.take_offer` carries, when `presence.also_ask_for` lists `take_offer`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub take_offer: Option<TakeOfferChoice>,
    /// Beside `decision`, the further commands re-approved with it after a re-trust, as
    /// `decision.admit` carries them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub readmit: Vec<AdmissionDecision>,
}

impl DecisionChallengeParams {
    /// The challenge for an admission.
    pub fn admission(decision: AdmissionDecision) -> Self {
        Self {
            decision: Some(decision),
            ..Self::default()
        }
    }

    /// The challenge for several unchanged commands re-approved together after a re-trust:
    /// `decision` and the further commands in `readmit`.
    pub fn readmission(decision: AdmissionDecision, readmit: Vec<AdmissionDecision>) -> Self {
        Self {
            decision: Some(decision),
            readmit,
            ..Self::default()
        }
    }

    /// The challenge for a profile's creation or edit.
    pub fn profile_save(decision: ProfileSaveDecision) -> Self {
        Self {
            profile_save: Some(decision),
            ..Self::default()
        }
    }

    /// The challenge for a profile's deletion.
    pub fn profile_delete(decision: ProfileDeleteDecision) -> Self {
        Self {
            profile_delete: Some(decision),
            ..Self::default()
        }
    }

    /// The challenge for a recovery from integrity lockdown.
    pub fn recover(decision: RecoveryDecision) -> Self {
        Self {
            recover: Some(decision),
            ..Self::default()
        }
    }

    /// The challenge for a decision about a schedule.
    pub fn schedule(choice: ScheduleChoice) -> Self {
        Self {
            schedule: Some(choice),
            ..Self::default()
        }
    }

    /// The challenge for a client's enrollment.
    pub fn enroll_client(decision: EnrollmentDecision) -> Self {
        Self {
            enroll_client: Some(decision),
            ..Self::default()
        }
    }

    /// The challenge for a root's registration.
    pub fn register_root(decision: RootDecision) -> Self {
        Self {
            register_root: Some(decision),
            ..Self::default()
        }
    }

    /// The challenge for first-run setup's decision.
    pub fn setup(decision: SetupDecision) -> Self {
        Self {
            setup: Some(decision),
            ..Self::default()
        }
    }

    /// The challenge for a capability granted apart.
    pub fn grant_capability(decision: CapabilityDecision) -> Self {
        Self {
            grant_capability: Some(decision),
            ..Self::default()
        }
    }

    /// The challenge for a change to how long run history is kept.
    pub fn retention(decision: RetentionChoice) -> Self {
        Self {
            retention: Some(decision),
            ..Self::default()
        }
    }

    /// The challenge for saving or replacing a secret's value under `slot`.
    pub fn secret_set(slot: impl Into<String>) -> Self {
        Self {
            secret_set: Some(SecretDecision { slot: slot.into() }),
            ..Self::default()
        }
    }

    /// The challenge for deleting the secret saved under `slot`.
    pub fn secret_remove(slot: impl Into<String>) -> Self {
        Self {
            secret_remove: Some(SecretDecision { slot: slot.into() }),
            ..Self::default()
        }
    }

    /// The challenge for saving the values a client's request names in a file.
    pub fn secret_import(request_id: impl Into<String>, decision: SecretImportDecision) -> Self {
        Self {
            secret_import: Some(SecretImportChallenge {
                request_id: request_id.into(),
                decision,
            }),
            ..Self::default()
        }
    }

    /// The challenge for saving the value a client's request typed under `slot`.
    pub fn secret_add(request_id: impl Into<String>, slot: impl Into<String>) -> Self {
        Self {
            secret_add: Some(SecretAddChallenge {
                request_id: request_id.into(),
                decision: SecretDecision { slot: slot.into() },
            }),
            ..Self::default()
        }
    }

    /// The challenge for confirming one waiting run.
    pub fn confirm_run(choice: ConfirmRunChoice) -> Self {
        Self {
            confirm_run: Some(choice),
            ..Self::default()
        }
    }

    /// The challenge for disabling or enabling a command.
    pub fn disable_command(decision: DisableCommandDecision) -> Self {
        Self {
            disable_command: Some(decision),
            ..Self::default()
        }
    }

    /// The challenge for restoring an archived command.
    pub fn restore_command(decision: RestoreCommandDecision) -> Self {
        Self {
            restore_command: Some(decision),
            ..Self::default()
        }
    }

    /// The challenge for setting the buttons a command's file lists.
    pub fn set_buttons(decision: SetButtonsDecision) -> Self {
        Self {
            set_buttons: Some(decision),
            ..Self::default()
        }
    }

    /// The challenge for changing when one schedule of a command's file is due.
    pub fn set_schedule_timing(decision: SetScheduleTimingDecision) -> Self {
        Self {
            set_schedule_timing: Some(decision),
            ..Self::default()
        }
    }
}

/// The run a `confirm_run` challenge names, and the invocation fingerprint the person saw for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmRunChoice {
    pub run_id: RunId,
    pub invocation_fingerprint: String,
}

/// `decision.challenge` result: the challenge, and the payload it fingerprints, which is what the
/// decision's own operation will append when nothing changes in between. A `confirm_run` or a
/// secret decision appends no record, so its `payload` is `None`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionChallengeResult {
    pub challenge: PresenceChallenge,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Map<String, Value>>,
    /// For a decision that names `readmit`, each further command's admission payload, in the
    /// order `readmit` names them; the fingerprint covers them after `payload`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readmissions: Option<Vec<Readmission>>,
    /// For a flow's decision that names `approve_children`, each child's admission payload, in
    /// that order; the fingerprint covers them before `payload`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_admissions: Option<Vec<Readmission>>,
    /// For a decision that names `reacknowledge`, each flow's admission; the fingerprint covers
    /// them after `payload`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reacknowledgments: Option<Vec<Readmission>>,
    /// For a settings page's approval, each `setting_change` payload it would append, in the
    /// page's order; the fingerprint covers them all, and `payload` is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting_changes: Option<Vec<Map<String, Value>>>,
}

/// An admission payload a decision appends, as the challenge answers it (the schema's
/// `admission_payloads`): a further command of a re-approval after a re-trust, or a flow the
/// decision re-acknowledges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Readmission {
    pub payload: Map<String, Value>,
}

/// `decision.admit` parameters. `readmit` names the further commands re-approved together with
/// `decision` after a re-trust (`spec/policy/decisions.md`, re-approving unchanged commands
/// together); without it the decision is the ordinary one, for one command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionAdmitParams {
    pub decision: AdmissionDecision,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub readmit: Vec<AdmissionDecision>,
    pub presence: Option<PresenceAssertion>,
}

/// `decision.admit` result: the appended record's place in the chain and the generation it
/// starts, for `decision`'s command, and each further command's admission when the decision
/// named `readmit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionAdmitResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub generation: u64,
    pub decision_fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readmitted: Option<Vec<Readmitted>>,
    /// For a decision that names `reacknowledge`, every admission it appended but its
    /// own command's, in the order appended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appended: Option<Vec<Readmitted>>,
}

/// An admission a decision appended beside its own command's: a further command's in a
/// re-approval after a re-trust, or a re-acknowledged flow's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Readmitted {
    pub command_id: CommandId,
    pub seq: u64,
    pub generation: u64,
}

/// `admission.forecast` parameters: the command's own approval as the person would decide it now,
/// in `decision.admit`'s members. The person chooses no step grant, so it takes none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdmissionForecastParams {
    pub command_id: CommandId,
    pub executable_digest: Revision,
    pub schema_digest: Revision,
    pub policy: RunPolicy,
    pub scope: Option<Map<String, Value>>,
    pub target: Option<Map<String, Value>>,
    pub profiles: Vec<Map<String, Value>>,
    pub secret_grants: Vec<Map<String, Value>>,
}

/// The rule of a grant never exceeding its child that a step's derived grant fails, as
/// `step_grant_exceeds_child` names it in `reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantExcess {
    Policy,
    Scope,
    Target,
}

/// What `admission.forecast` reads for one call step or service of a flow that takes a step
/// grant: the scope the runtime derives, the grant it derives from the step's child, as the
/// record schema's `step_grant`, null for a child with no approval in force that admits its file,
/// and the rule that grant fails against the child's policy in force, null when it lies within.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantForecast {
    pub step: String,
    pub command_id: CommandId,
    pub scope: Map<String, Value>,
    pub grant: Option<Map<String, Value>>,
    pub exceeds: Option<GrantExcess>,
}

/// Whether a decision could re-acknowledge one flow: the refusal it would answer naming that
/// flow, null when it could, and the flow's verdict before and after, each the record schema's
/// `flow_verdict`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReacknowledgmentForecast {
    pub command_id: CommandId,
    pub pins_flows: Vec<CommandId>,
    pub code: Option<String>,
    pub details: Option<Map<String, Value>>,
    pub before: Map<String, Value>,
    pub after: Option<Map<String, Value>>,
}

/// For a flow, what its approval would derive: each step's grant and the verdict, as the record
/// schema's `flow_verdict`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowForecast {
    pub steps: Vec<GrantForecast>,
    /// The children the decision would approve with the flow, ordered by command ID.
    pub approve_children: Vec<ChildApprovalForecast>,
    pub verdict: Map<String, Value>,
}

/// `admission.forecast` result. `flow` is null for a command that is no flow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdmissionForecastResult {
    pub command_id: CommandId,
    pub flow: Option<FlowForecast>,
    pub reacknowledgments: Vec<ReacknowledgmentForecast>,
}

/// `decision.reject` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRejectParams {
    pub command_id: CommandId,
    pub note: String,
}

/// `decision.reject` result: the revision the note is attached to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionRejectResult {
    pub command_id: CommandId,
    pub full_file_revision: Revision,
    pub recorded_at: Time,
}

/// `decision.profile_save` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionProfileSaveParams {
    pub decision: ProfileSaveDecision,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
    /// The client's request this decision answers, by the ID `request.create` gave it; not the
    /// envelope's `request_id`, which no decision carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// `decision.profile_delete` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionProfileDeleteParams {
    pub decision: ProfileDeleteDecision,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
    /// The client's request this decision answers, by the ID `request.create` gave it; not the
    /// envelope's `request_id`, which no decision carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// `decision.profile_save` and `decision.profile_delete` result: the appended record's place in
/// the chain, the revision it names, and the commands whose current admission names the profile,
/// which need the person's acknowledgment before their next run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionProfileResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub name: String,
    pub revision: u64,
    pub decision_fingerprint: String,
    pub needs_acknowledgment: Vec<CommandId>,
}

/// `decision.recover` parameters. Presence is always required; a null assertion is refused with
/// `presence_required`, as for every other decision that needs one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRecoverParams {
    pub decision: RecoveryDecision,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

/// `decision.recover` result: the resolution, the new chain's last record and when it was
/// recorded, and how many records the new chain carried from the replaced one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionRecoverResult {
    pub resolution: RecoveryResolution,
    pub seq: u64,
    pub recorded_at: Time,
    pub carried: u64,
    pub decision_fingerprint: String,
}

string_enum! {
    /// The person's answer to a pending run.
    pub enum RunAnswer {
        Confirm = "confirm",
        Decline = "decline",
    }
}

string_enum! {
    /// The policy a pending run's confirmation was raised under.
    pub enum ConfirmationPolicy {
        Confirm = "confirm",
        ConfirmTarget = "confirm_target",
    }
}

/// What the person re-enters for a `confirm_target` run: the string form of each named input, or
/// the configured label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TargetResponse {
    Inputs {
        values: std::collections::BTreeMap<String, String>,
    },
    Label {
        text: String,
    },
}

/// `decision.confirm_run` parameters. `presence` is the assertion a confirmation of a run whose
/// run setting in force is `touch_id` carries, bound to the invocation fingerprint, and null
/// otherwise. `target` is always null: the runtime refuses a target response, since no target
/// is typed, and reads one only to refuse it at `/params/target`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionConfirmRunParams {
    pub run_id: RunId,
    pub answer: RunAnswer,
    pub invocation_fingerprint: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub target: Option<TargetResponse>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

/// The target response can hold a sensitive input's value, so `Debug` names only its kind.
impl std::fmt::Debug for DecisionConfirmRunParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecisionConfirmRunParams")
            .field("run_id", &self.run_id)
            .field("answer", &self.answer)
            .field("invocation_fingerprint", &self.invocation_fingerprint)
            .field(
                "target",
                &self.target.as_ref().map(|target| match target {
                    TargetResponse::Inputs { .. } => "inputs",
                    TargetResponse::Label { .. } => "label",
                }),
            )
            .field("presence", &self.presence)
            .finish()
    }
}

/// `decision.confirm_run` result: the run and its state after the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionConfirmRunResult {
    pub run_id: RunId,
    pub answer: RunAnswer,
    pub state: RunState,
    pub answered_at: Time,
}

/// `decision.enroll_client` parameters. Enrolling a client always needs presence; a null
/// `presence` is refused by the runtime, not by the shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionEnrollClientParams {
    pub decision: EnrollmentDecision,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

/// `decision.enroll_client` result: the appended record's place in the chain and the principal
/// the client now authenticates as.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionEnrollClientResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub principal: Principal,
    pub decision_fingerprint: String,
}

/// `decision.reject_client` parameters: the request, and the note the person leaves for the
/// client, when they leave one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRejectClientParams {
    pub enrollment_id: EnrollmentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

string_enum! {
    /// The state a rejected enrollment is left in.
    pub enum RejectedState {
        Rejected = "rejected",
    }
}

/// `decision.reject_client` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionRejectClientResult {
    pub enrollment_id: EnrollmentId,
    pub state: RejectedState,
    pub decided_at: Time,
}

string_enum! {
    /// What a decision that withdraws a flow's requester does to the flows the requester started
    /// that are running when it commits (`spec/policy/flows.md`, a withdrawn requester).
    pub enum RunningFlows {
        Stop = "stop",
        Finish = "finish",
    }
}

/// `decision.revoke_client` parameters: the principal, and the person's choice for the flows it
/// started that are running, absent meaning [`RunningFlows::Stop`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRevokeClientParams {
    pub principal_id: PrincipalId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_flows: Option<RunningFlows>,
    /// The assertion `presence.also_ask_for` asks for when it lists `disconnect`; absent or null
    /// otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence: Option<PresenceAssertion>,
}

/// A client disconnected, as a challenge's `revoke_client` member names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeClientDecision {
    pub principal_id: PrincipalId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_flows: Option<RunningFlows>,
}

/// `decision.revoke_client` result: the appended revocation's place in the chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionRevokeClientResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub principal_id: PrincipalId,
}

/// What a person decides when granting a capability no enrollment grants: the enrolled principal
/// and the capability. Which capabilities and client kinds qualify is
/// `spec/protocol/capabilities.json`'s `granted_by_decision` (`crate::capabilities`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityDecision {
    pub principal_id: PrincipalId,
    pub capability: Capability,
}

/// `decision.grant_capability` parameters: the decision, and the presence assertion it always
/// needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionGrantCapabilityParams {
    pub decision: CapabilityDecision,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
    /// The client's request this decision answers, by the ID `request.create` gave it; not the
    /// envelope's `request_id`, which no decision carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// `decision.grant_capability` result: the appended `capability_grant`'s place in the chain, the
/// principal with its capabilities in force afterwards, and the decision fingerprint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionGrantCapabilityResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub principal: Principal,
    pub decision_fingerprint: String,
}

/// `decision.withdraw_capability` parameters: the principal and the capability whose grant the
/// person withdraws, and the assertion `presence.also_ask_for` asks for when it lists
/// `withdraw_capability`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionWithdrawCapabilityParams {
    pub principal_id: PrincipalId,
    pub capability: Capability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence: Option<PresenceAssertion>,
}

/// `decision.withdraw_capability` result: the appended revocation's place in the chain, and the
/// principal with its capabilities in force afterwards.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionWithdrawCapabilityResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub principal: Principal,
}

/// The decision of `decision.disable_command`, as its challenge's `disable_command` member names
/// it: the command, and true to disable it or false to enable it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisableCommandDecision {
    pub command_id: CommandId,
    pub disabled: bool,
}

/// `decision.disable_command` parameters: the command, true to disable it or false to enable it
/// again, and the assertion enabling carries (`spec/policy/presence.md`, in the Commands
/// window).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionDisableCommandParams {
    pub command_id: CommandId,
    pub disabled: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

/// `decision.disable_command` result: the appended `command_disable`'s place in the chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionDisableCommandResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub command_id: CommandId,
    pub disabled: bool,
}

/// `decision.command_settings` parameters: the command, and true to allow it parallel runs or
/// false to return it to one run at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionCommandSettingsParams {
    pub command_id: CommandId,
    pub allow_parallel_runs: bool,
}

/// `decision.command_settings` result: the appended `command_settings` record's place in the
/// chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionCommandSettingsResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub command_id: CommandId,
    pub allow_parallel_runs: bool,
}

/// `decision.revoke_admission` parameters: the command whose approval in force is withdrawn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRevokeAdmissionParams {
    pub command_id: CommandId,
}

/// `decision.revoke_admission` result: the appended revocation and the generation it revoked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionRevokeAdmissionResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub command_id: CommandId,
    pub generation: u64,
}

/// `decision.archive_command` parameters: the command and the full-file revision the person
/// saw, which is the file the archive takes out of its folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionArchiveCommandParams {
    pub command_id: CommandId,
    pub full_file_revision: Revision,
    /// The assertion `presence.also_ask_for` asks for when it lists `archive`; absent or null
    /// otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence: Option<PresenceAssertion>,
}

/// A command archived, as a challenge's `archive_command` member names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveCommandDecision {
    pub command_id: CommandId,
    pub full_file_revision: Revision,
}

/// `decision.archive_command` result. `seq` is the revocation's, or none when the command had
/// no approval in force and nothing was appended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionArchiveCommandResult {
    pub command_id: CommandId,
    pub full_file_revision: Revision,
    pub archived_at: Time,
    pub seq: Option<u64>,
    pub review_state: ReviewState,
}

/// The decision of `decision.restore_command`, as its challenge's `restore_command` member names
/// it: the command whose latest archive is restored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreCommandDecision {
    pub command_id: CommandId,
}

/// `decision.restore_command` parameters: the command whose latest archive is restored, and the
/// assertion every restore carries, which binds the operation and the command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRestoreCommandParams {
    pub command_id: CommandId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

/// The decision of `decision.set_buttons`, as its challenge's `set_buttons` member names it: the
/// command, the buttons its file should list (empty for none), the full-file revision the
/// window showed, and the flows the admission it may append re-acknowledges, as
/// `decision.admit` names them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetButtonsDecision {
    pub command_id: CommandId,
    pub buttons: Vec<Button>,
    pub expected_revision: Revision,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reacknowledge: Vec<Reacknowledgment>,
}

/// `decision.set_buttons` parameters: the decision and the assertion turning a button on carries
/// when the command's approval in force covers its file (`spec/policy/decisions.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionSetButtonsParams {
    pub command_id: CommandId,
    pub buttons: Vec<Button>,
    pub expected_revision: Revision,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reacknowledge: Vec<Reacknowledgment>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

impl DecisionSetButtonsParams {
    /// The decision the parameters carry, without the assertion.
    pub fn decision(&self) -> SetButtonsDecision {
        SetButtonsDecision {
            command_id: self.command_id.clone(),
            buttons: self.buttons.clone(),
            expected_revision: self.expected_revision.clone(),
            reacknowledge: self.reacknowledge.clone(),
        }
    }
}

/// `decision.set_buttons` result: the command, the full-file revision written (the file's own
/// when nothing was written), the buttons the file lists, and the admission's sequence number,
/// none when nothing was appended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionSetButtonsResult {
    pub command_id: CommandId,
    pub full_file_revision: Revision,
    pub buttons: Vec<Button>,
    pub seq: Option<u64>,
}

/// The decision of `decision.set_schedule_timing`, as its challenge's `set_schedule_timing`
/// member names it: the command, the schedule, the timing its entry in the file should hold,
/// the full-file revision the window read, and the flows the admission re-acknowledges, as
/// `decision.admit` names them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetScheduleTimingDecision {
    pub command_id: CommandId,
    pub schedule_id: ScheduleId,
    pub timing: Timing,
    pub expected_revision: Revision,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reacknowledge: Vec<Reacknowledgment>,
}

/// `decision.set_schedule_timing` parameters: the decision and the assertion it always carries,
/// since it approves the version it writes (`spec/policy/decisions.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionSetScheduleTimingParams {
    pub command_id: CommandId,
    pub schedule_id: ScheduleId,
    pub timing: Timing,
    pub expected_revision: Revision,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reacknowledge: Vec<Reacknowledgment>,
    /// Required, and null or an assertion: `Option::deserialize` keeps an absent member an error.
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

impl DecisionSetScheduleTimingParams {
    /// The decision the parameters carry, without the assertion.
    pub fn decision(&self) -> SetScheduleTimingDecision {
        SetScheduleTimingDecision {
            command_id: self.command_id.clone(),
            schedule_id: self.schedule_id.clone(),
            timing: self.timing.clone(),
            expected_revision: self.expected_revision.clone(),
            reacknowledge: self.reacknowledge.clone(),
        }
    }
}

/// `decision.set_schedule_timing` result: the written full-file revision, the admission that
/// approves it, every other admission it appended in order, and the schedule afterwards, none
/// once it is no longer listed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionSetScheduleTimingResult {
    pub command_id: CommandId,
    pub schedule_id: ScheduleId,
    pub full_file_revision: Revision,
    pub seq: u64,
    pub recorded_at: Time,
    pub generation: u64,
    pub decision_fingerprint: String,
    /// For a decision that names `reacknowledge`, each flow's admission, in the order appended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appended: Option<Vec<Readmitted>>,
    pub schedule: Option<Schedule>,
}

/// `decision.restore_command` result: where the file is again, and the review state it has,
/// which is never `approved`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionRestoreCommandResult {
    pub command_id: CommandId,
    pub source: Source,
    pub full_file_revision: Revision,
    pub restored_at: Time,
    pub review_state: ReviewState,
}

/// The longest value a secret slot holds, in bytes of UTF-8 (`spec/policy/decisions.md`).
pub const MAX_SECRET_BYTES: usize = 16_384;

/// `decision.secret_set` parameters: the slot and its value. `Debug` withholds the value, which
/// only the keychain item keeps.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionSecretSetParams {
    pub slot: String,
    pub value: String,
    /// The assertion every save or replacement of a secret carries, bound to the slot alone
    /// (`spec/policy/presence.md`).
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

impl std::fmt::Debug for DecisionSecretSetParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecisionSecretSetParams")
            .field("slot", &self.slot)
            .field("value", &"withheld")
            .field("presence", &self.presence)
            .finish()
    }
}

/// `decision.secret_set` result: the slot's row as the store now holds it. No value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionSecretSetResult {
    pub slot: String,
    pub replaced: bool,
    pub created_at: Time,
    pub rotated_at: Time,
}

/// `decision.secret_remove` parameters: the slot, and the assertion every deletion of a secret
/// carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionSecretRemoveParams {
    pub slot: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

/// The secret slot a `decision.challenge` names for `decision.secret_set` or
/// `decision.secret_remove`: the slot alone, never a value (the schema's `secret_decision`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretDecision {
    pub slot: String,
}

/// The most entries one secret import names (`spec/policy/decisions.md`,
/// `decision.secret_import`).
pub const MAX_IMPORT_ENTRIES: usize = 16;

/// Where one imported value is in its file: the slot it is saved under, and either the key path
/// that finds it or the whole file (the schema's `secret_import_entry`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretImportEntry {
    pub slot: String,
    /// A key path in a YAML, JSON or `.env` file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The file's whole content, written `true`; never beside `key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole_file: Option<bool>,
}

impl SecretImportEntry {
    /// The entry that reads `key` from the file into `slot`.
    pub fn key(slot: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            slot: slot.into(),
            key: Some(key.into()),
            whole_file: None,
        }
    }

    /// The entry that saves the whole file under `slot`.
    pub fn whole_file(slot: impl Into<String>) -> Self {
        Self {
            slot: slot.into(),
            key: None,
            whole_file: Some(true),
        }
    }
}

/// What a secret import names: one file, by an absolute path or one under the home folder
/// written `~/...`, and the entries read from it (the schema's `secret_import_decision`). It
/// holds no value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretImportDecision {
    pub file: String,
    pub entries: Vec<SecretImportEntry>,
}

/// The import a `decision.challenge` names: the request and exactly the decision it holds, so
/// the assertion binds both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretImportChallenge {
    pub request_id: String,
    pub decision: SecretImportDecision,
}

/// `decision.secret_import` parameters: the client's request it answers, the decision that
/// request holds, and the assertion that binds both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionSecretImportParams {
    pub request_id: String,
    pub decision: SecretImportDecision,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

string_enum! {
    /// Why one entry of a secret import gave no value (the schema's `secret_import_failure`).
    pub enum SecretImportReason {
        FileMissing = "file_missing",
        FileUnreadable = "file_unreadable",
        FileTooLarge = "file_too_large",
        FormatUnparseable = "format_unparseable",
        KeyNotFound = "key_not_found",
        ValueNotScalar = "value_not_scalar",
        ValueEmpty = "value_empty",
        ValueNotText = "value_not_text",
        ValueTooLarge = "value_too_large",
    }
}

/// One entry of a secret import that gave no value: its index in the decision's entries, its
/// slot and why. Never a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretImportFailure {
    pub entry: u64,
    pub slot: String,
    pub reason: SecretImportReason,
}

/// `decision.secret_import` result: each slot saved, as the store now holds it, in entry order,
/// each entry that gave no value, and when the person decided. No value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionSecretImportResult {
    pub request_id: String,
    pub slots: Vec<DecisionSecretSetResult>,
    pub failures: Vec<SecretImportFailure>,
    pub decided_at: Time,
}

/// The typed value a `decision.challenge` names: the request and exactly the slot it holds, so
/// the assertion binds both. It never carries the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretAddChallenge {
    pub request_id: String,
    pub decision: SecretDecision,
}

/// `decision.secret_add` parameters: the client's request it answers, the slot that request
/// holds, and the assertion that binds both. The value is the runtime's, held since the request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionSecretAddParams {
    pub request_id: String,
    pub decision: SecretDecision,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

/// `decision.secret_add` result: the slot as the store now holds it, and when the person
/// decided. No value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionSecretAddResult {
    pub request_id: String,
    pub saved: DecisionSecretSetResult,
    pub decided_at: Time,
}

/// `decision.secret_remove` result: when the slot was removed, and the approvals in force that
/// still grant it, by command ID and then variable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionSecretRemoveResult {
    pub slot: String,
    pub removed_at: Time,
    pub grants: Vec<SecretGrantEntry>,
}

/// `decision.verify_proposal` parameters: the command, the executable digest the person saw,
/// and the cases, all of them when empty. The result is `verify.request`'s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionVerifyProposalParams {
    pub command_id: CommandId,
    pub executable_digest: Revision,
    pub cases: Vec<String>,
}

/// `decision.share_repair_package` parameters: the package and the client it is shared with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionShareRepairPackageParams {
    pub repair_package_id: RepairPackageId,
    pub principal_id: PrincipalId,
}

/// `decision.share_repair_package` result: every client the package is shared with, in
/// ascending order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionShareRepairPackageResult {
    pub repair_package_id: RepairPackageId,
    pub shared_with: Vec<PrincipalId>,
    pub recorded_at: Time,
}

/// `decision.write_repair_file` parameters: the package Fix with hands to the person's agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionWriteRepairFileParams {
    pub repair_package_id: RepairPackageId,
}

/// `decision.write_repair_file` result: the package, its run, the file's absolute path, which
/// the fix prompt names, and when it was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionWriteRepairFileResult {
    pub repair_package_id: RepairPackageId,
    pub run_id: RunId,
    pub path: String,
    pub written_at: Time,
}

/// What a person decides about a schedule (`spec/scheduling/schedules.md`): a pause or a
/// resume. Enabling, editing and removing a schedule are the approval of a version of its file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScheduleDecision {
    /// An enabled schedule paused, with the person's choice for the flows it started that are
    /// running, absent meaning [`RunningFlows::Stop`]. A struct variant keeps unknown members an
    /// error, which a unit variant of a tagged enum would ignore.
    Pause {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        running_flows: Option<RunningFlows>,
    },
    /// A paused schedule resumed, naming the generation it runs against, or null, never left out,
    /// for a command that runs without approval.
    Resume {
        #[serde(deserialize_with = "Option::deserialize")]
        generation: Option<u64>,
    },
}

impl ScheduleDecision {
    /// The choice a pause carries for the flows the schedule started that are running; none for
    /// a resume, and for a pause that names none.
    pub fn running_flows(&self) -> Option<RunningFlows> {
        match self {
            Self::Pause { running_flows } => *running_flows,
            Self::Resume { .. } => None,
        }
    }
}

/// A decision about one schedule, as `decision.challenge` names it in its `schedule` member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleChoice {
    pub schedule_id: ScheduleId,
    pub decision: ScheduleDecision,
}

/// `decision.schedule` parameters: the schedule, the decision and its assertion, required
/// whenever the decision enables the schedule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionScheduleParams {
    pub schedule_id: ScheduleId,
    pub decision: ScheduleDecision,
    /// Required, and null or an assertion: `Option::deserialize` keeps an absent member an error.
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

/// `decision.schedule` result: the record the decision appended, when it appended one, and the
/// schedule afterwards, none once removed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionScheduleResult {
    pub schedule_id: ScheduleId,
    pub seq: Option<u64>,
    pub recorded_at: Option<Time>,
    pub decision_fingerprint: Option<String>,
    pub schedule: Option<Schedule>,
}

/// `client.pending` parameters: none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientPendingParams {}

/// An enrollment waiting for the person's answer. The name, kind, display name, version and
/// claimed information are what the client says about itself; the pairing code only lets the
/// person match this request to the client in front of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingEnrollment {
    pub enrollment_id: EnrollmentId,
    pub principal_id: PrincipalId,
    pub name: String,
    pub kind: ClientKind,
    pub display_name: String,
    pub client_version: String,
    pub claimed_info: Map<String, Value>,
    pub pairing_code: String,
    pub proposed_capabilities: Vec<Capability>,
    pub begun_at: Time,
    pub expires_at: Time,
}

/// `request.pending` parameters: none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestPendingParams {}

/// A client's request waiting for the person's answer: who asked, and the decision it holds in
/// the form the operation that answers its kind takes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRequest {
    pub request_id: String,
    pub requester: Requester,
    pub kind: crate::ops::ClientRequestKind,
    pub decision: Map<String, Value>,
    pub created_at: Time,
}

/// `request.pending` result: every pending request, oldest first, then by request ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestPendingResult {
    pub requests: Vec<PendingRequest>,
}

/// `decision.decline_request` parameters: the request, and the person's note for the requester.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionDeclineRequestParams {
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

string_enum! {
    /// The state a declined request is in.
    pub enum DeclinedState {
        Declined = "declined",
    }
}

/// `decision.decline_request` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionDeclineRequestResult {
    pub request_id: String,
    pub state: DeclinedState,
    pub decided_at: Time,
}

/// The page a settings challenge names: the challenge's `settings` member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPageChoice {
    pub page_id: String,
}

/// Where a safety value is in force: everywhere, or for one command by its ID, one folder or
/// client by the name the app shows, or one schedule by its ID (the record schema's
/// `setting_scope`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SettingScope {
    Global,
    Command { name: String },
    Folder { name: String },
    Client { name: String },
    Schedule { name: String },
}

impl SettingScope {
    /// The scope's kind, as the record names it.
    pub fn kind(&self) -> crate::settings::Scope {
        match self {
            Self::Global => crate::settings::Scope::Global,
            Self::Command { .. } => crate::settings::Scope::Command,
            Self::Folder { .. } => crate::settings::Scope::Folder,
            Self::Client { .. } => crate::settings::Scope::Client,
            Self::Schedule { .. } => crate::settings::Scope::Schedule,
        }
    }

    /// The command, folder, client or schedule it names; empty for the global scope.
    pub fn name(&self) -> &str {
        match self {
            Self::Global => "",
            Self::Command { name }
            | Self::Folder { name }
            | Self::Client { name }
            | Self::Schedule { name } => name,
        }
    }

    /// The scope of `kind` named `name`; the global scope ignores the name.
    pub fn of(kind: crate::settings::Scope, name: &str) -> Self {
        let name = name.to_owned();
        match kind {
            crate::settings::Scope::Global => Self::Global,
            crate::settings::Scope::Command => Self::Command { name },
            crate::settings::Scope::Folder => Self::Folder { name },
            crate::settings::Scope::Client => Self::Client { name },
            crate::settings::Scope::Schedule => Self::Schedule { name },
        }
    }
}

string_enum! {
    /// Whether a value a safety line asks for is looser or stricter than the value in force.
    pub enum SettingDirection {
        Looser = "looser",
        Stricter = "stricter",
    }
}

/// One safety value the settings file asks for that waits for the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingSetting {
    pub key: String,
    pub scope: SettingScope,
    pub in_force: Value,
    pub asked: Value,
    pub direction: SettingDirection,
    /// True for a looser value of an `approval` or `presence` key, which reaches commands not
    /// yet written.
    pub reaches_new_commands: bool,
}

/// A page of the decision window: the safety values one read of the settings file asks for that
/// wait for the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPage {
    pub page_id: String,
    pub read: u64,
    pub read_at: Time,
    pub changes: Vec<PendingSetting>,
}

/// `settings.pending` parameters: none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPendingParams {}

/// `settings.pending` result: every page with a pending change, oldest read first, then by page
/// ID.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsPendingResult {
    pub pages: Vec<SettingsPage>,
}

string_enum! {
    /// The person's answer to a settings page.
    pub enum SettingsAnswer {
        Approve = "approve",
        Decline = "decline",
    }
}

string_enum! {
    /// The state a settings page's changes move to.
    pub enum SettingsDecided {
        Approved = "approved",
        Declined = "declined",
    }
}

/// `decision.settings` parameters: the page, the answer, a decline's optional note and the
/// presence an approval needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionSettingsParams {
    pub page_id: String,
    pub answer: SettingsAnswer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub presence: Option<PresenceAssertion>,
}

/// `decision.settings` result: the page, its new state, when it was decided and the sequence
/// number of each record an approval appended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionSettingsResult {
    pub page_id: String,
    pub state: SettingsDecided,
    pub decided_at: Time,
    pub seqs: Vec<u64>,
}

/// `client.pending` result: every pending enrollment, oldest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientPendingResult {
    pub enrollments: Vec<PendingEnrollment>,
}

/// `run.pending` parameters: none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunPendingParams {}

/// The invocation a pending run would dispatch, prepared from current state. The executable and
/// the argument list carry sensitive inputs' values, which only the app receives; no environment
/// value appears. `Debug` withholds the executable and the arguments.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingInvocation {
    pub runner: Runner,
    pub executable: String,
    pub argv: Vec<String>,
    pub cwd: String,
    pub environment: Vec<ResolvedEnv>,
    pub profiles: Vec<ProfileUse>,
    pub timeout_seconds: u64,
}

impl std::fmt::Debug for PendingInvocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingInvocation")
            .field("runner", &self.runner)
            .field("executable", &"withheld")
            .field("argv", &format_args!("{} withheld", self.argv.len()))
            .field("cwd", &self.cwd)
            .field("environment", &self.environment)
            .field("profiles", &self.profiles)
            .field("timeout_seconds", &self.timeout_seconds)
            .finish()
    }
}

/// The principal that requested a pending run, by the name its enrollment gave it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requester {
    pub principal_id: PrincipalId,
    pub name: String,
}

/// The flow-run caller that requested a pending step run, which no principal requests: the flow
/// run whose step it is, the step, and the instance's fan-out items, as `run.status` names them
/// in `parent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepRequester {
    pub flow_run_id: RunId,
    pub step: String,
    pub items: Vec<u16>,
}

/// Who asked for a pending run: a principal, or for a flow's step run, the flow run whose step it
/// is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PendingRequester {
    Principal(Requester),
    Step(StepRequester),
}

impl PendingRequester {
    /// The principal that requested the run; none for a step run.
    pub fn principal(&self) -> Option<&Requester> {
        match self {
            Self::Principal(requester) => Some(requester),
            Self::Step(_) => None,
        }
    }
}

string_enum! {
    /// The runner of a flow's own run, which starts no process.
    pub enum FlowRunner {
        Flow = "flow",
    }
}

/// A child a flow's approval pins, as a flow's prepared invocation names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedChild {
    pub command_id: CommandId,
    pub executable_digest: Revision,
    pub generation: u64,
}

/// What a flow's own pending run would dispatch: the children it pins and its deadline. It runs
/// no process, so it has no executable, argument list, working directory, environment or
/// profiles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingFlowInvocation {
    pub runner: FlowRunner,
    pub children: Vec<PinnedChild>,
    pub timeout_seconds: u64,
}

/// What a pending run would dispatch: the process of a run of a command or of a step run, or a
/// flow's own run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PendingDispatch {
    Process(PendingInvocation),
    Flow(PendingFlowInvocation),
}

impl PendingDispatch {
    /// The process the run would start; none for a flow's own run.
    pub fn process(&self) -> Option<&PendingInvocation> {
        match self {
            Self::Process(invocation) => Some(invocation),
            Self::Flow(_) => None,
        }
    }
}

/// A run waiting for the person's answer. `target` is the `policy` area's target object, or null.
/// `inputs` carries sensitive values, which only the app receives, so `Debug` names the inputs
/// and withholds every value.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingRun {
    pub run_id: RunId,
    pub command: CommandSummary,
    pub requested_by: PendingRequester,
    pub requested_at: Time,
    pub expires_at: Time,
    pub policy: ConfirmationPolicy,
    /// The run setting the confirmation is answered under: a `touch_id` run's confirmation
    /// carries presence, an `automatic` one's none (`spec/policy/decisions.md`, `run.pending`).
    pub run_setting: overcoil_format::RunSetting,
    pub inputs: Inputs,
    pub invocation: PendingDispatch,
    pub target: Option<Map<String, Value>>,
    pub invocation_fingerprint: String,
}

impl std::fmt::Debug for PendingRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingRun")
            .field("run_id", &self.run_id)
            .field("command", &self.command)
            .field("requested_by", &self.requested_by)
            .field("requested_at", &self.requested_at)
            .field("expires_at", &self.expires_at)
            .field("policy", &self.policy)
            .field("run_setting", &self.run_setting)
            .field("inputs", &self.inputs.keys().collect::<Vec<_>>())
            .field("invocation", &self.invocation)
            .field("target", &self.target)
            .field("invocation_fingerprint", &self.invocation_fingerprint)
            .finish()
    }
}

/// `run.pending` result: every pending run, oldest request first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunPendingResult {
    pub runs: Vec<PendingRun>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_step_run_and_a_pending_flow_read_as_their_own_shapes() {
        let step: PendingRequester = serde_json::from_value(serde_json::json!({
            "flow_run_id": "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
            "step": "publish",
            "items": [],
        }))
        .unwrap();
        assert_eq!(step.principal(), None);
        let principal: PendingRequester = serde_json::from_value(serde_json::json!({
            "principal_id": "prn_01j8x3m0a2b4c6d8e0f2g4h6j8",
            "name": "cli",
        }))
        .unwrap();
        assert_eq!(principal.principal().map(|p| p.name.as_str()), Some("cli"));

        let flow: PendingDispatch = serde_json::from_value(serde_json::json!({
            "runner": "flow",
            "children": [{
                "command_id": "cmd_01j8x4a0b2c4d6e8f0g2h4j6k8",
                "executable_digest": "0".repeat(64),
                "generation": 1,
            }],
            "timeout_seconds": 7200,
        }))
        .unwrap();
        assert_eq!(flow.process(), None);
        let process: PendingDispatch = serde_json::from_value(serde_json::json!({
            "runner": "argv",
            "executable": "/usr/bin/printf",
            "argv": ["printf"],
            "cwd": "/Users/example",
            "environment": [],
            "profiles": [],
            "timeout_seconds": 60,
        }))
        .unwrap();
        assert_eq!(process.process().map(|p| p.timeout_seconds), Some(60));
        // A process invocation that also names children is neither shape.
        assert!(
            serde_json::from_value::<PendingDispatch>(serde_json::json!({
                "runner": "argv",
                "executable": "/usr/bin/printf",
                "argv": [],
                "cwd": "/Users/example",
                "environment": [],
                "profiles": [],
                "timeout_seconds": 60,
                "children": [],
            }))
            .is_err()
        );
    }

    #[test]
    fn a_secret_value_is_withheld_from_debug() {
        let params = DecisionSecretSetParams {
            slot: "fake_slot".to_owned(),
            value: "fake-secret-debug-6c1".to_owned(),
            presence: None,
        };
        let debug = format!("{params:?}");
        assert!(debug.contains("fake_slot"), "{debug}");
        assert!(!debug.contains("fake-secret-debug-6c1"), "{debug}");
    }

    #[test]
    fn the_operation_names_have_the_envelope_shape_and_the_params_are_strict() {
        for op in HUMAN_DECISIONS {
            let parts: Vec<&str> = op.split('.').collect();
            assert_eq!(parts.len(), 2, "{op}");
            assert!(parts.iter().all(|part| {
                part.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
                    && part.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            }));
        }
        let params: DecisionRejectParams = serde_json::from_value(serde_json::json!({
            "command_id": "3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b",
            "note": "Print two words."
        }))
        .unwrap();
        assert_eq!(params.note, "Print two words.");
        assert!(
            serde_json::from_value::<DecisionRejectParams>(serde_json::json!({
                "command_id": "3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b",
                "note": "x",
                "extra": 1
            }))
            .is_err()
        );
        let admit: DecisionAdmitParams = serde_json::from_value(serde_json::json!({
            "decision": {
                "command_id": "3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b",
                "executable_digest": "0".repeat(64),
                "schema_digest": "0".repeat(64),
                "policy": "allow_scoped",
                "scope": {"kind": "any_valid"},
                "target": null,
                "profiles": [],
                "secret_grants": []
            },
            "presence": null
        }))
        .unwrap();
        assert_eq!(admit.decision.policy, RunPolicy::AllowScoped);
        assert_eq!(admit.presence, None);
    }

    #[test]
    fn a_challenge_names_its_decision_in_one_member() {
        let delete = ProfileDeleteDecision {
            name: "tools".to_owned(),
            revision: 2,
        };
        let params = DecisionChallengeParams::profile_delete(delete.clone());
        assert_eq!(
            serde_json::to_value(&params).unwrap(),
            serde_json::json!({"profile_delete": {"name": "tools", "revision": 2}})
        );
        let read: DecisionChallengeParams = serde_json::from_value(serde_json::json!({
            "profile_save": {
                "name": "tools",
                "base_revision": null,
                "profile": {"overcoil_profile": 1, "path_prepend": [], "pass": [], "set": {}}
            }
        }))
        .unwrap();
        assert_eq!(read.decision, None);
        assert_eq!(
            read.profile_save.map(|save| save.base_revision),
            Some(None::<u64>)
        );
        assert!(
            serde_json::from_value::<DecisionChallengeParams>(serde_json::json!({
                "profile_delete": {"name": "tools", "revision": 2},
                "extra": 1
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<DecisionProfileDeleteParams>(serde_json::json!({
                "decision": {"name": "tools"},
                "presence": null
            }))
            .is_err()
        );
    }

    #[test]
    fn a_schedule_decision_is_tagged_by_kind_and_strict() {
        assert_eq!(
            serde_json::to_value(ScheduleDecision::Pause {
                running_flows: None
            })
            .unwrap(),
            serde_json::json!({"kind": "pause"})
        );
        let decision: ScheduleDecision =
            serde_json::from_value(serde_json::json!({"kind": "pause", "running_flows": "finish"}))
                .unwrap();
        assert_eq!(decision.running_flows(), Some(RunningFlows::Finish));
        assert_eq!(
            serde_json::to_value(&decision).unwrap(),
            serde_json::json!({"kind": "pause", "running_flows": "finish"})
        );
        // Enabling, reconnecting, editing and removing are the approval of a version, so no
        // decision of those kinds reads.
        for refused in [
            serde_json::json!({"kind": "enable", "generation": 1}),
            serde_json::json!({"kind": "enable", "generation": 2, "allow_saved_inputs": true}),
            serde_json::json!({"kind": "reconnect", "generation": 2}),
            serde_json::json!({"kind": "remove"}),
            serde_json::json!({"kind": "remove", "running_flows": "finish"}),
            serde_json::json!({"kind": "edit", "revision": 3, "timing": {"kind": "daily", "times": ["09:00"], "time_zone": "Europe/Belgrade"}, "inputs": {}, "missed": {"policy": "skip"}}),
            serde_json::json!({"kind": "pause", "generation": 1}),
            serde_json::json!({"kind": "pause", "running_flows": "drain"}),
            serde_json::json!({"kind": "resume", "generation": 1, "running_flows": "finish"}),
            serde_json::json!({"kind": "resume", "generation": 2, "allow_saved_inputs": true}),
            serde_json::json!({"kind": "grant", "generation": 1}),
            serde_json::json!({"kind": "resume"}),
        ] {
            assert!(
                serde_json::from_value::<ScheduleDecision>(refused.clone()).is_err(),
                "{refused}"
            );
        }
        let params: DecisionScheduleParams = serde_json::from_value(serde_json::json!({
            "schedule_id": "sch_01j8x3k9m2p4q6r8s0t2v4w6y8",
            "decision": {"kind": "resume", "generation": 2},
            "presence": null
        }))
        .unwrap();
        assert_eq!(
            params.decision,
            ScheduleDecision::Resume {
                generation: Some(2)
            }
        );
        assert_eq!(params.decision.running_flows(), None);
        assert_eq!(
            serde_json::from_value::<ScheduleDecision>(
                serde_json::json!({"kind": "resume", "generation": null})
            )
            .unwrap(),
            ScheduleDecision::Resume { generation: None }
        );
        // presence is required, even when null
        assert!(
            serde_json::from_value::<DecisionScheduleParams>(serde_json::json!({
                "schedule_id": "sch_01j8x3k9m2p4q6r8s0t2v4w6y8",
                "decision": {"kind": "pause"}
            }))
            .is_err()
        );
        let challenge = DecisionChallengeParams::schedule(ScheduleChoice {
            schedule_id: "sch_01j8x3k9m2p4q6r8s0t2v4w6y8".to_owned(),
            decision: ScheduleDecision::Resume {
                generation: Some(1),
            },
        });
        assert_eq!(
            serde_json::to_value(challenge).unwrap(),
            serde_json::json!({"schedule": {
                "schedule_id": "sch_01j8x3k9m2p4q6r8s0t2v4w6y8",
                "decision": {"kind": "resume", "generation": 1}
            }})
        );
    }

    #[test]
    fn a_run_answer_is_strict_and_its_debug_form_carries_no_target_value() {
        let params: DecisionConfirmRunParams = serde_json::from_value(serde_json::json!({
            "run_id": "run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "answer": "confirm",
            "invocation_fingerprint": "0".repeat(64),
            "target": {"kind": "inputs", "values": {"account": "acme-secret-name"}},
            "presence": null
        }))
        .unwrap();
        assert_eq!(params.answer, RunAnswer::Confirm);
        assert_eq!(
            params.target,
            Some(TargetResponse::Inputs {
                values: [("account".to_owned(), "acme-secret-name".to_owned())].into()
            })
        );
        let debug = format!("{params:?}");
        assert!(debug.contains("inputs"), "{debug}");
        assert!(!debug.contains("acme-secret-name"), "{debug}");

        let label: DecisionConfirmRunParams = serde_json::from_value(serde_json::json!({
            "run_id": "run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "answer": "decline",
            "invocation_fingerprint": "0".repeat(64),
            "target": {"kind": "label", "text": "production"},
            "presence": null
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(&label).unwrap()["target"],
            serde_json::json!({"kind": "label", "text": "production"})
        );
        for refused in [
            // target and presence are required, even when null, and presence is only ever null
            serde_json::json!({"run_id": "r", "answer": "confirm", "invocation_fingerprint": "f", "presence": null}),
            serde_json::json!({"run_id": "r", "answer": "confirm", "invocation_fingerprint": "f", "target": null}),
            serde_json::json!({"run_id": "r", "answer": "confirm", "invocation_fingerprint": "f", "target": null, "presence": {"presence_assertion": 1}}),
            serde_json::json!({"run_id": "r", "answer": "maybe", "invocation_fingerprint": "f", "target": null, "presence": null}),
            serde_json::json!({"run_id": "r", "answer": "confirm", "invocation_fingerprint": "f", "target": {"kind": "label", "text": "x", "extra": 1}, "presence": null}),
            serde_json::json!({"run_id": "r", "answer": "confirm", "invocation_fingerprint": "f", "target": null, "presence": null, "extra": 1}),
        ] {
            assert!(
                serde_json::from_value::<DecisionConfirmRunParams>(refused.clone()).is_err(),
                "{refused}"
            );
        }
        assert!(serde_json::from_value::<RunPendingParams>(serde_json::json!({"x": 1})).is_err());
        // One settings line: the member names its value's type, and nothing else rides along.
        let change: SettingChange = serde_json::from_value(
            serde_json::json!({"member": "fix_failed_runs.ask_each_time", "value": true}),
        )
        .unwrap();
        assert_eq!(change, SettingChange::AskEachTime(true));
        assert_eq!(change.member(), "fix_failed_runs.ask_each_time");
        assert_eq!(change.value_text(), "true");
        for refused in [
            serde_json::json!({"member": "appearance", "value": true}),
            serde_json::json!({"member": "agent.terminal", "value": "kitty"}),
            serde_json::json!({"member": "appearance", "value": "dark", "presence": null}),
        ] {
            assert!(
                serde_json::from_value::<SettingChange>(refused.clone()).is_err(),
                "{refused}"
            );
        }
        assert!(APPROVAL_ONLY.iter().all(|op| {
            HUMAN_DECISIONS.contains(op)
                || PENDING_READS.contains(op)
                || *op == ADMISSION_FORECAST
                || *op == SETTINGS_SET
        }));
        assert_eq!(
            APPROVAL_ONLY.len(),
            HUMAN_DECISIONS.len() + PENDING_READS.len() + 2
        );
    }

    #[test]
    fn enrollment_decisions_are_strict_and_a_challenge_can_name_one() {
        let decision = EnrollmentDecision {
            enrollment_id: "enr_01j8x3m0a2b4c6d8e0f2g4h6j8".to_owned(),
            name: "claude-code".to_owned(),
            capabilities: vec![Capability::CatalogueRead, Capability::RunsRequest],
            writable_roots: Vec::new(),
            grants: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(DecisionChallengeParams::enroll_client(decision.clone())).unwrap(),
            serde_json::json!({"enroll_client": {
                "enrollment_id": "enr_01j8x3m0a2b4c6d8e0f2g4h6j8",
                "name": "claude-code",
                "capabilities": ["catalogue.read", "runs.request"],
                "writable_roots": []
            }})
        );
        let params: DecisionEnrollClientParams = serde_json::from_value(serde_json::json!({
            "decision": serde_json::to_value(&decision).unwrap(),
            "presence": null
        }))
        .unwrap();
        assert_eq!(params.decision, decision);
        for refused in [
            // presence is required, even when null
            serde_json::json!({"decision": serde_json::to_value(&decision).unwrap()}),
            serde_json::json!({"decision": {"enrollment_id": "e", "name": "n", "capabilities": ["root.admin"], "writable_roots": []}, "presence": null}),
            serde_json::json!({"decision": {"enrollment_id": "e", "name": "n", "capabilities": [], "writable_roots": [], "kind": "cli"}, "presence": null}),
        ] {
            assert!(
                serde_json::from_value::<DecisionEnrollClientParams>(refused.clone()).is_err(),
                "{refused}"
            );
        }
        // The assertion the settings file may ask for is optional, null or absent otherwise.
        let unasked: DecisionRevokeClientParams =
            serde_json::from_value(serde_json::json!({"principal_id": "p", "presence": null}))
                .unwrap();
        assert_eq!(unasked.presence, None);
        let revoke: DecisionRevokeClientParams =
            serde_json::from_value(serde_json::json!({"principal_id": "p"})).unwrap();
        assert_eq!(revoke.running_flows, None);
        let finish: DecisionRevokeClientParams = serde_json::from_value(
            serde_json::json!({"principal_id": "p", "running_flows": "finish"}),
        )
        .unwrap();
        assert_eq!(finish.running_flows, Some(RunningFlows::Finish));
        assert!(
            serde_json::from_value::<DecisionRevokeClientParams>(
                serde_json::json!({"principal_id": "p", "running_flows": "keep"})
            )
            .is_err()
        );
        let rejected: DecisionRejectClientParams =
            serde_json::from_value(serde_json::json!({"enrollment_id": "e", "note": "no"}))
                .unwrap();
        assert_eq!(rejected.note.as_deref(), Some("no"));
        let bare: DecisionRejectClientParams =
            serde_json::from_value(serde_json::json!({"enrollment_id": "e"})).unwrap();
        assert_eq!(bare.note, None);
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            serde_json::json!({"enrollment_id": "e"})
        );
        assert!(
            serde_json::from_value::<DecisionRejectClientParams>(
                serde_json::json!({"enrollment_id": "e", "reason": "no"})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<ClientPendingParams>(serde_json::json!({"x": 1})).is_err()
        );
    }

    #[test]
    fn capability_decisions_are_strict_and_a_withdrawal_carries_presence_only_when_asked() {
        let decision = CapabilityDecision {
            principal_id: "prn_01j8x3m0a2b4c6d8e0f2g4h6j8".to_owned(),
            capability: Capability::RunsObserveScheduled,
        };
        assert_eq!(
            serde_json::to_value(DecisionChallengeParams::grant_capability(decision.clone()))
                .unwrap(),
            serde_json::json!({"grant_capability": {
                "principal_id": "prn_01j8x3m0a2b4c6d8e0f2g4h6j8",
                "capability": "runs.observe_scheduled"
            }})
        );
        let params: DecisionGrantCapabilityParams = serde_json::from_value(serde_json::json!({
            "decision": serde_json::to_value(&decision).unwrap(),
            "presence": null
        }))
        .unwrap();
        assert_eq!(params.decision, decision);
        for refused in [
            // presence is required, even when null
            serde_json::json!({"decision": serde_json::to_value(&decision).unwrap()}),
            serde_json::json!({"decision": {"principal_id": "p", "capability": "root.admin"}, "presence": null}),
            serde_json::json!({"decision": {"principal_id": "p", "capability": "runs.observe_scheduled", "kind": "mcp"}, "presence": null}),
        ] {
            assert!(
                serde_json::from_value::<DecisionGrantCapabilityParams>(refused.clone()).is_err(),
                "{refused}"
            );
        }
        let withdrawal: DecisionWithdrawCapabilityParams = serde_json::from_value(
            serde_json::json!({"principal_id": "p", "capability": "runs.observe_scheduled"}),
        )
        .unwrap();
        assert_eq!(withdrawal.capability, Capability::RunsObserveScheduled);
        let unasked: DecisionWithdrawCapabilityParams = serde_json::from_value(serde_json::json!({
            "principal_id": "p",
            "capability": "runs.observe_scheduled",
            "presence": null
        }))
        .unwrap();
        assert_eq!(unasked.presence, None);
    }

    #[test]
    fn a_pending_runs_debug_form_withholds_every_input_value() {
        let run: PendingRun = serde_json::from_value(serde_json::json!({
            "run_id": "run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "command": {"id": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", "root": "work", "name": "deploy", "title": "Deploy"},
            "requested_by": {"principal_id": "prn_01j8x3m0a2b4c6d8e0f2g4h6j8", "name": "cli"},
            "requested_at": "2026-03-02T10:00:00Z",
            "expires_at": "2026-03-02T10:05:00Z",
            "policy": "confirm",
            "run_setting": "touch_id",
            "inputs": {"token": "s3cr3t-value"},
            "invocation": {
                "runner": "argv",
                "executable": "/opt/s3cr3t-value/bin/tool",
                "argv": ["tool", "s3cr3t-value"],
                "cwd": "/tmp",
                "environment": [],
                "profiles": [],
                "timeout_seconds": 10
            },
            "target": null,
            "invocation_fingerprint": "0".repeat(64)
        }))
        .unwrap();
        let debug = format!("{run:?}");
        assert!(debug.contains("token"), "{debug}");
        assert!(!debug.contains("s3cr3t-value"), "{debug}");
    }
}

/// The limits of one retention scope (`spec/policy/decisions.md`, Retention): the global one when
/// `command_id` is none. Each limit is none to leave the default or the global value in force.
/// Members are declared in the byte order of their names, the order a record serializes in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionChoice {
    pub artifact_budget_bytes: Option<u64>,
    pub artifact_max_age_ms: Option<u64>,
    pub command_id: Option<CommandId>,
    pub metadata_only: bool,
    pub run_max_age_ms: Option<u64>,
    pub run_max_count: Option<u64>,
    pub run_max_output_bytes: Option<u64>,
}

/// `decision.retention` parameters: the limits of one scope and the presence assertion every
/// change to how long run history is kept carries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRetentionParams {
    pub decision: RetentionChoice,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
    /// The client's request this decision answers, by the ID `request.create` gave it; not the
    /// envelope's `request_id`, which no decision carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// `decision.retention` result: the appended `retention_settings` record's place in the chain,
/// and the values it recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionRetentionResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub settings: RetentionChoice,
}

string_enum! {
    /// What a person does to an artifact.
    pub enum ArtifactAction {
        Delete = "delete",
        Protect = "protect",
    }
}

/// `decision.artifact` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionArtifactParams {
    pub run_id: RunId,
    pub name: String,
    pub action: ArtifactAction,
    /// The client's request this decision answers, by the ID `request.create` gave it; not the
    /// envelope's `request_id`, which no decision carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// What a person decides about an artifact, as a client's request holds it: `decision.artifact`'s
/// parameters without `request_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactDecision {
    pub run_id: RunId,
    pub name: String,
    pub action: ArtifactAction,
}

/// `decision.artifact` result: the artifact as `artifact.list` lists it afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionArtifactResult {
    pub run_id: RunId,
    pub artifact: crate::ops::ArtifactEntry,
    pub recorded_at: Time,
}

/// `decision.state_reset` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionStateResetParams {
    pub command_id: CommandId,
    /// The client's request this decision answers, by the ID `request.create` gave it; not the
    /// envelope's `request_id`, which no decision carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// The command whose routine state the person empties, as a client's request holds it:
/// `decision.state_reset`'s parameters without `request_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateResetDecision {
    pub command_id: CommandId,
}

/// `decision.state_reset` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionStateResetResult {
    pub command_id: CommandId,
    pub reset_at: Time,
    pub backed_up: bool,
}

/// A folder the person registers as a root: its name, its absolute path, and whether the
/// runtime creates it when it is absent. The challenge and the decision carry the same one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootDecision {
    pub name: String,
    pub path: String,
    pub create: bool,
}

/// `decision.register_root` parameters: the root ID the challenge's payload named, the root,
/// whether the shipped example is written into it, and the presence assertion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRegisterRootParams {
    pub root_id: RootId,
    pub decision: RootDecision,
    pub example: bool,
    /// Whether the settings file is written with its defaults when none exists.
    #[serde(default)]
    pub settings_file: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
    /// The client's request this decision answers, by the ID `request.create` gave it; not the
    /// envelope's `request_id`, which no decision carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// `decision.register_root` result: the appended record's place in the chain, the root as
/// `root.list` lists it, whether the folder was created, and the example file written, by its
/// path inside the root, when one was, and the settings file written, by its absolute path, when
/// the decision wrote one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionRegisterRootResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub root: crate::ops::RootEntry,
    pub created: bool,
    pub example: Option<String>,
    /// An earlier release's runtime, which wrote no settings file, leaves it out.
    #[serde(default)]
    pub settings_file: Option<String>,
    pub decision_fingerprint: String,
}

/// Reads a member whose one value is true: leaving it out is how it says anything else.
fn only_true<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    if bool::deserialize(deserializer)? {
        Ok(true)
    } else {
        Err(serde::de::Error::custom("the member is true or absent"))
    }
}

/// What first-run setup decides under one presence assertion (`spec/policy/decisions.md`,
/// `decision.setup`): the first folder's registration under the root ID a `register_root`
/// challenge drew, and the enrollments the app began for the tools the person chose, in the
/// order they are appended. An enrollment's writable roots may name that root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupDecision {
    /// True when the person turned off running low-risk commands without asking, which records
    /// `approval.needed_when.access` as true ahead of the folder (`spec/policy/eligibility.md`,
    /// the setting and setup); absent when it stayed on, and never false.
    #[serde(
        default,
        deserialize_with = "only_true",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub ask_for_access: bool,
    pub root_id: RootId,
    pub register_root: RootDecision,
    pub enrollments: Vec<EnrollmentDecision>,
}

/// `decision.setup` parameters: the decision, whether the shipped example and the settings file
/// are written, as `decision.register_root` writes them, and the one presence assertion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionSetupParams {
    pub decision: SetupDecision,
    pub example: bool,
    #[serde(default)]
    pub settings_file: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub presence: Option<PresenceAssertion>,
}

/// `decision.setup` result: the root registration's place in the chain, the root as `root.list`
/// lists it, whether the folder was created, the example and the settings file written, the
/// principals the clients now authenticate as, in the decision's order, and the fingerprint of
/// every record it appended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionSetupResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub root: crate::ops::RootEntry,
    pub created: bool,
    pub example: Option<String>,
    pub settings_file: Option<String>,
    pub principals: Vec<Principal>,
    pub decision_fingerprint: String,
}

/// `decision.remove_root` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRemoveRootParams {
    pub root_id: RootId,
    /// The assertion `presence.also_ask_for` asks for when it lists `remove_folder`; absent or
    /// null otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence: Option<PresenceAssertion>,
}

/// A folder Overcoil stops reading, as a challenge's `remove_root` member names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveRootDecision {
    pub root_id: RootId,
}

/// `decision.remove_root` result: the revocation's place in the chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionRemoveRootResult {
    pub seq: u64,
    pub recorded_at: Time,
    pub root_id: RootId,
}

/// `decision.request_notifications` parameters: none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRequestNotificationsParams {}

/// `decision.request_notifications` result: where the helper's notification settings stand
/// after the request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionRequestNotificationsResult {
    pub notifications: crate::ops::Notifications,
}

/// `decision.skip_cleanup` parameters: the flow's run the person stops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionSkipCleanupParams {
    pub run_id: RunId,
    /// The assertion `presence.also_ask_for` asks for when it lists `skip_cleanup`; absent or
    /// null otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence: Option<PresenceAssertion>,
}

/// A flow stopped with its clean-up steps skipped, as a challenge's `skip_cleanup` member names
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkipCleanupDecision {
    pub run_id: RunId,
}

/// `decision.skip_cleanup` result: whether the decision requested the flow's cancellation or
/// found it requested already, never `not_needed`, the clean-up steps it settled skipped in
/// written order, and when the person decided.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionSkipCleanupResult {
    pub run_id: RunId,
    pub cancel: crate::ops::CancelOutcome,
    pub skipped: Vec<String>,
    pub decided_at: Time,
}

string_enum! {
    /// The person's answer to a waiting step: open it, which requests its run and asks for its
    /// confirmation next, or skip it.
    pub enum WaitAnswer {
        Open = "open",
        Skip = "skip",
    }
}

/// `decision.answer_wait` parameters: the flow's run, the waiting step, the last index of its
/// instance's items path, null for a step that doesn't fan out, the scope's item before it when
/// the path has two, and the answer. It carries presence only when the settings file's
/// `presence.also_ask_for` lists `open_waiting_step` and the answer opens the step: opening
/// raises an ordinary confirmation next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionAnswerWaitParams {
    pub run_id: RunId,
    pub step: String,
    /// Required, and null or an index: `Option::deserialize` keeps an absent member an error.
    #[serde(deserialize_with = "Option::deserialize")]
    pub item: Option<u16>,
    /// Optional: absent reads as null.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_item: Option<u16>,
    pub answer: WaitAnswer,
    /// The assertion `presence.also_ask_for` asks for when it lists `open_waiting_step` and the
    /// answer opens the step; absent or null otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence: Option<PresenceAssertion>,
}

/// A waiting step answered, as a challenge's `answer_wait` member names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerWaitDecision {
    pub run_id: RunId,
    pub step: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub item: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_item: Option<u16>,
    pub answer: WaitAnswer,
}

/// `decision.answer_wait` result: the step run opening requested, which waits for its
/// confirmation, null for a skip, and when the person answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionAnswerWaitResult {
    pub run_id: RunId,
    pub step: String,
    pub item: Option<u16>,
    /// Absent when the decision named no scope item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_item: Option<u16>,
    pub answer: WaitAnswer,
    pub step_run_id: Option<RunId>,
    pub answered_at: Time,
}

/// `decision.take_offer` parameters: the offer, and the string form of each sensitive input it
/// holds as a commitment, entered again by the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionTakeOfferParams {
    pub offer_id: String,
    pub sensitive_inputs: std::collections::BTreeMap<String, String>,
    /// The assertion `presence.also_ask_for` asks for when it lists `take_offer`; absent or null
    /// otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence: Option<PresenceAssertion>,
}

/// An offer taken, as a challenge's `take_offer` member names it: by its ID alone, so no
/// sensitive input reaches a challenge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakeOfferChoice {
    pub offer_id: String,
}

/// `decision.take_offer` result: the offer, the run requested from it, the run's state after
/// the request, and when the offer was taken.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionTakeOfferResult {
    pub offer_id: String,
    pub run_id: RunId,
    pub state: RunState,
    pub taken_at: Time,
}

/// `decision.dismiss_offer` parameters: the offer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionDismissOfferParams {
    pub offer_id: String,
}

/// `decision.dismiss_offer` result: the offer, and when it was dismissed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionDismissOfferResult {
    pub offer_id: String,
    pub dismissed_at: Time,
}

/// `decision.drain` parameters: none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionDrainParams {}

/// `decision.drain` result: since when the runtime takes no runs, and the runs it still holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionDrainResult {
    pub draining_since: Time,
    pub running: u64,
    pub queued: u64,
}

/// `decision.undrain` parameters: none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionUndrainParams {}

/// `decision.undrain` result: whether the runtime was draining when the decision came.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionUndrainResult {
    pub draining: bool,
}

string_enum! {
    /// How an updater check, or the update the app started, ended
    /// (`spec/scheduling/auto-update.md`).
    pub enum UpdateOutcome {
        UpToDate = "up_to_date",
        Staged = "staged",
        DiskFull = "disk_full",
        NetworkUnreachable = "network_unreachable",
        ReleaseKeyMissing = "release_key_missing",
        TagNotSigned = "tag_not_signed",
        TagInconsistent = "tag_inconsistent",
        TagMissingHash = "tag_missing_hash",
        DownloadFailed = "download_failed",
        HashMismatch = "hash_mismatch",
        StageFailed = "stage_failed",
        VerificationFailed = "verification_failed",
        TimedOut = "timed_out",
        ScriptFailed = "script_failed",
        NotStarted = "not_started",
        InstallFailed = "install_failed",
        InstallRolledBack = "install_rolled_back",
    }
}

impl UpdateOutcome {
    /// Whether the outcome is a failure the app shows as a Needs you row; `up_to_date` and
    /// `staged` aren't.
    pub fn is_failure(self) -> bool {
        !matches!(self, Self::UpToDate | Self::Staged)
    }
}

/// `decision.check_for_update` parameters: `opened` when the app sends it as it opens, rather
/// than for the person's `--check-for-update`; left out, the person's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionCheckForUpdateParams {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opened: bool,
}

string_enum! {
    /// Why `decision.check_for_update` started no check. `install_failure` and
    /// `checked_recently` answer only a check the app's opening asks for.
    pub enum CheckRefusal {
        AutoUpdateOff = "auto_update_off",
        NotInstalled = "not_installed",
        Draining = "draining",
        Checking = "checking",
        InstallFailure = "install_failure",
        CheckedRecently = "checked_recently",
    }
}

/// `decision.check_for_update` result: whether a check starts, and otherwise why not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionCheckForUpdateResult {
    pub started: bool,
    pub refused: Option<CheckRefusal>,
}

/// `update.status` parameters: none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateStatusParams {}

/// A built release waiting for the app to install it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StagedRelease {
    pub version: String,
    /// The staged `Overcoil.app`'s absolute path.
    pub app: String,
}

/// When the last check ended and how.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateCheck {
    pub at: Time,
    pub outcome: UpdateOutcome,
}

/// The updater's failure, which the app shows as one Needs you row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateFailure {
    pub reason: UpdateOutcome,
    pub version: Option<String>,
    pub at: Time,
}

/// `update.status` result (`spec/policy/decisions.md`, `update.status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateStatusResult {
    /// The settings file's `auto_update` in force on the chain.
    pub auto_update: bool,
    pub staged: Option<StagedRelease>,
    pub last_check: Option<UpdateCheck>,
    pub failure: Option<UpdateFailure>,
    pub next_check_at: Option<Time>,
}

/// One line of the settings file the app changes, `settings.set`'s parameters and its result
/// (`spec/policy/decisions.md`, preferences): the member and its new value, from the members the
/// app's own controls write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "member", content = "value", deny_unknown_fields)]
pub enum SettingChange {
    /// The menu's Appearance switch.
    #[serde(rename = "appearance")]
    Appearance(Appearance),
    /// Setup's first agent connected, and a pick in setup's agent menu or Fix with's menu.
    #[serde(rename = "agent.use")]
    AgentUse(AgentName),
    /// A pick in setup's agent menu or Fix with's menu.
    #[serde(rename = "agent.open_in")]
    AgentOpenIn(AgentOpenIn),
    /// Fix with's "Ask me each time".
    #[serde(rename = "fix_failed_runs.ask_each_time")]
    AskEachTime(bool),
    /// Setup's "Keep Overcoil up to date". The line is a safety value: off applies on save, and
    /// on over a recorded off waits for the person's Touch ID (`spec/storage/settings-file.md`).
    #[serde(rename = "auto_update")]
    AutoUpdate(bool),
    /// Setup's "Run low-risk commands without asking" once a folder is registered, turned the
    /// other way: true asks before low-risk work uses a saved secret, a profile or a protected
    /// location. A safety value too: true applies on save, and false over a recorded true waits
    /// for the person's Touch ID.
    #[serde(rename = "approval.needed_when.access")]
    AskForAccess(bool),
}

impl SettingChange {
    /// The member's dotted name, as the settings file and `settings_problem` name it.
    pub fn member(self) -> &'static str {
        match self {
            Self::Appearance(_) => "appearance",
            Self::AgentUse(_) => "agent.use",
            Self::AgentOpenIn(_) => "agent.open_in",
            Self::AskEachTime(_) => "fix_failed_runs.ask_each_time",
            Self::AutoUpdate(_) => "auto_update",
            Self::AskForAccess(_) => "approval.needed_when.access",
        }
    }

    /// The value as the settings file writes it.
    pub fn value_text(self) -> &'static str {
        match self {
            Self::Appearance(value) => value.as_str(),
            Self::AgentUse(value) => value.as_str(),
            Self::AgentOpenIn(value) => value.as_str(),
            Self::AskEachTime(value) | Self::AutoUpdate(value) | Self::AskForAccess(value) => {
                if value {
                    "true"
                } else {
                    "false"
                }
            }
        }
    }
}

/// `settings.set` parameters.
pub type SettingsSetParams = SettingChange;

/// `settings.set` result: the line as the file now holds it.
pub type SettingsSetResult = SettingChange;

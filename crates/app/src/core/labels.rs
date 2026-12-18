//! The display-label-to-identifier mappings `spec/design/core-screens.md` states: a command's
//! state, a run's two outcomes, the run policies, a schedule's states, the texts of a lockdown's
//! causes and a recovery's resolutions, what each capability lets a client do, in the words of
//! `spec/protocol/principals.md`, and the name each client goes by. The identifier is the
//! contract; the label is what a surface shows.

use overcoil_protocol::decisions::RecoveryResolution;
use overcoil_protocol::ops::{
    Capability, CatalogueState, CommandCore, LockdownCause, ResultFileState, ReviewState,
    RunPolicy, RunState, TaskOutcome, TaskStatus,
};
use overcoil_protocol::scheduling::ScheduleState;

use super::state::Tone;
use super::strings;

/// The reserved name of the app principal (`spec/protocol/principals.md`, principals).
pub const APP_NAME: &str = "app";
/// The name the command-line tool enrolls under by default (`spec/protocol/principals.md`,
/// credential file).
pub const CLI_NAME: &str = "cli";
/// The name `overcoil mcp` enrolls under by default (`spec/protocol/principals.md`, credential
/// file).
pub const MCP_NAME: &str = "mcp";
/// The enrollment name of a Stream Deck client (`spec/protocol/principals.md`).
pub const STREAM_DECK_NAME: &str = "stream-deck";

/// The name a client goes by in the line that says who asked: "Terminal asked" for the
/// command-line tool's default client, else its name on every other screen.
pub fn asker_label(name: &str) -> String {
    match name {
        CLI_NAME => strings::CLIENT_CLI_ASKER.to_owned(),
        _ => client_label(name),
    }
}

/// The name a client goes by on every screen (`spec/design/core-screens.md`, client names): the
/// host's name for an agent host's client, Raycast for the name its shims select, the words for
/// the command-line tool's two default names, else the enrollment name the client or the person
/// chose. An enrollment name is an identifier; no screen shows one of these four as it is.
pub fn client_label(name: &str) -> String {
    let label = match name {
        super::raycast::RAYCAST_NAME => strings::TAB_RAYCAST,
        CLI_NAME => strings::CLIENT_CLI,
        MCP_NAME => strings::CLIENT_MCP,
        STREAM_DECK_NAME => strings::CLIENT_STREAM_DECK,
        _ => match super::clients::host_of(name) {
            Some(host) => strings::agent_host_label(host),
            None => name,
        },
    };
    label.to_owned()
}

/// A command's state, as the recovery page lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandState {
    Proposed,
    Approved,
    NeedsReview,
    Invalid,
    Conflict,
    Unavailable,
    Disabled,
}

impl CommandState {
    /// The state's label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Proposed => strings::STATE_PROPOSED,
            Self::Approved => strings::STATE_APPROVED,
            Self::NeedsReview => strings::STATE_NEEDS_REVIEW,
            Self::Invalid => strings::STATE_INVALID,
            Self::Conflict => strings::STATE_CONFLICT,
            Self::Unavailable => strings::STATE_UNAVAILABLE,
            Self::Disabled => strings::WORDS_TURNED_OFF,
        }
    }
}

/// The state a catalogue entry shows. The conditions are checked in the order the gates of
/// `spec/policy/gates.json` refuse a run: the definition first, then admission, then the disable
/// record, so an entry that meets several conditions shows the one a run would fail on first.
pub fn state_of(core: &CommandCore) -> CommandState {
    match core.catalogue_state {
        CatalogueState::Unavailable | CatalogueState::Missing => return CommandState::Unavailable,
        CatalogueState::IdentityConflict => return CommandState::Conflict,
        CatalogueState::Invalid | CatalogueState::UnsupportedVersion => {
            return CommandState::Invalid;
        }
        CatalogueState::Valid => {}
    }
    match core.review_state {
        Some(ReviewState::Approved) => {}
        Some(ReviewState::NeedsReview) => return CommandState::NeedsReview,
        Some(ReviewState::Proposed | ReviewState::Rejected | ReviewState::Archived) | None => {
            return CommandState::Proposed;
        }
    }
    if core.disabled {
        CommandState::Disabled
    } else {
        CommandState::Approved
    }
}

/// The words a surface says a command's state in
/// (`spec/design/core-screens.md`, command states): Proposed is "New", Invalid "Has errors",
/// Conflict "Duplicate", Unavailable "<folder> is offline" or "File missing", Disabled "Turned
/// off", and an archived command "Archived".
pub fn state_words(core: &CommandCore) -> String {
    if core.review_state == Some(ReviewState::Archived)
        && core.catalogue_state == CatalogueState::Missing
    {
        return strings::WORDS_ARCHIVED.to_owned();
    }
    match state_of(core) {
        CommandState::Proposed => strings::WORDS_NEW.to_owned(),
        CommandState::Approved => strings::WORDS_APPROVED.to_owned(),
        CommandState::NeedsReview => strings::WORDS_NEEDS_REVIEW.to_owned(),
        CommandState::Invalid => strings::WORDS_HAS_ERRORS.to_owned(),
        CommandState::Conflict => strings::WORDS_DUPLICATE.to_owned(),
        CommandState::Unavailable if core.catalogue_state == CatalogueState::Unavailable => {
            strings::folder_offline(&core.root)
        }
        CommandState::Unavailable => strings::WORDS_FILE_MISSING.to_owned(),
        CommandState::Disabled => strings::WORDS_TURNED_OFF.to_owned(),
    }
}

/// What Overcoil saw of a run, as a row's word and as the outcome card's, from its state; a
/// rejection the person declined says so on the card.
pub fn run_outcome_words(
    state: RunState,
    rejection_code: Option<&str>,
) -> (&'static str, &'static str) {
    match state {
        RunState::Requested | RunState::Queued | RunState::Starting => (
            strings::OUTCOME_WAITING_TO_START,
            strings::OUTCOME_WAITING_TO_START,
        ),
        RunState::AwaitingConfirmation => (
            strings::OUTCOME_WAITING_FOR_YOU,
            strings::OUTCOME_WAITING_FOR_YOU,
        ),
        RunState::Running => (strings::OUTCOME_RUNNING, strings::OUTCOME_RUNNING),
        RunState::Succeeded => (strings::OUTCOME_FINISHED, strings::OUTCOME_FINISHED),
        RunState::Failed => (strings::OUTCOME_FAILED, strings::OUTCOME_FAILED),
        RunState::Cancelled => (strings::OUTCOME_CANCELLED, strings::OUTCOME_CANCELLED),
        RunState::TimedOut => (strings::OUTCOME_TIMED_OUT, strings::OUTCOME_TIMED_OUT),
        RunState::InterruptedUnknown => {
            (strings::OUTCOME_INTERRUPTED, strings::OUTCOME_INTERRUPTED)
        }
        RunState::Rejected if rejection_code == Some("confirmation_declined") => {
            (strings::OUTCOME_DIDNT_START, strings::OUTCOME_DECLINED)
        }
        RunState::Rejected => (strings::OUTCOME_DIDNT_START, strings::OUTCOME_DIDNT_START),
    }
}

/// Why a run didn't start, in the few words the menu's Recent puts after "didn't start", from
/// its refusal's code and `details.reason` (`spec/design/core-screens.md`, the menu); none for a
/// refusal these words don't name, whose result says why.
pub fn refusal_words(code: &str, reason: Option<&str>) -> Option<&'static str> {
    Some(match code {
        "not_approved" if reason == Some("client_not_allowed") => {
            strings::REFUSED_AGENT_NOT_ALLOWED
        }
        "not_approved" => strings::REFUSED_NEEDS_APPROVAL,
        "command_disabled" => strings::REFUSED_TURNED_OFF,
        "confirmation_declined" => strings::REFUSED_DECLINED,
        "confirmation_expired" => strings::REFUSED_NOT_CONFIRMED,
        "integrity_lockdown" => strings::REFUSED_LOCKDOWN,
        "already_running" => strings::REFUSED_ALREADY_RUNNING,
        "queue_full" => strings::REFUSED_QUEUE_FULL,
        "executable_not_found" => strings::REFUSED_PROGRAM_NOT_FOUND,
        "full_disk_access_missing" => strings::REFUSED_FULL_DISK_ACCESS,
        "volume_unavailable" => strings::REFUSED_DRIVE,
        "secret_unavailable" => strings::REFUSED_SECRET,
        "command_invalid" | "unsupported_format_version" => strings::REFUSED_FILE_INVALID,
        "command_unavailable" => strings::REFUSED_FILE_UNREADABLE,
        "identity_conflict" => strings::REFUSED_DUPLICATE_ID,
        _ => return None,
    })
}

/// Whether asking for a run again could start it while nothing but the person's decision in
/// Overcoil changes: not for a version that waits for approval or a command turned off or a
/// lockdown, which only that decision lifts. A refusal of an agent the person hasn't allowed is
/// one the person's own run never meets, so their Run again could start it.
pub fn refusal_lifts_on_retry(code: &str, reason: Option<&str>) -> bool {
    match code {
        "not_approved" => reason == Some("client_not_allowed"),
        "command_disabled" | "integrity_lockdown" => false,
        _ => true,
    }
}

/// A run's row word and outcome card, with a flow's run that a stop has reached read as
/// "Stopping" in place of "Running" (`spec/design/core-screens.md`, run outcomes).
pub(crate) fn run_words(
    run: &overcoil_protocol::ops::Run,
    rejection_code: Option<&str>,
) -> (&'static str, &'static str) {
    if super::cleanup::stopping(run) {
        return (strings::STOPPING, strings::STOPPING);
    }
    run_outcome_words(run.state, rejection_code)
}

pub fn task_outcome_words(outcome: &TaskOutcome) -> (&'static str, &'static str, Tone) {
    let reported = matches!(
        outcome.result_file,
        ResultFileState::Valid | ResultFileState::Composed
    );
    match (outcome.result_file, outcome.status) {
        (ResultFileState::Invalid, _) => (
            strings::TASK_CARD_UNREADABLE,
            strings::TASK_ROW_UNREADABLE,
            Tone::Neutral,
        ),
        (_, Some(TaskStatus::Complete)) if reported => (
            strings::TASK_CARD_DONE,
            strings::TASK_ROW_DONE,
            Tone::Success,
        ),
        (_, Some(TaskStatus::Incomplete)) if reported => (
            strings::TASK_CARD_INCOMPLETE,
            strings::TASK_ROW_INCOMPLETE,
            Tone::Caution,
        ),
        (_, Some(TaskStatus::Failed)) if reported => (
            strings::TASK_CARD_FAILED,
            strings::TASK_ROW_FAILED,
            Tone::Failure,
        ),
        _ => (
            strings::TASK_CARD_NO_REPORT,
            strings::TASK_ROW_NO_REPORT,
            Tone::Neutral,
        ),
    }
}

/// A schedule state's chip: its label, and the command state whose colors it takes
/// (`spec/design/core-screens.md`, schedules).
pub const fn schedule_chip(state: ScheduleState) -> (CommandState, &'static str) {
    match state {
        ScheduleState::Enabled => (CommandState::Approved, strings::SCHEDULE_ON),
        ScheduleState::Paused => (CommandState::Disabled, strings::SCHEDULE_PAUSED),
        ScheduleState::NeedsReview => (CommandState::NeedsReview, strings::SCHEDULE_NEEDS_REVIEW),
    }
}

/// A run policy as every other place says it.
pub const fn policy_words(policy: RunPolicy) -> &'static str {
    match policy {
        RunPolicy::Confirm => strings::POLICY_WORDS_CONFIRM,
        RunPolicy::ConfirmTarget => strings::POLICY_WORDS_CONFIRM_TARGET,
        RunPolicy::AllowScoped => strings::POLICY_WORDS_ALLOW_SCOPED,
    }
}

/// What a lockdown's cause means, as a title and a sentence (`spec/policy/chain.md`, lockdown).
pub const fn lockdown_cause_text(cause: LockdownCause) -> (&'static str, &'static str) {
    match cause {
        LockdownCause::RecordAltered => (
            strings::RECOVERY_CAUSE_RECORD_ALTERED,
            strings::RECOVERY_DETAIL_RECORD_ALTERED,
        ),
        LockdownCause::ChainBroken => (
            strings::RECOVERY_CAUSE_CHAIN_BROKEN,
            strings::RECOVERY_DETAIL_CHAIN_BROKEN,
        ),
        LockdownCause::HeadBehind => (
            strings::RECOVERY_CAUSE_HEAD_BEHIND,
            strings::RECOVERY_DETAIL_HEAD_BEHIND,
        ),
        LockdownCause::KeyMissing => (
            strings::RECOVERY_CAUSE_KEY_MISSING,
            strings::RECOVERY_DETAIL_KEY_MISSING,
        ),
        LockdownCause::KeyUnreadable => (
            strings::RECOVERY_CAUSE_KEY_UNREADABLE,
            strings::RECOVERY_DETAIL_KEY_UNREADABLE,
        ),
    }
}

/// Why Overcoil stopped, as the recovery page's line ends it.
pub const fn lockdown_because(cause: LockdownCause) -> &'static str {
    match cause {
        LockdownCause::RecordAltered => strings::RECOVERY_BECAUSE_RECORD_ALTERED,
        LockdownCause::ChainBroken => strings::RECOVERY_BECAUSE_CHAIN_BROKEN,
        LockdownCause::HeadBehind => strings::RECOVERY_BECAUSE_HEAD_BEHIND,
        LockdownCause::KeyMissing => strings::RECOVERY_BECAUSE_KEY_MISSING,
        LockdownCause::KeyUnreadable => strings::RECOVERY_BECAUSE_KEY_UNREADABLE,
    }
}

/// A recovery's resolution as a choice's label and what it keeps and withdraws
/// (`spec/policy/chain.md`, recovery). Both withdraw every approval, and each says so.
pub const fn resolution_text(resolution: RecoveryResolution) -> (&'static str, &'static str) {
    match resolution {
        RecoveryResolution::Retrust => {
            (strings::RECOVERY_RETRUST, strings::RECOVERY_RETRUST_DETAIL)
        }
        RecoveryResolution::Reset => (strings::RECOVERY_RESET, strings::RECOVERY_RESET_DETAIL),
    }
}

/// The mark on the resolution to pick when unsure, on re-trusting alone
/// (`spec/design/core-screens.md`, lockdown).
pub const fn resolution_tag(resolution: RecoveryResolution) -> Option<&'static str> {
    match resolution {
        RecoveryResolution::Retrust => Some(strings::RECOVERY_UNSURE),
        RecoveryResolution::Reset => None,
    }
}

/// The presence dialog's reason for a resolution, which names it.
pub const fn resolution_reason(resolution: RecoveryResolution) -> &'static str {
    match resolution {
        RecoveryResolution::Retrust => strings::RECOVERY_RETRUST_REASON,
        RecoveryResolution::Reset => strings::RECOVERY_RESET_REASON,
    }
}

/// A run setting as a review page says it (`spec/design/core-screens.md`, run settings).
pub fn run_setting_review_words(setting: overcoil_format::RunSetting) -> &'static str {
    match setting {
        overcoil_format::RunSetting::Automatic => strings::RUN_SETTING_AUTOMATIC_REVIEW,
        overcoil_format::RunSetting::TouchId => strings::RUN_SETTING_TOUCH_ID_REVIEW,
    }
}

/// A `risk` above `low` as a review page's Risk row says it, and as its notice says the file
/// marks it (`spec/design/core-screens.md`, review); none for `low`, which shows neither.
pub fn risk_review_words(risk: overcoil_format::Risk) -> Option<(&'static str, &'static str)> {
    match risk {
        overcoil_format::Risk::Low => None,
        overcoil_format::Risk::Confirm => {
            Some((strings::RISK_CONFIRM_REVIEW, strings::RISK_CONFIRM_MARKS))
        }
        overcoil_format::Risk::Destructive => Some((
            strings::RISK_DESTRUCTIVE_REVIEW,
            strings::RISK_DESTRUCTIVE_MARKS,
        )),
    }
}

/// What a capability lets a client do, in the sentence a request to connect shows.
pub fn capability_sentence(capability: Capability) -> &'static str {
    match capability {
        Capability::CatalogueRead => strings::CAPABILITY_CATALOGUE_READ,
        Capability::ProposalsWrite => strings::CAPABILITY_PROPOSALS_WRITE,
        Capability::RunsRequest => strings::CAPABILITY_RUNS_REQUEST,
        Capability::RunsWithoutApproval => strings::CAPABILITY_RUNS_WITHOUT_APPROVAL,
        Capability::RunsObserveOwn => strings::CAPABILITY_RUNS_OBSERVE_OWN,
        Capability::RunsObserveScheduled => strings::CAPABILITY_RUNS_OBSERVE_SCHEDULED,
        Capability::RunsObserveAll => strings::CAPABILITY_RUNS_OBSERVE_ALL,
        Capability::RunsCancelOwn => strings::CAPABILITY_RUNS_CANCEL_OWN,
        Capability::RunsCancelAll => strings::CAPABILITY_RUNS_CANCEL_ALL,
        Capability::SchedulesPropose => strings::CAPABILITY_SCHEDULES_PROPOSE,
        Capability::RepairBuild => strings::CAPABILITY_REPAIR_BUILD,
        Capability::RepairReadShared => strings::CAPABILITY_REPAIR_READ_SHARED,
        Capability::RepairReadOwn => strings::CAPABILITY_REPAIR_READ_OWN,
        Capability::RepairReadAll => strings::CAPABILITY_REPAIR_READ_ALL,
        Capability::DiagnosticsRead => strings::CAPABILITY_DIAGNOSTICS_READ,
        Capability::DiagnosticsProbe => strings::CAPABILITY_DIAGNOSTICS_PROBE,
        Capability::ExportsWrite => strings::CAPABILITY_EXPORTS_WRITE,
        Capability::AppOpen => strings::CAPABILITY_APP_OPEN,
        Capability::KeysRecord => strings::CAPABILITY_KEYS_RECORD,
    }
}

/// What a capability lets a client of a kind do: Raycast and Stream Deck, `buttoned`, reach only
/// the commands whose file lists their button, so their `runs.request` says so.
pub fn capability_sentence_for(capability: Capability, buttoned: bool) -> &'static str {
    match capability {
        Capability::RunsRequest if buttoned => strings::CAPABILITY_RUNS_REQUEST_BUTTON,
        other => capability_sentence(other),
    }
}

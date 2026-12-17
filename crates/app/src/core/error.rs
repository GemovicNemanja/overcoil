//! Why an action had no effect. Every variant is a typed outcome a shell can show; none panics.

use std::fmt;

use overcoil_protocol::envelope::ProtocolError;

use crate::client::ClientError;

use super::channel::ChannelError;
use super::strings;

#[derive(Debug, Clone, PartialEq)]
pub enum ActionError {
    /// The action's JSON isn't an action.
    Malformed(String),
    /// The action needs a review screen and none is open.
    NoReviewOpen,
    /// The action needs the recovery and it isn't open.
    NoRecoveryOpen,
    /// The runtime reports no integrity lockdown, so there is nothing to recover from.
    NotInLockdown,
    /// The action needs the page for approving unchanged commands again and none is open.
    NoReapprovalOpen,
    /// No command carries a prior approval, so there is nothing to approve again together.
    NothingToReapprove,
    /// The page lists no command or schedule by that ID.
    NotOfferedAgain(String),
    /// The URL names no item Overcoil opens. The URL is never echoed.
    UnknownItemUrl,
    /// A link's address isn't in the form a link's URL must have, so it isn't opened. The
    /// address is never echoed.
    LinkRefused,
    /// The command list holds no such command.
    UnknownCommand(String),
    /// An input's text isn't a value of its parameter's type. The value is never echoed.
    InvalidInput(String),
    /// The decision requires presence, so it can't be confirmed without authentication.
    PresenceRequired,
    /// The shell reported the person's presence, or its failure, and no decision is waiting
    /// for it: none asked, or its dialog was already answered. Nothing is sent.
    NoPresenceAsked,
    /// The registry the core reads is unusable.
    Registry(String),
    /// The runtime refused or couldn't be reached. The state carries the readable notice too.
    Client(ClientError),
    /// The approval channel refused or couldn't be reached.
    Channel(ChannelError),
    /// The decision can't be built because a fact the admission needs is unknown.
    DecisionIncomplete(String),
    /// No request waiting for the person has that enrollment ID.
    UnknownEnrollment(String),
    /// The action needs the decision window open at a page it acts on.
    NoDecisionOpen,
    /// No page of the decision window waits by that key.
    UnknownDecision(String),
    /// The core knows no home folder to find the settings file in.
    NoSettingsFile,
    /// Pause all, or a row's Pause, with no schedule on to pause.
    NothingToPause,
    /// Resume all, or a row's Resume, with no paused schedule it can resume.
    NothingToResume,
    /// Edit on a schedule that isn't on or paused, or whose timing the core hasn't read.
    ScheduleNotEditable(String),
    /// The action changes the Schedules window's edit panel, and none is open.
    NoScheduleEdit,
    /// Save in the edit panel while its controls make no timing the schedule schema allows.
    TimingIncomplete,
    /// Save in the edit panel while its timing is the schedule's own.
    TimingUnchanged,
    /// The action answers the stop question, and it isn't asking.
    NoStopQuestion,
    /// The action answers the question whether to move this copy to the Applications folder,
    /// and it isn't asking.
    NoMoveQuestion,
    /// Stop on a run that isn't under way, or is stopping already.
    NotStoppable(String),
    /// The action answers the question whether to stop a run, and it isn't asking.
    NoStopRunQuestion,
    /// The action needs a run's result window open.
    NoResultOpen,
    /// Fix with's main part was pressed with no default target to hand the run to.
    NoFixDefault,
    /// The result's run can't be asked for again from its window.
    NotRunnableAgain,
    /// The Commands window's Run is off for the command, for the reason its tooltip gives.
    NotRunnable(String),
    /// The action needs a window's field or question open, or a decision it pressed.
    NoWindowDecision,
    /// The Raycast button can't carry the command, so its switch can't be turned on.
    ButtonRefused(String),
    /// The add row's name is one a command file can't name, so Save can't save under it.
    InvalidSecretName(String),
    /// The root isn't one `root.list` listed.
    UnknownRoot(String),
    /// The action needs a secret's field waiting for its value, and none is.
    NoSecretSheetOpen,
    /// The secret's name or value is empty. The value is never echoed.
    SecretIncomplete,
    /// Connect isn't offered now: Raycast is connected, a `raycast` request waits, the clients
    /// couldn't be read, or a connection is already under way.
    RaycastConnectionNotOffered,
    /// No key could be drawn for the connection; nothing was sent.
    NoKey(String),
    /// The credential file could not be written, so the request was rejected. The reason never
    /// holds the key.
    CredentialNotWritten(String),
    /// The enrollment the app began no longer waits for the person: it expired or was decided
    /// elsewhere. Its credential file was deleted.
    RaycastRequestGone,
    /// Stream Deck's card offers no Connect now: setup isn't at its connect step, the Stream Deck
    /// app isn't on this Mac, or the plugin is connected.
    StreamDeckConnectionNotOffered,
    /// The Stream Deck request the press began no longer waits for the person.
    StreamDeckRequestGone,
    /// No surface offers the plugin's installer now: Stream Deck isn't connected, or it holds the
    /// bundle's plugin.
    StreamDeckInstallNotOffered,
    /// A host card offers nothing to press now: the host is connected, a press of it is under
    /// way, or a request of its name begun elsewhere waits.
    AgentConnectionNotOffered,
    /// The enrollment the app began for a host no longer waits for the person: it expired or was
    /// decided elsewhere. Its credential file was deleted.
    AgentRequestGone,
    /// The action needs the setup window, or a page of it, and it isn't shown.
    NoSetupOpen,
    /// The example isn't in a folder, isn't approved, or has a run on its way.
    ExampleNotReady,
    /// The review's approval is already waiting for Touch ID or on its way.
    ApprovalInProgress,
    /// The flow's graph couldn't be read, so its steps and the children they run aren't known.
    FlowStepsUnread,
    /// The forecast of the flow's approval couldn't be read, so its step grants aren't known.
    ForecastUnread,
    /// A step of the flow has no grant yet.
    StepGrantMissing(String),
    /// A command the flow runs has no approval in force that admits its file, so the flow
    /// can't pin it.
    ChildNotApproved(String),
    /// A command the flow's tap would approve with it failed its saved examples on its file,
    /// and the flow's decision overrides no child's examples.
    ChildExamplesFailing(String),
    /// The decision window lists no such open offer.
    UnknownOffer(String),
    /// The action needs an offer's page and it isn't open.
    NoOfferOpen,
    /// The offer holds no sensitive input of that name.
    UnknownOfferInput(String),
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(reason) => write!(f, "not an action: {reason}"),
            Self::NoReviewOpen => f.write_str("no review is open"),
            Self::NoRecoveryOpen => f.write_str("the recovery is not open"),
            Self::NotInLockdown => f.write_str("the runtime reports no integrity lockdown"),
            Self::NoReapprovalOpen => f.write_str("approving unchanged commands again is not open"),
            Self::NothingToReapprove => {
                f.write_str("no command carries an approval from before the lockdown")
            }
            Self::NotOfferedAgain(id) => write!(f, "{id} is not offered for approval again"),
            Self::UnknownItemUrl => f.write_str("the link names no item Overcoil can open"),
            Self::LinkRefused => f.write_str("the link\u{2019}s address isn\u{2019}t one Overcoil opens"),
            Self::UnknownCommand(command) => write!(f, "no command {command} in the library"),
            Self::InvalidInput(name) => write!(f, "{name} is not a value of its type"),
            Self::PresenceRequired => f.write_str("this decision requires human presence"),
            Self::NoPresenceAsked => f.write_str("no decision is waiting for your presence"),
            Self::Registry(reason) => write!(f, "registry unusable: {reason}"),
            Self::Client(error) => write!(f, "{error}"),
            Self::Channel(error) => write!(f, "{error}"),
            Self::DecisionIncomplete(reason) => write!(f, "cannot build the decision: {reason}"),
            Self::UnknownEnrollment(id) => write!(f, "no request {id} waits for you"),
            Self::NoDecisionOpen => f.write_str("the decision window shows no page this acts on"),
            Self::UnknownDecision(page) => write!(f, "nothing waits in the decision window as {page}"),
            Self::NoSettingsFile => f.write_str("no home folder to find the settings file in"),
            Self::NothingToPause => f.write_str("no schedule is on"),
            Self::NothingToResume => f.write_str("no paused schedule can be resumed"),
            Self::ScheduleNotEditable(id) => write!(f, "the schedule {id} can\u{2019}t be edited"),
            Self::NoScheduleEdit => f.write_str("no schedule is being edited"),
            Self::TimingIncomplete => f.write_str("the edit panel\u{2019}s controls make no timing"),
            Self::TimingUnchanged => f.write_str("the timing is the schedule\u{2019}s own"),
            Self::NoStopQuestion => f.write_str("nothing asks whether the running flows stop"),
            Self::NoMoveQuestion => {
                f.write_str("nothing asks whether to move Overcoil to Applications")
            }
            Self::NotStoppable(run) => write!(f, "run {run} isn\u{2019}t under way, so Stop has nothing to stop"),
            Self::NoStopRunQuestion => f.write_str("nothing asks whether to stop a run"),
            Self::NoResultOpen => f.write_str("no run\u{2019}s result is open"),
            Self::NoFixDefault => f.write_str("Fix with names no default agent to hand the run to"),
            Self::NotRunnableAgain => f.write_str("this run can\u{2019}t be asked for again here"),
            Self::NotRunnable(command) => {
                write!(f, "command {command} can\u{2019}t be run from the Commands window")
            }
            Self::NoWindowDecision => f.write_str("the window has nothing this acts on"),
            Self::InvalidSecretName(name) => {
                write!(f, "{name:?} isn\u{2019}t a name a command file can name")
            }
            Self::UnknownRoot(root) => write!(f, "no folder {root} is registered"),
            Self::ButtonRefused(command) => {
                write!(f, "the Raycast button can\u{2019}t carry command {command}")
            }
            Self::NoSecretSheetOpen => f.write_str("no secret is waiting for its value"),
            Self::SecretIncomplete => f.write_str("the slot needs a name and a value"),
            Self::RaycastConnectionNotOffered => {
                f.write_str("connecting Raycast isn\u{2019}t offered now")
            }
            Self::NoKey(reason) => write!(f, "no key could be drawn: {reason}"),
            Self::CredentialNotWritten(reason) => {
                write!(f, "the credential file could not be written: {reason}")
            }
            Self::RaycastRequestGone => f.write_str("the Raycast request no longer waits for you"),
            Self::StreamDeckConnectionNotOffered => {
                f.write_str("connecting Stream Deck isn\u{2019}t offered now")
            }
            Self::StreamDeckRequestGone => {
                f.write_str("the Stream Deck request no longer waits for you")
            }
            Self::StreamDeckInstallNotOffered => {
                f.write_str("the Stream Deck plugin\u{2019}s installer isn\u{2019}t offered now")
            }
            Self::AgentConnectionNotOffered => {
                f.write_str("connecting this agent isn\u{2019}t offered now")
            }
            Self::AgentRequestGone => f.write_str("the agent\u{2019}s request no longer waits for you"),
            Self::NoSetupOpen => f.write_str("setup isn\u{2019}t showing the page this acts on"),
            Self::ExampleNotReady => f.write_str(
                "the example can\u{2019}t run now: it needs a folder, your approval and no run on its way",
            ),
            Self::ApprovalInProgress => {
                f.write_str("the approval is already waiting for Touch ID or on its way")
            }
            Self::FlowStepsUnread => f.write_str("the flow\u{2019}s steps couldn\u{2019}t be read"),
            Self::ForecastUnread => {
                f.write_str("the forecast of the flow\u{2019}s approval couldn\u{2019}t be read")
            }
            Self::StepGrantMissing(step) => write!(f, "step {step} has no grant yet"),
            Self::ChildNotApproved(id) => {
                write!(
                    f,
                    "command {id} that the flow runs has no approval in force"
                )
            }
            Self::ChildExamplesFailing(id) => {
                write!(
                    f,
                    "command {id} that the flow would approve with it failed its saved examples"
                )
            }
            Self::UnknownOffer(offer_id) => write!(f, "no open offer {offer_id} is listed"),
            Self::NoOfferOpen => f.write_str("no offer is being taken"),
            Self::UnknownOfferInput(name) => {
                write!(f, "the offer holds no sensitive input {name}")
            }
        }
    }
}

impl std::error::Error for ActionError {}

impl From<ClientError> for ActionError {
    fn from(error: ClientError) -> Self {
        Self::Client(error)
    }
}

impl From<ChannelError> for ActionError {
    fn from(error: ChannelError) -> Self {
        Self::Channel(error)
    }
}

/// What a surface says of a decision the channel didn't record: the refusal's sentence for a
/// refusal, as the Touch ID area's refused state shows it (`spec/design/visual-system.md`), never
/// its code; the channel's own words otherwise.
pub fn refusal_text(error: &ChannelError) -> String {
    match error {
        ChannelError::Refused(refusal) => refusal_sentence(refusal),
        other => other.to_string(),
    }
}

/// What a page says of a press that did nothing: the refusal's sentence for a refusal, the
/// core's sentence when the runtime couldn't be reached, and otherwise that the page lacks a
/// fact its decision records. It never carries a value the person typed.
pub fn press_sentence(error: &ActionError) -> String {
    match error {
        ActionError::Channel(channel) => refusal_text(channel),
        ActionError::Client(ClientError::Refused(refusal)) => refusal_sentence(refusal),
        ActionError::Client(_) => strings::RUNTIME_NOT_REACHED.to_owned(),
        _ => strings::DECISION_INCOMPLETE.to_owned(),
    }
}

/// A refusal's sentence: for `presence_required`, the core's sentence for the reason its details
/// name (`spec/design/core-screens.md`, the decision window), and the runtime's own sentence for
/// any other refusal or a reason the core doesn't name.
pub fn refusal_sentence(refusal: &ProtocolError) -> String {
    let reason = refusal
        .details
        .get("reason")
        .and_then(|reason| reason.as_str());
    match (refusal.code.as_str(), reason) {
        ("presence_required", Some(reason)) => {
            strings::presence_refused(reason).map_or_else(|| refusal.message.clone(), str::to_owned)
        }
        _ => refusal.message.clone(),
    }
}

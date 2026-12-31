//! Every interaction a shell can send, one variant per interaction the core screens name.

use overcoil_protocol::decisions::RecoveryResolution;
use serde::{Deserialize, Serialize};

use super::state::{
    AgentConfiguration, AgentHost, AppearanceChoice, BackgroundStatus, DecisionPage, FixOutcome,
    FixTarget, InstallOutcome, InstallPhase, MenuShortcut, MoveOutcome, PresenceResult,
    ScheduleEditKind, ScheduleIntervalUnit, SettingsPane, SetupTool, StreamDeckFound, TerminalApp,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    /// Loads or reloads everything the menu and the windows show from the runtime.
    Refresh,
    /// The app's launch: reads everything as `Refresh` does. `at_login` is the platform's fact
    /// that macOS opened the app as a login item (decision 0015, the launch Apple event's
    /// `keyAELaunchedAsLogInItem`), rather than the person from the Finder, Spotlight, the Dock
    /// or `open`. A window the person's launch opens, such as setup, comes forward with the
    /// keyboard; one a login launch opens comes forward without it.
    Launched {
        at_login: bool,
    },

    // A run's result.
    /// Opens a link a run's result reports, on the person's press of its button: the core checks
    /// the address's form again and hands the exact string to the operating system.
    OpenLink {
        url: String,
    },
    // Presence.
    /// Reports that LocalAuthentication succeeded; the core sends the decision that asked for
    /// presence with `token`, the one its `AuthenticatePresence` effect carried, if it still
    /// waits.
    ConfirmPresence {
        presence: PresenceResult,
        token: u64,
    },
    /// Reports that the person cancelled the LocalAuthentication dialog the effect with `token`
    /// showed, or that it timed out: the decision that asked returns to its choices without a
    /// message.
    PresenceCancelled {
        token: u64,
    },
    /// Reports that the LocalAuthentication dialog the effect with `token` showed failed. The
    /// decision that asked shows the core's own sentence; the platform's error text never
    /// reaches the person.
    PresenceFailed {
        token: u64,
    },

    // Clients. `Refresh` and `RefreshPending` also read the requests waiting for the person, so
    // a shell that sends `RefreshPending` every 2 seconds learns of a new one.
    /// Rejects a request begun elsewhere, from the host's card in setup, which needs no
    /// presence.
    RejectEnrollment {
        enrollment_id: String,
    },

    // Recovery from integrity lockdown.
    /// Reads what the recovery page shows, as the decision window opens it in lockdown.
    OpenRecovery,
    /// Selects a resolution in the page's radio list; nothing is asked or sent.
    SelectRecovery {
        resolution: RecoveryResolution,
    },
    /// Recover with a resolution, the one the page shows selected: the core asks the runtime
    /// for the challenge that binds it and the shell for presence.
    ChooseRecovery {
        resolution: RecoveryResolution,
    },
    CancelRecovery,

    // Approving unchanged commands again after a re-trust.
    /// Reads what the re-approval page lists: every command carrying a prior approval, each
    /// checked.
    OpenReapproval,
    /// Checks or unchecks one command of the page.
    ToggleReapprovalCommand {
        command_id: String,
    },
    /// Approves the checked commands again: the core asks the runtime for the challenge that
    /// binds them all and the shell for presence, once.
    ConfirmReapproval,
    /// Review one by one instead: closes the page and sends nothing.
    CancelReapproval,

    // What waits for the person.
    /// Reads what waits for the person again: the runs, the clients' requests and the flows'
    /// steps and offers, opening the decision window at a page that joined. The shell sends it
    /// on a timer and when the app becomes active.
    RefreshPending,
    /// Opens the item a URL names, such as the one a notification carries. The URL selects an
    /// item and changes nothing.
    OpenItem {
        url: String,
    },

    // The runtime helper's background item.
    /// What the platform read of the background item, after a `CheckBackground`,
    /// `RegisterBackground` or `RestartRuntime` effect. While the runtime can't be reached it
    /// decides the cause the menu shows and the one step the core asks for next.
    BackgroundChecked {
        status: BackgroundStatus,
    },

    // Setup's folder and agent hosts.
    /// The folder the person chose in the panel, after a `ChooseFolder` effect.
    OnboardingFolderChosen {
        path: String,
    },
    /// Connect on a host's card, in setup's connect step: asks the shell to
    /// add Overcoil's server to the host's configuration, then begins the server's enrollment on
    /// the approval endpoint and asks for Touch ID to approve exactly it. The other host's card
    /// keeps what it said.
    ConnectAgent {
        host: AgentHost,
    },
    /// The switch "Let agents run low-risk commands" on setup's connect step, which an agent
    /// host's Connect reads, so its one Touch ID also lets the host run them without approval.
    SetAgentRuns {
        on: bool,
    },
    /// The same switch on the Connect page of an agent's own request, which its Connect reads.
    SetConnectAgentRuns {
        enrollment_id: String,
        on: bool,
    },
    /// "Install Claude Code" (or Codex) on a host's card, or its Try again: asks the shell to run
    /// the host's official installer, then goes straight on to connect it.
    InstallAgent {
        host: AgentHost,
    },
    /// How far the installer has come, as the shell's listener heard it during an
    /// `InstallAgent` effect.
    AgentInstallProgress {
        host: AgentHost,
        phase: InstallPhase,
    },
    /// What the installer and looking for the host again came to, after an `InstallAgent`
    /// effect.
    AgentInstalled {
        host: AgentHost,
        outcome: InstallOutcome,
    },
    /// What Stream Deck holds, after a `CheckStreamDeck` effect.
    StreamDeckChecked {
        found: StreamDeckFound,
    },
    /// The hosts on this Mac, after a `DetectAgents` effect.
    AgentsDetected {
        found: Vec<AgentHost>,
    },
    /// What adding the server did, after a `ConfigureAgent` effect.
    AgentConfigured {
        host: AgentHost,
        configuration: AgentConfiguration,
    },
    /// Opens a System Settings pane from a control that offers it. Opening Full Disk Access
    /// while the grant isn't on also puts up the panel to drag Overcoil into its list.
    OpenSystemSettings {
        pane: SettingsPane,
    },
    /// Closes the panel to drag Overcoil into the Full Disk Access list, from its close button.
    CloseDiskAccessHelper,
    /// Asks, once, for the helper's notifications (`decision.request_notifications`), from
    /// setup's permissions step or the menu's notifications row.
    RequestNotifications,
    /// Whether the menu is on the screen, each time that changes. As it opens with the
    /// notifications row in it, the helper's settings are read again.
    MenuOnScreen {
        shows: bool,
    },

    // The menu bar extra (decision 0015).
    /// What the platform reports for the app's own login item, after a `CheckAppLoginItem`,
    /// `RegisterAppLoginItem` or `UnregisterAppLoginItem` effect, and whether it refused a
    /// registration.
    AppLoginItemChecked {
        status: BackgroundStatus,
        #[serde(default)]
        refused: bool,
    },
    /// Quit Overcoil, from the menu.
    QuitOvercoil,
    /// The menu's keyboard shortcut was pressed: opens the menu, or closes it while it shows, as
    /// a click on the icon does.
    PressMenuShortcut,
    /// The platform couldn't register the menu's shortcut the snapshot held, since another app
    /// registered it first. The core writes one line to the log and nothing else.
    MenuShortcutTaken {
        shortcut: MenuShortcut,
    },

    // The decision window (`spec/design/core-screens.md`, the decision window).
    /// Opens the window at the page given, or at the first page waiting.
    OpenDecisions {
        page: Option<DecisionPage>,
    },
    /// Closes the window, or Escape: it decides nothing, and every page stays waiting.
    CloseDecisions,
    /// Shows another page, from the pager.
    ShowDecision {
        page: DecisionPage,
    },
    /// The decision's button on the page shown. A decision that takes Touch ID asks for the
    /// challenge and the person's presence; `ConfirmPresence` then sends it.
    Decide,
    /// Run both on an offer whose command is already running: the command is allowed several runs
    /// at once, then the offer is taken, after the one Touch ID the settings file may ask for.
    RunOfferBoth,
    /// The page's dismissing button: Decline opens the note it sends; Cancel, Not now and
    /// Dismiss act at once.
    DismissDecision,
    /// The decline's note as the person types it.
    EditDeclineNote {
        text: String,
    },
    /// Sends the decline with its note.
    SendDecline,
    /// Leaves the note without declining.
    CancelDecline,
    /// Opens the shown command's file in the person's editor.
    OpenDecisionFile,
    /// Shows the Run block's code on the page shown, or hides it again. The code is hidden each
    /// time a page is shown.
    ToggleRunCode,
    /// Fix with on the settings file's problems: hands them to `target`, making it the default,
    /// or to the default target when none is given.
    FixSettingsWith {
        target: Option<FixTarget>,
    },
    /// "Copy fix prompt" on the settings file's problems.
    CopySettingsFixPrompt,
    /// Copy path on Raycast's folder below setup's cards: the folder's whole path on the
    /// pasteboard.
    CopySetupRaycastFolder,
    /// The system's response to a copy control. Only a successful write gets a check.
    CopyFinished {
        request: u64,
        written: bool,
    },
    /// The shell's answer to `Effect::EndCopiedAfter` once its time has passed: the copy control
    /// that said "Copied" reads as before.
    CopiedEnded,
    /// The instant `State::running_times` named has come: the running times are said again from
    /// the start times the core holds. It reads nothing from the runtime.
    CountRunning,
    /// The shell's answer to `Effect::EndRunShownAfter` once its time has passed: the command's
    /// row that said how a run ended reads as before.
    RunEndShown,
    /// The shell's answer to `Effect::EndAskingAfter` once its time has passed: the notifications
    /// row says where they stand, read again.
    AskingEnded,
    /// What the platform reports a Fix with press on the settings file's problems started.
    SettingsFixHandedOff {
        outcome: FixOutcome,
    },

    // Setup's window (`spec/design/core-screens.md`, onboarding).
    /// The welcome's Get started: step 1, the command folder.
    SetupGetStarted,
    /// Back: the page before.
    SetupBack,
    /// The footer's forward button: on the review, Set up, which sets up everything the person
    /// chose with one Touch ID; on the last step, Finish, which closes setup; otherwise the next
    /// step.
    SetupForward,
    /// Closes the setup window from its close control. Nothing is undone.
    CloseSetup,
    /// Change: asks the shell for a folder with the system's folder panel
    /// (`Effect::ChooseFolder`), whose answer is `OnboardingFolderChosen`.
    ChooseSetupFolder,
    /// Ticks or clears "Add an example command".
    ToggleSetupExample,
    /// Turns "Keep Overcoil up to date" off or on: the settings file's `auto_update`, whose
    /// turning on waits for Touch ID once the runtime recorded it off.
    ToggleSetupAutoUpdate,
    /// Turns "Run low-risk commands without asking" off or on: `approval.needed_when.access`,
    /// recorded for Set up while no folder is registered. Once one is, turning it off applies at
    /// once and turning it on again waits for Touch ID.
    ToggleSetupLowRisk,
    /// Move to Applications, on the question a copy opened outside the Applications folders
    /// asks: moves it there (`Effect::MoveToApplications`), answered by `MoveFinished`.
    MoveToApplications,
    /// Quit, on the same question: quits the app, which asks again at its next launch.
    QuitUnmoved,
    /// What `bindings::move_to_applications` answers. A copy moved, or a newer one found there,
    /// opens once this one quits, so the app quits; a failure is said in the question.
    MoveFinished {
        outcome: MoveOutcome,
    },
    /// What `bindings::install_update` answers: whether the update started, after which the
    /// app quits so it can swap the bundles.
    UpdateStarted {
        started: bool,
    },
    /// Try it: runs the example, which needs no approval.
    TrySetupExample,
    /// Connect on a tool's card on setup's connect step while no folder is registered, or its
    /// check: chooses the tool, or takes the choice back. Nothing connects until Set up.
    ChooseSetupTool {
        tool: SetupTool,
    },
    /// A target picked from "Your agent" on setup's connect step while no folder is registered:
    /// the choice, which Set up writes to the settings file.
    ChooseSetupAgent {
        target: FixTarget,
    },
    /// Connect on Raycast's card: begins Raycast's enrollment and opens the decision window at
    /// its Connect page, where one Touch ID connects it.
    ConnectSetupRaycast,
    /// Connect on Stream Deck's card: begins the plugin's enrollment and opens the decision window
    /// at its Connect page, or at the plugin's own request's page while that request waits.
    ConnectSetupStreamDeck,
    /// Install plugin or Update plugin, on setup's Stream Deck card or the Connections window's
    /// Stream Deck row: opens the bundle's installer with the Stream Deck app.
    InstallStreamDeckPlugin,
    /// The agent hand-off targets installed and the person's default terminal, after a
    /// `FindFixTargets` effect; none when no terminal handler was found.
    FixTargetsFound {
        targets: Vec<FixTarget>,
        terminal: Option<TerminalApp>,
    },

    // The settings file lines the app writes (`settings.set`).
    /// A target picked in setup's "Your agent" menu or in Fix with's menu: writes `agent.use`
    /// and `agent.open_in`.
    PickAgent {
        target: FixTarget,
    },
    /// Fix with's "Ask me each time": writes `fix_failed_runs.ask_each_time`.
    SetAskEachTime {
        on: bool,
    },
    /// Finds the agent hand-off targets and the default terminal again, as an agent menu opens
    /// and as setup's window becomes active on its connect step, and reads what Stream Deck
    /// holds again while an installer the app opened is pending.
    RefreshFixTargets,
    /// The menu's Appearance switch: writes `appearance`.
    SetAppearance {
        appearance: AppearanceChoice,
    },
    // The menu, the result window and the app's windows (`spec/design/core-screens.md`).
    /// One of their interactions, which keep to an enum of their own.
    Window {
        act: WindowAction,
    },
}

/// The interactions of the menu, a run's result window and the Secrets, Schedules, Commands and
/// Connections windows (`spec/design/core-screens.md`), sent as [`Action::Window`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum WindowAction {
    /// The Schedules window's Pause all: pauses every schedule that is on, with one Touch ID each
    /// when the settings file asks it, asking first whether the flows they started stop or finish
    /// while any runs.
    PauseSchedules,
    /// The Schedules window's Resume all: resumes every paused schedule.
    ResumeSchedules,
    OpenSchedulesWindow,
    CloseSchedulesWindow,
    /// Pause on a schedule's row: at once, with Touch ID only when the settings file asks it,
    /// asking first whether the flows it started stop or finish while any runs.
    SchedulesPause {
        schedule_id: String,
    },
    /// Resume on a paused schedule's row: at once with no Touch ID.
    SchedulesResume {
        schedule_id: String,
    },
    /// Edit on a schedule's row: opens the panel under it, closing any other row's.
    SchedulesEdit {
        schedule_id: String,
    },
    /// The panel's Cancel: closes it, changing nothing.
    SchedulesEditCancel,
    /// The panel's repeat kind chosen.
    SchedulesEditKind {
        kind: ScheduleEditKind,
    },
    /// A day chip pressed: `day` is its place in the week, Monday 0 to Sunday 6.
    SchedulesEditDay {
        day: u8,
    },
    /// A time field's text, at each keystroke; `index` is its place among the times.
    SchedulesEditTime {
        index: u32,
        text: String,
    },
    /// The interval's number, at each keystroke.
    SchedulesEditEvery {
        text: String,
    },
    /// The interval's unit chosen.
    SchedulesEditUnit {
        unit: ScheduleIntervalUnit,
    },
    /// A once timing's date, at each keystroke.
    SchedulesEditDate {
        text: String,
    },
    /// The panel's Save: the new timing written and approved with Touch ID.
    SchedulesEditSave,
    /// The stop question's answer: the running flows finish, or stop.
    AnswerStopQuestion {
        finish: bool,
    },
    /// The stop question's Cancel: nothing is sent.
    CancelStopQuestion,
    /// Stop on a running row of the menu: the question whether to stop that run, under its row
    /// (`spec/design/core-screens.md`, stopping a run).
    MenuStopRun {
        run_id: String,
    },
    /// Stop in the footer of a result under way: the same question, above the footer.
    ResultStopRun,
    /// Stop on a command's row in the Commands window: the same question, under that row, for the
    /// run the row shows.
    CommandsStopRun {
        run_id: String,
    },
    /// Stop in that question: `run.cancel` for its run, with no Touch ID.
    ConfirmStopRun,
    /// Cancel in that question: nothing is sent.
    CancelStopRun,
    /// Opens a run's result in its window, from a Recent row, a notification or `app.open`.
    OpenResult {
        run_id: String,
    },
    /// Opens a flow's step's result from the Steps panel of the flow's result, which the back
    /// row then shows again.
    OpenStepResult {
        run_id: String,
    },
    /// The back row: the flow's result the step's was opened from.
    ResultBack,
    CloseResult,
    /// Run again: an ordinary run request; a run that then waits for the person opens its page
    /// in the decision window, where Run takes Touch ID.
    ResultRunAgain,
    /// The row under a file's long text: shows it whole, or its first lines again. `path` is the
    /// one the file's Open opens.
    ToggleResultText {
        path: String,
    },
    /// Copy details: all the result can show, whole, on the pasteboard.
    CopyResultDetails,
    /// Copy link on one of the result's link buttons: its whole address on the pasteboard.
    CopyResultLink {
        url: String,
    },
    /// Shows the whole log in place of its last lines, or the last lines again.
    ToggleResultLog,
    /// Fix with's note as the person types it.
    EditFixNote {
        text: String,
    },
    /// Fix with: hands the run to `target`, making it the default, or to the default target
    /// when none is named. The package is built and written first, then the target opens.
    FixWith {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<FixTarget>,
    },
    /// "Copy fix prompt": builds and writes the package, then puts the prompt naming its file
    /// on the pasteboard.
    CopyFixPrompt,
    /// What the platform reports a Fix with press started.
    FixHandedOff {
        outcome: FixOutcome,
    },
    OpenSecretsWindow,
    CloseSecretsWindow,
    /// Replace on a secret's row: the field that saves a new value under its name.
    SecretsReplace {
        name: String,
    },
    /// The add row's name as the person types it. The value never travels here.
    SecretsEditName {
        text: String,
    },
    /// Whether the add row's secure field holds anything, as it changes. The value never
    /// travels here.
    SecretsEditValue {
        filled: bool,
    },
    /// Save in the add row: asks for Touch ID, then the shell sends the value with
    /// `set_secret`.
    SecretsAddSave,
    /// Save in the Replace field: asks for Touch ID, then the shell sends the value with
    /// `set_secret`.
    SecretsSave,
    /// Leaves the Replace field or the delete question without deciding.
    SecretsCancel,
    /// Delete on a secret's row: the question it asks once.
    SecretsDelete {
        name: String,
    },
    /// Delete in that question: asks for Touch ID, then deletes the secret.
    SecretsConfirmDelete,
    OpenCommandsWindow,
    CloseCommandsWindow,
    /// A Raycast or Deck switch flipped: `raycast` names the switch, `on` where it goes.
    CommandsSetButton {
        command_id: String,
        raycast: bool,
        on: bool,
    },
    /// Run now: its button shows the loader and takes no second press, and the core asks the
    /// shell with `Effect::SendRun` for `CommandsSendRun`, which asks the runtime.
    CommandsRun {
        command_id: String,
    },
    /// The shell's answer to `Effect::SendRun`: `run.request` as the app with every input left to
    /// its default, for a Run just pressed. A run that waits for Touch ID opens its page in the
    /// decision window, which asks at once.
    CommandsSendRun {
        command_id: String,
    },
    /// Allow several runs at once, or Run one at a time: `decision.command_settings`, at once and
    /// never with Touch ID.
    CommandsAllowSeveral {
        command_id: String,
        several: bool,
    },
    /// Disable, at once, with Touch ID only when the settings file asks it.
    CommandsDisable {
        command_id: String,
    },
    /// Enable, with Touch ID unless the settings file turned it off.
    CommandsEnable {
        command_id: String,
    },
    /// Archive, naming the full-file revision the window shows, at once, with Touch ID only when
    /// the settings file asks it.
    CommandsArchive {
        command_id: String,
    },
    /// Restore, with Touch ID unless the settings file turned it off.
    CommandsRestore {
        command_id: String,
    },
    /// Add folder: the folder panel; the folder chosen is then registered, with Touch ID unless
    /// the settings file turned it off.
    CommandsAddFolder,
    /// Remove on a folder's header: the question it asks once, under the header.
    CommandsRemoveFolder {
        root_id: String,
    },
    /// Show in Finder on a folder's header: the folder opens in Finder. It decides nothing.
    CommandsShowFolder {
        root_id: String,
    },
    /// Remove in that question: `decision.remove_root`, at once, with Touch ID only when the
    /// settings file asks it.
    CommandsConfirmRemoveFolder,
    /// Cancel in that question: nothing is sent.
    CommandsCancelRemoveFolder,
    OpenConnectionsWindow,
    CloseConnectionsWindow,
    /// Copy path on Raycast's folder under Raycast's row: the folder's whole path on the
    /// pasteboard.
    ConnectionsCopyRaycastFolder,
    /// Disconnect, at once, with Touch ID only when the settings file asks it, asking first
    /// whether the flows the client started stop or finish while any runs.
    ConnectionsDisconnect {
        principal_id: String,
    },
    /// Withdraw a capability granted apart, at once, with Touch ID only when the settings file
    /// asks it.
    ConnectionsWithdraw {
        principal_id: String,
    },
    /// Allow on an agent host's line: lets it run commands without approval, with Touch ID.
    ConnectionsAllowAgentRuns {
        principal_id: String,
    },
    /// Withdraw on that line: at once, with Touch ID only when the settings file asks it.
    ConnectionsWithdrawAgentRuns {
        principal_id: String,
    },
    /// Withdraw on a command-line client's "Sees every run": at once, with Touch ID only when
    /// the settings file asks it.
    ConnectionsWithdrawEveryRun {
        principal_id: String,
    },
    /// Connect on the row of an agent host that isn't connected: setup's one press
    /// (`ConnectAgent`), which reads the row's own switch.
    ConnectionsConnectAgent {
        host: AgentHost,
    },
    /// Install on the row of an agent host that isn't on this Mac, or Try again after its
    /// installer failed: setup's (`InstallAgent`), going on to connect it as the row's Connect
    /// does.
    ConnectionsInstallAgent {
        host: AgentHost,
    },
    /// The switch under an agent host that isn't connected, which its Connect and Install read.
    ConnectionsSetAgentRuns {
        host: AgentHost,
        on: bool,
    },
    /// Settings: the settings file in the person's editor.
    OpenSettingsFile,
}

impl From<WindowAction> for Action {
    fn from(act: WindowAction) -> Self {
        Self::Window { act }
    }
}

impl Action {
    /// Whether the person made the action, rather than the shell's timer or a report of what the
    /// platform did after an effect. A window the person's action opens, or asks for again,
    /// comes forward with the keyboard; one that opens on the timer's read comes forward without
    /// it (`Effect::RaiseWindow`). A launch is the person's unless macOS opened the app at login;
    /// a `Refresh` only reads again.
    pub(crate) fn is_persons(&self) -> bool {
        !matches!(
            self,
            Self::Refresh
                | Self::Launched { at_login: true }
                | Self::RefreshPending
                | Self::ConfirmPresence { .. }
                | Self::PresenceCancelled { .. }
                | Self::PresenceFailed { .. }
                | Self::BackgroundChecked { .. }
                | Self::AppLoginItemChecked { .. }
                | Self::MenuShortcutTaken { .. }
                | Self::OnboardingFolderChosen { .. }
                | Self::AgentInstallProgress { .. }
                | Self::AgentInstalled { .. }
                | Self::AgentsDetected { .. }
                | Self::AgentConfigured { .. }
                | Self::FixTargetsFound { .. }
                | Self::MoveFinished { .. }
                | Self::CopyFinished { .. }
                | Self::CopiedEnded
                | Self::RunEndShown
                | Self::AskingEnded
                | Self::CountRunning
                | Self::MenuOnScreen { .. }
                | Self::Window {
                    act: WindowAction::FixHandedOff { .. }
                }
        )
    }

    /// Whether the action is the Touch ID dialog's answer, whatever it was: the window whose
    /// press asked for it comes forward again with the keyboard, which the dialog took
    /// (`Effect::RaiseWindow`).
    pub(crate) fn answers_presence(&self) -> bool {
        matches!(
            self,
            Self::ConfirmPresence { .. }
                | Self::PresenceCancelled { .. }
                | Self::PresenceFailed { .. }
        )
    }
}

//! The application core: state in, actions in, snapshots out.
//!
//! [`AppCore`] holds the whole application state. A shell calls [`AppCore::dispatch`] with an
//! [`Action`] and reads the [`State`] that [`AppCore::state`] returns afterwards; nothing flows
//! the other way. The runtime is reached through a [`ProtocolClient`] and human decisions leave
//! through an [`ApprovalChannel`], both traits, so the core and every test of what the app does
//! run on Linux.

pub mod action;
pub mod channel;
pub mod error;
pub mod labels;
pub mod placement;
pub mod policy;
pub mod state;
pub mod strings;

mod agents;
mod cleanup;
mod clients;
mod command_runs;
mod confirmation;
mod copied;
mod decision;
mod details;
mod diff;
mod examples;
mod fix;
mod flow_approval;
mod flow_review;
mod flow_run;
mod login_item;
mod low_risk;
mod model;
mod moving;
mod person;
mod presence;
mod raycast;
mod reapproval;
mod recovery;
mod refusals;
mod result;
mod review;
mod run_sheet;
mod running_flows;
mod running_times;
mod schedule_edit;
mod schedule_stop;
mod schedules;
mod settings_problems;
mod setup;
mod status;
mod stop_run;
mod stream_deck;
mod updates;
pub(crate) mod waits;
mod windows;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use overcoil_protocol::decisions::RecoveryResolution;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    ClientEntry, ClientListParams, CommandListParams, CommandShowResult, EnrollmentState, EnvKind,
    EventName, EventsWatchParams, FullDiskAccess, HistoryListParams, NotificationsRead, Page,
    PageParams, ProcessOutcome, ResultFileState, ReviewState, RevisionEntry, Run, RunOutputParams,
    RunPolicy, RunState, ScheduleListParams, SecretEntry, SubjectKind, TaskStatus, Topic,
};
use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceAssertion};

use crate::client::{ClientError, Paths, ProtocolClient, ops};

pub use action::{Action, WindowAction};
pub use channel::{
    Admission, ApprovalChannel, CapabilityChoice, ChannelError, ChildPin, Decision,
    DecisionOutcome, EnrollClient, FlowDecision, LifecycleDecision, Reapproval, Recovery,
    RejectClient, Rejection, RemoveRoot, RequestAnswer, RequestDecline, RevokeClient,
    RootChallenge, Scope, SecretGrant, SecretInput, SecretSlot, SettingsDecision,
};
pub use error::ActionError;
pub use labels::CommandState;
/// The schedule column's text for a timing, for shells that list schedules elsewhere.
pub use schedules::timing_words;
pub use state::*;
pub use stream_deck::bundled_version as bundled_stream_deck_version;
pub use waits::{PRESENCE_WAIT_LIMIT_MS, SENDING_WAIT_LIMIT_MS};
use waits::{PresenceAsker, Waits};

use model::{
    ApprovedSource, BackgroundSteps, ClientsModel, FailureGroup, GrantChoice, Model, ProfileLookup,
    ReapprovalModel, RecoveryModel, ReviewModel, RunModel, ShownFiles, TaskProblem,
};

/// How many pages a listing is followed for before the core stops asking.
const MAX_PAGES: usize = 64;
/// How many of a command's latest runs a problem lists as its recent history.
const RECENT_RUNS: usize = 3;

/// How long after the person pressed the menu's notifications row the timer keeps reading the
/// helper's settings again, for the answer to the system's prompt or a change in System Settings:
/// 10 minutes. After that the row is read again as the menu opens.
const NOTIFICATIONS_FOLLOWED_MS: i64 = 10 * 60 * 1000;

/// What the core is configured with at startup.
#[derive(Debug, Clone)]
pub struct Config {
    /// Where the support directory is, from the platform adapter.
    pub paths: Paths,
    /// A value the platform drew at startup that no other instance shares. Request IDs for the
    /// deduplicated operations are this value followed by a counter, so a retry after a lost
    /// connection names the same submission and a new instance never repeats one.
    pub instance: String,
    /// Tells the core the time, so a confirmation past its expiry is never sent.
    pub clock: Clock,
    /// Where this copy of the app runs from: only the installed copy touches the background
    /// item and the app's own login item (`placement`).
    pub placement: placement::Placement,
    /// The Mac's time zone, an IANA name, from the platform adapter; none where it has none. A
    /// timing the Schedules window makes from an interval into a kind that names a zone takes it.
    pub time_zone: Option<String>,
}

/// The instant now, in Unix milliseconds: the system's clock in the app, a set one in a test.
#[derive(Clone)]
pub struct Clock(Arc<dyn Fn() -> i64 + Send + Sync>);

impl Clock {
    pub fn new(now: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        Self(Arc::new(now))
    }

    /// The system's clock. An instant before 1970 reads as 1970, which expires nothing: the
    /// runtime judges every expiry itself.
    pub fn system() -> Self {
        Self::new(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
                .unwrap_or(0)
        })
    }

    pub fn now(&self) -> i64 {
        (self.0)()
    }
}

impl std::fmt::Debug for Clock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Clock")
    }
}

/// The application.
pub struct AppCore<C, A> {
    client: C,
    channel: A,
    config: Config,
    model: Model,
    requests: u64,
    state: State,
    /// How many snapshots the core has derived that differ from the one before them or carry
    /// effects, so a shell that holds the snapshot of a revision has nothing new to read until it
    /// moves.
    revision: u64,
    /// The events the session's subscriptions delivered before the timer's latest refresh, which
    /// it took at its start.
    events: Vec<overcoil_protocol::envelope::Event>,
    /// The window the action being performed asked for by name, such as the Commands window from
    /// its menu row or the result a link names, which comes forward again when it is already
    /// open.
    asked: Option<AppWindow>,
    /// The decisions that wait between actions: the Touch ID asks unanswered and when each wait
    /// began.
    waits: Waits,
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// A core with nothing loaded. The first `Refresh` reads what every surface shows.
    pub fn new(client: C, channel: A, config: Config) -> Self {
        let model = Model {
            home: config
                .paths
                .login_home()
                .and_then(|home| home.to_str())
                .map(str::to_owned),
            support: config.paths.support().to_path_buf(),
            placement: config.placement.clone(),
            ..Model::default()
        };
        let state = derive(&model);
        Self {
            client,
            channel,
            config,
            model,
            requests: 0,
            state,
            revision: 0,
            events: Vec::new(),
            asked: None,
            waits: Waits::default(),
        }
    }

    /// The snapshot after the last action.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// The updater's failure, as its Needs you row shows it (`spec/design/core-screens.md`,
    /// updates).
    pub fn update_failure(&self) -> Option<state::UpdateFailureView> {
        updates::failure_view(&self.model)
    }

    /// The revision of [`state`](Self::state). It moves when a derivation produces a snapshot
    /// that differs from the one before it, or one that carries effects, which ask the shell to
    /// act again even when they repeat; a timer's refresh that finds nothing new leaves it.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Performs one action. On an error the state still reflects everything that happened,
    /// including a readable notice, which the next action other than `RefreshPending` clears.
    pub fn dispatch(&mut self, action: Action) -> Result<(), ActionError> {
        self.model.effects.clear();
        self.asked = None;
        // The clock alone moved: nothing is read, ended or cleared, only said again.
        if action == Action::CountRunning {
            self.rederive();
            return Ok(());
        }
        self.end_overdue_waits(self.config.clock.now());
        // After a recovery, everything is read again before the action, which then acts on it.
        if std::mem::take(&mut self.waits.refresh_due) {
            // A runtime that can't be reached says so through the read's own path.
            let _ = self.refresh();
        }
        // Timer and pasteboard callbacks are not new presses, so
        // they keep the notice the person's last action left.
        if !matches!(
            action,
            Action::RefreshPending
                | Action::CopyFinished { .. }
                | Action::CopiedEnded
                | Action::RunEndShown
                | Action::MenuOnScreen { .. }
        ) {
            self.model.notice = None;
        }
        let persons = action.is_persons().then(|| open_windows(&self.state));
        let answers_presence = action.answers_presence();
        let pressed_on_page = matches!(
            action,
            Action::Decide | Action::RunOfferBoth | Action::DismissDecision | Action::SendDecline
        );
        let outcome = self.perform(action);
        if let Err(error) = &outcome {
            self.notice_for(error);
            // The page's own footer says why its press did nothing; the notice has no place in
            // the decision window.
            if pressed_on_page {
                self.leave_page_refused(error);
            }
        }
        let raising = match persons.as_deref() {
            Some(before) => Raising::Persons(before),
            // The Touch ID dialog took the keyboard from the window whose press asked for it, and
            // macOS gives it back to whichever app was active before Overcoil, so that window
            // comes forward again once the dialog answers, if it is still open.
            None if answers_presence => Raising::Asked,
            None => Raising::Nothing,
        };
        self.rederive_raising(raising);
        outcome
    }

    /// Performs an action given as JSON, the form a generated binding sends. Displayed that isn't an
    /// action is [`ActionError::Malformed`].
    pub fn dispatch_json(&mut self, action: &str) -> Result<(), ActionError> {
        let action: Action = serde_json::from_str(action)
            .map_err(|error| ActionError::Malformed(error.to_string()))?;
        self.dispatch(action)
    }

    /// The snapshot as JSON, the form a generated binding reads.
    pub fn state_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&self.state)
    }

    /// Derives the snapshot from the model, at the instant the clock reads now, which a running
    /// run's time so far is counted to.
    fn rederive(&mut self) {
        self.rederive_raising(Raising::Nothing);
    }

    /// Derives the snapshot, bringing forward with the keyboard (`Effect::RaiseWindow`) the
    /// windows `raising` names that are open in it. After the person's action, each window it
    /// opened and the one it asked for by name come forward, after the menu closes
    /// (`Effect::CloseMenu`); after the Touch ID dialog's answer, only the window that asked for
    /// it. A window that opens on the timer's read comes forward without the keyboard.
    fn rederive_raising(&mut self, raising: Raising<'_>) {
        // Whatever the action read or decided, a decision window with nothing left in it closes
        // before the snapshot shows it.
        self.close_emptied_decisions();
        self.model.now = self.config.clock.now();
        self.note_waits(self.model.now);
        let logs = std::mem::take(&mut self.waits.logs);
        self.model
            .effects
            .extend(logs.into_iter().map(|line| Effect::Log { line }));
        // The menu a link asked for before the first read opens once a read tells whether
        // there is one, and the ask ends either way.
        if self.model.windows.menu_asked && !windows::menu_unread(&self.model) {
            self.model.windows.menu_asked = false;
            if windows::menu(&self.model).is_some() {
                self.model.effects.push(Effect::OpenMenu);
            }
        }
        let mut next = derive(&self.model);
        let open = open_windows(&next);
        let raised: Vec<AppWindow> = match raising {
            Raising::Nothing => Vec::new(),
            Raising::Persons(before) => {
                let raised: Vec<AppWindow> = open
                    .into_iter()
                    .filter(|window| !before.contains(window) || self.asked == Some(*window))
                    .collect();
                // A window the person's action brings forward takes the menu's place, as a
                // macOS menu closes once its row opens something.
                if !raised.is_empty() {
                    self.model.effects.push(Effect::CloseMenu);
                }
                raised
            }
            // A window the person closed while the dialog was up stays closed, and the menu,
            // which asked for nothing, is left as it is.
            Raising::Asked => open
                .into_iter()
                .filter(|window| self.asked == Some(*window))
                .collect(),
        };
        if !raised.is_empty() {
            self.model.effects.extend(
                raised
                    .into_iter()
                    .map(|window| Effect::RaiseWindow { window }),
            );
            next.effects.clone_from(&self.model.effects);
        }
        if next != self.state || !next.effects.is_empty() {
            self.revision += 1;
        }
        self.state = next;
    }

    fn notice_for(&mut self, error: &ActionError) {
        let notice = match error {
            ActionError::Client(ClientError::Refused(refusal))
            | ActionError::Channel(ChannelError::Refused(refusal)) => notice_of(refusal),
            ActionError::Client(client) => Notice {
                code: client.code().to_owned(),
                text: client.to_string(),
                next_step: None,
            },
            ActionError::Channel(channel) => Notice {
                code: "approval_channel_rejected".to_owned(),
                text: channel.to_string(),
                next_step: None,
            },
            other => Notice {
                code: "action".to_owned(),
                text: other.to_string(),
                next_step: None,
            },
        };
        self.model.notice = Some(notice);
    }

    fn next_request_id(&mut self) -> String {
        self.requests += 1;
        format!("{}-{}", self.config.instance, self.requests)
    }

    fn perform(&mut self, action: Action) -> Result<(), ActionError> {
        match action {
            Action::Refresh => self.refresh(),
            Action::Launched { .. } => {
                self.ask_to_move();
                let refreshed = self.refresh();
                // Whatever the read found, the opening asks for its update check once.
                self.check_on_open();
                refreshed
            }
            Action::MoveToApplications => self.move_to_applications(),
            Action::QuitUnmoved => self.quit_unmoved(),
            Action::MoveFinished { outcome } => self.move_finished(outcome),
            // The presence dialog's answer carries the token of the ask that showed it, and goes
            // to the one decision that holds that ask and still waits: the recovery, an
            // enrollment or a page's decision. An answer no decision holds sends nothing, and a
            // cancelled or failed dialog drops the challenge, so no later answer can carry it.
            Action::ConfirmPresence { presence, token } => match self.answered(token) {
                Some(PresenceAsker::Decision) => self.confirm_decision(presence),
                Some(PresenceAsker::Window) => self.confirm_window(presence),
                Some(PresenceAsker::Recovery) => self.confirm_recovery(presence),
                Some(PresenceAsker::Reapproval) => self.confirm_reapproval(presence),
                Some(PresenceAsker::Agent(host)) => self.confirm_agent(host, presence),
                Some(PresenceAsker::Setup) => self.confirm_set_up(presence),
                Some(PresenceAsker::Pause) => self.confirm_pause(presence),
                None => Err(ActionError::NoPresenceAsked),
            },
            // A Needs you row that names a waiting run asks for its Touch ID at once.
            Action::OpenDecisions {
                page: Some(page @ DecisionPage::Run { .. }),
            } => {
                self.asked = Some(AppWindow::Decisions);
                self.open_run_page(page)
            }
            Action::OpenDecisions { page } => {
                self.asked = Some(AppWindow::Decisions);
                self.open_decisions(page)
            }
            Action::CloseDecisions => self.close_decisions(),
            Action::ShowDecision { page } => self.show_decision(page),
            Action::Decide => self.decide(),
            Action::RunOfferBoth => self.run_offer_both(),
            Action::DismissDecision => self.dismiss_decision(),
            Action::EditDeclineNote { text } => self.edit_decline_note(text),
            Action::SendDecline => self.send_decline(),
            Action::CancelDecline => self.cancel_decline(),
            Action::OpenDecisionFile => self.open_decision_file(),
            Action::ToggleRunCode => self.toggle_run_code(),
            Action::FixSettingsWith { target } => self.fix_settings_with(target),
            Action::CopySettingsFixPrompt => self.copy_settings_fix_prompt(),
            Action::CopySetupRaycastFolder => {
                self.copy_raycast_folder(copied::RaycastFolderPlace::Setup);
                Ok(())
            }
            Action::CopyFinished { request, written } => {
                self.copy_finished(request, written);
                Ok(())
            }
            Action::CopiedEnded => self.copied_ended(),
            // The derivation after it reads the clock, which is all a run's end shown waits for.
            Action::RunEndShown | Action::CountRunning => Ok(()),
            Action::SettingsFixHandedOff { outcome } => self.settings_fix_handed_off(outcome),
            Action::SetupGetStarted => self.setup_get_started(),
            Action::SetupBack => self.setup_back(),
            Action::SetupForward => self.setup_forward(),
            Action::CloseSetup => self.close_setup(),
            Action::ChooseSetupFolder => self.choose_setup_folder(),
            Action::ToggleSetupExample => self.toggle_setup_example(),
            Action::ToggleSetupAutoUpdate => self.toggle_setup_auto_update(),
            Action::ToggleSetupLowRisk => self.toggle_setup_low_risk(),
            Action::UpdateStarted { started } => {
                self.update_started(started);
                Ok(())
            }
            Action::TrySetupExample => self.try_setup_example(),
            Action::ChooseSetupTool { tool } => self.choose_setup_tool(tool),
            Action::ChooseSetupAgent { target } => self.choose_setup_agent(target),
            Action::ConnectSetupRaycast => self.connect_setup_raycast(),
            Action::ConnectSetupStreamDeck => self.connect_setup_stream_deck(),
            Action::InstallStreamDeckPlugin => self.install_stream_deck_plugin(),
            Action::StreamDeckChecked { found } => {
                self.stream_deck_checked(found);
                Ok(())
            }
            Action::FixTargetsFound { targets, terminal } => {
                self.fix_targets_found(targets, terminal);
                Ok(())
            }
            Action::PickAgent { target } => self.pick_agent(target),
            Action::SetAskEachTime { on } => self.set_ask_each_time(on),
            Action::RefreshFixTargets => {
                self.model.effects.push(Effect::FindFixTargets);
                // Setup's connect step sends it as its window becomes active, which is also when
                // the person comes back from Stream Deck's installer.
                self.follow_stream_deck_installer();
                Ok(())
            }
            Action::SetAppearance { appearance } => self.set_appearance(appearance),
            Action::Window { act } => self.window_action(act),
            Action::PresenceCancelled { token } => self.end_presence(token, None),
            Action::PresenceFailed { token } => {
                self.end_presence(token, Some(strings::PRESENCE_FAILED))
            }
            Action::RejectEnrollment { enrollment_id } => self.reject_request(&enrollment_id),
            Action::OpenRecovery => self.open_recovery(),
            Action::SelectRecovery { resolution } => self.select_recovery(resolution),
            Action::ChooseRecovery { resolution } => self.choose_recovery(resolution),
            // Not now on the recovery page closes the window; the page still waits.
            Action::CancelRecovery => {
                self.recovery_mut()?;
                self.model.recovery = None;
                if self.model.decision.at == Some(DecisionPage::Recovery) {
                    self.close_decisions()?;
                }
                Ok(())
            }
            Action::OpenReapproval => self.open_reapproval(),
            Action::ToggleReapprovalCommand { command_id } => self.toggle_reapproval(command_id),
            Action::ConfirmReapproval => self.ask_reapproval_presence(),
            Action::CancelReapproval => {
                let reapproval = self.reapproval_mut()?;
                if reapproval.stage == ApprovalStage::Sending {
                    return Err(ActionError::DecisionIncomplete(
                        "the decision is on its way".to_owned(),
                    ));
                }
                self.model.reapproval = None;
                if self.model.decision.at == Some(DecisionPage::Reapproval) {
                    self.close_decisions()?;
                }
                Ok(())
            }
            // While the runtime can't be reached, the timer's refresh reads it again, so the
            // menu follows a helper that starts or an item switched back on.
            Action::RefreshPending if self.model.runtime_error.is_some() => self.refresh(),
            Action::RefreshPending => self.refresh_pending(),
            Action::OpenItem { url } => self.open_item(&url),
            // The address is checked again on the person's press, and only one in the form a
            // link's URL must have reaches the operating system (`spec/results/result-file.md`).
            Action::OpenLink { url } => {
                if !overcoil_format::is_link_url(&url) {
                    return Err(ActionError::LinkRefused);
                }
                self.model.effects.push(Effect::OpenUrl { url });
                Ok(())
            }
            // The folder panel answers Add folder in the Commands window while it asked.
            Action::OnboardingFolderChosen { path } if self.adding_folder() => {
                self.folder_added(path)
            }
            Action::OnboardingFolderChosen { path } => {
                if self.setup_folder_chosen(&path) {
                    return Ok(());
                }
                Err(ActionError::NoSetupOpen)
            }
            // An agent host is connected or installed from its card on setup's connect step, each
            // card on its own.
            Action::ConnectAgent { host } => self.connect_agent(host, true),
            Action::SetAgentRuns { on } => {
                self.model.setup_agent_runs_off = !on;
                Ok(())
            }
            Action::SetConnectAgentRuns { enrollment_id, on } => {
                if on {
                    self.model.connect_agent_runs_off.remove(&enrollment_id);
                } else {
                    self.model.connect_agent_runs_off.insert(enrollment_id);
                }
                Ok(())
            }
            Action::InstallAgent { host } => self.install_agent(host, true),
            Action::AgentInstallProgress { host, phase } => {
                self.agent_install_progress(host, phase);
                Ok(())
            }
            Action::AgentInstalled { host, outcome } => {
                self.agent_installed(host, outcome);
                Ok(())
            }
            Action::AgentsDetected { found } => {
                self.model.agents_found = Some(found);
                Ok(())
            }
            Action::AgentConfigured {
                host,
                configuration,
            } => {
                self.agent_configured(host, &configuration);
                Ok(())
            }
            Action::OpenSystemSettings { pane } => {
                self.open_system_settings(pane);
                Ok(())
            }
            Action::CloseDiskAccessHelper => {
                self.model.disk_access_helper = false;
                Ok(())
            }
            Action::RequestNotifications => {
                if windows::notifications_row(&self.model).is_none() {
                    self.agents_open()?;
                }
                self.follow_notifications();
                let answer = self.channel.request_notifications()?;
                if let Some(runtime) = self.model.runtime.as_mut() {
                    runtime.notifications = answer;
                }
                self.refresh()
            }
            Action::MenuOnScreen { shows } => {
                self.model.windows.menu_on_screen = shows;
                if shows && windows::notifications_row(&self.model).is_some() {
                    self.refresh_status(NotificationsRead::Read)?;
                }
                Ok(())
            }
            Action::BackgroundChecked { status } => {
                self.background_checked(status);
                Ok(())
            }
            Action::AppLoginItemChecked { status, refused } => {
                self.app_login_item_checked(status, refused);
                Ok(())
            }
            // Quitting stops the app and its status item; the runtime keeps running.
            Action::QuitOvercoil => {
                self.model.effects.push(Effect::QuitApp);
                Ok(())
            }
            // The shortcut opens and closes the menu as a click on the icon does, while there is
            // a menu to open.
            Action::PressMenuShortcut => {
                if windows::menu(&self.model).is_some() {
                    self.model.effects.push(Effect::ToggleMenu);
                }
                Ok(())
            }
            // Another app holds the shortcut: the app goes on without it, showing nothing.
            Action::MenuShortcutTaken { shortcut } => {
                self.waits.logs.push(format!(
                    "menu shortcut {} not registered: another app registered it first",
                    shortcut.written()
                ));
                Ok(())
            }
        }
    }

    /// Records what the platform read of the background item and, while the runtime can't be
    /// reached, asks for the one step that can bring it back (decision 0004): registering an item
    /// that isn't registered, or starting a helper launchd holds but that isn't running. Each step
    /// is asked for once until the runtime is reached again, so a helper that keeps failing is
    /// never restarted in a loop. An item the person switched off is left as they set it, and a
    /// copy outside the installed locations asks for nothing.
    fn background_checked(&mut self, status: BackgroundStatus) {
        self.model.background = Some(status);
        if self.model.runtime_error.is_none() || !self.model.placement.is_installed() {
            return;
        }
        let steps = &mut self.model.background_steps;
        match status {
            BackgroundStatus::NotRegistered | BackgroundStatus::NotFound if !steps.registration => {
                // Registering starts the helper, so no restart follows it.
                steps.registration = true;
                steps.restart = true;
                self.model.effects.push(Effect::RegisterBackground);
            }
            BackgroundStatus::Enabled if !steps.restart => {
                steps.restart = true;
                self.model.effects.push(Effect::RestartRuntime);
            }
            _ => {}
        }
    }

    fn review_mut(&mut self) -> Result<&mut ReviewModel, ActionError> {
        self.model.review.as_mut().ok_or(ActionError::NoReviewOpen)
    }

    fn recovery_mut(&mut self) -> Result<&mut RecoveryModel, ActionError> {
        self.model
            .recovery
            .as_mut()
            .ok_or(ActionError::NoRecoveryOpen)
    }

    /// Ends the presence step of the decision whose ask `token` names without sending anything:
    /// the challenge is dropped, and the decision returns to its choices, with the core's
    /// sentence when the dialog failed and without a message when the person cancelled it.
    fn end_presence(&mut self, token: u64, failure: Option<&str>) -> Result<(), ActionError> {
        match self.answered(token) {
            Some(asker) => self.end_wait(asker, failure),
            None => Err(ActionError::NoPresenceAsked),
        }
    }

    // Clients.

    /// Reads the requests waiting for the person from `client.pending`, and brings an open
    /// clients view up to date with them: an approval whose request no longer waits closes.
    /// A runtime that doesn't serve the read leaves none known.
    fn refresh_enrollments(&mut self) -> Result<(), ActionError> {
        let pending = match self.channel.pending_enrollments() {
            Ok(pending) => Some(pending),
            Err(ChannelError::Refused(error)) if error.code == "unknown_operation" => None,
            Err(error) => return Err(error.into()),
        };
        if let (Some(pending), Some(clients)) = (&pending, self.model.clients.as_mut())
            && clients.approval.as_ref().is_some_and(|approval| {
                !pending
                    .iter()
                    .any(|request| request.enrollment_id == approval.decision.enrollment_id)
            })
        {
            clients.approval = None;
        }
        self.model.enrollment_requests = pending;
        self.settle_setup_clients()
    }

    /// Saves the secret the decision window's secret page or the Secrets window's Replace field
    /// asked for, after Touch ID, with the value from the shell's secure field
    /// (`decision.secret_set`). The value goes to the approval channel and nowhere else: it is not
    /// an [`Action`], and neither the model, the state nor an error holds it.
    pub fn set_secret(&mut self, value: SecretInput) -> Result<(), ActionError> {
        self.model.effects.clear();
        self.model.notice = None;
        self.end_overdue_waits(self.config.clock.now());
        let outcome = self.save_secret(&value);
        drop(value);
        if let Err(error) = &outcome {
            self.notice_for(error);
        }
        self.rederive();
        outcome
    }

    fn save_secret(&mut self, value: &SecretInput) -> Result<(), ActionError> {
        // The decision window's secret page waits for the value once the person authenticated.
        if self.decision_awaits_secret() {
            return self.save_page_secret(value);
        }
        // The Secrets window's Replace field waits for it the same way.
        if self.window_awaits_secret() {
            return self.save_window_secret(value);
        }
        Err(ActionError::NoSecretSheetOpen)
    }

    /// Reads every schedule and what `schedule.show` says of each, for the menu's pause and
    /// resume and the lines that name a command's schedule.
    fn read_schedules(&mut self) -> Result<(), ActionError> {
        // Every page, in the runtime's order.
        let mut listed = Vec::new();
        let mut served = true;
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = ScheduleListParams {
                page: cursor.take().map(|cursor| Page {
                    limit: None,
                    cursor: Some(Some(cursor)),
                }),
                ..ScheduleListParams::default()
            };
            let Some(listing) = ops::served(ops::schedule_list(&mut self.client, &params))? else {
                served = false;
                break;
            };
            listed.extend(listing.items);
            match listing.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        self.model.schedules_served = Some(served);
        self.model.schedules = listed;
        let mut details = BTreeMap::new();
        for schedule in &self.model.schedules {
            if let Some(detail) =
                ops::served(ops::schedule_show(&mut self.client, &schedule.schedule_id))?
            {
                details.insert(schedule.schedule_id.clone(), detail);
            }
        }
        // A flow's schedule numbers its steps as the flow's outline does.
        let flows: Vec<String> = details
            .values()
            .filter(|detail| detail.step_forecasts.is_some())
            .map(|detail| detail.core.command_id.clone())
            .collect();
        self.model.schedule_details = details;
        for flow in flows {
            self.know_graph(&flow)?;
        }
        if self.model.watching_schedules.is_none() && self.model.schedules_served == Some(true) {
            let params = EventsWatchParams {
                topics: vec![Topic::Schedules],
            };
            self.model.watching_schedules =
                Some(ops::served(ops::events_watch(&mut self.client, &params))?.is_some());
        }
        Ok(())
    }

    /// Reads the schedules again when a `schedule.changed` arrived since the last look, so what
    /// names a schedule follows the runtime.
    fn follow_schedule_events(&mut self) -> Result<(), ActionError> {
        let changed = self
            .events
            .iter()
            .any(|event| event.event == EventName::ScheduleChanged.as_str());
        if changed {
            self.read_schedules()?;
        }
        Ok(())
    }

    /// Every slot `secret.list` lists, every page of it; none when the runtime doesn't serve it.
    fn list_secret_slots(&mut self) -> Result<Option<Vec<SecretEntry>>, ActionError> {
        let mut listed = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = PageParams {
                page: Some(Page {
                    limit: None,
                    cursor: cursor.clone().map(Some),
                }),
            };
            let Some(listing) = ops::served(ops::secret_list(&mut self.client, &params))? else {
                return Ok(None);
            };
            listed.extend(listing.items);
            match listing.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        Ok(Some(listed))
    }

    /// Reads `client.pending` and every page of `client.list` into the clients model setup's
    /// connect step and the Connections window read, keeping an approval whose request still
    /// waits.
    pub(crate) fn read_clients(&mut self) -> Result<(), ActionError> {
        let pending = self.channel.pending_enrollments()?;
        self.model.enrollment_requests = Some(pending.clone());
        let clients = self.client_listing()?;
        let approval = self
            .model
            .clients
            .take()
            .and_then(|clients| clients.approval)
            .filter(|approval| {
                pending
                    .iter()
                    .any(|request| request.enrollment_id == approval.decision.enrollment_id)
            });
        // The Connections window lists the same clients, so a connection made from it shows there
        // at once.
        self.model.windows.clients.clone_from(&clients);
        self.model.clients = Some(ClientsModel { clients, approval });
        self.settle_setup_clients()
    }

    /// Reads the clients into the clients model when nothing has read them yet, so a relaunch
    /// with a host already connected says so; every decision about a client reads them again.
    fn read_clients_once(&mut self) -> Result<(), ActionError> {
        if self.model.clients.is_none() {
            let clients = self.client_listing()?;
            self.model.clients = Some(ClientsModel {
                clients,
                approval: None,
            });
        }
        Ok(())
    }

    /// Takes a fresh `client.list` as what every surface says of the clients: the Connections
    /// window's rows and the cards setup and those rows share, so a client disconnected from the
    /// window loses its badge and gets Connect back at once, not only its row's other parts.
    pub(crate) fn take_clients(&mut self, clients: Option<Vec<ClientEntry>>) {
        self.model.windows.clients.clone_from(&clients);
        match self.model.clients.as_mut() {
            Some(model) => model.clients = clients,
            None => {
                self.model.clients = Some(ClientsModel {
                    clients,
                    approval: None,
                });
            }
        }
    }

    /// Every page of `client.list`, enrolled and revoked clients alike, or none when the runtime
    /// doesn't serve it.
    fn client_listing(&mut self) -> Result<Option<Vec<ClientEntry>>, ActionError> {
        let mut listed = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = ClientListParams {
                states: None,
                page: Some(Page {
                    limit: None,
                    cursor: cursor.clone().map(Some),
                }),
            };
            let Some(listing) = ops::served(ops::client_list(&mut self.client, &params))? else {
                return Ok(None);
            };
            listed.extend(listing.items);
            match listing.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        Ok(Some(listed))
    }

    /// Opens a System Settings pane. Full Disk Access can't be requested programmatically, so
    /// while the runtime's latest check hasn't found it on, opening its pane also puts up the
    /// panel whose icon the person drags into the pane's list.
    fn open_system_settings(&mut self, pane: SettingsPane) {
        if pane == SettingsPane::FullDiskAccess
            && self
                .model
                .runtime
                .as_ref()
                .is_none_or(|runtime| runtime.full_disk_access != FullDiskAccess::Granted)
        {
            self.model.disk_access_helper = true;
        }
        // From the menu it opens over what the person looks at, so the menu closes, as any row
        // that opens something closes it.
        if pane == SettingsPane::Notifications {
            self.follow_notifications();
            if self.model.windows.menu_on_screen {
                self.model.effects.push(Effect::CloseMenu);
            }
        }
        self.model.effects.push(Effect::OpenSystemSettings { pane });
    }

    /// Has the timer read the helper's notification settings again for [`NOTIFICATIONS_FOLLOWED_MS`]
    /// from now, so the menu's row goes once the person allowed them, with the menu closed too.
    fn follow_notifications(&mut self) {
        self.model.windows.notifications_followed_until = Some(
            self.config
                .clock
                .now()
                .saturating_add(NOTIFICATIONS_FOLLOWED_MS),
        );
    }

    // Loading.

    /// Reads `runtime.status`: the runtime's state, integrity, settings and latest Full Disk
    /// Access check, which the menu, setup and the drag-in panel follow, and the helper's
    /// notification settings, read again or as the runtime last read them.
    fn refresh_status(&mut self, notifications: NotificationsRead) -> Result<(), ActionError> {
        match ops::runtime_status(&mut self.client, notifications) {
            Ok(status) => {
                // The grant landed: the panel to drag Overcoil in has done its work.
                if status.full_disk_access == FullDiskAccess::Granted {
                    self.model.disk_access_helper = false;
                }
                self.model.presence = status.settings.presence.clone();
                self.model.runtime = Some(status);
                self.model.runtime_error = None;
                self.model.background_steps = BackgroundSteps::default();
                self.follow_open_at_login();
                Ok(())
            }
            Err(ClientError::Transport(error)) => {
                self.model.runtime = None;
                self.model.runtime_error = Some(ClientError::Transport(error.clone()));
                // Only the app can read the background item, so it says why the runtime is
                // away (decision 0004); only the installed copy reads it, since a read points
                // the item at the copy that made it.
                if self.model.placement.is_installed() {
                    self.model.effects.push(Effect::CheckBackground);
                }
                Err(ClientError::Transport(error).into())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// How the timer's status gets the helper's notification settings: read again only while
    /// setup's permissions step or the open menu's row shows them, or shortly after the person
    /// pressed the row's button, since they may have just changed them in System Settings or
    /// answered the system's prompt, and as last read otherwise, since every read leaves its
    /// lines in the system log (`spec/protocol/operations.md`, `runtime.status`).
    fn notifications_read(&self) -> NotificationsRead {
        let in_setup = self
            .model
            .setup
            .as_ref()
            .is_some_and(|setup| setup.page == SetupPage::Permissions);
        let windows = &self.model.windows;
        let followed = windows
            .notifications_followed_until
            .is_some_and(|until| self.config.clock.now() < until);
        let in_menu = (windows.menu_on_screen || followed)
            && windows::notifications_row(&self.model).is_some();
        if in_setup || in_menu {
            NotificationsRead::Read
        } else {
            NotificationsRead::LastRead
        }
    }

    fn refresh(&mut self) -> Result<(), ActionError> {
        // The app's own login item is read once the app opens, whether or not the runtime
        // answers, so it can follow the settings file's `open_at_login` (decision 0015).
        self.ask_app_login_item_once();
        self.refresh_status(NotificationsRead::Read)?;
        // What names what flows left for the person is read again from the start.
        self.model.person.runs.clear();
        self.model.person.graphs.clear();
        let roots = ops::served(ops::root_list(&mut self.client))?;
        let roots_served = roots.is_some();
        self.model.roots = roots.map(|listing| listing.items).unwrap_or_default();
        self.read_commands()?;
        self.model.failures = self.read_failures()?;
        self.model.task_problems = self.read_task_problems()?;
        self.read_schedules()?;
        self.read_clients_once()?;
        self.name_principals()?;
        // The setup window opens by itself once a session while the runtime lists no registered
        // folder (`spec/design/core-screens.md`, onboarding).
        if roots_served
            && self.model.roots.is_empty()
            && !self.model.setup_offered
            && self.model.setup.is_none()
        {
            self.offer_setup();
        }
        self.refresh_status(self.notifications_read())?;
        self.follow_pending()
    }

    /// Reads every page of `command.list` into the command list. The timer reads the whole list
    /// every 2 seconds, so each page is as long as a page may be: one request reads up to
    /// `PAGE_LIMIT_MAX` commands, where the default page holds a quarter of them.
    fn read_commands(&mut self) -> Result<(), ActionError> {
        let mut commands = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            // The Commands window lists archived commands too, so the person can restore one.
            let params = CommandListParams {
                archived: Some(true),
                page: Some(Page {
                    limit: Some(overcoil_protocol::ops::PAGE_LIMIT_MAX),
                    cursor: cursor.clone().map(Some),
                }),
                ..CommandListParams::default()
            };
            let listing = ops::command_list(&mut self.client, &params)?;
            commands.extend(listing.items);
            match listing.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        self.model.commands = commands;
        // The Commands window turns Run off for a command whose inputs a run from it can not
        // give, which only `command.show` says, and says a file's own run setting for a command
        // no approval records one for, which only its source says; a result window's Run again
        // asks for Touch ID by that setting too.
        if self.model.windows.commands_open {
            self.read_file_facts()?;
        } else if self.model.windows.result.is_some() {
            self.read_run_settings()?;
        }
        Ok(())
    }

    /// For each command whose latest run failed, reads its runs from `history.list`, newest
    /// first, and counts the latest ones that ended the way the latest did: the same state and the
    /// same summary, which names why.
    fn read_failures(&mut self) -> Result<BTreeMap<String, FailureGroup>, ActionError> {
        let failing: Vec<String> = self
            .model
            .commands
            .iter()
            .filter(|entry| {
                entry
                    .core
                    .last_run
                    .as_ref()
                    .is_some_and(|last| status::is_failure(last.state))
            })
            .filter_map(|entry| entry.core.id.clone())
            .collect();
        let mut groups = BTreeMap::new();
        for id in failing {
            let mut group: Option<(String, FailureGroup)> = None;
            let mut cursor: Option<String> = None;
            'pages: for _ in 0..MAX_PAGES {
                let params = HistoryListParams {
                    kinds: Some(vec![SubjectKind::Run]),
                    command: Some(Some(id.clone())),
                    page: Some(Page {
                        limit: None,
                        cursor: cursor.clone().map(Some),
                    }),
                    ..HistoryListParams::default()
                };
                let listing = ops::history_list(&mut self.client, &params)?;
                for entry in listing.items {
                    match &mut group {
                        None => {
                            let failed = RunState::ALL
                                .iter()
                                .find(|state| state.as_str() == entry.state)
                                .is_some_and(|state| status::is_failure(*state));
                            let Some(run_id) = entry.run_id.filter(|_| failed) else {
                                break 'pages;
                            };
                            group = Some((
                                entry.state,
                                FailureGroup {
                                    run_id,
                                    count: 1,
                                    summary: entry.summary,
                                    since: entry.at,
                                    cause: None,
                                },
                            ));
                        }
                        Some((state, same))
                            if *state == entry.state && same.summary == entry.summary =>
                        {
                            same.count += 1;
                            same.since = entry.at;
                        }
                        Some(_) => break 'pages,
                    }
                }
                match listing.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
            if let Some((_, mut group)) = group {
                group.cause = self.failure_cause(&group.run_id)?;
                groups.insert(id, group);
            }
        }
        Ok(groups)
    }

    /// Why a grouped failure ended as it did, in words, from the latest run's record, which the
    /// runs it groups share, since they share its summary; none for a record the runtime doesn't
    /// give or one that says no more than the summary. A flow's run has no process, so only the
    /// runtime's sentence says why it failed; a command's run names no process that started only
    /// when its process couldn't be spawned, or when it never reached its start.
    fn failure_cause(&mut self, run_id: &str) -> Result<Option<String>, ActionError> {
        let run = match ops::run_status(&mut self.client, run_id) {
            Ok(status) => status.run,
            Err(ClientError::Refused(_)) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        Ok(match run.state {
            RunState::TimedOut => Some(strings::CAUSE_TIMED_OUT.to_owned()),
            RunState::InterruptedUnknown => Some(strings::CAUSE_INTERRUPTED.to_owned()),
            RunState::Failed if run.flow.is_some() => None,
            RunState::Failed => match run.process_outcome.as_ref() {
                Some(ProcessOutcome {
                    exit_code: Some(code),
                    ..
                }) => Some(strings::cause_exit_code(*code)),
                Some(ProcessOutcome {
                    signal: Some(signal),
                    ..
                }) => Some(strings::cause_signal(signal)),
                Some(ProcessOutcome {
                    spawn_error: Some(_),
                    ..
                }) => Some(strings::CAUSE_NO_PROCESS.to_owned()),
                None if run.started_at.is_none() => Some(strings::CAUSE_NO_PROCESS.to_owned()),
                Some(_) | None => None,
            },
            _ => None,
        })
    }

    /// For each command whose latest run finished while its routine reports the task unfinished
    /// or failed, reads its latest runs from `history.list`, newest first: who asked for the
    /// latest, and the recent history the problem lists.
    fn read_task_problems(&mut self) -> Result<BTreeMap<String, TaskProblem>, ActionError> {
        let candidates: Vec<(String, String, bool)> = self
            .model
            .commands
            .iter()
            .filter_map(|entry| {
                let last = entry.core.last_run.as_ref()?;
                let status = last
                    .task_outcome
                    .as_ref()
                    .filter(|outcome| outcome.result_file == ResultFileState::Valid)?
                    .status?;
                let failed = match status {
                    TaskStatus::Incomplete => false,
                    TaskStatus::Failed => true,
                    TaskStatus::Complete => return None,
                };
                (last.state == RunState::Succeeded)
                    .then(|| (entry.core.id.clone(), last.run_id.clone(), failed))
                    .and_then(|(id, run, failed)| id.map(|id| (id, run, failed)))
            })
            .collect();
        let mut problems = BTreeMap::new();
        for (id, run_id, failed) in candidates {
            let mut problem: Option<TaskProblem> = None;
            let mut cursor: Option<String> = None;
            'pages: for _ in 0..MAX_PAGES {
                let params = HistoryListParams {
                    kinds: Some(vec![SubjectKind::Run]),
                    command: Some(Some(id.clone())),
                    page: Some(Page {
                        limit: None,
                        cursor: cursor.clone().map(Some),
                    }),
                    ..HistoryListParams::default()
                };
                let listing = ops::history_list(&mut self.client, &params)?;
                for entry in listing.items {
                    match &mut problem {
                        None => {
                            if entry.run_id.as_deref() != Some(run_id.as_str()) {
                                // The history moved on since the listing; the next refresh reads
                                // it again.
                                break 'pages;
                            }
                            problem = Some(TaskProblem {
                                run_id: run_id.clone(),
                                failed,
                                scheduled: entry.schedule_id.is_some(),
                                at: entry.at.clone(),
                                recent: vec![entry],
                            });
                        }
                        Some(found) => found.recent.push(entry),
                    }
                    if problem
                        .as_ref()
                        .is_some_and(|found| found.recent.len() >= RECENT_RUNS)
                    {
                        break 'pages;
                    }
                }
                match listing.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
            if let Some(problem) = problem {
                problems.insert(id, problem);
            }
        }
        Ok(problems)
    }

    /// What a command's review reads from the runtime: its object, its file, its revisions,
    /// its profiles, its examples, the saved secret names, the approved file, the
    /// clients that wrote it, and for a flow its graph and children, with the flows that use it.
    fn load_review(&mut self, reference: &str) -> Result<ReviewModel, ActionError> {
        if self.model.command(reference).is_none() {
            return Err(ActionError::UnknownCommand(reference.to_owned()));
        }
        let show = ops::command_show(&mut self.client, reference)?;
        let source = ops::served(ops::command_source(&mut self.client, reference))?;
        let revisions = ops::served(ops::command_revisions(&mut self.client, reference))?
            .map(|listing| listing.items);
        // The approval names each profile at the revision read here. No preview is read: it
        // binds inputs, and the review binds none.
        let mut profiles = Vec::new();
        for name in show.authored.iter().flat_map(|a| a.profiles.iter()) {
            let lookup = match ops::profile_show(&mut self.client, name) {
                Ok(shown) => ProfileLookup::Shown(shown),
                Err(error) if error.is_refusal("unknown_operation") => ProfileLookup::Unserved,
                Err(error) if error.is_refusal("not_found") => ProfileLookup::NotFound,
                Err(error) => return Err(error.into()),
            };
            profiles.push((name.clone(), lookup));
        }
        // A re-approval starts from the scope and the slots the approval in force granted. The
        // policy is the file's run setting's, which the version's page sets.
        let in_force = show
            .core
            .approval
            .as_ref()
            .filter(|_| show.core.review_state == Some(ReviewState::NeedsReview));
        // An `exact` scope in force is carried as it was. One that holds a masked value can't
        // be: the app never learns the value, and widening it to any inputs is not the person's
        // choice to make by default, so the re-approval starts from asking before each run.
        let inputs_in_force =
            in_force.and_then(|approval| review::unmasked_inputs(approval.scope.as_ref()));
        let scope = if inputs_in_force.is_some() {
            ScopeChoice::InputsInForce
        } else {
            ScopeChoice::AnyInputs
        };
        let grants = show
            .authored
            .iter()
            .flat_map(|a| a.env.iter())
            .filter(|variable| variable.kind == EnvKind::Secret)
            .map(|variable| {
                let slot = variable.slot.clone().unwrap_or_default();
                GrantChoice {
                    granted: in_force.is_some_and(|approval| {
                        approval
                            .secret_grants
                            .iter()
                            .any(|grant| grant.slot == slot && grant.variable == variable.name)
                    }),
                    slot,
                    variable: variable.name.clone(),
                }
            })
            .collect();
        // The engine's status for this version and the current examples, which the approval
        // records and which needs the person's override when it failed.
        let listing =
            match show.core.id.as_deref() {
                Some(id) => ops::served(ops::example_list(&mut self.client, id, false)).or_else(
                    |error| match error {
                        ClientError::Refused(_) => Ok(None),
                        other => Err(other),
                    },
                )?,
                None => None,
            };
        let example_cases = listing.as_ref().map_or(0, |listing| listing.cases.len());
        let examples = listing.and_then(|listing| {
            examples::current_line(&listing, show.core.executable_digest.as_deref())
        });
        // Which slots have a value: Approve stays off until every slot the file names has one.
        let valued_slots = self
            .list_secret_slots()?
            .map(|entries| entries.into_iter().map(|entry| entry.slot).collect());
        let approved = self.approved_source(reference, &show, revisions.as_deref())?;
        let flow = self.read_flow_review(&show)?;
        let used_by = self.read_used_by(&show)?;
        Ok(ReviewModel {
            examples,
            scope,
            inputs_in_force,
            policy: RunPolicy::Confirm,
            example_cases,
            valued_slots,
            approved,
            flow,
            used_by,
            show,
            source,
            profiles,
            grants,
            forecast: flow_approval::ForecastRead::NotAsked,
        })
    }

    /// The file of the revision an approval last covered, when it isn't the one under review:
    /// the approval in force's, or else the latest revision `command.revisions` says an
    /// admission named. A revision whose bytes the store no longer keeps, or that the runtime
    /// doesn't serve, is said as such and never read again.
    fn approved_source(
        &mut self,
        reference: &str,
        show: &CommandShowResult,
        revisions: Option<&[RevisionEntry]>,
    ) -> Result<ApprovedSource, ActionError> {
        let current = show.core.full_file_revision.as_deref();
        let from_revisions = || {
            revisions?
                .iter()
                .filter(|revision| revision.approved_at.is_some())
                .max_by(|a, b| a.approved_at.cmp(&b.approved_at))
                .map(|revision| revision.full_file_revision.clone())
        };
        let Some(revision) = show
            .core
            .approval
            .as_ref()
            .map(|approval| approval.full_file_revision.clone())
            .or_else(from_revisions)
            .filter(|revision| Some(revision.as_str()) != current)
        else {
            return Ok(ApprovedSource::None);
        };
        let retained = revisions
            .and_then(|revisions| {
                revisions
                    .iter()
                    .find(|entry| entry.full_file_revision == revision)
            })
            .is_none_or(|entry| entry.source_retained);
        if !retained {
            return Ok(ApprovedSource::Unkept);
        }
        match ops::command_source_at(&mut self.client, reference, &revision) {
            Ok(source) => Ok(ApprovedSource::Kept(source)),
            // `not_found`, `payload_expired` or an unserved operation: the bytes aren't there to
            // compare with, and the review shows the full code.
            Err(ClientError::Refused(_)) => Ok(ApprovedSource::Unkept),
            Err(other) => Err(other.into()),
        }
    }

    /// The title of the flow that handed a detached run off, from its flow run's record; none
    /// for any other run, and for one whose flow run the runtime doesn't give, which then says
    /// nothing of where it came from rather than guess. It reads the flow run's record only when
    /// `known` isn't it.
    fn handed_off_by(
        &mut self,
        run: &Run,
        known: Option<&Run>,
    ) -> Result<Option<String>, ActionError> {
        let Some(parent) = run.parent.as_ref().filter(|parent| parent.detached) else {
            return Ok(None);
        };
        if let Some(known) = known.filter(|known| known.run_id == parent.run_id) {
            return Ok(Some(self.model.summary_title(&known.command)));
        }
        match ops::run_status(&mut self.client, &parent.run_id) {
            Ok(status) => Ok(Some(self.model.summary_title(&status.run.command))),
            Err(ClientError::Refused(_)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Reads a run: its record, all of its output, its result and its artifacts.
    /// `held` is the flow of an earlier read of the same run, whose ended steps aren't read again.
    fn read_run(
        &mut self,
        run_id: &str,
        held: Option<&flow_run::FlowRunModel>,
    ) -> Result<RunModel, ActionError> {
        let status = ops::run_status(&mut self.client, run_id)?;
        let chunks = self.read_output(run_id)?;
        let result = ops::served(ops::result_get(&mut self.client, run_id))?;
        let title = self.model.summary_title(&status.run.command);
        let mut flow = self.read_shown_flow(&status.run, held)?;
        if let Some(flow) = flow.as_mut().filter(|_| !result::ended(status.run.state)) {
            self.read_latest_lines(flow)?;
        }
        // A flow's run has read its parent's record already.
        let known = status.run.parent.as_ref().and_then(|parent| {
            flow.as_ref()
                .and_then(|flow| flow.runs.get(&parent.run_id))
                .cloned()
        });
        let handed_off_by = self.handed_off_by(&status.run, known.as_ref())?;
        let failed_step = match flow.as_ref() {
            Some(flow) if result::ended(status.run.state) => flow.failed_step(&self.model),
            _ => None,
        };
        let mut shown = ShownFiles::default();
        if result::ended(status.run.state) {
            let mut left = result::FILE_TEXT_BYTES;
            if let Some(flow) = &flow {
                self.read_step_files(flow, result.as_ref(), &mut left, &mut shown)?;
            } else if let Some(read) = &result {
                let files = result::deliverables(&self.model.support, &status.run.run_id, read);
                self.read_file_texts(&status.run, files, &mut left, &mut shown)?;
            }
        }
        Ok(RunModel {
            run: status.run,
            title,
            chunks,
            result,
            handed_off_by,
            failed_step,
            shown,
            flow,
        })
    }

    /// All of a run's output, page by page.
    fn read_output(
        &mut self,
        run_id: &str,
    ) -> Result<Vec<overcoil_protocol::envelope::Chunk>, ActionError> {
        let mut chunks = Vec::new();
        let mut after_seq = 0;
        for _ in 0..MAX_PAGES {
            let output = ops::run_output(
                &mut self.client,
                &RunOutputParams {
                    run_id: run_id.to_owned(),
                    after_seq: Some(after_seq),
                    limit: None,
                    streams: None,
                },
            )?;
            let received = output.chunks.len();
            chunks.extend(output.chunks);
            if output.complete || received == 0 || output.next_seq <= after_seq {
                break;
            }
            after_seq = output.next_seq;
        }
        Ok(chunks)
    }

    /// Adds `files`, which `run` named, to `shown`, each in its run's artifact directory with its
    /// text, read through the runtime and escaped as output is. A file keeps its card when the
    /// runtime refuses it, when it isn't UTF-8 or has nothing to read, and when it passes `left`,
    /// what the window's files have left of `result::FILE_TEXT_BYTES`; and so does every file of
    /// a run that was given a value its output is redacted of, since the runtime doesn't redact
    /// files.
    pub(super) fn read_file_texts(
        &mut self,
        run: &Run,
        files: Vec<result::Deliverable>,
        left: &mut u64,
        shown: &mut ShownFiles,
    ) -> Result<(), ActionError> {
        let redacts = result::redacts(run);
        for file in files {
            let mut text = None;
            if let Some(name) = file.artifact.as_deref().filter(|_| !redacts && *left > 0) {
                match ops::artifact_read(&mut self.client, &run.run_id, name, *left) {
                    Ok(served) => {
                        text = result::file_text(&served);
                        if text.is_some() {
                            *left = left.saturating_sub(served.length);
                        }
                    }
                    Err(ClientError::Refused(_)) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            shown.files.push((file, text));
        }
        Ok(())
    }

    // Recovery from integrity lockdown.

    fn open_recovery(&mut self) -> Result<(), ActionError> {
        let in_lockdown = self
            .model
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.lockdown.is_some());
        if !in_lockdown {
            return Err(ActionError::NotInLockdown);
        }
        // The folders, commands and schedules are read with every refresh; the
        // clients are read here, so the person reviews them before choosing.
        let clients = self.list_clients(Some(vec![
            EnrollmentState::Enrolled,
            EnrollmentState::Revoked,
        ]))?;
        self.model.recovery = Some(RecoveryModel {
            clients,
            selected: None,
            challenge: None,
            stage: RecoveryStage::Choosing,
        });
        Ok(())
    }

    /// Selects a resolution on the page. It decides nothing: Recover asks for the selected one.
    /// The selection holds still while the dialog is up or the decision is on its way, so what
    /// is sent is what the page showed.
    fn select_recovery(&mut self, resolution: RecoveryResolution) -> Result<(), ActionError> {
        let recovery = self.recovery_mut()?;
        if matches!(
            recovery.stage,
            RecoveryStage::Authenticating | RecoveryStage::Sending
        ) {
            return Err(ActionError::DecisionIncomplete(
                "the recovery waits for presence".to_owned(),
            ));
        }
        recovery.selected = Some(resolution);
        Ok(())
    }

    /// Asks the runtime for the challenge that binds the recovery with this resolution, then the
    /// shell for presence, with a reason that names the resolution. Recovery always needs
    /// presence (`spec/policy/presence.md`). Nothing is asked while an earlier ask waits.
    fn choose_recovery(&mut self, resolution: RecoveryResolution) -> Result<(), ActionError> {
        let stage = self.recovery_mut()?.stage.clone();
        if matches!(
            stage,
            RecoveryStage::Authenticating | RecoveryStage::Sending
        ) {
            return Err(ActionError::DecisionIncomplete(
                "the recovery waits for presence".to_owned(),
            ));
        }
        let decision = Decision::Recovery(Recovery { resolution });
        let issued = self.channel.challenge(&decision);
        let recovery = self.recovery_mut()?;
        recovery.selected = Some(resolution);
        match issued {
            Ok(challenge) => {
                let seconds =
                    presence::dialog_seconds(&challenge.challenge, self.config.clock.now());
                let recovery = self.recovery_mut()?;
                recovery.challenge = Some(challenge.challenge);
                recovery.stage = RecoveryStage::Authenticating;
                self.ask_presence(
                    PresenceAsker::Recovery,
                    labels::resolution_reason(resolution).to_owned(),
                    seconds,
                );
                Ok(())
            }
            Err(error) => {
                recovery.challenge = None;
                recovery.stage = RecoveryStage::Failed {
                    cause: FailureCause::NoChallenge,
                    message: error::refusal_text(&error),
                };
                Err(error.into())
            }
        }
    }

    /// Sends the recovery with the assertion for its challenge. On success the lockdown is over,
    /// and everything is read again from the new chain.
    fn confirm_recovery(&mut self, presence: PresenceResult) -> Result<(), ActionError> {
        let recovery = self.recovery_mut()?;
        let (Some(resolution), Some(challenge)) = (recovery.selected, recovery.challenge.take())
        else {
            return Err(ActionError::DecisionIncomplete(
                "no challenge was issued for this recovery".to_owned(),
            ));
        };
        let assertion = PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: challenge.challenge,
            decision_fingerprint: challenge.decision_fingerprint,
            method: presence.method,
            authenticated_at: presence.authenticated_at,
        };
        recovery.stage = RecoveryStage::Sending;
        let decision = Decision::Recovery(Recovery { resolution });
        match self.channel.send(&decision, Some(&assertion)) {
            Ok(_) => {
                self.model.recovery = None;
                self.refresh()
            }
            Err(error) => {
                self.recovery_mut()?.stage = RecoveryStage::Failed {
                    cause: FailureCause::Refused,
                    message: error::refusal_text(&error),
                };
                Err(error.into())
            }
        }
    }

    // Approving unchanged commands again after a re-trust.

    fn reapproval_mut(&mut self) -> Result<&mut ReapprovalModel, ActionError> {
        self.model
            .reapproval
            .as_mut()
            .ok_or(ActionError::NoReapprovalOpen)
    }

    /// Reads the page with every command the runtime offers checked.
    fn open_reapproval(&mut self) -> Result<(), ActionError> {
        if reapproval::offered(&self.model).is_empty() {
            return Err(ActionError::NothingToReapprove);
        }
        self.model.reapproval = Some(ReapprovalModel {
            unchecked: BTreeSet::new(),
            step: Vec::new(),
            challenge: None,
            stage: ApprovalStage::Deciding,
        });
        Ok(())
    }

    /// Checks or unchecks a command the page lists. Nothing changes while the presence dialog is
    /// up or the decision is on its way, so what is sent is what was shown.
    fn toggle_reapproval(&mut self, id: String) -> Result<(), ActionError> {
        let listed = reapproval::offered(&self.model)
            .iter()
            .any(|(entry, _)| entry.core.id.as_ref() == Some(&id));
        let reapproval = self.reapproval_mut()?;
        if matches!(
            reapproval.stage,
            ApprovalStage::Authenticating | ApprovalStage::Sending
        ) {
            return Err(ActionError::DecisionIncomplete(
                "the decision waits for presence".to_owned(),
            ));
        }
        if !listed {
            return Err(ActionError::NotOfferedAgain(id));
        }
        if !reapproval.unchecked.remove(&id) {
            reapproval.unchecked.insert(id);
        }
        Ok(())
    }

    /// Why the step was refused, naming the command the runtime names.
    fn reapproval_failure(&self, error: &ChannelError) -> String {
        match error {
            ChannelError::Refused(refusal) => {
                let command = refusal.details.get("command_id").and_then(|id| id.as_str());
                let title = command
                    .and_then(|id| self.model.command(id))
                    .map(model::title_of)
                    .or_else(|| command.map(str::to_owned));
                match title {
                    Some(title) => strings::reapproval_refused(
                        &title,
                        refusal
                            .details
                            .get("reason")
                            .and_then(|reason| reason.as_str()),
                        &refusal.message,
                    ),
                    None => error::refusal_text(error),
                }
            }
            other => error::refusal_text(other),
        }
    }

    /// Asks the runtime for the one challenge that binds every checked command, then the shell
    /// for presence. The step is kept as built from what the page shows, and it is what goes
    /// out once the person authenticates.
    fn ask_reapproval_presence(&mut self) -> Result<(), ActionError> {
        let stage = self.reapproval_mut()?.stage.clone();
        if matches!(
            stage,
            ApprovalStage::Authenticating | ApprovalStage::Sending
        ) {
            return Err(ActionError::DecisionIncomplete(
                "the decision waits for presence".to_owned(),
            ));
        }
        let step = match self.model.reapproval.as_ref() {
            Some(reapproval) => reapproval::step(&self.model, reapproval),
            None => return Err(ActionError::NoReapprovalOpen),
        };
        if step.is_empty() {
            return Err(ActionError::NothingToReapprove);
        }
        let count = step.len();
        let decision = Decision::Reapproval(Reapproval {
            commands: step.clone(),
        });
        // Approving versions again goes at once when the settings file turned their presence
        // off.
        if !decision.asks_presence(&self.model.presence) {
            let reapproval = self.reapproval_mut()?;
            reapproval.step = step;
            reapproval.stage = ApprovalStage::Sending;
            return self.send_reapproval(None);
        }
        match self.channel.challenge(&decision) {
            Ok(challenge) => {
                let seconds =
                    presence::dialog_seconds(&challenge.challenge, self.config.clock.now());
                let reapproval = self.reapproval_mut()?;
                reapproval.step = step;
                reapproval.challenge = Some(challenge.challenge);
                reapproval.stage = ApprovalStage::Authenticating;
                self.ask_presence(
                    PresenceAsker::Reapproval,
                    strings::reapproval_presence_reason(count),
                    seconds,
                );
                Ok(())
            }
            Err(error) => {
                let message = self.reapproval_failure(&error);
                let reapproval = self.reapproval_mut()?;
                reapproval.challenge = None;
                reapproval.stage = ApprovalStage::Failed {
                    cause: FailureCause::NoChallenge,
                    message,
                };
                // The commands are read again, so one that no longer qualifies leaves the list.
                let _ = self.refresh();
                Err(error.into())
            }
        }
    }

    /// Sends the step the challenge was issued for with the assertion. On success the page
    /// closes and everything is read again with the commands approved and the chosen schedules
    /// reconnected; on a refusal nothing was approved, and the page reads the commands again.
    fn confirm_reapproval(&mut self, presence: PresenceResult) -> Result<(), ActionError> {
        let reapproval = self.reapproval_mut()?;
        let Some(challenge) = reapproval.challenge.take() else {
            return Err(ActionError::DecisionIncomplete(
                "no challenge was issued for this step".to_owned(),
            ));
        };
        let assertion = PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: challenge.challenge,
            decision_fingerprint: challenge.decision_fingerprint,
            method: presence.method,
            authenticated_at: presence.authenticated_at,
        };
        reapproval.stage = ApprovalStage::Sending;
        self.send_reapproval(Some(assertion))
    }

    /// Sends the step kept on the page, with the assertion when its presence was asked.
    fn send_reapproval(&mut self, assertion: Option<PresenceAssertion>) -> Result<(), ActionError> {
        let step = std::mem::take(&mut self.reapproval_mut()?.step);
        let decision = Decision::Reapproval(Reapproval { commands: step });
        match self.channel.send(&decision, assertion.as_ref()) {
            Ok(_) => {
                self.model.reapproval = None;
                self.refresh()
            }
            Err(error) => {
                let message = self.reapproval_failure(&error);
                self.reapproval_mut()?.stage = ApprovalStage::Failed {
                    cause: FailureCause::Refused,
                    message,
                };
                let _ = self.refresh();
                Err(error.into())
            }
        }
    }

    /// Reads `run.pending`. A runtime that doesn't serve it has no run waiting. Every run it
    /// lists is the person's to answer: a principal's, a flow's step run, and a flow's own run,
    /// which starts no process and whose confirmation shows what it allows instead.
    fn load_pending(&mut self) -> Result<(), ActionError> {
        self.model.pending = match self.channel.pending() {
            Ok(pending) => pending.runs,
            Err(ChannelError::Refused(error)) if error.code == "unknown_operation" => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        Ok(())
    }

    /// The timer's and the activation's refresh: the runtime's status, so a Full Disk Access
    /// grant the person just switched on or off shows without a full reload (decision 0008),
    /// then the command list, the waiting runs and enrollments, then what the menu bar extra
    /// lists, and last what Stream Deck holds while an installer the app opened is pending.
    fn refresh_pending(&mut self) -> Result<(), ActionError> {
        self.refresh_status(self.notifications_read())?;
        // The runtime announces no change of its catalogue (`spec/protocol/operations.md`,
        // `events.watch`), so a file that joined a folder while the app runs, and waits for its
        // approval, is found only by reading the list again.
        self.read_commands()?;
        self.follow_pending()
    }

    /// What the timer reads after the status and the command list, which `refresh` has just
    /// read in full.
    fn follow_pending(&mut self) -> Result<(), ActionError> {
        // What the subscriptions delivered by now, the status read's included, for each follower
        // below to read.
        self.events = self.client.take_events();
        self.load_pending()?;
        self.read_person()?;
        self.follow_schedule_events()?;
        self.refresh_enrollments()?;
        self.read_decisions()?;
        self.read_windows()?;
        self.follow_stream_deck_installer();
        // Last, once the status, what waits and the windows are read: the updater's state, and
        // the start of a staged update when nothing runs or waits.
        self.read_update()
    }

    /// A link's item (`spec/design/core-screens.md`, notifications): anything waiting opens the
    /// decision window at its page, a flow's item the page of what its run left first, a run that
    /// ended its result, the lockdown the recovery page, and missing Full Disk Access System
    /// Settings with the panel to drag Overcoil in. A link only chooses what shows; it decides
    /// nothing. Any other URL is refused and never echoed.
    fn open_item(&mut self, url: &str) -> Result<(), ActionError> {
        let item = match confirmation::link_of(url).ok_or(ActionError::UnknownItemUrl)? {
            confirmation::Link::Item(item) => item,
            confirmation::Link::Menu => {
                // With the icon hidden there is no menu, and the link opens nothing. A link that
                // started the app arrives before the launch's first read, so it waits for the
                // read that tells whether there is a menu (`rederive_raising`).
                if windows::menu(&self.model).is_some() {
                    self.model.effects.push(Effect::OpenMenu);
                } else if windows::menu_unread(&self.model) {
                    self.model.windows.menu_asked = true;
                }
                return Ok(());
            }
            confirmation::Link::NeedsYou => return self.open_needs_you(),
        };
        let last_run = |model: &Model, command_id: &str| {
            model
                .command(command_id)
                .and_then(|entry| entry.core.last_run.as_ref())
                .map(|last| last.run_id.clone())
        };
        let (run_id, command_id) = match item {
            // A link to a waiting run, a notification's among them, opens its page asking for
            // its Touch ID, as its Needs you row does. What waits is read first, since the link
            // may name a run that joined after the last read.
            confirmation::Item::Run(run_id) => {
                let run_id = run_id.to_owned();
                self.load_pending()?;
                self.read_decisions()?;
                let page = DecisionPage::Run {
                    run_id: run_id.clone(),
                };
                if decision::pages(&self.model).contains(&page) {
                    self.asked = Some(AppWindow::Decisions);
                    return self.open_run_page(page);
                }
                self.asked = Some(AppWindow::Result);
                return self.open_result(&run_id);
            }
            confirmation::Item::Failures(command_id) => (
                self.model
                    .failures
                    .get(command_id)
                    .map(|group| group.run_id.clone())
                    .or_else(|| last_run(&self.model, command_id)),
                Some(command_id.to_owned()),
            ),
            confirmation::Item::Findings(command_id) | confirmation::Item::Finished(command_id) => {
                (
                    last_run(&self.model, command_id),
                    Some(command_id.to_owned()),
                )
            }
            confirmation::Item::Blocked(command_id) => (None, Some(command_id.to_owned())),
            // A command that waits for approval may have joined since the list was read.
            confirmation::Item::Approval(command_id) => {
                let command_id = command_id.to_owned();
                self.read_commands()?;
                (None, Some(command_id))
            }
            confirmation::Item::Request(request_id) => {
                let page = DecisionPage::Request {
                    request_id: request_id.to_owned(),
                };
                return self.open_waiting_page(page);
            }
            confirmation::Item::Enrollment(enrollment_id) => {
                let page = DecisionPage::Connect {
                    enrollment_id: enrollment_id.to_owned(),
                };
                self.refresh_enrollments()?;
                return self.open_waiting_page(page);
            }
            confirmation::Item::Lockdown => {
                self.asked = Some(AppWindow::Decisions);
                return self.open_decisions(Some(DecisionPage::Recovery));
            }
            confirmation::Item::FullDiskAccess => {
                return self.perform(Action::OpenSystemSettings {
                    pane: SettingsPane::FullDiskAccess,
                });
            }
            confirmation::Item::Flow(origin) => {
                let origin = origin.to_owned();
                self.load_pending()?;
                self.read_person()?;
                self.read_decisions()?;
                let page = person::first_left_by(&self.model, &origin);
                let page = page.filter(|page| decision::pages(&self.model).contains(page));
                self.asked = Some(AppWindow::Decisions);
                return self.open_decisions(page);
            }
        };
        self.read_decisions()?;
        let pages = decision::pages(&self.model);
        if let Some(run_id) = run_id {
            let page = DecisionPage::Run {
                run_id: run_id.clone(),
            };
            if pages.contains(&page) {
                self.asked = Some(AppWindow::Decisions);
                return self.open_decisions(Some(page));
            }
            self.asked = Some(AppWindow::Result);
            return self.open_result(&run_id);
        }
        let page = command_id
            .map(|command_id| DecisionPage::Command { command_id })
            .filter(|page| pages.contains(page));
        self.asked = Some(AppWindow::Decisions);
        self.open_decisions(page)
    }

    /// The Needs you link: the decision window at the first page waiting, read again first, as
    /// that page's Needs you row opens it, a waiting run's asking for its Touch ID. With nothing
    /// waiting it opens nothing.
    fn open_needs_you(&mut self) -> Result<(), ActionError> {
        self.load_pending()?;
        self.read_decisions()?;
        let open = decision::waiting_rows(&self.model)
            .rows
            .into_iter()
            .next()
            .map_or_else(
                || Action::OpenDecisions {
                    page: decision::pages(&self.model).into_iter().next(),
                },
                |row| row.open,
            );
        self.perform(open)
    }

    /// Opens the decision window at `page` when it still waits, read again first, and otherwise
    /// at the window's first page: a link to something answered meanwhile shows what waits now.
    fn open_waiting_page(&mut self, page: DecisionPage) -> Result<(), ActionError> {
        self.read_decisions()?;
        let page = Some(page).filter(|page| decision::pages(&self.model).contains(page));
        self.asked = Some(AppWindow::Decisions);
        self.open_decisions(page)
    }

    // The run result.

    /// Every artifact `artifact.list` names for a run, page by page; none when the runtime
    /// doesn't serve it.
    fn list_artifacts(
        &mut self,
        run_id: &str,
    ) -> Result<Option<Vec<overcoil_protocol::ops::ArtifactEntry>>, ActionError> {
        let mut listed = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let Some(listing) =
                ops::served(ops::artifact_list(&mut self.client, run_id, cursor.take()))?
            else {
                return Ok(None);
            };
            listed.extend(listing.items);
            match listing.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        Ok(Some(listed))
    }

    /// Reads the clients once the command list names a writer or a proposer `client.list` hasn't been
    /// asked for, so each is named by the name its enrollment gave it; one it doesn't list is
    /// left unnamed and not asked for again.
    fn name_principals(&mut self) -> Result<(), ActionError> {
        let wanted = self.model.principals_to_name();
        if wanted.is_empty() {
            return Ok(());
        }
        for client in self.list_clients(None)? {
            let name = labels::client_label(&client.name);
            self.model.principals.insert(client.principal_id, name);
        }
        for principal in wanted {
            if !self.model.principals.contains_key(&principal) {
                self.model.principals_unnamed.insert(principal);
            }
        }
        Ok(())
    }

    /// Every client `client.list` names in the given states, all of them when none are given,
    /// page by page. A runtime that doesn't serve it leaves none.
    fn list_clients(
        &mut self,
        states: Option<Vec<EnrollmentState>>,
    ) -> Result<Vec<ClientEntry>, ActionError> {
        let mut listed = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = ClientListParams {
                states: states.clone(),
                page: Some(Page {
                    limit: None,
                    cursor: cursor.clone().map(Some),
                }),
            };
            let Some(listing) = ops::served(ops::client_list(&mut self.client, &params))? else {
                break;
            };
            listed.extend(listing.items);
            match listing.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        Ok(listed)
    }
}

/// The readable notice an error object makes.
fn notice_of(error: &ProtocolError) -> Notice {
    Notice {
        code: error.code.clone(),
        text: error.message.clone(),
        next_step: error.next_step.as_ref().map(|step| step.text.clone()),
    }
}

/// The snapshot the model makes.
fn derive(model: &Model) -> State {
    let mut state = State {
        running_times: Vec::new(),
        notice: model.notice.clone(),
        effects: model.effects.clone(),
        disk_access_helper: model.disk_access_helper.then(disk_access_helper),
        decision_window: decision::derive(model),
        setup: model.setup.as_ref().map(|open| setup::derive(model, open)),
        appearance: windows::appearance(model),
        menu: windows::menu(model),
        menu_shortcut: windows::menu_shortcut(model),
        move_question: moving::question(model),
        stop_question: windows::stop_question(model),
        result_window: windows::result_window(model),
        secrets_window: windows::secrets_window(model),
        schedules_window: windows::schedules_window(model),
        commands_window: windows::commands_window(model),
        connections_window: windows::connections_window(model),
    };
    state.running_times = running_times::derive(model, &state);
    state
}

/// The windows a snapshot holds open, in the order the shell opens them.
/// Which windows a derivation brings forward with the keyboard.
#[derive(Debug, Clone, Copy)]
enum Raising<'a> {
    /// None: the timer's read, a plain read again, or a report of what the platform did.
    Nothing,
    /// After the person's action, given the windows open before it: each window it opened, and
    /// the one it asked for by name.
    Persons(&'a [AppWindow]),
    /// After the Touch ID dialog answered a decision that still waited for it: the window whose
    /// press asked for it, which the answer names (`AppCore::answered`).
    Asked,
}

fn open_windows(state: &State) -> Vec<AppWindow> {
    [
        (AppWindow::Decisions, state.decision_window.is_some()),
        (AppWindow::Setup, state.setup.is_some()),
        (AppWindow::Result, state.result_window.is_some()),
        (AppWindow::Secrets, state.secrets_window.is_some()),
        (AppWindow::Schedules, state.schedules_window.is_some()),
        (AppWindow::Commands, state.commands_window.is_some()),
        (AppWindow::Connections, state.connections_window.is_some()),
        (AppWindow::StopQuestion, state.stop_question.is_some()),
        (AppWindow::MoveQuestion, state.move_question.is_some()),
    ]
    .into_iter()
    .filter_map(|(window, open)| open.then_some(window))
    .collect()
}

/// The panel to drag Overcoil into the Full Disk Access list.
fn disk_access_helper() -> DiskAccessHelperView {
    DiskAccessHelperView {
        title: strings::DISK_ACCESS_HELPER_TITLE.to_owned(),
        line: strings::DISK_ACCESS_HELPER_LINE.to_owned(),
        item_label: strings::WORDMARK.to_owned(),
        close_label: strings::CLOSE.to_owned(),
        close: Action::CloseDiskAccessHelper,
    }
}

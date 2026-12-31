//! The menu, a run's result window and the app's windows (`spec/design/core-screens.md`, the
//! menu, run result, the Secrets, Schedules, Commands and Connections windows).
//!
//! Every decision a window's button makes goes on the approval channel with the presence it
//! needs, as the decision window's do: Replace, Delete, Enable, Restore, Add folder and a
//! button switch turned on over an approval that covers the file ask for Touch ID; Disable,
//! Archive, a switch turned off, Disconnect, Withdraw and the schedules' pause and resume take
//! effect at once. The menu decides nothing itself: each of its rows opens something. Pausing
//! schedules and disconnecting a client ask once whether the flows they started stop or finish,
//! while any runs.

use std::collections::{BTreeMap, BTreeSet};

use overcoil_format::{Button, RunSetting};
use overcoil_protocol::decisions::{
    RootDecision, RunningFlows, ScheduleChoice, ScheduleDecision, SetButtonsDecision,
};
use overcoil_protocol::ops::ScheduleCore;
use overcoil_protocol::ops::{
    Appearance, Capability, CatalogueState, ClientEntry, ClientKind, CommandCore, CommandEntry,
    EnableRefusal, EnrollmentState, HistoryEntry, HistoryListParams, InvocationParams,
    Notifications, Page, RaycastRefusalReason, RequesterKind, ReviewState, RootEntry, Run,
    RunPolicy, RunState, SubjectKind,
};
use overcoil_protocol::presence::{
    PRESENCE_ASSERTION_VERSION, PresenceAssertion, PresenceDecision,
};
use overcoil_protocol::scheduling::ScheduleState;
use serde_json::Value as Json;

use crate::client::{ClientError, ProtocolClient, ops};

use super::channel::{
    ApprovalChannel, ChannelError, Decision, LifecycleDecision, RemoveRoot, RevokeClient,
    SecretInput, SecretSlot,
};
use super::copied::{CopiedControl, RaycastFolderPlace};
use super::error::ActionError;
use super::low_risk::Asks;
use super::model::{
    CameFrom, Model, PauseModel, ResultWindowModel, RunningFlowModel, StopKind, StopModel,
    ValueWait, WindowKind, WindowPress,
};
use super::state::{
    AgentHost, AppWindow, AppearanceChoice, AppearanceOptionView, AppearanceSwitchView,
    ApprovalStage, ArchivedRowView, BackgroundStatus, ButtonSwitchView, CommandRowView,
    CommandsWindowView, ConnectionRowView, ConnectionsWindowView, DecisionPage, Effect,
    FailureCause, FolderGroupView, GrantLineView, MenuChipView, MenuIconView, MenuItemRowView,
    MenuNotificationsButtonView, MenuNotificationsView, MenuRecentView, MenuRunView, MenuShortcut,
    MenuView, Notice, OutputEntry, PresenceResult, ResultBackView, ResultCheckView, ResultFileView,
    ResultFoldView, ResultOutputView, ResultWindowView, RowIcon, RowIconButtonView, RowTone,
    ScheduleRowView, SchedulesFooterGlyph, SchedulesNoteGlyph, SchedulesWindowView, SecretAddView,
    SecretFieldView, SecretRowView, SecretsWindowView, SettingsPane, SetupToolCardView, StatusPart,
    StopQuestionView, TimeStyle, Tone, WindowButtonView, WindowQuestionView, WordmarkView,
};
use super::status::{time, words};
use super::{Action, AppCore, WindowAction, labels, result, running_flows, strings};

/// How many ended runs the menu's Recent lists.
const RECENT_MOST: usize = 5;
/// How many runs past their boundary the menu's Running lists.
const RUNNING_MOST: usize = 5;
/// How many history entries the menu reads for both, newest first.
const HISTORY_READ: u64 = 50;
/// How many lines of output a result shows before the whole log.
const RESULT_TAIL_LINES: usize = 12;
/// The most lines of output a result shows whole, and a run that succeeded shows open; more
/// start with the last lines, folded when the run succeeded.
const RESULT_OPEN_LINES: u64 = 12;
/// The most drawn lines of a file's text that show whole, and how many a longer one shows first:
/// in a flow's result, where its steps follow, and in a command's own.
const FLOW_TEXT_LINES: (usize, usize) = (8, 6);
const RESULT_TEXT_LINES: (usize, usize) = (20, 16);

// The menu.

/// The wordmark's two parts, as the menu's head and setup's welcome set them.
pub(crate) fn wordmark() -> WordmarkView {
    WordmarkView {
        strong: strings::ENGINE_MENU_WORDMARK_STRONG.to_owned(),
        rest: strings::ENGINE_MENU_WORDMARK_REST.to_owned(),
    }
}

/// The menu's shortcut in force while there is a menu to open: the settings file's
/// `menu_bar.shortcut` from the last status read, or its default before one, and none while the
/// file turns it off.
pub(crate) fn menu_shortcut(model: &Model) -> Option<MenuShortcut> {
    menu(model)?;
    model
        .runtime
        .as_ref()
        .map_or_else(
            || overcoil_protocol::ops::MenuBarSettings::default().shortcut,
            |runtime| runtime.settings.menu_bar.shortcut,
        )
        .map(MenuShortcut::from)
}

/// Whether the core has yet to read whether there is a menu: the settings file's `menu_bar.show`
/// isn't known to be false, and neither what the menu lists nor that the runtime doesn't answer
/// has been read.
pub(crate) fn menu_unread(model: &Model) -> bool {
    let hidden = model
        .runtime
        .as_ref()
        .is_some_and(|runtime| !runtime.settings.menu_bar.show);
    !hidden && !model.windows.menu_read && model.runtime_error.is_none()
}

/// Needs you's first row while macOS lets the helper post nothing (`spec/design/core-screens.md`,
/// the menu): none while the helper may post, isn't there to, or the settings file asks for no
/// notification.
pub(crate) fn notifications_row(model: &Model) -> Option<MenuNotificationsView> {
    let runtime = model.runtime.as_ref()?;
    if runtime.settings.notifications.both_off() {
        return None;
    }
    let button =
        |label: &str, accessibility_label: &str, action: Action| MenuNotificationsButtonView {
            label: label.to_owned(),
            accessibility_label: accessibility_label.to_owned(),
            action,
        };
    let (detail, button, state) = match super::asking::shown(model)? {
        Notifications::Authorized | Notifications::Unavailable => return None,
        Notifications::NotAsked => (
            strings::MENU_NOTIFICATIONS_NOT_ASKED,
            Some(button(
                strings::ONBOARD_ALLOW,
                strings::MENU_NOTIFICATIONS_ALLOW_LABEL,
                Action::RequestNotifications,
            )),
            None,
        ),
        Notifications::Asking => (
            strings::MENU_NOTIFICATIONS_NOT_ASKED,
            None,
            Some(strings::ONBOARD_ASKING.to_owned()),
        ),
        Notifications::Refused => (
            strings::MENU_NOTIFICATIONS_REFUSED,
            Some(button(
                strings::TRY_AGAIN,
                strings::MENU_NOTIFICATIONS_TRY_AGAIN_LABEL,
                Action::RequestNotifications,
            )),
            None,
        ),
        Notifications::Off => (
            strings::MENU_NOTIFICATIONS_OFF,
            Some(button(
                strings::OPEN_SYSTEM_SETTINGS,
                strings::MENU_NOTIFICATIONS_SETTINGS_LABEL,
                Action::OpenSystemSettings {
                    pane: SettingsPane::Notifications,
                },
            )),
            None,
        ),
    };
    Some(MenuNotificationsView {
        title: strings::MENU_NOTIFICATIONS_TITLE.to_owned(),
        detail: detail.to_owned(),
        button,
        state,
    })
}

/// The menu, once the core has read what it shows.
pub(crate) fn menu(model: &Model) -> Option<MenuView> {
    let settings = model.runtime.as_ref().map(|runtime| &runtime.settings);
    // The icon shows while the settings file's `menu_bar.show` is true, and the menu while the
    // core has read what it lists or knows the runtime doesn't answer, so the person always
    // has a way to see why.
    if settings.is_some_and(|settings| !settings.menu_bar.show) {
        return None;
    }
    if !model.windows.menu_read && model.runtime_error.is_none() {
        return None;
    }
    // The head says nothing of a runtime that answers, so its chip is never read as a run under
    // way; it shows only while something is wrong.
    let chip = match (&model.runtime, &model.runtime_error) {
        (Some(_), None) => None,
        _ => {
            // A helper launchd holds that doesn't answer isn't responding; one it doesn't hold
            // is stopped.
            let word = match model.background {
                Some(BackgroundStatus::Enabled | BackgroundStatus::Unknown) | None => {
                    strings::ENGINE_MENU_NOT_RESPONDING
                }
                Some(
                    BackgroundStatus::RequiresApproval
                    | BackgroundStatus::NotRegistered
                    | BackgroundStatus::NotFound,
                ) => strings::ENGINE_MENU_STOPPED,
            };
            Some(MenuChipView {
                word: word.to_owned(),
                tone: Tone::Failure,
                help: super::status::away(model).detail.to_owned(),
            })
        }
    };
    let super::decision::WaitingRows {
        rows: needs_you,
        count: pages,
    } = super::decision::waiting_rows(model);
    let notifications = notifications_row(model);
    let waiting = pages + usize::from(notifications.is_some());
    let all_running: Vec<MenuRunView> = model
        .windows
        .runs
        .iter()
        .filter(|entry| entry.state == RunState::Running.as_str())
        .filter_map(|entry| running_row(model, entry))
        .collect();
    let icon = MenuIconView {
        running: !all_running.is_empty(),
        needs_you: waiting > 0,
        label: strings::status_item_label(waiting as u64, all_running.len() as u64, 0),
    };
    let running: Vec<MenuRunView> = all_running.into_iter().take(RUNNING_MOST).collect();
    let recent: Vec<MenuRecentView> = model
        .windows
        .runs
        .iter()
        .filter(|entry| state_of(entry).is_some_and(result::ended))
        .filter_map(|entry| recent_row(model, entry))
        .take(RECENT_MOST)
        .collect();
    let commands = model
        .commands
        .iter()
        .filter(|entry| model.has_row(entry))
        .count();
    let secrets = model.windows.secrets.as_ref().map(Vec::len);
    let connections = connected(model).count();
    let appearance = settings
        .map(|settings| settings.appearance)
        .unwrap_or_default();
    Some(MenuView {
        icon,
        title: strings::ENGINE_MENU_TITLE.to_owned(),
        wordmark: wordmark(),
        chip,
        stray_copy: (!model.placement.is_installed()).then(strings::stray_copy_note),
        needs_you_label: (waiting > 0).then(|| strings::engine_menu_needs_you(waiting)),
        notifications,
        needs_you,
        running_label: (!running.is_empty())
            .then(|| strings::ENGINE_MENU_RUNNING_SECTION.to_owned()),
        running,
        recent_label: (!recent.is_empty()).then(|| strings::ENGINE_MENU_RECENT.to_owned()),
        recent,
        commands: item(
            strings::ENGINE_MENU_COMMANDS,
            Some(commands.to_string()),
            Action::from(WindowAction::OpenCommandsWindow),
        ),
        secrets: item(
            strings::ENGINE_MENU_SECRETS,
            secrets.map(|count| count.to_string()),
            Action::from(WindowAction::OpenSecretsWindow),
        ),
        connections: item(
            strings::ENGINE_MENU_CONNECTIONS,
            model
                .windows
                .clients
                .is_some()
                .then(|| connections.to_string()),
            Action::from(WindowAction::OpenConnectionsWindow),
        ),
        schedules: schedules_row(model),
        appearance: AppearanceSwitchView {
            label: strings::ENGINE_MENU_APPEARANCE.to_owned(),
            options: [
                (Appearance::System, strings::ENGINE_MENU_APPEARANCE_SYSTEM),
                (Appearance::Light, strings::ENGINE_MENU_APPEARANCE_LIGHT),
                (Appearance::Dark, strings::ENGINE_MENU_APPEARANCE_DARK),
            ]
            .into_iter()
            .map(|(option, label)| AppearanceOptionView {
                label: label.to_owned(),
                selected: option == appearance,
                action: Action::SetAppearance {
                    appearance: choice(option),
                },
            })
            .collect(),
        },
        open_settings: shortcut_item(
            strings::ENGINE_MENU_SETTINGS,
            strings::ENGINE_MENU_SETTINGS_KEY,
            Action::from(WindowAction::OpenSettingsFile),
        ),
        quit: shortcut_item(
            strings::ENGINE_MENU_QUIT,
            strings::ENGINE_MENU_QUIT_KEY,
            Action::QuitOvercoil,
        ),
    })
}

/// The appearance the windows and the menu draw in: the settings file's, once the runtime said.
pub(crate) fn appearance(model: &Model) -> Option<AppearanceChoice> {
    model
        .runtime
        .as_ref()
        .map(|runtime| choice(runtime.settings.appearance))
}

fn choice(appearance: Appearance) -> AppearanceChoice {
    match appearance {
        Appearance::System => AppearanceChoice::System,
        Appearance::Light => AppearanceChoice::Light,
        Appearance::Dark => AppearanceChoice::Dark,
    }
}

fn item(label: &str, detail: Option<String>, action: Action) -> MenuItemRowView {
    MenuItemRowView {
        label: label.to_owned(),
        detail,
        shortcut: None,
        action,
    }
}

/// A foot row with its keyboard shortcut in place of a count.
fn shortcut_item(label: &str, shortcut: &str, action: Action) -> MenuItemRowView {
    MenuItemRowView {
        label: label.to_owned(),
        detail: None,
        shortcut: Some(shortcut.to_owned()),
        action,
    }
}

/// The schedules that are on and the ones paused among those the Schedules window shows, by ID in
/// the runtime's order. A schedule under review is neither: it runs nothing until its command is
/// approved again.
fn on_and_paused(model: &Model) -> (Vec<&str>, Vec<&str>) {
    let of = |state: ScheduleState| -> Vec<&str> {
        model
            .schedules
            .iter()
            .filter(|schedule| schedule.state == state && model.schedule_shown(schedule))
            .map(|schedule| schedule.schedule_id.as_str())
            .collect()
    };
    (of(ScheduleState::Enabled), of(ScheduleState::Paused))
}

/// Schedules, with how many are active and how many paused, opening the Schedules window.
fn schedules_row(model: &Model) -> MenuItemRowView {
    let (on, paused) = on_and_paused(model);
    item(
        strings::ENGINE_MENU_SCHEDULES,
        strings::engine_menu_schedules(on.len(), paused.len()),
        Action::from(WindowAction::OpenSchedulesWindow),
    )
}

/// The clients a Connections row shows: enrolled ones that aren't the app.
fn connected(model: &Model) -> impl Iterator<Item = &overcoil_protocol::ops::ClientEntry> {
    model.windows.clients.iter().flatten().filter(|client| {
        client.state == EnrollmentState::Enrolled && client.kind != ClientKind::App
    })
}

fn state_of(entry: &HistoryEntry) -> Option<RunState> {
    RunState::ALL
        .iter()
        .copied()
        .find(|state| state.as_str() == entry.state)
}

/// The title of the command a listed run ran: the catalogue's while the command is in it, and
/// otherwise the title the run was requested under, then the name it recorded, as its result
/// names it, so a run of a command removed since keeps its title; its ID only when its record
/// couldn't be read.
fn entry_title(model: &Model, entry: &HistoryEntry) -> String {
    let record = entry
        .run_id
        .as_deref()
        .and_then(|run_id| model.windows.records.get(run_id))
        .and_then(Option::as_ref);
    match record.filter(|run| !run.command.name.is_empty() || run.command.title.is_some()) {
        Some(run) => model.summary_title(&run.command),
        None => entry
            .command_id
            .as_deref()
            .map(|id| model.title_for(id, id))
            .unwrap_or_default(),
    }
}

/// Whether the menu lists the run: a step run is its flow's, which the menu lists instead.
pub(super) fn listed(model: &Model, entry: &HistoryEntry) -> bool {
    let Some(run_id) = entry.run_id.as_deref() else {
        return false;
    };
    match model.windows.records.get(run_id).and_then(Option::as_ref) {
        Some(run) => {
            run.requested_by.kind != RequesterKind::Verification
                && run.parent.as_ref().is_none_or(|parent| parent.detached)
        }
        None => entry.verification_id.is_none(),
    }
}

/// The label of the one item a run was made for, which names it in place of its command: each
/// control and invisible character in it, which a step wrote, as its escape, as an offer's row
/// shows it. None for every other run.
pub(super) fn run_label(run: &Run) -> Option<String> {
    run.item_label
        .as_deref()
        .map(crate::document::output::escaped_text)
}

/// What heads a run's result: its item's label, or its command's title.
pub(super) fn heading(run: &super::model::RunModel) -> String {
    run_label(&run.run).unwrap_or_else(|| run.title.clone())
}

fn running_row(model: &Model, entry: &HistoryEntry) -> Option<MenuRunView> {
    if !listed(model, entry) {
        return None;
    }
    let run_id = entry.run_id.clone()?;
    let record = model.windows.records.get(&run_id).and_then(Option::as_ref);
    let elapsed = record
        .and_then(|run| run.started_at.as_deref())
        .and_then(|started| result::elapsed_seconds(started, model.now));
    // A flow that is stopping says so in place of its step; while a clean-up step is left its
    // row opens the clean-up's page, and otherwise its result as any run's.
    let stopping = record.is_some_and(super::cleanup::stopping);
    let first = if stopping {
        Some(strings::STOPPING.to_owned())
    } else {
        model
            .windows
            .flow_steps
            .get(&run_id)
            .map(|(at, of)| strings::engine_menu_step_of(*at, *of))
    };
    let open = if stopping && super::cleanup::offered(model, &run_id) {
        Action::OpenDecisions {
            page: Some(DecisionPage::Cleanup {
                run_id: run_id.clone(),
            }),
        }
    } else {
        Action::from(WindowAction::OpenResult {
            run_id: run_id.clone(),
        })
    };
    let command = entry_title(model, entry);
    let label = record.and_then(run_label);
    let title = label.clone().unwrap_or_else(|| command.clone());
    let (stop, stop_question) = super::stop_run::menu_parts(model, record, &title);
    let line = strings::engine_menu_running_line(first, elapsed);
    let help = strings::run_name(label.as_deref(), &command);
    Some(MenuRunView {
        accessibility_label: strings::spoken_row(&help, line.as_deref()),
        help,
        line: match (&label, line) {
            (Some(_), Some(line)) => Some(strings::after_command(&line)),
            (_, line) => line,
        },
        command: label.map(|_| command),
        title,
        open,
        run_id,
        stop,
        stop_question,
    })
}

fn recent_row(model: &Model, entry: &HistoryEntry) -> Option<MenuRecentView> {
    if !listed(model, entry) {
        return None;
    }
    let run_id = entry.run_id.clone()?;
    let state = state_of(entry)?;
    let (word, _) = labels::run_outcome_words(state, entry.rejection_code.as_deref());
    let record = model.windows.records.get(&run_id).and_then(Option::as_ref);
    let mut line = vec![time(
        record
            .and_then(|run| run.ended_at.as_deref())
            .unwrap_or(&entry.at),
        TimeStyle::ClockOrShortDay,
    )];
    // A run that didn't start says only that, since it shares the red cross with one that failed
    // and nothing else tells the two apart: why is its result's. Every other run's mark says how
    // it ended, so its line says nothing of how but who started it. The routine's summary stays
    // in the result window and the finish notification, where a long one has room.
    if state == RunState::Rejected {
        line.push(words(strings::SOURCE_SEPARATOR));
        line.push(words(strings::RECENT_DIDNT_START));
    } else if let Some(who) = record.and_then(|run| who_started(model, run)) {
        line.push(words(strings::SOURCE_SEPARATOR));
        line.push(words(who));
    }
    let command = entry_title(model, entry);
    let label = record.and_then(run_label);
    Some(MenuRecentView {
        help: strings::run_name(label.as_deref(), &command),
        title: label.unwrap_or(command),
        word: word.to_owned(),
        tone: outcome_tone(state),
        line,
        open: Action::from(WindowAction::OpenResult {
            run_id: run_id.clone(),
        }),
        run_id,
    })
}

/// A run's tone: a check for one that finished, a cross for one that failed or never started,
/// and neither for one a stop cancelled, whose Recent mark is the grey cross.
fn outcome_tone(state: RunState) -> Tone {
    match state {
        RunState::Succeeded => Tone::Success,
        RunState::Failed
        | RunState::TimedOut
        | RunState::InterruptedUnknown
        | RunState::Rejected => Tone::Failure,
        _ => Tone::Neutral,
    }
}

/// Who started a run, by its source alone (`spec/design/core-screens.md`, who started a run):
/// "manually" for the person's own, a client by the name it goes by in the line that says who
/// asked, and none for a run the record doesn't tie to anyone, which the line never guesses.
pub(crate) fn who_started(model: &Model, run: &Run) -> Option<String> {
    let requested_by = &run.requested_by;
    match requested_by.kind {
        RequesterKind::Schedule => Some(strings::WHO_LINE_SCHEDULED.to_owned()),
        RequesterKind::Principal if result::is_app(requested_by) => {
            Some(strings::WHO_LINE_MANUALLY.to_owned())
        }
        RequesterKind::Principal => Some(match requested_by.principal_kind {
            Some(ClientKind::Raycast) => strings::WHO_LINE_RAYCAST.to_owned(),
            Some(ClientKind::StreamDeck) => strings::WHO_LINE_STREAM_DECK.to_owned(),
            _ => requested_by
                .principal_name
                .as_deref()
                .map_or_else(|| result::principal_name(requested_by), labels::asker_label),
        }),
        RequesterKind::Flow => {
            let parent = run.parent.as_ref().filter(|parent| parent.detached)?;
            let flow = model
                .windows
                .records
                .get(&parent.run_id)
                .and_then(Option::as_ref)?;
            Some(strings::who_line_handed_off_by(
                &model.summary_title(&flow.command),
            ))
        }
        RequesterKind::Verification => None,
    }
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// One of the windows' interactions.
    pub(super) fn window_action(&mut self, act: WindowAction) -> Result<(), ActionError> {
        match act {
            WindowAction::PauseSchedules => {
                let (on, _) = on_and_paused(&self.model);
                let on: Vec<String> = on.into_iter().map(str::to_owned).collect();
                self.pause_schedules(on)
            }
            WindowAction::ResumeSchedules => {
                let (_, paused) = on_and_paused(&self.model);
                let paused: Vec<String> = paused.into_iter().map(str::to_owned).collect();
                self.resume_schedules(&paused)
            }
            WindowAction::OpenSchedulesWindow => {
                self.asked = Some(AppWindow::Schedules);
                self.open_window(WindowKind::Schedules)
            }
            WindowAction::CloseSchedulesWindow => self.close_window(WindowKind::Schedules),
            WindowAction::SchedulesPause { schedule_id } => {
                let on = on_and_paused(&self.model).0.contains(&schedule_id.as_str());
                if !on {
                    return Err(ActionError::NothingToPause);
                }
                self.pause_schedules(vec![schedule_id])
            }
            WindowAction::SchedulesResume { schedule_id } => {
                let paused = on_and_paused(&self.model).1.contains(&schedule_id.as_str());
                if !paused {
                    return Err(ActionError::NothingToResume);
                }
                self.resume_schedules(&[schedule_id])
            }
            act @ (WindowAction::SchedulesEdit { .. }
            | WindowAction::SchedulesEditCancel
            | WindowAction::SchedulesEditKind { .. }
            | WindowAction::SchedulesEditDay { .. }
            | WindowAction::SchedulesEditTime { .. }
            | WindowAction::SchedulesEditEvery { .. }
            | WindowAction::SchedulesEditUnit { .. }
            | WindowAction::SchedulesEditDate { .. }
            | WindowAction::SchedulesEditSave) => self.schedule_edit_action(act),
            WindowAction::AnswerStopQuestion { finish } => self.answer_stop_question(finish),
            WindowAction::CancelStopQuestion => self.cancel_stop_question(),
            WindowAction::MenuStopRun { run_id } => self.menu_stop_run(run_id),
            WindowAction::CommandsStopRun { run_id } => self.commands_stop_run(run_id),
            WindowAction::ResultStopRun => self.result_stop_run(),
            WindowAction::ConfirmStopRun => self.confirm_stop_run(),
            WindowAction::CancelStopRun => self.cancel_stop_run(),
            WindowAction::OpenResult { run_id } => {
                self.asked = Some(AppWindow::Result);
                self.open_result(&run_id)
            }
            WindowAction::OpenStepResult { run_id } => self.open_step_result(&run_id),
            WindowAction::ResultBack => self.result_back(),
            WindowAction::CloseResult => self.close_result(),
            WindowAction::ResultRunAgain => self.result_run_again(),
            WindowAction::CopyResultDetails => self.copy_result_details(),
            WindowAction::CopyResultLink { url } => self.copy_result_link(url),
            WindowAction::ToggleResultLog => self.toggle_result_log(),
            WindowAction::ToggleResultText { path } => self.toggle_result_text(path),
            WindowAction::EditFixNote { text } => self.edit_fix_note(text),
            WindowAction::FixWith { target } => self.fix_with(target),
            WindowAction::CopyFixPrompt => self.copy_fix_prompt(),
            WindowAction::FixHandedOff { outcome } => self.fix_handed_off(outcome),
            WindowAction::OpenSecretsWindow => {
                self.asked = Some(AppWindow::Secrets);
                self.open_window(WindowKind::Secrets)
            }
            WindowAction::CloseSecretsWindow => self.close_window(WindowKind::Secrets),
            WindowAction::SecretsReplace { name } => self.secrets_replace(name),
            WindowAction::SecretsEditName { text } => self.secrets_edit_name(text),
            WindowAction::SecretsEditValue { filled } => {
                self.model.windows.adding_value = filled;
                Ok(())
            }
            WindowAction::SecretsAddSave => self.secrets_add_save(),
            WindowAction::SecretsSave => self.secrets_save(),
            WindowAction::SecretsCancel => self.secrets_cancel(),
            WindowAction::SecretsDelete { name } => self.secrets_delete(name),
            WindowAction::SecretsConfirmDelete => self.secrets_confirm_delete(),
            WindowAction::OpenCommandsWindow => {
                self.asked = Some(AppWindow::Commands);
                self.open_window(WindowKind::Commands)
            }
            WindowAction::CloseCommandsWindow => self.close_window(WindowKind::Commands),
            WindowAction::CommandsSetButton {
                command_id,
                raycast,
                on,
            } => self.commands_set_button(&command_id, raycast, on),
            WindowAction::CommandsRun { command_id } => self.commands_run(command_id),
            WindowAction::CommandsSendRun { command_id } => self.commands_send_run(&command_id),
            WindowAction::CommandsAllowSeveral {
                command_id,
                several,
            } => self.commands_allow_several(&command_id, several),
            WindowAction::CommandsDisable { command_id } => {
                self.commands_lifecycle(&command_id, Lifecycle::Disable)
            }
            WindowAction::CommandsEnable { command_id } => {
                self.commands_lifecycle(&command_id, Lifecycle::Enable)
            }
            WindowAction::CommandsArchive { command_id } => {
                self.commands_lifecycle(&command_id, Lifecycle::Archive)
            }
            WindowAction::CommandsRestore { command_id } => {
                self.commands_lifecycle(&command_id, Lifecycle::Restore)
            }
            WindowAction::CommandsAddFolder => self.commands_add_folder(),
            WindowAction::CommandsRemoveFolder { root_id } => self.commands_remove_folder(root_id),
            WindowAction::CommandsShowFolder { root_id } => self.commands_show_folder(&root_id),
            WindowAction::CommandsConfirmRemoveFolder => self.commands_confirm_remove_folder(),
            WindowAction::CommandsCancelRemoveFolder => self.commands_cancel_remove_folder(),
            WindowAction::OpenConnectionsWindow => {
                self.asked = Some(AppWindow::Connections);
                self.open_window(WindowKind::Connections)
            }
            WindowAction::CloseConnectionsWindow => self.close_window(WindowKind::Connections),
            WindowAction::ConnectionsCopyRaycastFolder => {
                self.copy_raycast_folder(RaycastFolderPlace::Connections);
                Ok(())
            }
            WindowAction::ConnectionsDisconnect { principal_id } => {
                self.connections_disconnect(principal_id)
            }
            WindowAction::ConnectionsWithdraw { principal_id } => {
                self.connections_withdraw(principal_id, Capability::RunsObserveScheduled)
            }
            WindowAction::ConnectionsAllowAgentRuns { principal_id } => {
                self.connections_allow_agent_runs(principal_id)
            }
            WindowAction::ConnectionsWithdrawAgentRuns { principal_id } => {
                self.connections_withdraw(principal_id, Capability::RunsWithoutApproval)
            }
            WindowAction::ConnectionsWithdrawEveryRun { principal_id } => {
                self.connections_withdraw(principal_id, Capability::RunsObserveAll)
            }
            // An agent host's Connect and Install are setup's presses, made from the window.
            WindowAction::ConnectionsConnectAgent { host } => self.connect_agent(host, false),
            WindowAction::ConnectionsInstallAgent { host } => self.install_agent(host, false),
            WindowAction::ConnectionsSetAgentRuns { host, on } => {
                self.connections_set_agent_runs(host, on)
            }
            WindowAction::OpenSettingsFile => self.open_settings_file(),
        }
    }

    /// Reads what the menu and the open windows show: the latest runs with their records, the
    /// saved secrets and the clients.
    pub(super) fn read_windows(&mut self) -> Result<(), ActionError> {
        let params = HistoryListParams {
            kinds: Some(vec![SubjectKind::Run]),
            page: Some(Page {
                limit: Some(HISTORY_READ),
                cursor: None,
            }),
            ..HistoryListParams::default()
        };
        let entries = match ops::served(ops::history_list(&mut self.client, &params))? {
            Some(listing) => listing.items,
            None => Vec::new(),
        };
        let mut records = std::mem::take(&mut self.model.windows.records);
        let were_under_way: BTreeSet<String> = records
            .values()
            .flatten()
            .filter(|run| super::command_runs::under_way(run))
            .map(|run| run.run_id.clone())
            .collect();
        let mut flow_steps = BTreeMap::new();
        let mut runs: Vec<HistoryEntry> = Vec::new();
        for entry in entries {
            let Some(run_id) = entry.run_id.clone() else {
                continue;
            };
            if runs
                .iter()
                .any(|kept| kept.run_id.as_deref() == Some(&run_id))
            {
                continue;
            }
            let state = state_of(&entry);
            let ended = state.is_some_and(result::ended);
            // A run that hasn't ended changes; one that has is read once.
            let known = records.get(&run_id).and_then(Option::as_ref);
            if !ended || known.is_none_or(|run| !result::ended(run.state)) {
                let read = self.windows_record(&run_id)?;
                records.insert(run_id.clone(), read);
            }
            let Some(record) = records.get(&run_id).cloned().flatten() else {
                runs.push(entry);
                continue;
            };
            // A detached run names the flow that handed it off, read once.
            if let Some(parent) = record.parent.as_ref().filter(|parent| parent.detached)
                && !records.contains_key(&parent.run_id)
            {
                let read = self.windows_record(&parent.run_id)?;
                records.insert(parent.run_id.clone(), read);
            }
            if record.state == RunState::Running && record.flow.is_some() {
                let held = self.model.windows.flows.remove(&run_id);
                let read = self.read_shown_flow(&record, held.as_ref());
                if let (Err(_), Some(held)) = (&read, held) {
                    self.model.windows.flows.insert(run_id.clone(), held);
                }
                if let Some(flow) = read? {
                    if let Some(place) = flow.place(&record, self.config.clock.now()) {
                        flow_steps.insert(run_id.clone(), place);
                    }
                    self.model.windows.flows.insert(run_id.clone(), flow);
                }
            }
            runs.push(entry);
        }
        let listed: Vec<String> = runs
            .iter()
            .filter_map(|entry| entry.run_id.clone())
            .collect();
        let parents: Vec<String> = listed
            .iter()
            .filter_map(|run_id| records.get(run_id).cloned().flatten())
            .filter_map(|run| run.parent.map(|parent| parent.run_id))
            .collect();
        records.retain(|run_id, _| listed.contains(run_id) || parents.contains(run_id));
        let secrets = self.list_secret_slots()?;
        let clients = self.client_listing()?;
        self.take_clients(clients);
        let windows = &mut self.model.windows;
        windows.runs = runs;
        windows.records = records;
        windows.flows.retain(|run_id, _| {
            let record = windows.records.get(run_id).and_then(Option::as_ref);
            record.is_some_and(|run| run.state == RunState::Running)
        });
        windows.flow_steps = flow_steps;
        let shown = windows
            .result
            .as_ref()
            .and_then(|open| open.run.flow.as_ref());
        windows.output_seen.retain(|run_id, _| {
            let mut flows = windows.flows.values().chain(shown);
            flows.any(|flow| flow.runs.contains_key(run_id))
        });
        windows.secrets = secrets;
        windows.menu_read = true;
        self.note_run_ends(&were_under_way);
        let windows = &mut self.model.windows;
        if let Some(open) = windows
            .result
            .as_ref()
            .map(|open| open.run.run.run_id.clone())
            && windows
                .result
                .as_ref()
                .is_some_and(|open| !result::ended(open.run.run.state))
        {
            let held = self
                .model
                .windows
                .result
                .as_mut()
                .and_then(|open| open.run.flow.take());
            let read = self.read_run(&open, held.as_ref());
            if let (Err(_), Some(window)) = (&read, self.model.windows.result.as_mut()) {
                window.run.flow = held;
            }
            let run = read?;
            let now = self.config.clock.now();
            if let Some(window) = self.model.windows.result.as_mut() {
                // Run again takes Stop's place once the run ends; it waits a second first.
                if result::ended(run.run.state) {
                    window.again_from = Some(now + RUN_AGAIN_WAITS_MS);
                }
                window.run = run;
            }
        }
        self.follow_run_again()?;
        self.settle_stop_run();
        self.settle_offer_behind()?;
        self.follow_cleanup()
    }

    /// A run's record for the menu; none when the runtime refuses it.
    pub(super) fn windows_record(&mut self, run_id: &str) -> Result<Option<Run>, ActionError> {
        match ops::run_status(&mut self.client, run_id) {
            Ok(status) => Ok(Some(status.run)),
            Err(ClientError::Refused(_)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Settings: the settings file in the person's editor.
    pub(super) fn open_settings_file(&mut self) -> Result<(), ActionError> {
        let home = self.model.home.clone().ok_or(ActionError::NoSettingsFile)?;
        // The file opens in the person's editor, so the menu closes as a macOS menu does.
        self.model.effects.push(Effect::CloseMenu);
        self.model.effects.push(Effect::OpenPath {
            path: format!("{home}/Overcoil/overcoil.yaml"),
        });
        Ok(())
    }

    // Pausing and resuming the schedules (the Schedules window).

    /// Pauses `on`, each at once, or with one Touch ID each when the settings file asks it;
    /// while flows they started run, or not every run that could be one was read, the question
    /// asks first.
    pub(super) fn pause_schedules(&mut self, on: Vec<String>) -> Result<(), ActionError> {
        if on.is_empty() {
            return Err(ActionError::NothingToPause);
        }
        self.window_idle()?;
        let mut flows: Vec<RunningFlowModel> = Vec::new();
        let mut unread = false;
        for schedule_id in &on {
            let (found, short) = self.running_flows_of(schedule_id);
            unread |= short;
            for flow in found {
                if !flows.iter().any(|known| known.run_id == flow.run_id) {
                    flows.push(flow);
                }
            }
        }
        if !running_flows::asks(&flows, unread) {
            return self.send_pauses(&on, None);
        }
        self.model.windows.stop = Some(StopModel {
            kind: StopKind::Pause(on),
            flows: flows.len(),
        });
        Ok(())
    }

    /// Sends a pause of each schedule; a refusal shows in the Schedules window, which then
    /// reads everything again.
    fn send_pauses(
        &mut self,
        schedules: &[String],
        choice: Option<RunningFlows>,
    ) -> Result<(), ActionError> {
        self.model.windows.refusal = None;
        if self.model.pausing.is_some() {
            return Err(ActionError::PresenceRequired);
        }
        if self.model.presence.asks(PresenceDecision::PauseSchedules) {
            self.model.pausing = Some(PauseModel {
                left: schedules.to_vec(),
                choice,
                challenge: None,
                stage: ApprovalStage::Deciding,
            });
            return self.ask_next_pause();
        }
        for schedule_id in schedules {
            let sent = self.channel.send(
                &Decision::Schedule(ScheduleChoice {
                    schedule_id: schedule_id.clone(),
                    decision: ScheduleDecision::Pause {
                        running_flows: choice,
                    },
                }),
                None,
            );
            if let Err(error) = sent {
                self.model.windows.at = WindowKind::Schedules;
                return self.window_failed(error);
            }
        }
        self.refresh()
    }

    /// Asks for the challenge of the next schedule to pause and the person's Touch ID for it;
    /// with none left, the schedules are read again.
    fn ask_next_pause(&mut self) -> Result<(), ActionError> {
        let Some(pausing) = self.model.pausing.as_ref() else {
            return Ok(());
        };
        let Some(schedule_id) = pausing.left.first().cloned() else {
            self.model.pausing = None;
            return self.refresh();
        };
        let decision = Decision::Schedule(ScheduleChoice {
            schedule_id,
            decision: ScheduleDecision::Pause {
                running_flows: pausing.choice,
            },
        });
        match self.channel.challenge(&decision) {
            Ok(challenge) => {
                let seconds =
                    super::presence::dialog_seconds(&challenge.challenge, self.config.clock.now());
                if let Some(pausing) = self.model.pausing.as_mut() {
                    pausing.challenge = Some(challenge.challenge);
                    pausing.stage = ApprovalStage::Authenticating;
                }
                self.ask_presence(
                    super::waits::PresenceAsker::Pause,
                    strings::WINDOW_PRESENCE_REASON.to_owned(),
                    seconds,
                );
                Ok(())
            }
            Err(error) => {
                self.model.pausing = None;
                let _ = self.refresh();
                Err(error.into())
            }
        }
    }

    /// Whether a schedule's pause waits for the presence the shell reports.
    pub(super) fn pause_asks_presence(&self) -> bool {
        self.model.pausing.as_ref().is_some_and(|pausing| {
            pausing.challenge.is_some() && pausing.stage == ApprovalStage::Authenticating
        })
    }

    /// The person authenticated: the schedule the challenge bound pauses with the assertion,
    /// and the next one asks.
    pub(super) fn confirm_pause(&mut self, presence: PresenceResult) -> Result<(), ActionError> {
        let pausing = self
            .model
            .pausing
            .as_mut()
            .ok_or(ActionError::PresenceRequired)?;
        let challenge = pausing
            .challenge
            .take()
            .ok_or(ActionError::PresenceRequired)?;
        if pausing.left.is_empty() {
            self.model.pausing = None;
            return Err(ActionError::PresenceRequired);
        }
        let schedule_id = pausing.left.remove(0);
        pausing.stage = ApprovalStage::Sending;
        let decision = Decision::Schedule(ScheduleChoice {
            schedule_id,
            decision: ScheduleDecision::Pause {
                running_flows: pausing.choice,
            },
        });
        let assertion = PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: challenge.challenge,
            decision_fingerprint: challenge.decision_fingerprint,
            method: presence.method,
            authenticated_at: presence.authenticated_at,
        };
        if let Err(error) = self.channel.send(&decision, Some(&assertion)) {
            self.model.pausing = None;
            let _ = self.refresh();
            return Err(error.into());
        }
        self.ask_next_pause()
    }

    /// A cancelled or failed dialog pauses nothing more; the schedules already paused stay
    /// paused, and a failure says why.
    pub(super) fn end_pause_presence(&mut self, failure: Option<&str>) {
        self.model.pausing = None;
        if let Some(message) = failure {
            self.model.notice = Some(Notice {
                code: "presence_failed".to_owned(),
                text: message.to_owned(),
                next_step: None,
            });
        }
        let _ = self.refresh();
    }

    /// Resumes each of `paused` against the generation its version's tap approved, or none for a
    /// version that runs without approval, with no Touch ID. A schedule the runtime reports
    /// neither for has nothing to resume against.
    pub(super) fn resume_schedules(&mut self, paused: &[String]) -> Result<(), ActionError> {
        self.window_idle()?;
        let paused: Vec<(String, Option<u64>)> = paused
            .iter()
            .filter_map(|schedule_id| {
                let detail = self.model.schedule_details.get(schedule_id)?;
                (!nothing_to_resume(detail))
                    .then(|| (schedule_id.clone(), detail.admission_generation))
            })
            .collect();
        if paused.is_empty() {
            return Err(ActionError::NothingToResume);
        }
        self.model.windows.refusal = None;
        for (schedule_id, generation) in paused {
            let sent = self.channel.send(
                &Decision::Schedule(ScheduleChoice {
                    schedule_id,
                    decision: ScheduleDecision::Resume { generation },
                }),
                None,
            );
            if let Err(error) = sent {
                self.model.windows.at = WindowKind::Schedules;
                return self.window_failed(error);
            }
        }
        self.refresh()
    }

    /// The question's answer: the decision it held, with the person's choice for the flows.
    pub(super) fn answer_stop_question(&mut self, finish: bool) -> Result<(), ActionError> {
        let stop = self
            .model
            .windows
            .stop
            .take()
            .ok_or(ActionError::NoStopQuestion)?;
        let choice = running_flows::choice(true, finish);
        match stop.kind {
            StopKind::Pause(schedules) => self.send_pauses(&schedules, choice),
            StopKind::Disconnect { principal_id, .. } => self.send_disconnect(principal_id, choice),
        }
    }

    pub(super) fn cancel_stop_question(&mut self) -> Result<(), ActionError> {
        self.model.windows.stop = None;
        Ok(())
    }

    // The result window.

    /// Opens a run's result in its window.
    pub(super) fn open_result(&mut self, run_id: &str) -> Result<(), ActionError> {
        let run = self.read_run(run_id, None)?;
        let failed = {
            let record = &run.run;
            let task = run
                .result
                .as_ref()
                .and_then(|result| result.task_outcome.clone())
                .or_else(|| record.task_outcome.clone());
            result::ended(record.state) && result::needs_fixing(record.state, task.as_ref())
        };
        self.model.windows.result = Some(ResultWindowModel {
            run,
            whole: false,
            note: String::new(),
            fix_done: None,
            fix_handing: None,
            follows: None,
            again_from: None,
            came_from: Vec::new(),
            unfolded: BTreeSet::new(),
        });
        self.model.windows.refusal = None;
        // Fix with names what is on this Mac now, so a failed run's window asks again.
        if failed {
            self.model.effects.push(Effect::FindFixTargets);
        }
        // Run again's Touch ID mark, for a command that runs without approval, is its file's.
        self.read_run_settings()
    }

    /// Opens a step's result from its flow's, which the back row then leads to.
    fn open_step_result(&mut self, run_id: &str) -> Result<(), ActionError> {
        let open = self.result_mut()?;
        let mut came_from = open.came_from.clone();
        came_from.push(CameFrom {
            run_id: open.run.run.run_id.clone(),
            title: heading(&open.run),
            unfolded: open.unfolded.clone(),
        });
        self.open_result(run_id)?;
        self.result_mut()?.came_from = came_from;
        Ok(())
    }

    /// Shows the flow's result this step's was opened from, one level a press.
    fn result_back(&mut self) -> Result<(), ActionError> {
        let mut came_from = self.result_mut()?.came_from.clone();
        let Some(flow) = came_from.pop() else {
            return Ok(());
        };
        self.open_result(&flow.run_id)?;
        let open = self.result_mut()?;
        open.came_from = came_from;
        open.unfolded = flow.unfolded;
        Ok(())
    }

    pub(super) fn close_result(&mut self) -> Result<(), ActionError> {
        self.close_window(WindowKind::Result)
    }

    fn result_mut(&mut self) -> Result<&mut ResultWindowModel, ActionError> {
        self.model
            .windows
            .result
            .as_mut()
            .ok_or(ActionError::NoResultOpen)
    }

    pub(super) fn toggle_result_log(&mut self) -> Result<(), ActionError> {
        let open = self.result_mut()?;
        open.whole = !open.whole;
        Ok(())
    }

    /// A long text's row: shows it whole, or its first lines again.
    pub(super) fn toggle_result_text(&mut self, path: String) -> Result<(), ActionError> {
        let open = self.result_mut()?;
        if !open.unfolded.remove(&path) {
            open.unfolded.insert(path);
        }
        Ok(())
    }

    pub(super) fn edit_fix_note(&mut self, text: String) -> Result<(), ActionError> {
        self.result_mut()?.note = text;
        Ok(())
    }

    pub(super) fn copy_result_details(&mut self) -> Result<(), ActionError> {
        let run_id = self.result_mut()?.run.run.run_id.clone();
        let outputs = self.read_failed_outputs();
        let text = super::details::text(&self.model, &outputs, self.config.time_zone.as_deref())
            .ok_or(ActionError::NoResultOpen)?;
        self.copy_from(CopiedControl::ResultDetails { run_id }, text);
        Ok(())
    }

    /// Copy link: the address the result's link button carries, as the core put it there.
    pub(super) fn copy_result_link(&mut self, url: String) -> Result<(), ActionError> {
        let run_id = self.result_mut()?.run.run.run_id.clone();
        self.copy_from(
            CopiedControl::ResultLink {
                run_id,
                url: url.clone(),
            },
            url,
        );
        Ok(())
    }

    /// Copy path on Raycast's folder, at `place`: the folder's whole path.
    pub(super) fn copy_raycast_folder(&mut self, place: RaycastFolderPlace) {
        let text = self.model.raycast_folder();
        self.copy_from(CopiedControl::RaycastFolder(place), text);
    }

    /// Run again: `run.request` as the app with the run's inputs, or the schedule's saved
    /// inputs for a scheduled run of a command that runs on its own, for an approved command or
    /// one that runs without approval, as the Commands window's Run starts it. The window
    /// follows the run it asked for: one that starts at once shows in it straight away, and one
    /// that waits for the person opens its page in the decision window, which asks for Touch ID
    /// at once as a Needs you row does, and shows in it once confirmed.
    pub(super) fn result_run_again(&mut self) -> Result<(), ActionError> {
        let now = self.config.clock.now();
        let open = self.result_mut()?;
        if open.again_from.is_some_and(|from| now < from) {
            return Ok(());
        }
        let run = open.run.run.clone();
        let (command, inputs) =
            again_inputs(&self.model, &run).ok_or(ActionError::NotRunnableAgain)?;
        let show = ops::command_show(&mut self.client, &command)?;
        let params = InvocationParams {
            command,
            inputs,
            expected_schema_digest: show.core.schema_digest.clone(),
        };
        let request_id = self.next_request_id();
        match ops::run_request(&mut self.client, &params, request_id) {
            Ok(requested) if requested.state == RunState::AwaitingConfirmation => {
                self.result_mut()?.follows = Some(requested.run_id.clone());
                self.refresh()?;
                self.asked = Some(AppWindow::Decisions);
                self.open_run_page(DecisionPage::Run {
                    run_id: requested.run_id,
                })
            }
            Ok(requested) => {
                self.refresh()?;
                self.open_result(&requested.run_id)
            }
            Err(ClientError::Refused(error)) => {
                self.model.windows.refusal = Some((WindowKind::Result, error.message.clone()));
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// The run Run again asked for, which the person just confirmed: the window shows it.
    pub(super) fn follow_confirmed(&mut self, run_id: &str) -> Result<(), ActionError> {
        let follows = self
            .model
            .windows
            .result
            .as_ref()
            .and_then(|open| open.follows.as_deref());
        if follows == Some(run_id) {
            self.open_result(run_id)?;
        }
        Ok(())
    }

    /// The run Run again asked for, read again while it waits: once confirmed, wherever that
    /// happened, the window shows it; once declined, expired or cancelled before it started, or
    /// gone, there is nothing to follow and the window keeps its run.
    fn follow_run_again(&mut self) -> Result<(), ActionError> {
        let Some(run_id) = self
            .model
            .windows
            .result
            .as_ref()
            .and_then(|open| open.follows.clone())
        else {
            return Ok(());
        };
        let run = match ops::run_status(&mut self.client, &run_id) {
            Ok(status) => Some(status.run),
            Err(ClientError::Refused(_)) => None,
            Err(error) => return Err(error.into()),
        };
        match run {
            Some(run) if run.state == RunState::AwaitingConfirmation => Ok(()),
            Some(run)
                if run.state != RunState::Rejected
                    && !(run.state == RunState::Cancelled && run.started_at.is_none()) =>
            {
                self.open_result(&run_id)
            }
            _ => {
                if let Some(open) = self.model.windows.result.as_mut() {
                    open.follows = None;
                }
                Ok(())
            }
        }
    }

    // The windows.

    pub(super) fn open_window(&mut self, kind: WindowKind) -> Result<(), ActionError> {
        if kind == WindowKind::Commands {
            // Its rows say which commands run now, so it reads the runs as well.
            self.read_windows()?;
            if !self.model.windows.commands_open {
                self.pass_over_run_ends();
            }
        } else {
            self.read_windows_now()?;
        }
        // The window lists the schedules as the runtime holds them now.
        if kind == WindowKind::Schedules {
            self.read_schedules()?;
        }
        let windows = &mut self.model.windows;
        match kind {
            WindowKind::Secrets => windows.secrets_open = true,
            WindowKind::Schedules => windows.schedules_open = true,
            WindowKind::Commands => windows.commands_open = true,
            WindowKind::Connections => windows.connections_open = true,
            WindowKind::Result => {}
        }
        windows.refusal = None;
        // The window lists the commands as the runtime holds them now, and reading them with the
        // window open also reads what only each file says: which inputs a run from it can not
        // give and, for a command that needs no approval, its run setting.
        if kind == WindowKind::Commands {
            self.read_commands()?;
        }
        // The rows say which agent hosts are on this Mac, for Install, and whether the Stream
        // Deck app is, and when the plugin in Stream Deck isn't the bundle's.
        if kind == WindowKind::Connections {
            self.model.effects.push(Effect::DetectAgents);
            self.check_stream_deck();
        }
        Ok(())
    }

    /// Reads the secrets and the clients now, for a window opened before a refresh read them.
    fn read_windows_now(&mut self) -> Result<(), ActionError> {
        self.model.windows.secrets = self.list_secret_slots()?;
        let clients = self.client_listing()?;
        self.take_clients(clients);
        Ok(())
    }

    pub(super) fn close_window(&mut self, kind: WindowKind) -> Result<(), ActionError> {
        let windows = &mut self.model.windows;
        match kind {
            WindowKind::Secrets => {
                windows.secrets_open = false;
                windows.replacing = None;
                windows.deleting = None;
                windows.adding.clear();
                windows.adding_value = false;
                windows.adding_saving = false;
                // A save that waits for the field's value is dropped with its assertion, as the
                // decision window drops its own, so no other window's press waits on it.
                if windows.value_wait.take().is_some() {
                    windows.pressed = None;
                    windows.stage = ApprovalStage::Deciding;
                }
            }
            WindowKind::Schedules => {
                windows.schedules_open = false;
                windows.editing = None;
            }
            WindowKind::Commands => {
                windows.commands_open = false;
                windows.removing_root = None;
                windows.ends_seen.clear();
                if windows
                    .stop_run
                    .as_ref()
                    .is_some_and(|ask| ask.at == super::model::StopRunPlace::Commands)
                {
                    windows.stop_run = None;
                }
            }
            WindowKind::Connections => windows.connections_open = false,
            WindowKind::Result => {
                windows.result = None;
                if windows
                    .stop_run
                    .as_ref()
                    .is_some_and(|ask| ask.at == super::model::StopRunPlace::Result)
                {
                    windows.stop_run = None;
                }
            }
        }
        if windows.refusal.as_ref().is_some_and(|(at, _)| *at == kind) {
            windows.refusal = None;
        }
        // Only this closes the window in the shell, even when it was closed already, so a window
        // the shell still shows always closes with its Done or its close button.
        self.model.effects.push(Effect::CloseWindow {
            window: kind.window(),
        });
        Ok(())
    }

    pub(super) fn secrets_replace(&mut self, name: String) -> Result<(), ActionError> {
        self.window_idle()?;
        self.model.windows.deleting = None;
        self.model.windows.replacing = Some(name);
        Ok(())
    }

    pub(super) fn secrets_delete(&mut self, name: String) -> Result<(), ActionError> {
        self.window_idle()?;
        self.model.windows.replacing = None;
        self.model.windows.deleting = Some(name);
        Ok(())
    }

    /// The add row's name as the person types it; the core checks it as it reads.
    pub(super) fn secrets_edit_name(&mut self, text: String) -> Result<(), ActionError> {
        // The name the pressed Save carries stays the one the row shows.
        self.window_idle()?;
        self.model.windows.adding = text;
        Ok(())
    }

    pub(super) fn secrets_cancel(&mut self) -> Result<(), ActionError> {
        self.window_idle()?;
        self.model.windows.replacing = None;
        self.model.windows.deleting = None;
        Ok(())
    }

    /// Save in the Replace field: Touch ID for the slot, then the shell sends the value.
    pub(super) fn secrets_save(&mut self) -> Result<(), ActionError> {
        let name = self
            .model
            .windows
            .replacing
            .clone()
            .ok_or(ActionError::NoWindowDecision)?;
        self.press_secret_save(name, false)
    }

    /// Save in the add row: Touch ID for the typed name, then the shell sends the value. It goes
    /// only for a name a command file can name, with something in the secure field.
    pub(super) fn secrets_add_save(&mut self) -> Result<(), ActionError> {
        let windows = &self.model.windows;
        let name = windows.adding.clone();
        if name.is_empty() || secret_name_problem(&name).is_some() {
            return Err(ActionError::InvalidSecretName(name));
        }
        if !windows.adding_value {
            return Err(ActionError::SecretIncomplete);
        }
        self.press_secret_save(name, true)
    }

    /// Presses Save for `name`, remembering whether the add row pressed it, so only that row
    /// empties once the value is saved.
    fn press_secret_save(&mut self, name: String, adding: bool) -> Result<(), ActionError> {
        self.press(
            WindowKind::Secrets,
            WindowPress::Decision(Box::new(Decision::SecretSet(SecretSlot { slot: name }))),
            true,
        )?;
        self.model.windows.adding_saving = adding;
        Ok(())
    }

    /// Delete in the question: Touch ID, then the secret is deleted.
    pub(super) fn secrets_confirm_delete(&mut self) -> Result<(), ActionError> {
        let name = self
            .model
            .windows
            .deleting
            .clone()
            .ok_or(ActionError::NoWindowDecision)?;
        self.press(
            WindowKind::Secrets,
            WindowPress::Decision(Box::new(Decision::SecretRemove(SecretSlot { slot: name }))),
            true,
        )
    }

    pub(super) fn command_entry(&self, command_id: &str) -> Result<CommandEntry, ActionError> {
        self.model
            .commands
            .iter()
            .find(|entry| entry.core.id.as_deref() == Some(command_id))
            .cloned()
            .ok_or_else(|| ActionError::UnknownCommand(command_id.to_owned()))
    }

    /// A switch flipped: the file's `buttons` with the switch's button added or taken away.
    /// Turning one on over an approval that covers the file takes Touch ID.
    pub(super) fn commands_set_button(
        &mut self,
        command_id: &str,
        raycast: bool,
        on: bool,
    ) -> Result<(), ActionError> {
        let entry = self.command_entry(command_id)?;
        let button = if raycast {
            Button::Raycast
        } else {
            Button::StreamDeck
        };
        let mut buttons = entry.core.buttons.clone();
        if on {
            if raycast && entry.core.raycast_refusal.is_some() {
                return Err(ActionError::ButtonRefused(command_id.to_owned()));
            }
            if !buttons.contains(&button) {
                buttons.push(button);
            }
        } else {
            buttons.retain(|kept| *kept != button);
        }
        buttons.sort_by_key(|kept| Button::ALL.iter().position(|known| known == kept));
        let expected_revision = entry
            .core
            .full_file_revision
            .clone()
            .ok_or_else(|| ActionError::UnknownCommand(command_id.to_owned()))?;
        // Only turning a button on over an approval that covers the file can take presence.
        let touch_id = on && covers_file(&entry);
        self.press(
            WindowKind::Commands,
            WindowPress::Decision(Box::new(Decision::SetButtons(SetButtonsDecision {
                command_id: command_id.to_owned(),
                buttons,
                expected_revision,
                reacknowledge: Vec::new(),
            }))),
            touch_id,
        )
    }

    /// Reads what the Commands window says of each file that only the file says: the inputs
    /// with no default and, for a command that needs no approval, its run setting.
    pub(super) fn read_file_facts(&mut self) -> Result<(), ActionError> {
        self.read_inputs_without_default()?;
        self.read_run_settings()
    }

    /// Reads, for each command that needs no approval and has no approval in force, the run
    /// setting its file sets, again only for a file that changed since. No approval records it,
    /// and a `touch_id` file asks for Touch ID on every run all the same. A source the runtime
    /// refuses or the app can't parse reads as `touch_id`, the strictest, as the decision
    /// window reads one, and the runtime still judges each run.
    pub(super) fn read_run_settings(&mut self) -> Result<(), ActionError> {
        let mut known = std::mem::take(&mut self.model.run_settings);
        let wanted: Vec<(String, String)> = self
            .model
            .commands
            .iter()
            .filter(|entry| without_approval(&entry.core))
            .filter_map(|entry| {
                Some((
                    entry.core.id.clone()?,
                    entry.core.full_file_revision.clone()?,
                ))
            })
            .collect();
        known.retain(|id, _| wanted.iter().any(|(wanted, _)| wanted == id));
        for (id, revision) in wanted {
            if known.get(&id).is_some_and(|(read, _)| *read == revision) {
                continue;
            }
            // Kept under the revision the source names, so a file that changed between the
            // listing and the read is read again with the next listing.
            let (read, setting) = match ops::command_source(&mut self.client, &id) {
                Ok(source) => (
                    source.full_file_revision,
                    overcoil_format::parse_document(source.content.as_bytes())
                        .document
                        .map_or(RunSetting::TouchId, |document| document.run_setting()),
                ),
                Err(ClientError::Refused(_)) => (revision, RunSetting::TouchId),
                Err(error) => {
                    self.model.run_settings = known;
                    return Err(error.into());
                }
            };
            known.insert(id, (read, setting));
        }
        self.model.run_settings = known;
        Ok(())
    }

    /// Reads, for each command whose file changed since, the parameters its file declares with
    /// no default, which a run from the Commands window can not give. A command `command.show`
    /// refuses is read as declaring none, and the runtime judges its run.
    fn read_inputs_without_default(&mut self) -> Result<(), ActionError> {
        let mut known = std::mem::take(&mut self.model.inputs_without_default);
        let listed: Vec<(String, String)> = self
            .model
            .commands
            .iter()
            .filter(|entry| entry.core.review_state != Some(ReviewState::Archived))
            .filter_map(|entry| {
                Some((
                    entry.core.id.clone()?,
                    entry.core.full_file_revision.clone()?,
                ))
            })
            .collect();
        known.retain(|id, _| listed.iter().any(|(listed, _)| listed == id));
        for (id, revision) in listed {
            if known.get(&id).is_some_and(|(read, _)| *read == revision) {
                continue;
            }
            match ops::command_show(&mut self.client, &id) {
                Ok(show) => {
                    let missing = show
                        .authored
                        .as_ref()
                        .map(|authored| {
                            authored
                                .params
                                .iter()
                                .filter(|param| !super::run_sheet::has_default(param))
                                .map(|param| param.name().to_owned())
                                .collect()
                        })
                        .unwrap_or_default();
                    let read = show.core.full_file_revision.clone().unwrap_or(revision);
                    known.insert(id, (read, missing));
                }
                // Left unknown, and not asked again for this revision.
                Err(ClientError::Refused(_)) => {
                    known.insert(id, (revision, Vec::new()));
                }
                Err(error) => {
                    self.model.inputs_without_default = known;
                    return Err(error.into());
                }
            }
        }
        self.model.inputs_without_default = known;
        Ok(())
    }

    pub(super) fn commands_lifecycle(
        &mut self,
        command_id: &str,
        change: Lifecycle,
    ) -> Result<(), ActionError> {
        let entry = self.command_entry(command_id)?;
        let command_id = command_id.to_owned();
        let decision = match change {
            Lifecycle::Disable => LifecycleDecision::Disable {
                command_id,
                disabled: true,
            },
            Lifecycle::Enable => LifecycleDecision::Disable {
                command_id,
                disabled: false,
            },
            Lifecycle::Archive => LifecycleDecision::Archive {
                command_id: command_id.clone(),
                full_file_revision: entry
                    .core
                    .full_file_revision
                    .clone()
                    .ok_or(ActionError::UnknownCommand(command_id))?,
            },
            Lifecycle::Restore => LifecycleDecision::Restore { command_id },
        };
        self.press(
            WindowKind::Commands,
            WindowPress::Decision(Box::new(Decision::Lifecycle(decision))),
            true,
        )
    }

    /// Allow several runs at once, or Run one at a time: `decision.command_settings`, which takes
    /// no Touch ID and asks nothing (`spec/policy/decisions.md`).
    pub(super) fn commands_allow_several(
        &mut self,
        command_id: &str,
        several: bool,
    ) -> Result<(), ActionError> {
        self.command_entry(command_id)?;
        self.press(
            WindowKind::Commands,
            WindowPress::Decision(Box::new(Decision::Lifecycle(LifecycleDecision::Settings {
                command_id: command_id.to_owned(),
                allow_parallel_runs: several,
            }))),
            true,
        )
    }

    /// Add folder: the folder panel, which answers with `OnboardingFolderChosen`.
    pub(super) fn commands_add_folder(&mut self) -> Result<(), ActionError> {
        self.window_idle()?;
        self.model.windows.adding_folder = true;
        let path = self.model.home.clone().unwrap_or_default();
        self.model.effects.push(Effect::ChooseFolder { path });
        Ok(())
    }

    /// Remove on a folder's header: the question, under that header.
    pub(super) fn commands_remove_folder(&mut self, root_id: String) -> Result<(), ActionError> {
        self.window_idle()?;
        if !self.model.roots.iter().any(|root| root.root_id == root_id) {
            return Err(ActionError::UnknownRoot(root_id));
        }
        self.model.windows.removing_root = Some(root_id);
        Ok(())
    }

    /// Show in Finder on a folder's header: the folder at the path `root.list` gives, opened as
    /// the other files the app shows are, deciding nothing, so it waits on no Touch ID or press.
    pub(super) fn commands_show_folder(&mut self, root_id: &str) -> Result<(), ActionError> {
        let path = self
            .model
            .roots
            .iter()
            .find(|root| root.root_id == root_id)
            .map(|root| root.path.clone())
            .ok_or_else(|| ActionError::UnknownRoot(root_id.to_owned()))?;
        self.model.effects.push(Effect::OpenPath { path });
        Ok(())
    }

    /// Remove in the question: `decision.remove_root`, at once, or with Touch ID when the
    /// settings file asks it (`spec/policy/decisions.md`, roots).
    pub(super) fn commands_confirm_remove_folder(&mut self) -> Result<(), ActionError> {
        let root_id = self
            .model
            .windows
            .removing_root
            .clone()
            .ok_or(ActionError::NoWindowDecision)?;
        self.press(
            WindowKind::Commands,
            WindowPress::Decision(Box::new(Decision::RemoveRoot(RemoveRoot { root_id }))),
            true,
        )
    }

    pub(super) fn commands_cancel_remove_folder(&mut self) -> Result<(), ActionError> {
        self.window_idle()?;
        self.model.windows.removing_root = None;
        Ok(())
    }

    /// Whether the folder panel answers Add folder, rather than setup's folder step.
    pub(super) fn adding_folder(&self) -> bool {
        self.model.windows.adding_folder
    }

    /// The folder Add folder chose: registered as `decision.register_root` does from setup,
    /// with Touch ID unless the settings file turned it off, named after its last component.
    pub(super) fn folder_added(&mut self, path: String) -> Result<(), ActionError> {
        self.model.windows.adding_folder = false;
        let trimmed = path.trim().trim_end_matches('/').to_owned();
        let name = trimmed
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or(&trimmed)
            .to_owned();
        self.press(
            WindowKind::Commands,
            WindowPress::Root(RootDecision {
                name,
                path: trimmed,
                create: false,
            }),
            true,
        )
    }

    /// Disconnect: at once, or with Touch ID when the settings file asks it, asking first while
    /// flows the client started run.
    pub(super) fn connections_disconnect(
        &mut self,
        principal_id: String,
    ) -> Result<(), ActionError> {
        self.window_idle()?;
        let (flows, unread) = self.running_flows_requested_by(&principal_id);
        if !running_flows::asks(&flows, unread) {
            return self.send_disconnect(principal_id, None);
        }
        let name = connected(&self.model)
            .find(|client| client.principal_id == principal_id)
            .map_or_else(
                || strings::short_id(&principal_id),
                |client| labels::client_label(&client.name),
            );
        self.model.windows.stop = Some(StopModel {
            kind: StopKind::Disconnect { principal_id, name },
            flows: flows.len(),
        });
        Ok(())
    }

    fn send_disconnect(
        &mut self,
        principal_id: String,
        running_flows: Option<RunningFlows>,
    ) -> Result<(), ActionError> {
        self.press(
            WindowKind::Connections,
            WindowPress::Decision(Box::new(Decision::RevokeClient(RevokeClient {
                principal_id,
                running_flows,
            }))),
            true,
        )
    }

    /// Withdraw: a grant taken away at once, or with Touch ID when the settings file asks it.
    pub(super) fn connections_withdraw(
        &mut self,
        principal_id: String,
        capability: Capability,
    ) -> Result<(), ActionError> {
        self.press(
            WindowKind::Connections,
            WindowPress::Decision(Box::new(Decision::WithdrawCapability(
                super::channel::CapabilityChoice {
                    principal_id,
                    capability,
                },
            ))),
            true,
        )
    }

    /// Allow: an agent host lets run commands without approval, with Touch ID and no page
    /// (`spec/policy/approval.md`, agents the person allows).
    pub(super) fn connections_allow_agent_runs(
        &mut self,
        principal_id: String,
    ) -> Result<(), ActionError> {
        self.press(
            WindowKind::Connections,
            WindowPress::Decision(Box::new(Decision::GrantCapability(
                super::channel::CapabilityChoice {
                    principal_id,
                    capability: Capability::RunsWithoutApproval,
                },
            ))),
            true,
        )
    }

    // Presence for a window's decision.

    /// Refuses a second press while a decision is on its way or its dialog is up.
    pub(super) fn window_idle(&self) -> Result<(), ActionError> {
        match self.model.windows.stage {
            ApprovalStage::Authenticating | ApprovalStage::Sending => {
                Err(ActionError::PresenceRequired)
            }
            _ => Ok(()),
        }
    }

    /// A window's button pressed: a decision that takes Touch ID under the safety values in
    /// force asks for its challenge and the person's presence; any other goes at once. `may_ask`
    /// is false where the press takes no presence whatever the settings file says, as a button
    /// turned off or over no approval. A folder's registration always takes its challenge, which
    /// draws the root's ID.
    pub(super) fn press(
        &mut self,
        kind: WindowKind,
        press: WindowPress,
        may_ask: bool,
    ) -> Result<(), ActionError> {
        self.window_idle()?;
        self.model.windows.refusal = None;
        self.model.windows.at = kind;
        let touch_id = may_ask
            && match &press {
                WindowPress::Decision(decision) => decision.asks_presence(&self.model.presence),
                WindowPress::Root(_) => self.model.presence.asks(PresenceDecision::AddFolder),
            };
        if !touch_id {
            if let WindowPress::Root(root) = &press {
                let root_id = match self.channel.challenge_root(root) {
                    Ok(challenge) => challenge.root_id,
                    Err(error) => return self.window_failed(error),
                };
                self.model.windows.root_id = Some(root_id);
            }
            self.model.windows.pressed = Some(press);
            return self.send_window(None);
        }
        let challenged = match &press {
            WindowPress::Decision(decision) => self
                .channel
                .challenge(decision)
                .map(|challenge| (challenge.challenge, None)),
            WindowPress::Root(root) => self
                .channel
                .challenge_root(root)
                .map(|challenge| (challenge.challenge, Some(challenge.root_id))),
        };
        match challenged {
            Ok((challenge, root_id)) => {
                let seconds = super::presence::dialog_seconds(&challenge, self.config.clock.now());
                let windows = &mut self.model.windows;
                windows.pressed = Some(press);
                windows.challenge = Some(challenge);
                windows.root_id = root_id;
                windows.stage = ApprovalStage::Authenticating;
                self.ask_presence(
                    super::waits::PresenceAsker::Window,
                    strings::WINDOW_PRESENCE_REASON.to_owned(),
                    seconds,
                );
                Ok(())
            }
            Err(error) => self.window_failed(error),
        }
    }

    /// Whether a window waits for the presence the shell reports.
    pub(super) fn window_asks_presence(&self) -> bool {
        let windows = &self.model.windows;
        windows.challenge.is_some() && windows.stage == ApprovalStage::Authenticating
    }

    /// Whether the Replace field waits for the value, once the person authenticated.
    pub(super) fn window_awaits_secret(&self) -> bool {
        self.model.windows.value_wait.is_some()
    }

    /// The person authenticated: the decision goes with the assertion. A secret's save waits
    /// for the shell to send the field's value, which only `set_secret` carries.
    pub(super) fn confirm_window(&mut self, presence: PresenceResult) -> Result<(), ActionError> {
        let challenge = self
            .model
            .windows
            .challenge
            .take()
            .ok_or(ActionError::PresenceRequired)?;
        let assertion = PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: challenge.challenge,
            decision_fingerprint: challenge.decision_fingerprint,
            method: presence.method,
            authenticated_at: presence.authenticated_at,
        };
        self.send_window(Some(assertion))
    }

    /// The Replace field's value, after the person authenticated. An empty one, which the shell
    /// sends when no field holds a value, saves nothing and says so.
    pub(super) fn save_window_secret(&mut self, value: &SecretInput) -> Result<(), ActionError> {
        let wait = self.model.windows.value_wait.take();
        let pressed = self.model.windows.pressed.take();
        let slot = match (wait, pressed) {
            (Some(wait), Some(WindowPress::Decision(decision))) => match *decision {
                Decision::SecretSet(slot) => Some((wait.assertion, slot)),
                _ => None,
            },
            _ => None,
        };
        let Some((assertion, slot)) = slot else {
            return self.window_unsendable(ActionError::NoWindowDecision, None);
        };
        if value.is_empty() {
            return self.window_unsendable(
                ActionError::SecretIncomplete,
                Some(strings::SECRET_VALUE_MISSING),
            );
        }
        match self
            .channel
            .set_secret(&slot.slot, value, assertion.as_ref())
        {
            Ok(()) => self.after_window(),
            Err(error) => self.window_failed(error),
        }
    }

    /// A cancelled or failed Touch ID dialog sends nothing.
    pub(super) fn end_window_presence(&mut self, failure: Option<&str>) -> Result<(), ActionError> {
        let windows = &mut self.model.windows;
        windows.pressed = None;
        windows.challenge = None;
        windows.root_id = None;
        windows.value_wait = None;
        windows.adding_saving = false;
        // The edit panel's Save says a failed dialog in the panel, beside the controls it sent.
        if let Some(edit) = windows.editing.as_mut().filter(|edit| edit.saving) {
            edit.saving = false;
            edit.refusal = failure.map(str::to_owned);
            edit.review = false;
            windows.stage = ApprovalStage::Deciding;
            return Ok(());
        }
        windows.stage = match failure {
            Some(message) => ApprovalStage::Failed {
                cause: FailureCause::PresenceFailed,
                message: message.to_owned(),
            },
            None => ApprovalStage::Deciding,
        };
        Ok(())
    }

    /// Sends the pressed decision. Everything it needs is checked before the window says it is
    /// sending, so a press that can't go leaves the window ready for the next, saying why.
    fn send_window(&mut self, assertion: Option<PresenceAssertion>) -> Result<(), ActionError> {
        let Some(press) = self.model.windows.pressed.take() else {
            return self.window_unsendable(ActionError::NoWindowDecision, None);
        };
        let sent = match &press {
            // A secret's value travels only in `set_secret`, which the shell's answer calls.
            WindowPress::Decision(decision) if matches!(**decision, Decision::SecretSet(_)) => {
                let windows = &mut self.model.windows;
                windows.pressed = Some(press);
                windows.value_wait = Some(ValueWait { assertion });
                windows.stage = ApprovalStage::Sending;
                self.model.effects.push(Effect::SendSecretValue);
                return Ok(());
            }
            WindowPress::Decision(decision) => {
                self.model.windows.stage = ApprovalStage::Sending;
                self.channel.send(decision, assertion.as_ref()).map(drop)
            }
            WindowPress::Root(root) => {
                let Some(root_id) = self.model.windows.root_id.take() else {
                    return self.window_unsendable(ActionError::PresenceRequired, None);
                };
                self.model.windows.stage = ApprovalStage::Sending;
                self.channel
                    .register_root(&root_id, root, false, assertion.as_ref())
                    .map(drop)
            }
        };
        match sent {
            Ok(()) => self.after_window(),
            Err(error) => self.window_failed(error),
        }
    }

    /// What the runtime accepted closes the field or the question, or empties the add row when
    /// its Save sent it, and reads everything again.
    fn after_window(&mut self) -> Result<(), ActionError> {
        let windows = &mut self.model.windows;
        windows.stage = ApprovalStage::Deciding;
        if std::mem::take(&mut windows.adding_saving) {
            windows.adding.clear();
            windows.adding_value = false;
        } else {
            windows.replacing = None;
            windows.deleting = None;
        }
        windows.removing_root = None;
        // A saved timing closes the panel, and the row reads the new timing.
        if windows.editing.as_ref().is_some_and(|edit| edit.saving) {
            windows.editing = None;
        }
        self.refresh()?;
        self.read_windows_now()
    }

    /// A press that can't be sent leaves the window ready for the next press, with `sentence`, or
    /// the press's own, in the window that asked.
    fn window_unsendable(
        &mut self,
        error: ActionError,
        sentence: Option<&str>,
    ) -> Result<(), ActionError> {
        let kind = self.model.windows.at;
        let windows = &mut self.model.windows;
        windows.stage = ApprovalStage::Deciding;
        windows.challenge = None;
        windows.root_id = None;
        windows.value_wait = None;
        windows.pressed = None;
        windows.adding_saving = false;
        let sentence = sentence.map_or_else(|| super::error::press_sentence(&error), str::to_owned);
        if let Some(edit) = windows.editing.as_mut().filter(|edit| edit.saving) {
            edit.saving = false;
            edit.refusal = Some(sentence);
            edit.review = false;
            return Err(error);
        }
        windows.refusal = Some((kind, sentence));
        Err(error)
    }

    /// A refusal shows the runtime's words in the window that asked, and reads it again.
    fn window_failed(&mut self, error: ChannelError) -> Result<(), ActionError> {
        let kind = self.model.windows.at;
        let windows = &mut self.model.windows;
        windows.stage = ApprovalStage::Deciding;
        windows.challenge = None;
        windows.root_id = None;
        windows.value_wait = None;
        windows.pressed = None;
        windows.adding_saving = false;
        let editing = windows.editing.as_mut().filter(|edit| edit.saving);
        let saved_timing = editing.is_some();
        if let Some(edit) = editing {
            edit.saving = false;
        }
        match error {
            // The edit panel's Save says its refusal in the panel, which stays open.
            ChannelError::Refused(refusal) if saved_timing => {
                let (sentence, review) = super::schedule_edit::refusal_words(&refusal);
                if let Some(edit) = self.model.windows.editing.as_mut() {
                    edit.refusal = Some(sentence);
                    edit.review = review;
                }
                self.refresh()?;
                self.read_windows_now()?;
                if refusal.code == "revision_conflict" {
                    self.rebase_schedule_edit();
                }
                Ok(())
            }
            ChannelError::Refused(refusal) => {
                windows.refusal = Some((kind, super::error::refusal_sentence(&refusal)));
                self.refresh()?;
                self.read_windows_now()
            }
            other => Err(other.into()),
        }
    }
}

/// A lifecycle change a Commands row makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lifecycle {
    Disable,
    Enable,
    Archive,
    Restore,
}

/// Whether the command's approval in force covers its current file, so turning a button on
/// approves its own write with Touch ID.
fn covers_file(entry: &CommandEntry) -> bool {
    entry.core.review_state == Some(ReviewState::Approved)
}

/// Whether a listed command runs without approval: it needs none and no approval is in force,
/// nor is it archived.
pub(super) fn without_approval(core: &CommandCore) -> bool {
    core.needs_approval == Some(false)
        && !matches!(
            core.review_state,
            Some(ReviewState::Approved | ReviewState::Archived)
        )
}

/// Whether a command asks for Touch ID on every run: an approved one by its run setting in
/// force, and one that runs without approval by the run setting its file sets, as its source
/// said; `touch_id`, the strictest, until that is read.
pub(super) fn asks_every_run(model: &Model, core: &CommandCore) -> bool {
    if without_approval(core) {
        return core
            .id
            .as_deref()
            .and_then(|id| model.run_settings.get(id))
            .is_none_or(|(_, setting)| *setting == RunSetting::TouchId);
    }
    core.review_state == Some(ReviewState::Approved)
        && core.effective_policy != Some(RunPolicy::AllowScoped)
}

/// Why a Commands row's Run is off, said as its tooltip: the row's line while the command is
/// not valid, turned off or not approved, and the words for inputs with no default while its
/// file declares one, which name Raycast only while it can take the command and never Stream
/// Deck, whose key gives no input; none while it can run from the window.
pub(super) fn run_off_reason(model: &Model, entry: &CommandEntry) -> Option<String> {
    let core = &entry.core;
    let approved = core.review_state == Some(ReviewState::Approved);
    if core.catalogue_state != CatalogueState::Valid
        || core.disabled
        || !(approved || without_approval(core))
    {
        return Some(command_line(model, entry).0);
    }
    let missing = core
        .id
        .as_deref()
        .and_then(|id| model.inputs_without_default.get(id))
        .is_some_and(|(_, missing)| !missing.is_empty());
    missing.then(|| {
        if core.raycast_refusal.is_some() {
            strings::COMMANDS_WINDOW_NEEDS_INPUTS_AGENT
        } else {
            strings::COMMANDS_WINDOW_NEEDS_INPUTS
        }
        .to_owned()
    })
}

/// A Commands row's Run: on with "Run now", asking for Touch ID when its run setting is
/// `touch_id`, or off with why.
pub(super) fn run_button(
    model: &Model,
    entry: &CommandEntry,
    command_id: &str,
) -> RowIconButtonView {
    let reason = run_off_reason(model, entry);
    let touch_id = reason.is_none() && asks_every_run(model, &entry.core);
    RowIconButtonView {
        icon: RowIcon::Run,
        label: strings::COMMANDS_WINDOW_RUN.to_owned(),
        help: reason
            .clone()
            .unwrap_or_else(|| strings::COMMANDS_WINDOW_RUN.to_owned()),
        action: reason.is_none().then(|| {
            Action::from(WindowAction::CommandsRun {
                command_id: command_id.to_owned(),
            })
        }),
        touch_id,
        hint: reason.or_else(|| touch_id.then(|| strings::ASKS_FOR_TOUCH_ID.to_owned())),
        off: window_busy(&model.windows.stage),
        filled: false,
    }
}

/// A row's icon button other than Run, which its name says in full, and which a screen reader
/// hears ask for Touch ID while it does.
pub(super) fn icon_button(
    icon: RowIcon,
    label: &str,
    action: Action,
    touch_id: bool,
    stage: &ApprovalStage,
) -> RowIconButtonView {
    RowIconButtonView {
        icon,
        label: label.to_owned(),
        help: label.to_owned(),
        action: Some(action),
        touch_id,
        hint: touch_id.then(|| strings::ASKS_FOR_TOUCH_ID.to_owned()),
        off: window_busy(stage),
        filled: false,
    }
}

/// Whether a window decision waits for Touch ID or is being sent, which turns its buttons off.
fn window_busy(stage: &ApprovalStage) -> bool {
    matches!(
        stage,
        ApprovalStage::Authenticating | ApprovalStage::Sending
    )
}

/// What Run again requests: the schedule's saved inputs for a scheduled run of a command that
/// runs on its own, the run's own inputs otherwise; none while an input is sensitive, which the
/// record holds only as a mask, or the command can't run again.
fn again_inputs(model: &Model, run: &Run) -> Option<(String, overcoil_protocol::ops::Inputs)> {
    match result::run_again_plan(model, run)? {
        result::RunAgainPlan::Request { command, inputs } => Some((command, inputs)),
        result::RunAgainPlan::OwnInputs { command } => {
            let inputs = run
                .inputs
                .iter()
                .map(|(name, value)| {
                    use overcoil_protocol::ops::{BoundValue, InputValue};
                    let value = match value {
                        BoundValue::Text(text) => InputValue::Text(text.clone()),
                        BoundValue::Integer(number) => InputValue::Integer(*number),
                        BoundValue::Boolean(flag) => InputValue::Boolean(*flag),
                        BoundValue::Json(value) => InputValue::Json(value.clone()),
                        BoundValue::Masked(_) => return None,
                    };
                    Some((name.clone(), value))
                })
                .collect::<Option<_>>()?;
            Some((command, inputs))
        }
    }
}

// The windows' views.

/// How long, in milliseconds, Run again ignores presses after the run a result window shows
/// ends there, where Stop sat (`spec/design/core-screens.md`, run result).
pub(crate) const RUN_AGAIN_WAITS_MS: i64 = 1000;

pub(super) fn button(
    label: &str,
    action: Action,
    touch_id: bool,
    stage: &ApprovalStage,
) -> WindowButtonView {
    WindowButtonView {
        label: label.to_owned(),
        action,
        touch_id,
        touch_id_label: touch_id.then(|| strings::ASKS_FOR_TOUCH_ID.to_owned()),
        off: window_busy(stage),
    }
}

fn refusal_in(model: &Model, kind: WindowKind) -> Option<String> {
    model
        .windows
        .refusal
        .as_ref()
        .filter(|(at, _)| *at == kind)
        .map(|(_, message)| message.clone())
}

/// The stop question, while it asks.
pub(crate) fn stop_question(model: &Model) -> Option<StopQuestionView> {
    let stop = model.windows.stop.as_ref()?;
    let stage = &model.windows.stage;
    let message = match (&stop.kind, stop.flows) {
        (StopKind::Pause(_), 0) => strings::STOP_QUESTION_PAUSING_UNREAD.to_owned(),
        (StopKind::Pause(_), flows) => strings::stop_question_pausing(flows),
        (StopKind::Disconnect { name, .. }, 0) => strings::stop_question_disconnecting_unread(name),
        (StopKind::Disconnect { name, .. }, flows) => {
            strings::stop_question_disconnecting(name, flows)
        }
    };
    // Either answer sends the pause or the disconnection, with Touch ID while the settings file
    // asks it for that decision.
    let touch_id = model.presence.asks(match stop.kind {
        StopKind::Pause(_) => PresenceDecision::PauseSchedules,
        StopKind::Disconnect { .. } => PresenceDecision::Disconnect,
    });
    Some(StopQuestionView {
        title: strings::STOP_QUESTION_TITLE.to_owned(),
        message,
        finish: button(
            strings::STOP_QUESTION_FINISH,
            Action::from(WindowAction::AnswerStopQuestion { finish: true }),
            touch_id,
            stage,
        ),
        stop: button(
            strings::STOP_QUESTION_STOP,
            Action::from(WindowAction::AnswerStopQuestion { finish: false }),
            touch_id,
            stage,
        ),
        cancel: button(
            strings::CANCEL,
            Action::from(WindowAction::CancelStopQuestion),
            false,
            stage,
        ),
    })
}

/// The longest secret name a command file can name: `secret_reference`'s `maxLength` in
/// `spec/format/frontmatter.schema.json`.
pub(crate) const SECRET_NAME_MOST: usize = 64;

/// Why a typed name can't be a secret's, in the add row's words; none for one a command file can
/// name: `^[a-z][a-z0-9_]*$`, at most [`SECRET_NAME_MOST`] characters
/// (`spec/format/frontmatter.schema.json`, `secret_reference`). An empty name has no problem to
/// name, and Save stays off for it apart.
pub(crate) fn secret_name_problem(name: &str) -> Option<String> {
    let first = name.chars().next()?;
    if !first.is_ascii_lowercase() {
        return Some(strings::SECRETS_WINDOW_NAME_FIRST.to_owned());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Some(strings::SECRETS_WINDOW_NAME_CHARACTERS.to_owned());
    }
    if name.len() > SECRET_NAME_MOST {
        return Some(strings::secrets_window_name_too_long(SECRET_NAME_MOST));
    }
    None
}

/// The add row: the name as typed, with its hint, and Save off until the name can be one and the
/// secure field holds something.
fn secret_add(model: &Model, name: &str, stage: &ApprovalStage) -> SecretAddView {
    let saved = model
        .windows
        .secrets
        .iter()
        .flatten()
        .any(|entry| entry.slot == name);
    let problem = secret_name_problem(name);
    let (hint, hint_tone) = match (&problem, saved) {
        (Some(problem), _) => (problem.clone(), Tone::Failure),
        (None, true) => (strings::SECRETS_WINDOW_NAME_SAVED.to_owned(), Tone::Caution),
        (None, false) => (strings::SECRETS_WINDOW_NAME_HINT.to_owned(), Tone::Neutral),
    };
    let mut save = button(
        strings::SAVE,
        Action::from(WindowAction::SecretsAddSave),
        model.presence.asks(PresenceDecision::Secrets),
        stage,
    );
    save.off |= name.is_empty() || problem.is_some() || !model.windows.adding_value;
    SecretAddView {
        name: name.to_owned(),
        name_placeholder: strings::SECRETS_WINDOW_NAME_PLACEHOLDER.to_owned(),
        name_label: strings::SECRETS_WINDOW_NAME_LABEL.to_owned(),
        field_label: strings::SECRET_FIELD_LABEL.to_owned(),
        hint,
        hint_tone,
        save,
        name_off: matches!(
            stage,
            ApprovalStage::Authenticating | ApprovalStage::Sending
        ),
    }
}

/// The Secrets window, while it is open.
pub(crate) fn secrets_window(model: &Model) -> Option<SecretsWindowView> {
    let windows = &model.windows;
    if !windows.secrets_open {
        return None;
    }
    let stage = &windows.stage;
    let mut entries: Vec<_> = windows.secrets.iter().flatten().collect();
    entries.sort_by(|a, b| a.slot.cmp(&b.slot));
    let rows: Vec<SecretRowView> = entries
        .into_iter()
        .map(|entry| {
            let mut titles: Vec<String> = Vec::new();
            for reference in &entry.referenced_by {
                let title = model.title_for(&reference.command_id, &reference.command_id);
                if !titles.contains(&title) {
                    titles.push(title);
                }
            }
            let used = if titles.is_empty() {
                strings::SECRETS_WINDOW_UNUSED.to_owned()
            } else {
                strings::secrets_window_used_by(&titles)
            };
            SecretRowView {
                name: entry.slot.clone(),
                line: vec![
                    words(used),
                    words(strings::SOURCE_SEPARATOR),
                    words(strings::SECRETS_WINDOW_SAVED),
                    time(&entry.value_set_at, TimeStyle::Date),
                ],
                replace: icon_button(
                    RowIcon::Replace,
                    strings::SECRETS_WINDOW_REPLACE,
                    Action::from(WindowAction::SecretsReplace {
                        name: entry.slot.clone(),
                    }),
                    false,
                    stage,
                ),
                delete: icon_button(
                    RowIcon::Delete,
                    strings::SECRETS_WINDOW_DELETE,
                    Action::from(WindowAction::SecretsDelete {
                        name: entry.slot.clone(),
                    }),
                    false,
                    stage,
                ),
            }
        })
        .collect();
    Some(SecretsWindowView {
        title: strings::SECRETS_WINDOW_TITLE.to_owned(),
        subtitle: match super::low_risk::for_secrets(model) {
            Asks::Nothing => strings::SECRETS_WINDOW_SUBTITLE,
            Asks::Access => strings::SECRETS_WINDOW_SUBTITLE_ASKING,
            Asks::Chosen => strings::SECRETS_WINDOW_SUBTITLE_CHOSEN,
        }
        .to_owned(),
        empty: rows
            .is_empty()
            .then(|| strings::SECRETS_WINDOW_EMPTY.to_owned()),
        rows,
        note: strings::touch_id_note(
            if model.presence.asks(PresenceDecision::Secrets) {
                &strings::SECRETS_WINDOW_NOTE_ACTIONS
            } else {
                &[]
            },
            &[],
        ),
        replacing: windows.replacing.as_ref().map(|name| SecretFieldView {
            name: name.clone(),
            field_label: strings::SECRET_FIELD_LABEL.to_owned(),
            save: button(
                strings::SAVE,
                Action::from(WindowAction::SecretsSave),
                model.presence.asks(PresenceDecision::Secrets),
                stage,
            ),
            cancel: button(
                strings::CANCEL,
                Action::from(WindowAction::SecretsCancel),
                false,
                stage,
            ),
        }),
        deleting: windows.deleting.as_ref().map(|name| WindowQuestionView {
            title: strings::secrets_window_delete_title(name),
            message: strings::SECRETS_WINDOW_DELETE_MESSAGE.to_owned(),
            confirm: button(
                strings::SECRETS_WINDOW_DELETE,
                Action::from(WindowAction::SecretsConfirmDelete),
                model.presence.asks(PresenceDecision::Secrets),
                stage,
            ),
            cancel: button(
                strings::CANCEL,
                Action::from(WindowAction::SecretsCancel),
                false,
                stage,
            ),
        }),
        add_row: secret_add(model, &windows.adding, stage),
        stage: windows_stage(model, WindowKind::Secrets),
        refusal: refusal_in(model, WindowKind::Secrets),
        done: button(
            strings::DONE,
            Action::from(WindowAction::CloseSecretsWindow),
            false,
            stage,
        ),
    })
}

/// The Schedules window, while it is open: a row per schedule `schedule.list` lists, with its
/// command's title, its timing and its state, and Pause or Resume.
pub(crate) fn schedules_window(model: &Model) -> Option<SchedulesWindowView> {
    let windows = &model.windows;
    if !windows.schedules_open {
        return None;
    }
    let stage = &windows.stage;
    // A schedule whose command's file is gone has no row, as its command has none in the
    // Commands window; it comes back with the file.
    let rows: Vec<ScheduleRowView> = model
        .schedules
        .iter()
        .filter(|schedule| model.schedule_shown(schedule))
        .map(|schedule| schedule_row(model, schedule, stage))
        .collect();
    let (on, paused) = on_and_paused(model);
    let pausing_asks = model.presence.asks(PresenceDecision::PauseSchedules);
    let (label, action, glyph, touch_id) = if on.is_empty() && !paused.is_empty() {
        (
            strings::SCHEDULES_WINDOW_RESUME_ALL,
            WindowAction::ResumeSchedules,
            SchedulesFooterGlyph::Resume,
            false,
        )
    } else if pausing_asks {
        (
            strings::SCHEDULES_WINDOW_PAUSE_ALL,
            WindowAction::PauseSchedules,
            SchedulesFooterGlyph::TouchId,
            true,
        )
    } else {
        (
            strings::SCHEDULES_WINDOW_PAUSE_ALL,
            WindowAction::PauseSchedules,
            SchedulesFooterGlyph::Pause,
            false,
        )
    };
    let mut pause_all = button(label, Action::from(action), touch_id, stage);
    pause_all.off |= on.is_empty() && paused.is_empty();
    Some(SchedulesWindowView {
        title: strings::SCHEDULES_WINDOW_TITLE.to_owned(),
        subtitle: strings::SCHEDULES_WINDOW_SUBTITLE.to_owned(),
        note: schedules_note(model),
        note_glyph: if pausing_asks {
            SchedulesNoteGlyph::TouchId
        } else {
            SchedulesNoteGlyph::Clock
        },
        empty: rows
            .is_empty()
            .then(|| strings::SCHEDULES_WINDOW_EMPTY.to_owned()),
        rows,
        pause_all,
        pause_all_glyph: glyph,
        stage: windows_stage(model, WindowKind::Schedules),
        refusal: refusal_in(model, WindowKind::Schedules),
        done: button(
            strings::DONE,
            Action::from(WindowAction::CloseSchedulesWindow),
            false,
            stage,
        ),
    })
}

/// The Schedules window's notice: saving a changed timing while the settings file asks Touch ID
/// for approving a version, pausing while it asks it for pausing, then the rest, resuming always
/// among them, as the ones that don't.
fn schedules_note(model: &Model) -> Option<String> {
    let asks = |decision| model.presence.asks(decision);
    let (ask, dont): (Vec<_>, Vec<_>) = [
        (
            strings::SCHEDULES_WINDOW_NOTE_SAVE,
            asks(PresenceDecision::ApproveVersion),
        ),
        (
            strings::SCHEDULES_WINDOW_NOTE_PAUSE,
            asks(PresenceDecision::PauseSchedules),
        ),
        (strings::SCHEDULES_WINDOW_NOTE_RESUME, false),
    ]
    .into_iter()
    .partition(|(_, asked)| *asked);
    let words = |actions: Vec<(&'static str, bool)>| -> Vec<&'static str> {
        actions.into_iter().map(|(action, _)| action).collect()
    };
    strings::touch_id_note(&words(ask), &words(dont))
}

/// Whether a schedule has nothing to resume against: no approval in force, and no version that
/// runs without one, which the runtime reports as `generation_not_current`.
fn nothing_to_resume(detail: &overcoil_protocol::ops::ScheduleShowResult) -> bool {
    detail.admission_generation.is_none()
        && detail.enable_refusal == Some(EnableRefusal::GenerationNotCurrent)
}

/// A schedule's row: its timing in words, then its state ("next tomorrow at 9:00", "Paused",
/// "Waiting for your approval"), with Pause while it is on and Resume while it is paused.
fn schedule_row(model: &Model, schedule: &ScheduleCore, stage: &ApprovalStage) -> ScheduleRowView {
    let mut line: Vec<StatusPart> = Vec::new();
    if let Some(detail) = model.schedule_details.get(&schedule.schedule_id) {
        line.push(words(super::schedules::timing_words(
            &detail.schedule.timing,
        )));
    }
    let state: Vec<StatusPart> = match schedule.state {
        ScheduleState::Enabled => schedule
            .next_due_at
            .as_deref()
            .map(|next| {
                vec![
                    words(strings::SCHEDULES_WINDOW_NEXT),
                    time(next, TimeStyle::DayAndClock),
                ]
            })
            .unwrap_or_default(),
        ScheduleState::Paused => vec![toned(strings::SCHEDULES_WINDOW_PAUSED)],
        ScheduleState::NeedsReview => vec![toned(strings::SCHEDULES_WINDOW_WAITING)],
    };
    if !line.is_empty() && !state.is_empty() {
        line.push(words(strings::SOURCE_SEPARATOR));
    }
    line.extend(state);
    let id = schedule.schedule_id.clone();
    let button = match schedule.state {
        // Pause keeps its glyph while it asks for Touch ID, and says so to a screen reader.
        ScheduleState::Enabled => Some(button(
            strings::SCHEDULES_WINDOW_PAUSE,
            Action::from(WindowAction::SchedulesPause { schedule_id: id }),
            model.presence.asks(PresenceDecision::PauseSchedules),
            stage,
        )),
        ScheduleState::Paused => {
            let mut resume = button(
                strings::SCHEDULES_WINDOW_RESUME,
                Action::from(WindowAction::SchedulesResume { schedule_id: id }),
                false,
                stage,
            );
            // With neither an approval in force nor a version that runs without one there is
            // nothing to resume against.
            resume.off |= model
                .schedule_details
                .get(&schedule.schedule_id)
                .is_none_or(nothing_to_resume);
            Some(resume)
        }
        ScheduleState::NeedsReview => None,
    };
    // While the row's timing is being edited, the panel takes the place of its buttons.
    let editor = super::schedule_edit::editable(schedule.state)
        .then(|| super::schedule_edit::editor(model, &schedule.schedule_id, stage))
        .flatten();
    let (button, edit) = if editor.is_some() {
        (None, None)
    } else {
        let edit = super::schedule_edit::editable(schedule.state).then(|| {
            let mut edit = self::button(
                strings::SCHEDULES_WINDOW_EDIT,
                Action::from(WindowAction::SchedulesEdit {
                    schedule_id: schedule.schedule_id.clone(),
                }),
                false,
                stage,
            );
            // With no approval in force there is no version whose timing a save could approve.
            edit.off |= model
                .schedule_details
                .get(&schedule.schedule_id)
                .is_none_or(|detail| detail.admission_generation.is_none());
            edit
        });
        (button, edit)
    };
    // A schedule under review runs nothing until its command's version is approved, so its row
    // offers Review, which opens that version's page as its Needs you row does.
    let review = (schedule.state == ScheduleState::NeedsReview)
        .then(|| model.command(&schedule.command_id))
        .flatten()
        .filter(|entry| super::decision::command_waits(entry))
        .map(|_| review_button(&schedule.command_id));
    let icon = |icon: RowIcon| move |button: WindowButtonView| as_icon(icon, button);
    ScheduleRowView {
        schedule_id: schedule.schedule_id.clone(),
        title: model.title_for(&schedule.command_id, &schedule.command_id),
        line,
        button: button.map(icon(match schedule.state {
            ScheduleState::Paused => RowIcon::Resume,
            _ => RowIcon::Pause,
        })),
        edit: edit.map(icon(RowIcon::Edit)),
        editor,
        review,
    }
}

/// Review on a row whose command's version waits for approval: it opens the decision window at
/// the command's page, as its Needs you row does, and decides nothing, so it stays on while a
/// decision waits.
fn review_button(command_id: &str) -> WindowButtonView {
    WindowButtonView {
        label: strings::REVIEW.to_owned(),
        action: Action::OpenDecisions {
            page: Some(DecisionPage::Command {
                command_id: command_id.to_owned(),
            }),
        },
        touch_id: false,
        touch_id_label: None,
        off: false,
    }
}

/// A row's text button drawn as an icon button: its label its name and its tooltip, off when it
/// was.
fn as_icon(icon: RowIcon, button: WindowButtonView) -> RowIconButtonView {
    RowIconButtonView {
        icon,
        help: button.label.clone(),
        label: button.label,
        action: Some(button.action),
        touch_id: button.touch_id,
        hint: button.touch_id_label,
        off: button.off,
        filled: false,
    }
}

/// Words in the attention ink.
fn toned(text: &str) -> StatusPart {
    StatusPart::Words {
        text: text.to_owned(),
        tone: Some(RowTone::Attention),
    }
}

/// The stage a window shows: the windows' own while the decision is that window's.
fn windows_stage(model: &Model, kind: WindowKind) -> ApprovalStage {
    if model.windows.at == kind {
        model.windows.stage.clone()
    } else {
        ApprovalStage::Deciding
    }
}

/// A command's line in the Commands window: the first of the table's conditions that holds. A
/// command that asks for Touch ID on every run says so whether or not it needs approval.
fn command_line(model: &Model, entry: &CommandEntry) -> (String, bool) {
    let core = &entry.core;
    match core.catalogue_state {
        CatalogueState::Valid => {}
        _ => return (labels::state_words(core), false),
    }
    if core.disabled {
        return (strings::COMMANDS_WINDOW_TURNED_OFF.to_owned(), false);
    }
    let waiting = matches!(
        core.review_state,
        Some(ReviewState::Proposed | ReviewState::NeedsReview | ReviewState::Rejected) | None
    );
    if waiting && core.needs_approval != Some(false) {
        let version = core
            .approval
            .as_ref()
            .map_or(1, |approval| approval.generation + 1);
        return (strings::commands_window_waiting(version), true);
    }
    if asks_every_run(model, core) {
        return (strings::COMMANDS_WINDOW_TOUCH_ID.to_owned(), false);
    }
    if without_approval(core) {
        return (strings::COMMANDS_WINDOW_WITHOUT_APPROVAL.to_owned(), false);
    }
    match core.effective_policy {
        Some(RunPolicy::AllowScoped) => {
            let timing = core.id.as_deref().and_then(|id| {
                let first = model.schedules_of(id).into_iter().next()?;
                let detail = model.schedule_details.get(&first.schedule_id)?;
                Some(super::schedules::timing_in_line(&detail.schedule.timing))
            });
            (
                timing.map_or_else(
                    || strings::COMMANDS_WINDOW_AUTOMATIC.to_owned(),
                    |timing| strings::commands_window_automatic_at(&timing),
                ),
                false,
            )
        }
        _ => (strings::COMMANDS_WINDOW_TOUCH_ID.to_owned(), false),
    }
}

/// The help of a Raycast switch that can't be turned on.
fn raycast_help(refusal: &overcoil_protocol::ops::RaycastRefusal) -> String {
    match refusal.reason {
        RaycastRefusalReason::Inputs => strings::export_cannot_pass(&refusal.parameters),
        RaycastRefusalReason::Sensitive => strings::export_sensitive(&refusal.parameters),
        RaycastRefusalReason::Unavailable => strings::EXPORT_ROW_UNAVAILABLE.to_owned(),
        RaycastRefusalReason::Service => strings::EXPORT_ROW_SERVICE.to_owned(),
    }
}

/// The Commands window's note: each of its actions the settings file asks Touch ID for.
fn commands_note(model: &Model) -> Option<String> {
    let asks = |decision| model.presence.asks(decision);
    let ask: Vec<&str> = [
        (
            strings::COMMANDS_WINDOW_NOTE_BUTTON_ON,
            asks(PresenceDecision::ButtonOn),
        ),
        (
            strings::COMMANDS_WINDOW_NOTE_ENABLE,
            asks(PresenceDecision::EnableOrRestore),
        ),
        (
            strings::COMMANDS_WINDOW_NOTE_RESTORE,
            asks(PresenceDecision::EnableOrRestore),
        ),
        (
            strings::COMMANDS_WINDOW_NOTE_DISABLE,
            asks(PresenceDecision::Disable),
        ),
        (
            strings::COMMANDS_WINDOW_NOTE_ARCHIVE,
            asks(PresenceDecision::Archive),
        ),
        (
            strings::COMMANDS_WINDOW_NOTE_ADD_FOLDER,
            asks(PresenceDecision::AddFolder),
        ),
        (
            strings::COMMANDS_WINDOW_NOTE_REMOVE_FOLDER,
            asks(PresenceDecision::RemoveFolder),
        ),
    ]
    .into_iter()
    .filter_map(|(action, asked)| asked.then_some(action))
    .collect();
    strings::touch_id_note(&ask, &[])
}

/// The Commands window, while it is open.
pub(crate) fn commands_window(model: &Model) -> Option<CommandsWindowView> {
    let windows = &model.windows;
    if !windows.commands_open {
        return None;
    }
    let stage = &windows.stage;
    // A group per registered folder, in `root.list`'s order, then one per folder a command
    // names that `root.list` didn't list, which has no path and no Remove.
    let mut folders: Vec<(Option<&RootEntry>, String, Vec<CommandRowView>)> = model
        .roots
        .iter()
        .map(|root| (Some(root), root.name.clone(), Vec::new()))
        .collect();
    let mut archived = Vec::new();
    // A command whose file is gone from a folder Overcoil can read has no row, so no Archive
    // that its missing file would refuse; it comes back as it is with its file.
    for entry in model
        .commands
        .iter()
        .filter(|entry| !model.file_gone(entry))
    {
        let Some(command_id) = entry.core.id.clone() else {
            continue;
        };
        let title = super::model::title_of(entry);
        if entry.core.review_state == Some(ReviewState::Archived) {
            let mut line = vec![words(strings::COMMANDS_WINDOW_ARCHIVED_ON)];
            if let Some(at) = &entry.core.archived_at {
                line.push(time(at, TimeStyle::Date));
            }
            line.push(words(strings::commands_window_archived_from(
                &entry.core.root,
            )));
            let full_path = model
                .roots
                .iter()
                .find(|root| root.name == entry.core.root)
                .map(|root| root.path.clone());
            archived.push(ArchivedRowView {
                title,
                line,
                full_path,
                restore: button(
                    strings::COMMANDS_WINDOW_RESTORE,
                    Action::from(WindowAction::CommandsRestore {
                        command_id: command_id.clone(),
                    }),
                    model.presence.asks(PresenceDecision::EnableOrRestore),
                    stage,
                ),
                command_id,
            });
            continue;
        }
        let (line, attention) = command_line(model, entry);
        let switch = |raycast: bool| {
            let button = if raycast {
                Button::Raycast
            } else {
                Button::StreamDeck
            };
            let on = entry.core.buttons.contains(&button);
            let refusal = raycast
                .then_some(entry.core.raycast_refusal.as_ref())
                .flatten();
            let can = on || refusal.is_none();
            let touch_id =
                !on && covers_file(entry) && model.presence.asks(PresenceDecision::ButtonOn);
            ButtonSwitchView {
                on,
                touch_id,
                touch_id_label: touch_id.then(|| strings::ASKS_FOR_TOUCH_ID.to_owned()),
                toggle: can.then(|| {
                    Action::from(WindowAction::CommandsSetButton {
                        command_id: command_id.clone(),
                        raycast,
                        on: !on,
                    })
                }),
                help: refusal.filter(|_| !on).map(raycast_help),
            }
        };
        // A version waiting for approval runs nothing until it is approved, so its row offers
        // Review in place of Run, Allow several runs at once and Disable.
        let waits = !entry.core.disabled && super::decision::command_waits(entry);
        let allows_several = super::command_runs::row_several(entry);
        let several = (!waits).then(|| RowIconButtonView {
            filled: allows_several,
            ..icon_button(
                RowIcon::Several,
                if allows_several {
                    strings::COMMANDS_WINDOW_ONE_AT_A_TIME
                } else {
                    strings::COMMANDS_WINDOW_ALLOW_SEVERAL
                },
                Action::from(WindowAction::CommandsAllowSeveral {
                    command_id: command_id.clone(),
                    several: !allows_several,
                }),
                false,
                stage,
            )
        });
        let review = waits.then(|| review_button(&command_id));
        let lifecycle = if waits {
            None
        } else if entry.core.disabled {
            // Only its file turns on a command whose file says `enabled: false`.
            // Enable's name says it asks for Touch ID while it does, so no hint repeats it.
            entry.core.disabled_at.is_some().then(|| {
                let asks = model.presence.asks(PresenceDecision::EnableOrRestore);
                RowIconButtonView {
                    hint: None,
                    ..icon_button(
                        RowIcon::Enable,
                        if asks {
                            strings::COMMANDS_WINDOW_ENABLE
                        } else {
                            strings::COMMANDS_WINDOW_ENABLE_NO_TOUCH_ID
                        },
                        Action::from(WindowAction::CommandsEnable {
                            command_id: command_id.clone(),
                        }),
                        asks,
                        stage,
                    )
                }
            })
        } else {
            Some(icon_button(
                RowIcon::Disable,
                strings::COMMANDS_WINDOW_DISABLE,
                Action::from(WindowAction::CommandsDisable {
                    command_id: command_id.clone(),
                }),
                model.presence.asks(PresenceDecision::Disable),
                stage,
            ))
        };
        let group = match folders
            .iter()
            .position(|(_, name, _)| *name == entry.core.root)
        {
            Some(index) => index,
            None => {
                folders.push((None, entry.core.root.clone(), Vec::new()));
                folders.len() - 1
            }
        };
        let runs = super::command_runs::row_parts(model, entry, &command_id, &title);
        folders[group].2.push(CommandRowView {
            title,
            line,
            run_line: runs.line,
            attention,
            dimmed: entry.core.disabled,
            raycast: switch(true),
            deck: switch(false),
            // A waiting version's row has no Run, so no Stop in its place; the menu has it.
            run: (!waits).then_some(runs.button),
            stop_question: runs.stop_question.filter(|_| !waits),
            several,
            review,
            lifecycle,
            archive: entry.core.full_file_revision.is_some().then(|| {
                icon_button(
                    RowIcon::Archive,
                    strings::COMMANDS_WINDOW_ARCHIVE,
                    Action::from(WindowAction::CommandsArchive {
                        command_id: command_id.clone(),
                    }),
                    model.presence.asks(PresenceDecision::Archive),
                    stage,
                )
            }),
            command_id,
        });
    }
    Some(CommandsWindowView {
        title: strings::COMMANDS_WINDOW_TITLE.to_owned(),
        subtitle: strings::COMMANDS_WINDOW_SUBTITLE.to_owned(),
        command_column: strings::COMMANDS_WINDOW_COLUMN.to_owned(),
        raycast_column: strings::COMMANDS_WINDOW_RAYCAST.to_owned(),
        deck_column: strings::COMMANDS_WINDOW_DECK.to_owned(),
        folders: folders
            .into_iter()
            .map(|(root, name, rows)| folder_group(model, root, name, rows))
            .collect(),
        archived_label: (!archived.is_empty())
            .then(|| strings::commands_window_archived(archived.len())),
        archived,
        note: commands_note(model),
        add_folder: button(
            strings::COMMANDS_WINDOW_ADD_FOLDER,
            Action::from(WindowAction::CommandsAddFolder),
            false,
            stage,
        ),
        stage: windows_stage(model, WindowKind::Commands),
        refusal: refusal_in(model, WindowKind::Commands),
        done: button(
            strings::DONE,
            Action::from(WindowAction::CloseCommandsWindow),
            false,
            stage,
        ),
    })
}

/// A folder's group: its header with its count, Show in Finder and Remove, the question while it asks, and its
/// commands.
fn folder_group(
    model: &Model,
    root: Option<&RootEntry>,
    name: String,
    rows: Vec<CommandRowView>,
) -> FolderGroupView {
    let stage = &model.windows.stage;
    let path = root.map(|root| home_relative(model, &root.path));
    let removing = root
        .filter(|root| model.windows.removing_root.as_deref() == Some(root.root_id.as_str()))
        .map(|_| WindowQuestionView {
            title: strings::commands_window_remove_title(&name),
            message: strings::commands_window_remove_message(
                path.as_deref().unwrap_or_default(),
                rows.len(),
            ),
            confirm: button(
                strings::COMMANDS_WINDOW_REMOVE,
                Action::from(WindowAction::CommandsConfirmRemoveFolder),
                model.presence.asks(PresenceDecision::RemoveFolder),
                stage,
            ),
            cancel: button(
                strings::CANCEL,
                Action::from(WindowAction::CommandsCancelRemoveFolder),
                false,
                stage,
            ),
        });
    FolderGroupView {
        count: strings::commands_window_folder_count(rows.len()),
        full_path: root.map(|root| root.path.clone()),
        // Opening the folder decides nothing, so it stays on while a decision waits.
        show_in_finder: root.map(|root| WindowButtonView {
            label: strings::COMMANDS_WINDOW_SHOW_IN_FINDER.to_owned(),
            action: Action::from(WindowAction::CommandsShowFolder {
                root_id: root.root_id.clone(),
            }),
            touch_id: false,
            touch_id_label: None,
            off: false,
        }),
        remove: root.map(|root| {
            button(
                strings::COMMANDS_WINDOW_REMOVE_FOLDER,
                Action::from(WindowAction::CommandsRemoveFolder {
                    root_id: root.root_id.clone(),
                }),
                false,
                stage,
            )
        }),
        removing,
        name,
        path,
        rows,
    }
}

/// The line under an agent host's row that says whether it runs commands without approval, with
/// Withdraw or Allow; none for any other kind, which reads no such grant.
fn agent_runs_line(
    model: &Model,
    client: &ClientEntry,
    stage: &ApprovalStage,
) -> Option<GrantLineView> {
    if client.kind != ClientKind::Mcp {
        return None;
    }
    let principal_id = client.principal_id.clone();
    let allowed = client
        .capability_grants
        .iter()
        .any(|grant| grant.capability == Capability::RunsWithoutApproval);
    Some(if allowed {
        GrantLineView {
            label: strings::CONNECTIONS_WINDOW_RUNS_WITHOUT_APPROVAL.to_owned(),
            button: button(
                strings::CONNECTIONS_WINDOW_WITHDRAW,
                Action::from(WindowAction::ConnectionsWithdrawAgentRuns { principal_id }),
                model.presence.asks(PresenceDecision::WithdrawCapability),
                stage,
            ),
        }
    } else {
        GrantLineView {
            label: strings::CONNECTIONS_WINDOW_RUNS_ONLY_APPROVED.to_owned(),
            button: button(
                strings::ALLOW,
                Action::from(WindowAction::ConnectionsAllowAgentRuns { principal_id }),
                true,
                stage,
            ),
        }
    })
}

/// A tool setup's connect step connects, in the order it lists them: the agent hosts, Raycast
/// and Stream Deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Agent(AgentHost),
    Raycast,
    StreamDeck,
}

const TOOLS: [Tool; 4] = [
    Tool::Agent(AgentHost::ClaudeCode),
    Tool::Agent(AgentHost::Codex),
    Tool::Raycast,
    Tool::StreamDeck,
];

impl Tool {
    /// The name the tool's principal enrolls under.
    fn principal_name(self) -> &'static str {
        match self {
            Self::Agent(host) => super::clients::client_name(host),
            Self::Raycast => super::raycast::RAYCAST_NAME,
            Self::StreamDeck => labels::STREAM_DECK_NAME,
        }
    }

    /// What connecting it gives, under its name while it isn't connected.
    fn offer_line(self) -> &'static str {
        match self {
            Self::Agent(_) => strings::CONNECTIONS_WINDOW_AGENT_LINE,
            Self::Raycast => strings::CONNECTIONS_WINDOW_RAYCAST_OFFER,
            Self::StreamDeck => strings::CONNECTIONS_WINDOW_STREAM_DECK_OFFER,
        }
    }

    /// Setup's card for it, which says where it stands and offers its one press; none for Stream
    /// Deck while its app isn't on this Mac.
    fn card(self, model: &Model) -> Option<SetupToolCardView> {
        match self {
            Self::Agent(host) => Some(super::setup::host_card(
                model,
                host,
                super::agents::connections_runs(model, host),
            )),
            Self::Raycast => Some(super::setup::raycast_card(model)),
            Self::StreamDeck => super::stream_deck::card(model),
        }
    }
}

/// The row of a tool that isn't connected: its name and where it stands as setup's card says
/// it, what connecting it gives, and the card's one press, which is setup's own (an agent host's
/// sent as the window's, so it reads the switch the row shows).
fn offer_row(model: &Model, tool: Tool, stage: &ApprovalStage) -> Option<ConnectionRowView> {
    let card = tool.card(model)?;
    let offered = card.button.map(|offered| {
        let action = match offered.action {
            Action::ConnectAgent { host } => {
                Action::from(WindowAction::ConnectionsConnectAgent { host })
            }
            Action::InstallAgent { host } => {
                Action::from(WindowAction::ConnectionsInstallAgent { host })
            }
            other => other,
        };
        let shown = button(&offered.label, action, offered.touch_id, stage);
        WindowButtonView {
            off: shown.off || !offered.enabled,
            ..shown
        }
    });
    Some(ConnectionRowView {
        key: format!("tool:{}", tool.principal_name()),
        principal_id: None,
        name: card.name,
        pill: card.status,
        pill_tone: card.tone,
        line: tool.offer_line().to_owned(),
        detail: card.detail,
        grants: Vec::new(),
        agent_runs: match tool {
            Tool::Agent(host) => super::agents::connections_switch(model, host),
            Tool::Raycast | Tool::StreamDeck => None,
        },
        button: offered,
        disconnect: None,
        folder: None,
    })
}

/// A connected client's row: its name, "Connected", what it can do, each grant made apart with
/// its button, and Disconnect.
fn connected_row(model: &Model, client: &ClientEntry, stage: &ApprovalStage) -> ConnectionRowView {
    ConnectionRowView {
        key: format!("client:{}", client.principal_id),
        principal_id: Some(client.principal_id.clone()),
        // The command-line tool's row is "Terminal", as the line saying who asked names it.
        name: labels::asker_label(&client.name),
        pill: strings::CONNECTIONS_WINDOW_CONNECTED.to_owned(),
        pill_tone: Tone::Success,
        line: match client.kind {
            ClientKind::Raycast => strings::CONNECTIONS_WINDOW_RAYCAST_LINE,
            ClientKind::StreamDeck => strings::CONNECTIONS_WINDOW_STREAM_DECK_LINE,
            _ => strings::CONNECTIONS_WINDOW_AGENT_LINE,
        }
        .to_owned(),
        detail: None,
        grants: client
            .capability_grants
            .iter()
            .filter(|grant| grant.capability == Capability::RunsObserveScheduled)
            .map(|_| GrantLineView {
                label: strings::CONNECTIONS_WINDOW_SEES_SCHEDULED.to_owned(),
                button: button(
                    strings::CONNECTIONS_WINDOW_WITHDRAW,
                    Action::from(WindowAction::ConnectionsWithdraw {
                        principal_id: client.principal_id.clone(),
                    }),
                    model.presence.asks(PresenceDecision::WithdrawCapability),
                    stage,
                ),
            })
            // An agent host's runs without approval: Withdraw while granted, and Allow,
            // with Touch ID, while not.
            .chain(agent_runs_line(model, client, stage))
            // A command-line client's access to every run, while granted, with Withdraw.
            .chain(
                client
                    .capability_grants
                    .iter()
                    .filter(|grant| grant.capability == Capability::RunsObserveAll)
                    .map(|_| GrantLineView {
                        label: strings::CONNECTIONS_WINDOW_SEES_EVERY_RUN.to_owned(),
                        button: button(
                            strings::CONNECTIONS_WINDOW_WITHDRAW,
                            Action::from(WindowAction::ConnectionsWithdrawEveryRun {
                                principal_id: client.principal_id.clone(),
                            }),
                            model.presence.asks(PresenceDecision::WithdrawCapability),
                            stage,
                        ),
                    }),
            )
            // The Stream Deck plugin's line, while Stream Deck holds no plugin or another
            // version than the bundle's.
            .chain(
                (client.kind == ClientKind::StreamDeck)
                    .then(|| super::stream_deck::plugin_offer(model))
                    .flatten()
                    .map(|(line, label)| GrantLineView {
                        label: line.to_owned(),
                        button: button(label, Action::InstallStreamDeckPlugin, false, stage),
                    }),
            )
            .collect(),
        agent_runs: None,
        button: None,
        disconnect: Some(icon_button(
            RowIcon::Disconnect,
            strings::CONNECTIONS_WINDOW_DISCONNECT,
            Action::from(WindowAction::ConnectionsDisconnect {
                principal_id: client.principal_id.clone(),
            }),
            model.presence.asks(PresenceDecision::Disconnect),
            stage,
        )),
        folder: (client.kind == ClientKind::Raycast)
            .then(|| super::raycast::folder_view(model, RaycastFolderPlace::Connections)),
    }
}

/// The Connections window's note: connecting while the settings file asks Touch ID for it or a
/// switch that lets an agent run low-risk commands is on, which always asks, allowing always, then disconnecting and withdrawing each where it asks; the rest as the ones
/// that don't.
fn connections_note(model: &Model) -> Option<String> {
    let asks = |decision| model.presence.asks(decision);
    let (ask, dont): (Vec<_>, Vec<_>) = [
        (
            strings::CONNECTIONS_WINDOW_NOTE_CONNECT,
            asks(PresenceDecision::ConnectClient)
                || AgentHost::ALL.into_iter().any(|host| {
                    super::agents::connections_switch(model, host).is_some_and(|switch| switch.on)
                }),
        ),
        (strings::CONNECTIONS_WINDOW_NOTE_ALLOW, true),
        (
            strings::CONNECTIONS_WINDOW_NOTE_DISCONNECT,
            asks(PresenceDecision::Disconnect),
        ),
        (
            strings::CONNECTIONS_WINDOW_NOTE_WITHDRAW,
            asks(PresenceDecision::WithdrawCapability),
        ),
    ]
    .into_iter()
    .partition(|(_, asked)| *asked);
    let words = |actions: Vec<(&'static str, bool)>| -> Vec<&'static str> {
        actions.into_iter().map(|(action, _)| action).collect()
    };
    strings::touch_id_note(&words(ask), &words(dont))
}

/// The Connections window, while it is open: Claude Code, Codex, Raycast and Stream Deck in
/// setup's order, each connected or offering setup's Connect, Stream Deck only while connected or
/// while its app is on this Mac; then every other connected client.
pub(crate) fn connections_window(model: &Model) -> Option<ConnectionsWindowView> {
    let windows = &model.windows;
    if !windows.connections_open {
        return None;
    }
    let stage = &windows.stage;
    let clients: Vec<&ClientEntry> = connected(model).collect();
    let mut rows = Vec::new();
    for tool in TOOLS {
        let mut its = clients
            .iter()
            .filter(|client| client.name == tool.principal_name())
            .peekable();
        if its.peek().is_none() {
            rows.extend(offer_row(model, tool, stage));
        } else {
            rows.extend(its.map(|client| connected_row(model, client, stage)));
        }
    }
    rows.extend(
        clients
            .iter()
            .filter(|client| {
                !TOOLS
                    .iter()
                    .any(|tool| tool.principal_name() == client.name)
            })
            .map(|client| connected_row(model, client, stage)),
    );
    Some(ConnectionsWindowView {
        title: strings::CONNECTIONS_WINDOW_TITLE.to_owned(),
        subtitle: strings::CONNECTIONS_WINDOW_SUBTITLE.to_owned(),
        rows,
        note: connections_note(model),
        refusal: refusal_in(model, WindowKind::Connections),
        done: button(
            strings::DONE,
            Action::from(WindowAction::CloseConnectionsWindow),
            false,
            stage,
        ),
    })
}

/// A run's result window, while it is open.
pub(crate) fn result_window(model: &Model) -> Option<ResultWindowView> {
    let open = model.windows.result.as_ref()?;
    let run = &open.run;
    let record = &run.run;
    let stage = &model.windows.stage;
    let details = CopiedControl::ResultDetails {
        run_id: record.run_id.clone(),
    };
    let (word, _) = labels::run_words(
        record,
        record
            .rejection
            .as_ref()
            .map(|rejection| rejection.code.as_str()),
    );
    let mut line = Vec::new();
    // A heading that is an item's label leaves the command to the line.
    if run_label(record).is_some() {
        line.push(words(run.title.clone()));
    }
    if let Some(started) = &record.started_at {
        if !line.is_empty() {
            line.push(words(strings::SOURCE_SEPARATOR));
        }
        line.push(time(started, TimeStyle::Clock));
    }
    if let Some(who) = who_started_result(model, run) {
        push_part(&mut line, words(who));
    }
    let running = matches!(record.state, RunState::Starting | RunState::Running);
    if let Some(lasted) = lasted_words(record, model.now) {
        push_part(&mut line, words(lasted));
    }
    let report = run.result.as_ref().and_then(result::reported);
    let summary = report.and_then(result::summary);
    let checks: Vec<ResultCheckView> = report
        .and_then(|report| report.get("checks"))
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .map(|check| ResultCheckView {
            name: check
                .get("name")
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_owned(),
            ok: check.get("ok").and_then(Json::as_bool).unwrap_or(false),
        })
        .collect();
    // Each deliverable opens the file the runtime resolved it to, never the string as the routine
    // wrote it, which may be relative to the run's artifact directory.
    let mut files: Vec<ResultFileView> = run
        .shown
        .files
        .iter()
        .map(|(file, text)| {
            let (folder, name) = match file.shown.rsplit_once('/') {
                Some((folder, name)) => (folder.to_owned(), name.to_owned()),
                None => (String::new(), file.shown.clone()),
            };
            // The panel's heading is what the routine calls the file; a card names the file.
            let name = match text {
                Some(_) => file.heading().to_owned(),
                None => name,
            };
            ResultFileView {
                name,
                folder: home_relative(model, &folder),
                open_label: strings::RESULT_OPEN.to_owned(),
                open: Effect::OpenPath {
                    path: file.open.clone(),
                },
                fold: text.as_ref().map(|text| {
                    let lines = text.split('\n').count();
                    let (whole, first) = if record.flow.is_some() {
                        FLOW_TEXT_LINES
                    } else {
                        RESULT_TEXT_LINES
                    };
                    fold_view(
                        open.unfolded.contains(&file.open),
                        lines,
                        whole,
                        first,
                        WindowAction::ToggleResultText {
                            path: file.open.clone(),
                        },
                    )
                }),
                text: text.clone(),
            }
        })
        .collect();
    // A flow's steps' texts come first, then the files with cards.
    if record.flow.is_some() {
        files.sort_by_key(|file| file.text.is_none());
    }
    let links = result::shown_links(model, run);
    let task_outcome = run
        .result
        .as_ref()
        .and_then(|result| result.task_outcome.clone())
        .or_else(|| record.task_outcome.clone());
    let failed =
        result::ended(record.state) && result::needs_fixing(record.state, task_outcome.as_ref());
    // A run that never started has no output to show; the runtime's refusal says why in its
    // place, and Run again shows only where asking again could start it.
    let refused = (record.state == RunState::Rejected).then_some(record.rejection.as_ref());
    // A flow's run starts no process of its own, so it has no output: its steps' runs wrote what
    // there is.
    let output = (refused.is_none() && record.flow.is_none())
        .then(|| output_view(open, &files))
        .flatten();
    let refusal_code = refused.flatten().map(|rejection| rejection.code.as_str());
    let refusal_reason = refused
        .flatten()
        .and_then(|rejection| rejection.details.get("reason"))
        .and_then(Json::as_str);
    let retry_could_start =
        refusal_code.is_none_or(|code| labels::refusal_lifts_on_retry(code, refusal_reason));
    // A version waiting for approval is reviewed at its page in Needs you.
    let review = (refusal_code == Some("not_approved")
        && refusal_reason != Some("client_not_allowed"))
    .then(|| model.command(&record.command.id))
    .flatten()
    .filter(|entry| super::decision::command_waits(entry))
    .map(|_| review_button(&record.command.id));
    // Run again asks for Touch ID as a run from the Commands window would: by the run setting
    // in force, or for a command that runs without approval by the one its file sets.
    let touch_id = model
        .commands
        .iter()
        .find(|entry| entry.core.id.as_deref() == Some(record.command.id.as_str()))
        .is_some_and(|entry| asks_every_run(model, &entry.core));
    let steps = run
        .flow
        .as_ref()
        .map(|flow| flow.step_views(model, record))
        .unwrap_or_default();
    let (stop, stop_question) = super::stop_run::result_parts(model, record, &heading(run));
    Some(ResultWindowView {
        window_title: strings::RESULT_WINDOW_TITLE.to_owned(),
        run_id: record.run_id.clone(),
        back: open.came_from.last().map(|flow| ResultBackView {
            label: flow.title.clone(),
            accessibility_label: strings::result_back(&flow.title),
            action: Action::from(WindowAction::ResultBack),
        }),
        chip: word.to_owned(),
        chip_tone: outcome_tone(record.state),
        running,
        line,
        title: heading(run),
        summary,
        failed_step: run.failed_step.clone(),
        outcome: task_outcome
            .as_ref()
            .is_some_and(|outcome| result::report_differs(record.state, outcome))
            .then(|| result::outcome_pair(run)),
        checks_title: (!checks.is_empty()).then(|| strings::RESULT_CHECKS.to_owned()),
        checks_caption: (!checks.is_empty()).then(|| {
            strings::result_checks_passed(
                checks.iter().filter(|check| check.ok).count(),
                checks.len(),
            )
        }),
        checks,
        output,
        files,
        links,
        steps_title: (!steps.is_empty()).then(|| strings::RESULT_STEPS.to_owned()),
        steps_progress: run.flow.as_ref().and_then(|flow| flow.progress(record)),
        steps,
        didnt_start: refused.map(|rejection| {
            rejection.map_or_else(
                || strings::RESULT_DIDNT_START.to_owned(),
                |rejection| rejection.message.clone(),
            )
        }),
        run_again: (result::ended(record.state)
            && retry_could_start
            && again_inputs(model, record).is_some())
        .then(|| {
            button(
                strings::RUN_AGAIN,
                Action::from(WindowAction::ResultRunAgain),
                touch_id,
                stage,
            )
        }),
        review,
        copy_details: button(
            &super::copied::label(model, &details, strings::RESULT_COPY_DETAILS),
            Action::from(WindowAction::CopyResultDetails),
            false,
            stage,
        ),
        copy_details_copied: super::copied::shows(model, &details),
        done: button(
            strings::DONE,
            Action::from(WindowAction::CloseResult),
            false,
            stage,
        ),
        stop,
        stop_question,
        fix_with: failed.then(|| super::fix::view(model, open)),
        refusal: refusal_in(model, WindowKind::Result),
    })
}

/// How long a run took, "took 14s" or "stopped after 31s", or how long one under way has run so
/// far, as its row in the menu's Running says it; none for one that hasn't started.
pub(super) fn lasted_words(record: &Run, now: i64) -> Option<String> {
    let started = record.started_at.as_deref()?;
    if result::ended(record.state) {
        let ended = overcoil_protocol::time::parse_time(record.ended_at.as_deref()?)?;
        let seconds = result::elapsed_seconds(started, ended)?;
        return Some(if record.state == RunState::Succeeded {
            strings::result_took(seconds)
        } else {
            strings::result_stopped_after(seconds)
        });
    }
    matches!(record.state, RunState::Starting | RunState::Running)
        .then(|| result::elapsed_seconds(started, now).map(strings::short_duration))
        .flatten()
}

fn push_part(line: &mut Vec<StatusPart>, part: StatusPart) {
    if !line.is_empty() {
        line.push(words(strings::SOURCE_SEPARATOR));
    }
    line.push(part);
}

/// Who started the result's run: the menu's words, with a detached run's flow as the result
/// read it.
pub(super) fn who_started_result(model: &Model, run: &super::model::RunModel) -> Option<String> {
    if let Some(flow) = &run.handed_off_by {
        return Some(strings::who_line_handed_off_by(flow));
    }
    who_started(model, &run.run)
}

/// A folder under the home folder, with `~` for the home folder.
pub(crate) fn home_relative(model: &Model, folder: &str) -> String {
    match model.home.as_deref() {
        Some(home) if folder == home => "~".to_owned(),
        Some(home) => folder
            .strip_prefix(home)
            .filter(|rest| rest.starts_with('/'))
            .map_or_else(|| folder.to_owned(), |rest| format!("~{rest}")),
        None => folder.to_owned(),
    }
}

/// The row under a text that is long, or that shows whole though it is.
fn fold_view(
    open: bool,
    lines: usize,
    whole: usize,
    first: usize,
    action: WindowAction,
) -> ResultFoldView {
    ResultFoldView {
        open,
        label: if open {
            strings::RESULT_SHOW_LESS.to_owned()
        } else {
            strings::result_show_all(lines)
        },
        state: if open {
            strings::RESULT_FOLD_EXPANDED
        } else {
            strings::RESULT_FOLD_COLLAPSED
        }
        .to_owned(),
        action: Action::from(action),
        whole_lines: u32::try_from(whole).unwrap_or(u32::MAX),
        first_lines: u32::try_from(first).unwrap_or(u32::MAX),
    }
}

/// The output's panel; none when the run wrote nothing but the text of a file shown in full, and
/// when it wrote nothing at all, unless it ended without succeeding: how its process ended is
/// then the one thing to go by.
fn output_view(open: &ResultWindowModel, files: &[ResultFileView]) -> Option<ResultOutputView> {
    let run = &open.run;
    let (entries, count) = result::output_entries(&run.chunks, "");
    let repeats = files
        .iter()
        .filter_map(|file| file.text.as_deref())
        .any(|text| result::output_repeats(&entries, text));
    let exit = result::exit_line(&run.run);
    let silent = entries.is_empty();
    let failed_silently = silent
        && result::ended(run.run.state)
        && run.run.state != RunState::Succeeded
        && exit.is_some();
    if repeats || (silent && !failed_silently) {
        return None;
    }
    let lines_in = |entries: &[OutputEntry]| {
        entries
            .iter()
            .filter(|entry| matches!(entry, OutputEntry::Line { .. }))
            .count()
    };
    let total = lines_in(&entries);
    let short = count <= RESULT_OPEN_LINES;
    let shown: Vec<OutputEntry> = if open.whole || short {
        entries
    } else {
        let skip = entries.len().saturating_sub(RESULT_TAIL_LINES);
        entries.into_iter().skip(skip).collect()
    };
    let left_out = total > lines_in(&shown);
    Some(ResultOutputView {
        // "Last lines" only while some are left out: output shown whole is the output.
        label: if !left_out || run.run.state == RunState::Succeeded {
            strings::RESULT_OUTPUT
        } else {
            strings::RESULT_LAST_LINES
        }
        .to_owned(),
        exit,
        size: strings::result_lines(count),
        folded: run.run.state == RunState::Succeeded && !short,
        fold: (left_out || open.whole).then(|| {
            let whole = usize::try_from(RESULT_OPEN_LINES).unwrap_or(RESULT_TAIL_LINES);
            fold_view(
                open.whole,
                total,
                whole,
                RESULT_TAIL_LINES,
                WindowAction::ToggleResultLog,
            )
        }),
        empty: silent.then(|| strings::RESULT_PRINTED_NOTHING.to_owned()),
        lines: shown,
        stderr_label: strings::STDERR_MARK.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use overcoil_protocol::presence::PresenceSettings;

    /// The stop question's answers send the decision it holds, so they carry the Touch ID mark
    /// exactly while the settings file asks it for that decision: pausing for a pause, and
    /// disconnecting for a disconnection. Cancel decides nothing.
    #[test]
    fn the_stop_questions_answers_carry_the_mark_of_the_decision_they_send() {
        let pause = StopKind::Pause(vec!["sch_01j8x5a0b2c4d6e8f0g2h4j6k8".to_owned()]);
        let disconnect = StopKind::Disconnect {
            principal_id: "prn_01j8x3p0a2b4c6d8e0f2g4h6c1".to_owned(),
            name: "codex".to_owned(),
        };
        let asking = |added: &[PresenceDecision]| {
            let mut settings = PresenceSettings::default();
            settings.asks_for.extend_from_slice(added);
            settings
        };
        for (kind, presence, mark) in [
            (pause.clone(), PresenceSettings::default(), false),
            (
                pause.clone(),
                asking(&[PresenceDecision::Disconnect]),
                false,
            ),
            (pause, asking(&[PresenceDecision::PauseSchedules]), true),
            (disconnect.clone(), PresenceSettings::default(), false),
            (
                disconnect.clone(),
                asking(&[PresenceDecision::PauseSchedules]),
                false,
            ),
            (disconnect, asking(&[PresenceDecision::Disconnect]), true),
        ] {
            let mut model = Model {
                presence: presence.clone(),
                ..Model::default()
            };
            model.windows.stop = Some(StopModel {
                kind: kind.clone(),
                flows: 1,
            });
            let question = stop_question(&model).unwrap();
            for answer in [&question.finish, &question.stop] {
                assert_eq!(answer.touch_id, mark, "{kind:?} {presence:?}");
                assert_eq!(
                    answer.touch_id_label.as_deref(),
                    mark.then_some(strings::ASKS_FOR_TOUCH_ID)
                );
            }
            assert!(!question.cancel.touch_id);
        }
    }
}

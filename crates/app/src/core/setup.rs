//! Setup's window (`spec/design/core-screens.md`, onboarding; `spec/design/flows.md`, set
//! Overcoil up): the welcome, then four steps. While no folder is registered, each step only
//! records what the person chose: the folder, the example and "Keep Overcoil up to date", the
//! tools to connect, the switch for runs without approval and "Your agent". The review then
//! lists the choices, and Set up sends them as one `decision.setup` under one Touch ID
//! (`spec/policy/decisions.md`, decision 0049): the folder registered with the example and the
//! settings file written when they are absent, and each tool chosen connected, Claude Code and
//! Codex once the shell has added Overcoil's server to their configuration (`super::agents`).
//! Once a folder is registered, setup is over as the runtime sees it, so the connect step's
//! cards connect one at a time with their own Touch ID, as the Connections window's do. Full
//! Disk Access and notifications follow `runtime.status`, and the example, which needs no
//! approval, runs from the last step. Each step derives what it shows from what the runtime
//! reports, so the window remembers only the page it shows and the person's choices.
//!
//! The settings file lines the app writes are here too (`settings.set`): the first agent
//! connected, a pick in an agent menu, Fix with's "Ask me each time" and the menu's Appearance
//! switch. Each writes one line and nothing else; none takes Touch ID, since the file widens
//! nothing (`spec/storage/settings-file.md`).

use overcoil_protocol::decisions::{RootDecision, SettingChange};
use overcoil_protocol::ops::{
    AgentName, AgentOpenIn, AgentTerminal, Appearance, Capability, ClientKind, EnrollmentState,
    FullDiskAccess, InvocationParams, Notifications, NotificationsRead, ReviewState,
};
use overcoil_protocol::presence::{
    PRESENCE_ASSERTION_VERSION, PresenceAssertion, PresenceDecision,
};

use crate::client::{ClientError, ops, remove_credential};

use super::WindowAction;
use super::agents;
use super::clients::enrolled;
use super::model::{
    BegunEnrollment, FoundTargets, Model, SetupApply, SetupModel, SheetModel, reference_of,
    title_of,
};

use super::state::{
    AgentChoiceView, AgentConfiguration, AgentHost, AgentOptionView, AgentRunsSwitchView,
    AppWindow, AppearanceChoice, DecisionPage, Effect, FixTarget, FolderStage, OpenIn,
    PresenceResult, SettingsPane, SetupBody, SetupButtonView, SetupCheckView, SetupConnectView,
    SetupExampleView, SetupFolderView, SetupHeadingView, SetupIdeaIcon, SetupIdeaView,
    SetupNavView, SetupPage, SetupPermissionRowView, SetupPermissionsView, SetupReadyView,
    SetupReviewView, SetupTool, SetupToolCardView, SetupWelcomeStepView, SetupWelcomeView,
    SetupWindowView, TerminalApp, Tone,
};
use super::strings;
use super::{Action, ActionError, AppCore, ApprovalChannel, Decision, ProtocolClient, run_sheet};

/// A new setup window at the welcome, with the folder step at `~/Overcoil` under the login home.
pub(crate) fn new_model(home: Option<&std::path::Path>) -> SetupModel {
    SetupModel {
        page: SetupPage::Welcome,
        path: home
            .map(|home| {
                home.join(strings::FOLDER_DEFAULT_LEAF)
                    .to_string_lossy()
                    .into_owned()
            })
            .unwrap_or_default(),
        home: home.map(|home| home.to_string_lossy().into_owned()),
        example: true,
        stage: FolderStage::Editing,
        message: None,
        example_run: None,
        example_message: None,
        chosen: std::collections::BTreeSet::new(),
        auto_update: None,
        low_risk: None,
        agent_pick: None,
        apply: None,
    }
}

/// Whether setup decides everything at once: while no folder is registered, every step only
/// records the person's choices and the review's Set up sends them as one `decision.setup` with
/// one Touch ID (`spec/policy/decisions.md`, `decision.setup`). Once a folder is registered,
/// setup is over as the runtime sees it, and the connect step's cards connect one at a time as
/// the Connections window's do.
pub(crate) fn deciding_at_once(model: &Model) -> bool {
    model.roots.is_empty()
}

/// Whether the tool is connected, as the last `client.list` said.
fn tool_connected(model: &Model, tool: SetupTool) -> bool {
    match tool {
        SetupTool::ClaudeCode | SetupTool::Codex => {
            tool.host().is_some_and(|host| enrolled(model, host))
        }
        SetupTool::Raycast => enrolled_by_name(model, super::raycast::RAYCAST_NAME),
        SetupTool::StreamDeck => super::stream_deck::connected(model),
    }
}

/// The tools Set up connects: those chosen that aren't connected, in the cards' order.
pub(crate) fn tools_to_connect(model: &Model, setup: &SetupModel) -> Vec<SetupTool> {
    SetupTool::ALL
        .into_iter()
        .filter(|tool| setup.chosen.contains(tool) && !tool_connected(model, *tool))
        .collect()
}

/// Whether Set up asks for Touch ID: the values in force ask it of a folder's registration or of
/// a connection, or the switch grants agents runs without approval, which always asks
/// (`spec/policy/presence.md`).
pub(crate) fn set_up_asks(model: &Model, setup: &SetupModel) -> bool {
    let tools = tools_to_connect(model, setup);
    model.presence.asks(PresenceDecision::AddFolder)
        || (!tools.is_empty() && model.presence.asks(PresenceDecision::ConnectClient))
        || (!model.setup_agent_runs_off && tools.iter().any(|tool| tool.host().is_some()))
}

/// The enrollments Set up began and may still decide, which no request pane lists and no card
/// takes for a request begun elsewhere.
pub(crate) fn set_up_began(model: &Model) -> impl Iterator<Item = &str> {
    model
        .setup
        .iter()
        .flat_map(|setup| setup.apply.iter())
        .flat_map(|apply| apply.begun.iter())
        .map(|(_, begun)| begun.enrollment_id.as_str())
}

/// The tool's name on its card and in the review.
fn tool_label(tool: SetupTool) -> &'static str {
    match tool {
        SetupTool::ClaudeCode => strings::AGENT_CLAUDE_CODE,
        SetupTool::Codex => strings::AGENT_CODEX,
        SetupTool::Raycast => strings::ONBOARD_RAYCAST,
        SetupTool::StreamDeck => strings::CLIENT_STREAM_DECK,
    }
}

fn button(label: &str, touch_id: bool, enabled: bool, action: Action) -> SetupButtonView {
    SetupButtonView {
        label: label.to_owned(),
        touch_id,
        enabled,
        action,
    }
}

fn heading(title: &str, line: &str) -> SetupHeadingView {
    SetupHeadingView {
        title: title.to_owned(),
        line: line.to_owned(),
    }
}

/// The folder's last path component, which is also the root's name.
fn leaf(path: &str) -> String {
    std::path::Path::new(path.trim_end_matches('/'))
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A path under the login home written from it, "~/Overcoil"; any other path as it is.
fn from_home(path: &str, home: Option<&str>) -> String {
    home.and_then(|home| path.strip_prefix(home))
        .and_then(|rest| rest.strip_prefix('/'))
        .map_or_else(|| path.to_owned(), |rest| format!("~/{rest}"))
}

fn folder_page(model: &Model, setup: &SetupModel) -> (SetupFolderView, SetupButtonView) {
    let authenticating = setup.stage == FolderStage::Authenticating;
    let heading = heading(strings::ONBOARD_FOLDER_TITLE, strings::ONBOARD_FOLDER_LINE);
    // A folder registered already, here or elsewhere, is the step done: it is shown, and the
    // step goes on without a second registration.
    if let Some(root) = model.roots.first() {
        let view = SetupFolderView {
            heading,
            name: root.name.clone(),
            path: from_home(&root.path, setup.home.as_deref()),
            state: None,
            change: None,
            example: None,
            auto_update: super::updates::setup_switch(model),
            low_risk: super::low_risk::setup_box(model, setup),
            stage: setup.stage,
            message: setup.message.clone(),
        };
        let forward = button(strings::SETUP_CONTINUE, false, true, Action::SetupForward);
        return (view, forward);
    }
    let path = setup.path.trim();
    let view = SetupFolderView {
        heading,
        name: leaf(path),
        path: from_home(path, setup.home.as_deref()),
        state: (!path.is_empty() && !std::path::Path::new(path).exists())
            .then(|| strings::ONBOARD_FOLDER_NEW.to_owned()),
        change: Some(button(
            strings::ONBOARD_FOLDER_CHANGE,
            false,
            !authenticating,
            Action::ChooseSetupFolder,
        )),
        example: Some(SetupCheckView {
            title: strings::ONBOARD_EXAMPLE_TITLE.to_owned(),
            line: strings::ONBOARD_EXAMPLE_LINE.to_owned(),
            note: None,
            checked: setup.example,
            toggle: Action::ToggleSetupExample,
        }),
        auto_update: auto_update_switch(model, setup),
        low_risk: super::low_risk::setup_box(model, setup),
        stage: setup.stage,
        message: setup.message.clone(),
    };
    // The folder is registered with everything else at Set up, so going on records the choice.
    let forward = button(
        strings::SETUP_CONTINUE,
        false,
        !authenticating && !leaf(path).is_empty() && path.starts_with('/'),
        Action::SetupForward,
    );
    (view, forward)
}

/// "Keep Overcoil up to date" as the folder step shows it: the person's choice while no folder
/// is registered, otherwise the value in force.
fn auto_update_switch(model: &Model, setup: &SetupModel) -> Option<SetupCheckView> {
    let mut switch = super::updates::setup_switch(model)?;
    if deciding_at_once(model)
        && let Some(on) = setup.auto_update
    {
        switch.checked = on;
    }
    Some(switch)
}

/// Whether the client named `name` is enrolled.
pub(crate) fn enrolled_by_name(model: &Model, name: &str) -> bool {
    model
        .clients
        .as_ref()
        .and_then(|clients| clients.clients.as_ref())
        .is_some_and(|entries| {
            entries
                .iter()
                .any(|entry| entry.name == name && entry.state == EnrollmentState::Enrolled)
        })
}

/// An agent host's card: connected, waiting, installing or failed as its press left it, a
/// request begun elsewhere, not on this Mac, or not connected. `runs` says whether the switch
/// that lets it run low-risk commands is on where the card shows.
pub(crate) fn host_card(model: &Model, host: AgentHost, runs: bool) -> SetupToolCardView {
    let name = strings::agent_host_label(host);
    if enrolled(model, host) {
        let status = match host {
            AgentHost::ClaudeCode => strings::ONBOARD_CLAUDE_CONNECTED,
            AgentHost::Codex => strings::ONBOARD_CODEX_CONNECTED,
        };
        return SetupToolCardView {
            name: name.to_owned(),
            status: status.to_owned(),
            tone: Tone::Success,
            connected: true,
            progress: None,
            detail: None,
            button: None,
            unchoose: None,
        };
    }
    // The card's other states are the one-press connection's (`super::agents`), with the
    // canvas's words where the step has its own.
    let card = agents::host_card(model, host);
    let under_way = agents::connect_of(model, host).is_some();
    if !under_way && !agents::found(model, host) {
        let allowed = agents::install_allowed(model);
        return SetupToolCardView {
            name: name.to_owned(),
            status: strings::ONBOARD_NOT_ON_MAC.to_owned(),
            tone: Tone::Neutral,
            connected: false,
            progress: None,
            detail: (!allowed).then(|| strings::agent_install_off(name)),
            button: allowed.then(|| {
                button(
                    strings::ONBOARD_INSTALL,
                    false,
                    true,
                    Action::InstallAgent { host },
                )
            }),
            unchoose: None,
        };
    }
    SetupToolCardView {
        name: name.to_owned(),
        status: card.status,
        tone: card.tone,
        connected: false,
        progress: card.progress,
        detail: card.detail,
        button: card.button.map(|offered| {
            // The switch grants runs without approval with the connection, which always takes
            // presence.
            let touch_id = matches!(offered.action, Action::ConnectAgent { .. })
                && (model.presence.asks(PresenceDecision::ConnectClient) || runs);
            button(&offered.label, touch_id, true, offered.action)
        }),
        unchoose: None,
    }
}

/// Raycast's card: connected, or Connect, which opens the decision window's Connect page.
pub(crate) fn raycast_card(model: &Model) -> SetupToolCardView {
    let connected = enrolled_by_name(model, super::raycast::RAYCAST_NAME);
    SetupToolCardView {
        name: strings::ONBOARD_RAYCAST.to_owned(),
        status: if connected {
            strings::CLIENT_CONNECTED
        } else {
            strings::CLIENT_NOT_CONNECTED
        }
        .to_owned(),
        tone: if connected {
            Tone::Success
        } else {
            Tone::Neutral
        },
        connected,
        progress: None,
        detail: None,
        button: (!connected).then(|| {
            button(
                strings::CONNECT,
                model.presence.asks(PresenceDecision::ConnectClient),
                true,
                Action::ConnectSetupRaycast,
            )
        }),
        unchoose: None,
    }
}

/// The terminal a terminal target opens in: the one the settings file names, or the default
/// the shell found, or Terminal, the fallback (`spec/policy/fix-handoff.md`, the terminal).
pub(crate) fn terminal_in_use(model: &Model) -> TerminalApp {
    let named = model
        .runtime
        .as_ref()
        .map(|runtime| runtime.settings.agent.terminal);
    match named {
        Some(AgentTerminal::Terminal) => TerminalApp::Terminal,
        Some(AgentTerminal::Iterm) => TerminalApp::Iterm,
        Some(AgentTerminal::Ghostty) => TerminalApp::Ghostty,
        Some(AgentTerminal::Kitty) => TerminalApp::Kitty,
        Some(AgentTerminal::Warp) => TerminalApp::Warp,
        Some(AgentTerminal::Default) | None => model
            .fix_targets
            .as_ref()
            .and_then(|found| found.terminal)
            .unwrap_or(TerminalApp::Terminal),
    }
}

fn host_of(agent: AgentName) -> AgentHost {
    match agent {
        AgentName::ClaudeCode => AgentHost::ClaudeCode,
        AgentName::Codex => AgentHost::Codex,
    }
}

fn agent_of(host: AgentHost) -> AgentName {
    match host {
        AgentHost::ClaudeCode => AgentName::ClaudeCode,
        AgentHost::Codex => AgentName::Codex,
    }
}

fn open_in_of(open_in: OpenIn) -> AgentOpenIn {
    match open_in {
        OpenIn::Terminal => AgentOpenIn::Terminal,
        OpenIn::App => AgentOpenIn::App,
    }
}

/// The target the settings file's `agent` names, when it names a valid agent.
pub(crate) fn default_target(model: &Model) -> Option<FixTarget> {
    let agent = model.runtime.as_ref()?.settings.agent;
    Some(FixTarget {
        host: host_of(agent.agent?),
        open_in: match agent.open_in {
            AgentOpenIn::Terminal => OpenIn::Terminal,
            AgentOpenIn::App => OpenIn::App,
        },
    })
}

/// The agent Set up makes `agent.use` when the person picks none: while the settings file names
/// no agent, the first agent host chosen to connect, in the cards' order, opening as the file's
/// `open_in` says (`after_set_up`, `first_agent_connected`).
/// Only a host whose target the shell found counts; with none, the next chosen host does.
fn first_chosen_agent(model: &Model, setup: &SetupModel, found: &[FixTarget]) -> Option<FixTarget> {
    let agent = model.runtime.as_ref().map(|runtime| runtime.settings.agent);
    if agent.is_some_and(|agent| agent.agent.is_some()) {
        return None;
    }
    let open_in = match agent.map(|agent| agent.open_in) {
        Some(AgentOpenIn::App) => OpenIn::App,
        Some(AgentOpenIn::Terminal) | None => OpenIn::Terminal,
    };
    tools_to_connect(model, setup)
        .into_iter()
        .filter_map(|tool| tool.host())
        .map(|host| FixTarget { host, open_in })
        .find(|target| found.contains(target))
}

/// "Your agent": the targets the shell found, the default among them marked, once any is found.
/// While no folder is registered, the person's pick shows as the default and a pick is only
/// recorded, for Set up to write; with no pick, the first agent host chosen to connect shows as
/// the default.
fn agent_choice(model: &Model, setup: &SetupModel) -> Option<AgentChoiceView> {
    let found = model.fix_targets.as_ref()?;
    if found.targets.is_empty() {
        return None;
    }
    let terminal = terminal_in_use(model);
    // A terminal the settings file names is the person's pick; otherwise it is the Mac's default.
    let picked = model
        .runtime
        .as_ref()
        .is_some_and(|runtime| runtime.settings.agent.terminal != AgentTerminal::Default);
    let at_once = deciding_at_once(model);
    let default = at_once
        .then_some(setup.agent_pick)
        .flatten()
        .or_else(|| default_target(model))
        .filter(|target| found.targets.contains(target))
        .or_else(|| {
            at_once
                .then(|| first_chosen_agent(model, setup, &found.targets))
                .flatten()
        });
    Some(AgentChoiceView {
        title: strings::ONBOARD_YOUR_AGENT.to_owned(),
        line: default.map_or_else(
            || strings::ONBOARD_AGENT_NONE_LINE.to_owned(),
            |target| strings::agent_choice_line(target, terminal, picked),
        ),
        value: default.map_or_else(
            || strings::ONBOARD_AGENT_CHOOSE.to_owned(),
            |target| strings::fix_target_label(target, terminal),
        ),
        options: found
            .targets
            .iter()
            .map(|target| AgentOptionView {
                target: *target,
                label: strings::fix_target_label(*target, terminal),
                default: Some(*target) == default,
                action: if at_once {
                    Action::ChooseSetupAgent { target: *target }
                } else {
                    Action::PickAgent { target: *target }
                },
            })
            .collect(),
        opened: Action::RefreshFixTargets,
    })
}

/// A card on the connect step while no folder is registered: a tool not connected is chosen
/// with its Connect, which asks for no Touch ID, and once chosen says it connects when setup
/// finishes, its check taking the choice back. Install, a request begun elsewhere and a
/// connected tool stay as their cards say.
fn choosing_card(
    setup: &SetupModel,
    tool: SetupTool,
    card: SetupToolCardView,
) -> SetupToolCardView {
    if card.connected {
        return card;
    }
    if setup.chosen.contains(&tool) {
        return SetupToolCardView {
            status: strings::ONBOARD_CONNECTS_LATER.to_owned(),
            tone: Tone::Neutral,
            progress: None,
            detail: None,
            button: None,
            unchoose: Some(button(
                strings::ONBOARD_UNCHOOSE,
                false,
                true,
                Action::ChooseSetupTool { tool },
            )),
            ..card
        };
    }
    let connects = card.detail.is_none()
        && card.button.as_ref().is_some_and(|offered| {
            matches!(
                offered.action,
                Action::ConnectAgent { .. }
                    | Action::ConnectSetupRaycast
                    | Action::ConnectSetupStreamDeck
            )
        });
    if connects {
        return SetupToolCardView {
            button: Some(button(
                strings::CONNECT,
                false,
                true,
                Action::ChooseSetupTool { tool },
            )),
            ..card
        };
    }
    card
}

fn connect_page(model: &Model, setup: &SetupModel) -> SetupConnectView {
    let at_once = deciding_at_once(model);
    // Stream Deck's card shows while the Stream Deck app is on this Mac
    // (`spec/design/core-screens.md`, step 2 of 4).
    let mut cards: Vec<(SetupTool, SetupToolCardView)> = AgentHost::ALL
        .into_iter()
        .map(|host| {
            let card = host_card(model, host, !model.setup_agent_runs_off);
            (SetupTool::of_host(host), card)
        })
        .collect();
    cards.push((SetupTool::Raycast, raycast_card(model)));
    cards.extend(super::stream_deck::card(model).map(|card| (SetupTool::StreamDeck, card)));
    let cards = cards
        .into_iter()
        .map(|(tool, card)| {
            if at_once {
                choosing_card(setup, tool, card)
            } else {
                card
            }
        })
        .collect();
    let line = if at_once {
        if set_up_asks(model, setup) {
            strings::ONBOARD_CHOOSE_LINE
        } else {
            strings::ONBOARD_CHOOSE_LINE_NO_TOUCH_ID
        }
    } else if model.presence.asks(PresenceDecision::ConnectClient) {
        strings::ONBOARD_CONNECT_LINE
    } else {
        strings::ONBOARD_CONNECT_LINE_NO_TOUCH_ID
    };
    SetupConnectView {
        heading: heading(strings::ONBOARD_CONNECT_TITLE, line),
        cards,
        // A host chosen to connect needs the same restart as one connected.
        notes: AgentHost::ALL
            .into_iter()
            .filter(|host| {
                enrolled(model, *host)
                    || (at_once && setup.chosen.contains(&SetupTool::of_host(*host)))
            })
            .map(strings::onboard_restart_note)
            .collect(),
        agent_runs: AgentRunsSwitchView {
            title: strings::AGENT_RUNS_TITLE.to_owned(),
            detail: super::low_risk::setup_runs_detail(model, setup).to_owned(),
            on: !model.setup_agent_runs_off,
            enabled: true,
            toggle: Action::SetAgentRuns {
                on: model.setup_agent_runs_off,
            },
        },
        agent: agent_choice(model, setup),
        // Raycast reads only the folders added in its own settings, so once it is connected the
        // step names the folder to add there.
        raycast_folder: enrolled_by_name(model, super::raycast::RAYCAST_NAME)
            .then(|| super::raycast::folder_view(model, super::copied::RaycastFolderPlace::Setup)),
    }
}

/// The review: what Set up sets up, one property row per choice, and why the last Set up set
/// nothing up when it didn't.
fn review_page(model: &Model, setup: &SetupModel) -> SetupReviewView {
    let mut rows = vec![super::decision::row(
        strings::ONBOARD_REVIEW_FOLDER,
        vec![super::decision::code(from_home(
            setup.path.trim(),
            setup.home.as_deref(),
        ))],
    )];
    let text =
        |label: &str, value: &str| super::decision::row(label, vec![super::decision::fact(value)]);
    if setup.example {
        rows.push(text(
            strings::ONBOARD_REVIEW_EXAMPLE,
            strings::ONBOARD_REVIEW_EXAMPLE_TITLE,
        ));
    }
    if auto_update_switch(model, setup).is_some_and(|switch| switch.checked) {
        rows.push(text(
            strings::ONBOARD_REVIEW_UPDATES,
            strings::SETUP_AUTO_UPDATE_TITLE,
        ));
    }
    let tools = tools_to_connect(model, setup);
    if !tools.is_empty() {
        let names: Vec<&str> = tools.iter().map(|tool| tool_label(*tool)).collect();
        rows.push(text(strings::ONBOARD_REVIEW_CONNECT, &names.join(", ")));
    }
    rows.push(text(
        strings::ONBOARD_REVIEW_LOW_RISK,
        if super::low_risk::access_asks(model, setup) {
            strings::ONBOARD_REVIEW_LOW_RISK_ASK
        } else {
            strings::ONBOARD_REVIEW_LOW_RISK_RUN
        },
    ));
    // The grant reaches only the agent hosts Set up connects, so the row shows only while one
    // is chosen.
    if tools.iter().any(|tool| tool.host().is_some()) {
        rows.push(text(
            strings::ONBOARD_REVIEW_AGENTS,
            if model.setup_agent_runs_off {
                strings::ONBOARD_REVIEW_NO
            } else {
                strings::ONBOARD_REVIEW_YES
            },
        ));
    }
    if let Some(choice) = agent_choice(model, setup)
        && choice.options.iter().any(|option| option.default)
    {
        rows.push(text(strings::ONBOARD_YOUR_AGENT, &choice.value));
    }
    SetupReviewView {
        heading: heading(
            strings::ONBOARD_REVIEW_TITLE,
            if set_up_asks(model, setup) {
                strings::ONBOARD_REVIEW_LINE
            } else {
                strings::ONBOARD_REVIEW_LINE_NO_TOUCH_ID
            },
        ),
        rows,
        stage: setup.stage,
        message: setup.message.clone(),
    }
}

fn permission_row(
    title: &str,
    detail: &str,
    state: Option<(&str, Tone)>,
    button: Option<SetupButtonView>,
) -> SetupPermissionRowView {
    SetupPermissionRowView {
        title: title.to_owned(),
        detail: detail.to_owned(),
        state: state.map(|(words, _)| words.to_owned()),
        tone: state.map_or(Tone::Neutral, |(_, tone)| tone),
        opens_settings: button
            .as_ref()
            .is_some_and(|button| matches!(button.action, Action::OpenSystemSettings { .. })),
        button,
    }
}

fn permissions_page(model: &Model, setup: &SetupModel) -> SetupPermissionsView {
    let disk_line = if super::low_risk::access_asks(model, setup) {
        strings::ONBOARD_FDA_LINE_ASKING
    } else {
        strings::ONBOARD_FDA_LINE
    };
    let runtime = model.runtime.as_ref();
    let disk = runtime.map(|runtime| runtime.full_disk_access);
    let full_disk_access = if disk == Some(FullDiskAccess::Granted) {
        permission_row(
            strings::ONBOARD_FDA_TITLE,
            disk_line,
            Some((strings::PERMISSION_ON, Tone::Success)),
            None,
        )
    } else {
        // Opening the pane brings the panel to drag Overcoil into its list.
        permission_row(
            strings::ONBOARD_FDA_TITLE,
            disk_line,
            None,
            Some(button(
                strings::OPEN_SYSTEM_SETTINGS,
                false,
                true,
                Action::OpenSystemSettings {
                    pane: SettingsPane::FullDiskAccess,
                },
            )),
        )
    };
    let notifications = super::asking::shown(model);
    let ask = |label: &str| Some(button(label, false, true, Action::RequestNotifications));
    let (state, request) = match notifications {
        Some(Notifications::Authorized) => (Some((strings::PERMISSION_ON, Tone::Success)), None),
        Some(Notifications::Asking) => (Some((strings::ONBOARD_ASKING, Tone::Neutral)), None),
        Some(Notifications::Off) => (
            Some((strings::ONBOARD_OFF, Tone::Caution)),
            Some(button(
                strings::OPEN_SYSTEM_SETTINGS,
                false,
                true,
                Action::OpenSystemSettings {
                    pane: SettingsPane::Notifications,
                },
            )),
        ),
        Some(Notifications::NotAsked) => (None, ask(strings::ONBOARD_ALLOW)),
        Some(Notifications::Refused) => (None, ask(strings::TRY_AGAIN)),
        Some(Notifications::Unavailable) | None => (None, None),
    };
    SetupPermissionsView {
        heading: heading(
            strings::ONBOARD_PERMISSIONS_TITLE,
            strings::ONBOARD_PERMISSIONS_LINE,
        ),
        rows: vec![
            full_disk_access,
            permission_row(
                strings::ONBOARD_NOTIFICATIONS_TITLE,
                if notifications == Some(Notifications::Refused) {
                    strings::ONBOARD_NOTIFICATIONS_LINE_REFUSED
                } else {
                    strings::ONBOARD_NOTIFICATIONS_LINE
                },
                state,
                request,
            ),
        ],
    }
}

/// The example as the folders list it, when it is in one and needs no approval: only then
/// does its card say so.
fn runnable_example(model: &Model) -> Option<&overcoil_protocol::ops::CommandEntry> {
    model.commands.iter().find(|entry| {
        entry.core.name.as_deref() == Some(EXAMPLE_NAME)
            && entry.core.review_state != Some(ReviewState::Archived)
            && entry.core.needs_approval == Some(false)
    })
}

fn ready_page(model: &Model, setup: &SetupModel) -> SetupReadyView {
    let mut ideas: Vec<SetupIdeaView> = AgentHost::ALL
        .into_iter()
        .filter(|host| enrolled(model, *host))
        .map(|host| SetupIdeaView {
            icon: SetupIdeaIcon::Agent,
            text: strings::onboard_idea_agent(host),
        })
        .collect();
    if enrolled_by_name(model, super::raycast::RAYCAST_NAME) {
        ideas.push(SetupIdeaView {
            icon: SetupIdeaIcon::Raycast,
            text: strings::ONBOARD_IDEA_RAYCAST.to_owned(),
        });
    }
    ideas.extend(super::stream_deck::idea(model));
    SetupReadyView {
        heading: heading(strings::ONBOARD_READY_TITLE, strings::ONBOARD_READY_LINE),
        example: runnable_example(model).map(|entry| SetupExampleView {
            title: title_of(entry),
            line: strings::ONBOARD_EXAMPLE_CARD_LINE.to_owned(),
            // Nothing new starts while Overcoil is stopped.
            try_it: button(
                strings::ONBOARD_TRY_IT,
                false,
                !super::status::stopped(model),
                Action::TrySetupExample,
            ),
            message: setup.example_message.clone(),
        }),
        then_label: (!ideas.is_empty()).then(|| strings::ONBOARD_THEN.to_owned()),
        ideas,
    }
}

/// The welcome's steps, the second in the words that are true while every command needs approval.
fn welcome_steps(model: &Model) -> [&'static str; 4] {
    let [first, save, run, schedule] = strings::ONBOARD_WELCOME_STEPS;
    let save = if super::low_risk::all_ask(model) {
        strings::ONBOARD_WELCOME_SAVE_ASKING
    } else {
        save
    };
    [first, save, run, schedule]
}

pub(crate) fn derive(model: &Model, setup: &SetupModel) -> SetupWindowView {
    let page = setup.page;
    let back = |forward: SetupButtonView| {
        Some(SetupNavView {
            back_label: strings::SETUP_BACK.to_owned(),
            back: Action::SetupBack,
            forward,
        })
    };
    let next = || button(strings::SETUP_CONTINUE, false, true, Action::SetupForward);
    let (body, footer) = match page {
        SetupPage::Welcome => (
            SetupBody::Welcome {
                welcome: SetupWelcomeView {
                    title: strings::ONBOARD_WELCOME_TITLE.to_owned(),
                    lead: strings::ONBOARD_WELCOME_LEAD.to_owned(),
                    wordmark: super::windows::wordmark(),
                    line: strings::ONBOARD_WELCOME_LINE.to_owned(),
                    steps: (1..)
                        .zip(welcome_steps(model))
                        .map(|(number, text): (u32, &str)| SetupWelcomeStepView {
                            number: number.to_string(),
                            text: text.to_owned(),
                        })
                        .collect(),
                    start_label: strings::ONBOARD_GET_STARTED.to_owned(),
                    start: Action::SetupGetStarted,
                },
            },
            None,
        ),
        SetupPage::Folder => {
            let (folder, forward) = folder_page(model, setup);
            (SetupBody::Folder { folder }, back(forward))
        }
        SetupPage::Connect => (
            SetupBody::Connect {
                connect: connect_page(model, setup),
            },
            back(next()),
        ),
        SetupPage::Permissions => (
            SetupBody::Permissions {
                permissions: permissions_page(model, setup),
            },
            back(next()),
        ),
        SetupPage::Review => (
            SetupBody::Review {
                review: review_page(model, setup),
            },
            back(button(
                strings::ONBOARD_SET_UP,
                set_up_asks(model, setup),
                setup.stage == FolderStage::Editing
                    && setup.apply.is_none()
                    && !leaf(setup.path.trim()).is_empty()
                    && setup.path.trim().starts_with('/'),
                Action::SetupForward,
            )),
        ),
        SetupPage::Ready => (
            SetupBody::Ready {
                ready: ready_page(model, setup),
            },
            back(button(
                strings::ONBOARD_FINISH,
                false,
                true,
                Action::SetupForward,
            )),
        ),
    };
    let number = page.number();
    SetupWindowView {
        page,
        step_label: number.map(strings::onboard_step),
        stepper: number.map_or_else(Vec::new, |reached| {
            (1..=strings::ONBOARD_STEPS)
                .map(|step| step <= reached)
                .collect()
        }),
        body,
        footer,
        activated: (page == SetupPage::Connect).then_some(Action::RefreshFixTargets),
    }
}

/// The example command's name (`spec/format/first-run-example.md`).
pub const EXAMPLE_NAME: &str = "print-message";

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    fn setup_mut(&mut self) -> Result<&mut SetupModel, ActionError> {
        self.model.setup.as_mut().ok_or(ActionError::NoSetupOpen)
    }

    fn setup_page(&self) -> Option<SetupPage> {
        self.model.setup.as_ref().map(|setup| setup.page)
    }

    /// Opens the setup window at the welcome, by itself once a session while the runtime lists
    /// no folder.
    pub(crate) fn offer_setup(&mut self) {
        self.model.setup_offered = true;
        self.model.setup = Some(new_model(self.config.paths.login_home()));
    }

    /// Shows a page, reading what it shows: the connect step asks the shell which hosts and
    /// targets are on this Mac, and it and the last step read the clients.
    fn show_setup_page(&mut self, page: SetupPage) -> Result<(), ActionError> {
        self.setup_mut()?.page = page;
        if page == SetupPage::Connect {
            self.model.effects.push(Effect::DetectAgents);
            self.model.effects.push(Effect::FindFixTargets);
            self.check_stream_deck();
        }
        // The connect step's cards and the last step's next steps name the clients connected.
        if matches!(page, SetupPage::Connect | SetupPage::Ready) {
            self.read_clients()?;
        }
        // The permissions step shows the helper's notification settings, which the timer's
        // status reads nothing of elsewhere, so they are read as the step opens.
        if page == SetupPage::Permissions {
            self.refresh_status(NotificationsRead::Read)?;
        }
        Ok(())
    }

    pub(crate) fn setup_get_started(&mut self) -> Result<(), ActionError> {
        if self.setup_page() != Some(SetupPage::Welcome) {
            return Err(ActionError::NoSetupOpen);
        }
        self.show_setup_page(SetupPage::Folder)
    }

    pub(crate) fn setup_back(&mut self) -> Result<(), ActionError> {
        let setup = self.setup_mut()?;
        if setup.stage == FolderStage::Authenticating || setup.apply.is_some() {
            return Err(ActionError::PresenceRequired);
        }
        setup.message = None;
        let page = match setup.page {
            // Once something is set up, the review is behind it.
            SetupPage::Ready => SetupPage::Permissions,
            page => page.previous().ok_or(ActionError::NoSetupOpen)?,
        };
        self.show_setup_page(page)
    }

    /// The forward button: the review's Set up sets up everything chosen; the last step closes
    /// setup; every other step goes on, done or not, since each can be skipped. Past the
    /// permissions, the review shows only while no folder is registered.
    pub(crate) fn setup_forward(&mut self) -> Result<(), ActionError> {
        let page = self.setup_page().ok_or(ActionError::NoSetupOpen)?;
        match page {
            SetupPage::Welcome => Err(ActionError::NoSetupOpen),
            SetupPage::Review if deciding_at_once(&self.model) => self.set_up(),
            SetupPage::Review => self.show_setup_page(SetupPage::Ready),
            SetupPage::Permissions if !deciding_at_once(&self.model) => {
                self.show_setup_page(SetupPage::Ready)
            }
            SetupPage::Ready => self.close_setup(),
            _ => {
                let next = page.next().ok_or(ActionError::NoSetupOpen)?;
                self.setup_mut()?.message = None;
                self.show_setup_page(next)
            }
        }
    }

    /// Closes the window. A Touch ID dialog still up answers nothing afterwards, and whatever
    /// Set up began is withdrawn. Only this closes the window in the shell, even when it was
    /// closed already, so a window the shell still shows always closes with its close button.
    pub(crate) fn close_setup(&mut self) -> Result<(), ActionError> {
        self.abandon_set_up();
        self.model.setup = None;
        self.model.effects.push(Effect::CloseWindow {
            window: AppWindow::Setup,
        });
        Ok(())
    }

    pub(crate) fn choose_setup_folder(&mut self) -> Result<(), ActionError> {
        let setup = self.setup_mut()?;
        if setup.page != SetupPage::Folder || setup.stage == FolderStage::Authenticating {
            return Err(ActionError::NoSetupOpen);
        }
        let path = setup.path.clone();
        self.model.effects.push(Effect::ChooseFolder { path });
        Ok(())
    }

    /// The folder the person chose in the panel. True when the setup window took it.
    pub(crate) fn setup_folder_chosen(&mut self, path: &str) -> bool {
        let Some(setup) = self
            .model
            .setup
            .as_mut()
            .filter(|setup| setup.page == SetupPage::Folder)
        else {
            return false;
        };
        setup.path = path.to_owned();
        setup.message = None;
        true
    }

    pub(crate) fn toggle_setup_example(&mut self) -> Result<(), ActionError> {
        let setup = self.setup_mut()?;
        if setup.page != SetupPage::Folder {
            return Err(ActionError::NoSetupOpen);
        }
        setup.example = !setup.example;
        Ok(())
    }

    /// "Keep Overcoil up to date" on the folder step: recorded for Set up while no folder is
    /// registered, otherwise written at once (`AppCore::toggle_auto_update`).
    pub(crate) fn toggle_setup_auto_update(&mut self) -> Result<(), ActionError> {
        if !deciding_at_once(&self.model) {
            return self.toggle_auto_update();
        }
        let setup = self.model.setup.as_ref().ok_or(ActionError::NoSetupOpen)?;
        let on = auto_update_switch(&self.model, setup)
            .ok_or(ActionError::NoSetupOpen)?
            .checked;
        self.setup_mut()?.auto_update = Some(!on);
        Ok(())
    }

    /// Connect, or a chosen card's check, on the connect step while no folder is registered:
    /// chooses the tool or takes the choice back. Nothing is begun or connected.
    pub(crate) fn choose_setup_tool(&mut self, tool: SetupTool) -> Result<(), ActionError> {
        if self.setup_page() != Some(SetupPage::Connect)
            || !deciding_at_once(&self.model)
            || tool_connected(&self.model, tool)
        {
            return Err(ActionError::NoSetupOpen);
        }
        let setup = self.setup_mut()?;
        if setup.apply.is_some() {
            return Err(ActionError::PresenceRequired);
        }
        if !setup.chosen.remove(&tool) {
            setup.chosen.insert(tool);
        }
        Ok(())
    }

    /// A pick from "Your agent" while no folder is registered: recorded for Set up.
    pub(crate) fn choose_setup_agent(&mut self, target: FixTarget) -> Result<(), ActionError> {
        if !deciding_at_once(&self.model) {
            return self.pick_agent(target);
        }
        self.setup_mut()?.agent_pick = Some(target);
        Ok(())
    }

    fn setup_root(setup: &SetupModel) -> RootDecision {
        let path = setup.path.trim().trim_end_matches('/').to_owned();
        RootDecision {
            name: leaf(&path),
            path,
            create: true,
        }
    }

    /// Set up: the agent hosts chosen are configured first, through the shell, so nothing is
    /// begun for a host whose file can't be edited; then [`Self::prepare_set_up`].
    fn set_up(&mut self) -> Result<(), ActionError> {
        let setup = self.setup_mut()?;
        if setup.apply.is_some() || setup.stage == FolderStage::Authenticating {
            return Err(ActionError::PresenceRequired);
        }
        setup.message = None;
        let path = setup.path.trim();
        if leaf(path).is_empty() || !path.starts_with('/') {
            return Err(ActionError::NoSetupOpen);
        }
        let setup = self.model.setup.as_ref().ok_or(ActionError::NoSetupOpen)?;
        let tools = tools_to_connect(&self.model, setup);
        let hosts: Vec<AgentHost> = tools.iter().filter_map(|tool| tool.host()).collect();
        self.setup_mut()?.apply = Some(SetupApply {
            configuring: hosts.clone(),
            ..SetupApply::default()
        });
        if hosts.is_empty() {
            return self.prepare_set_up();
        }
        for host in hosts {
            self.model.effects.push(Effect::ConfigureAgent { host });
        }
        Ok(())
    }

    /// Whether Set up waits for the shell to configure `host`.
    pub(crate) fn set_up_configures(&self, host: AgentHost) -> bool {
        self.model
            .setup
            .as_ref()
            .and_then(|setup| setup.apply.as_ref())
            .is_some_and(|apply| apply.configuring.contains(&host))
    }

    /// The shell configured a host Set up chose, or couldn't: once every host has answered, Set
    /// up goes on, or ends with what couldn't be connected and sets nothing up.
    pub(crate) fn set_up_configured(
        &mut self,
        host: AgentHost,
        configuration: &AgentConfiguration,
    ) {
        let file = match configuration {
            AgentConfiguration::Failed { file, .. } => {
                Some(agents::home_relative(file, self.config.paths.login_home()))
            }
            AgentConfiguration::Added { .. } | AgentConfiguration::AlreadyPresent { .. } => None,
        };
        let Some(apply) = self
            .model
            .setup
            .as_mut()
            .and_then(|setup| setup.apply.as_mut())
        else {
            return;
        };
        apply.configuring.retain(|waiting| *waiting != host);
        if let Some(file) = file
            && apply.failed.is_none()
        {
            apply.failed = Some((
                SetupTool::of_host(host),
                strings::agent_file_unchanged(&file),
            ));
        }
        if !apply.configuring.is_empty() {
            return;
        }
        if let Some((tool, why)) = apply.failed.take() {
            self.end_set_up(Some(strings::setup_tool_failed(tool_label(tool), &why)));
            return;
        }
        // The review says why when it fails, as it does for the press.
        let _ = self.prepare_set_up();
    }

    /// Draws the folder's root ID, begins an enrollment for each tool chosen and writes its
    /// credential file, then asks for the challenge that binds the whole decision and for Touch
    /// ID; with nothing Set up decides asking presence, the decision goes at once. Whatever
    /// fails withdraws what it began, and nothing is set up.
    fn prepare_set_up(&mut self) -> Result<(), ActionError> {
        match self.begin_set_up() {
            Ok(Some(decision)) if !self.set_up_asks_now() => self.send_set_up(&decision, None),
            Ok(Some(decision)) => match self.channel.challenge_setup(&decision) {
                Ok(challenge) => {
                    let seconds =
                        super::presence::dialog_seconds(&challenge, self.config.clock.now());
                    let setup = self.setup_mut()?;
                    if let Some(apply) = setup.apply.as_mut() {
                        apply.challenge = Some(challenge);
                    }
                    setup.stage = FolderStage::Authenticating;
                    self.ask_presence(
                        super::waits::PresenceAsker::Setup,
                        strings::SETUP_PRESENCE_REASON.to_owned(),
                        seconds,
                    );
                    Ok(())
                }
                Err(error) => {
                    self.end_set_up(Some(strings::setup_not_set_up(
                        &super::error::refusal_text(&error),
                    )));
                    Err(error.into())
                }
            },
            Ok(None) => Ok(()),
            Err((tool, error)) => {
                let why = match tool {
                    Some(tool) => strings::setup_tool_failed(
                        tool_label(tool),
                        &agents::connect_failure_text(&error),
                    ),
                    None => strings::setup_not_set_up(&match &error {
                        ActionError::Channel(channel) => super::error::refusal_text(channel),
                        other => super::error::press_sentence(other),
                    }),
                };
                self.end_set_up(Some(why));
                Err(error)
            }
        }
    }

    fn set_up_asks_now(&self) -> bool {
        self.model
            .setup
            .as_ref()
            .is_some_and(|setup| set_up_asks(&self.model, setup))
    }

    /// The decision Set up sends, with every enrollment it holds begun and waiting as the app's
    /// own; none when setup closed meanwhile. A failure names the tool it was for, when it was
    /// for one.
    fn begin_set_up(
        &mut self,
    ) -> Result<Option<overcoil_protocol::decisions::SetupDecision>, (Option<SetupTool>, ActionError)>
    {
        let Some(setup) = self.model.setup.as_ref() else {
            return Ok(None);
        };
        let root = Self::setup_root(setup);
        let tools = tools_to_connect(&self.model, setup);
        let root_id = self
            .channel
            .challenge_root(&root)
            .map_err(|error| (None, ActionError::from(error)))?
            .root_id;
        let mut enrollments = Vec::new();
        for tool in tools {
            let begun = match tool.host() {
                Some(host) => self.begin_agent(host),
                None => self.begin_button_client(if tool == SetupTool::Raycast {
                    super::raycast::RAYCAST
                } else {
                    super::raycast::STREAM_DECK
                }),
            }
            .map_err(|error| (Some(tool), error))?;
            // The request is the app's own, so it is no Needs you page.
            self.model.hosts_began.insert(begun.enrollment_id.clone());
            if let Some(apply) = self
                .model
                .setup
                .as_mut()
                .and_then(|setup| setup.apply.as_mut())
            {
                apply.begun.push((tool, begun.clone()));
            }
            let kind = match tool {
                SetupTool::ClaudeCode | SetupTool::Codex => ClientKind::Mcp,
                SetupTool::Raycast => ClientKind::Raycast,
                SetupTool::StreamDeck => ClientKind::StreamDeck,
            };
            let capabilities = overcoil_protocol::capabilities::proposed(kind)
                .map_err(|error| (Some(tool), ActionError::Registry(error.to_string())))?;
            // A client that writes proposals writes into the folder Set up registers.
            let writable_roots = if capabilities.contains(&Capability::ProposalsWrite) {
                vec![root_id.clone()]
            } else {
                Vec::new()
            };
            let grants = if tool.host().is_some() && !self.model.setup_agent_runs_off {
                vec![Capability::RunsWithoutApproval]
            } else {
                Vec::new()
            };
            enrollments.push(overcoil_protocol::decisions::EnrollmentDecision {
                enrollment_id: begun.enrollment_id,
                name: match tool.host() {
                    Some(host) => super::clients::client_name(host).to_owned(),
                    None if tool == SetupTool::Raycast => super::raycast::RAYCAST_NAME.to_owned(),
                    None => super::labels::STREAM_DECK_NAME.to_owned(),
                },
                capabilities,
                writable_roots,
                grants,
            });
        }
        // Each request must be waiting before the person is asked to approve it.
        let pending = self
            .channel
            .pending_enrollments()
            .map_err(|error| (None, ActionError::from(error)))?;
        for enrollment in &enrollments {
            if !pending
                .iter()
                .any(|request| request.enrollment_id == enrollment.enrollment_id)
            {
                return Err((None, ActionError::AgentRequestGone));
            }
        }
        self.model.enrollment_requests = Some(pending);
        let decision = overcoil_protocol::decisions::SetupDecision {
            ask_for_access: self
                .model
                .setup
                .as_ref()
                .is_some_and(|setup| super::low_risk::set_up_records(&self.model, setup)),
            root_id,
            register_root: root,
            enrollments,
        };
        if let Some(apply) = self
            .model
            .setup
            .as_mut()
            .and_then(|setup| setup.apply.as_mut())
        {
            apply.decision = Some(decision.clone());
        }
        Ok(Some(decision))
    }

    /// Whether setup waits for the person's Touch ID: Set up's.
    pub(crate) fn setup_asks_presence(&self) -> bool {
        self.model.setup.as_ref().is_some_and(|setup| {
            setup.stage == FolderStage::Authenticating
                && setup
                    .apply
                    .as_ref()
                    .is_some_and(|apply| apply.challenge.is_some() && apply.decision.is_some())
        })
    }

    /// The person authenticated: Set up's decision goes with the assertion.
    pub(crate) fn confirm_set_up(&mut self, presence: PresenceResult) -> Result<(), ActionError> {
        let setup = self.setup_mut()?;
        setup.stage = FolderStage::Editing;
        let apply = setup.apply.as_mut().ok_or(ActionError::PresenceRequired)?;
        let challenge = apply
            .challenge
            .take()
            .ok_or(ActionError::PresenceRequired)?;
        let decision = apply
            .decision
            .clone()
            .ok_or(ActionError::PresenceRequired)?;
        let assertion = PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: challenge.challenge,
            decision_fingerprint: challenge.decision_fingerprint,
            method: presence.method,
            authenticated_at: presence.authenticated_at,
        };
        self.send_set_up(&decision, Some(&assertion))
    }

    /// Sends Set up's decision. Once the runtime commits it, the choices that are lines of the
    /// settings file are written, the folders and clients read again, Stream Deck's installer
    /// offered when its plugin is missing, and the last step shows. A refusal withdraws what Set
    /// up began and says why.
    fn send_set_up(
        &mut self,
        decision: &overcoil_protocol::decisions::SetupDecision,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<(), ActionError> {
        let example = self.setup_mut()?.example;
        match self.channel.setup(decision, example, assertion) {
            Ok(_) => {
                let (chosen, auto_update, low_risk, pick) = {
                    let setup = self.setup_mut()?;
                    let apply = setup.apply.take().unwrap_or_default();
                    (
                        apply.begun,
                        setup.auto_update,
                        setup.low_risk,
                        setup.agent_pick,
                    )
                };
                self.after_set_up(&chosen, auto_update, pick);
                let loosens = super::low_risk::set_up_loosens(&self.model, low_risk);
                self.refresh()?;
                if self.model.setup.is_some() {
                    self.show_setup_page(SetupPage::Ready)?;
                }
                // Ticked over a value in force that asks, which only Touch ID on its own page
                // loosens; what is set up stands whatever comes of it.
                if loosens && let Err(error) = self.write_low_risk(true) {
                    self.notice_for(&error);
                }
                Ok(())
            }
            Err(error) => {
                self.end_set_up(Some(strings::setup_not_set_up(
                    &super::error::refusal_text(&error),
                )));
                Err(error.into())
            }
        }
    }

    /// What Set up does once its decision is committed: "Keep Overcoil up to date" when the
    /// person changed it, the agent picked or else the first agent connected, and Stream Deck's
    /// installer. A write the runtime refuses is said as a notice; what is set up stands.
    fn after_set_up(
        &mut self,
        connected: &[(SetupTool, BegunEnrollment)],
        auto_update: Option<bool>,
        pick: Option<FixTarget>,
    ) {
        let in_force = self.model.update.as_ref().map(|update| update.auto_update);
        if let Some(on) = auto_update
            && Some(on) != in_force
        {
            match self.channel.set_setting(SettingChange::AutoUpdate(on)) {
                Ok(_) => {
                    if let Err(error) = self.read_update() {
                        self.notice_for(&error);
                    }
                }
                Err(error) => self.notice_for(&error.into()),
            }
        }
        if let Some(target) = pick {
            if let Err(error) = self.pick_agent(target) {
                self.notice_for(&error);
            }
        } else if let Some(host) = connected.iter().find_map(|(tool, _)| tool.host()) {
            self.first_agent_connected(host);
        }
        if connected
            .iter()
            .any(|(tool, _)| *tool == SetupTool::StreamDeck)
        {
            // The plugin's principal is connected once the clients are read again.
            let _ = self.read_clients();
            self.offer_stream_deck_installer();
        }
    }

    /// Ends Set up without setting anything up: what it began is withdrawn, and the review says
    /// why when there is a reason.
    fn end_set_up(&mut self, message: Option<String>) {
        self.abandon_set_up();
        if let Some(setup) = self.model.setup.as_mut() {
            setup.stage = FolderStage::Editing;
            setup.message = message;
        }
        let _ = self.read_clients();
    }

    /// Rejects each enrollment Set up began while it still waits and deletes the credential file
    /// that names it. A refusal (the request expired or was decided) leaves only the file to
    /// delete, and an unreachable runtime lets the request expire unapproved.
    fn abandon_set_up(&mut self) {
        let Some(apply) = self
            .model
            .setup
            .as_mut()
            .and_then(|setup| setup.apply.take())
        else {
            return;
        };
        for (tool, begun) in apply.begun {
            let _ = self.channel.send(
                &Decision::RejectClient(super::channel::RejectClient {
                    enrollment_id: begun.enrollment_id.clone(),
                    note: None,
                }),
                None,
            );
            let name = match tool.host() {
                Some(host) => super::clients::client_name(host),
                None if tool == SetupTool::Raycast => super::raycast::RAYCAST_NAME,
                None => super::labels::STREAM_DECK_NAME,
            };
            remove_credential(&self.config.paths.clients(), name, &begun.principal_id);
        }
    }

    /// A cancelled or failed Touch ID dialog sets nothing up: what Set up began is withdrawn, and
    /// a failure says why.
    pub(crate) fn end_setup_presence(&mut self, failure: Option<&str>) -> Result<(), ActionError> {
        self.setup_mut()?;
        self.end_set_up(failure.map(strings::setup_not_set_up));
        Ok(())
    }

    /// Whether a surface that offers the tools' Connect shows: setup's connect step or the
    /// Connections window.
    pub(crate) fn connecting_shown(&self) -> bool {
        self.setup_page() == Some(SetupPage::Connect) || self.model.windows.connections_open
    }

    /// Raycast's Connect, on setup's card or the Connections window's row: begins its enrollment
    /// with a fresh key and its credential file, as Raycast's own connection does, and opens the
    /// decision window at the Connect page that approves exactly it with Touch ID
    /// (`spec/design/flows.md`, connect Raycast later).
    pub(crate) fn connect_setup_raycast(&mut self) -> Result<(), ActionError> {
        if !self.connecting_shown() || enrolled_by_name(&self.model, super::raycast::RAYCAST_NAME) {
            return Err(ActionError::RaycastConnectionNotOffered);
        }
        let begun = self.begin_button_client(super::raycast::RAYCAST)?;
        self.model.setup_raycast = Some(begun.clone());
        self.read_clients()?;
        let waiting = self
            .model
            .enrollment_requests
            .iter()
            .flatten()
            .any(|request| {
                request.enrollment_id == begun.enrollment_id && request.kind == ClientKind::Raycast
            });
        if !waiting {
            return Err(ActionError::RaycastRequestGone);
        }
        // The page comes forward with the keyboard, over setup, even when the window was open.
        self.asked = Some(AppWindow::Decisions);
        self.open_decisions(Some(DecisionPage::Connect {
            enrollment_id: begun.enrollment_id,
        }))
    }

    /// Once the request setup's Connect began for Raycast or Stream Deck is no longer waiting,
    /// removes the credential file the press wrote unless the request was approved, so no file
    /// names a principal that was never enrolled: a declined or expired request leaves nothing
    /// behind. While the runtime doesn't say which, the file stays and the next read settles it.
    /// An approved Stream Deck request then offers the plugin's installer when Stream Deck needs
    /// it.
    pub(crate) fn settle_setup_clients(&mut self) -> Result<(), ActionError> {
        if self.settle_setup_client(super::raycast::RAYCAST)?.is_some() {
            self.model.setup_raycast = None;
        }
        if let Some(enrolled) = self.settle_setup_client(super::raycast::STREAM_DECK)? {
            self.model.setup_stream_deck = None;
            if enrolled {
                self.offer_stream_deck_installer();
            }
        }
        Ok(())
    }

    /// Settles one client's request: none while it waits or the runtime doesn't say, otherwise
    /// whether it was approved, with its file removed when it wasn't.
    fn settle_setup_client(
        &mut self,
        client: super::raycast::ButtonClient,
    ) -> Result<Option<bool>, ActionError> {
        let begun = if client.kind == ClientKind::Raycast {
            self.model.setup_raycast.clone()
        } else {
            self.model.setup_stream_deck.clone()
        };
        let Some(begun) = begun else {
            return Ok(None);
        };
        let Some(pending) = self.model.enrollment_requests.as_ref() else {
            return Ok(None);
        };
        if pending
            .iter()
            .any(|request| request.enrollment_id == begun.enrollment_id)
        {
            return Ok(None);
        }
        let Some(listed) = self.client_listing()? else {
            return Ok(None);
        };
        let enrolled = listed.iter().any(|entry| {
            entry.principal_id == begun.principal_id && entry.state == EnrollmentState::Enrolled
        });
        if !enrolled {
            remove_credential(
                &self.config.paths.clients(),
                client.name,
                &begun.principal_id,
            );
        }
        // The cards and the Connections window read the clients, so they say at once what the
        // request became.
        self.model.windows.clients = Some(listed.clone());
        if let Some(clients) = self.model.clients.as_mut() {
            clients.clients = Some(listed);
        }
        Ok(Some(enrolled))
    }

    /// Try it: runs the example with its defaults. It needs no approval, so it starts like any
    /// run, and its result window opens.
    pub(crate) fn try_setup_example(&mut self) -> Result<(), ActionError> {
        if self.setup_page() != Some(SetupPage::Ready) {
            return Err(ActionError::NoSetupOpen);
        }
        self.setup_mut()?.example_message = None;
        let reference = runnable_example(&self.model)
            .map(reference_of)
            .ok_or(ActionError::ExampleNotReady)?;
        let show = ops::command_show(&mut self.client, &reference)?;
        let values = run_sheet::defaults(
            show.authored
                .as_ref()
                .map(|authored| authored.params.as_slice())
                .unwrap_or_default(),
        );
        let sheet = SheetModel { show, values };
        let params = InvocationParams {
            command: sheet.show.core.id.clone().unwrap_or(reference),
            inputs: run_sheet::inputs(&sheet)?,
            expected_schema_digest: sheet.show.core.schema_digest.clone(),
        };
        let request_id = self.next_request_id();
        match ops::run_request(&mut self.client, &params, request_id) {
            Ok(requested) => {
                self.setup_mut()?.example_run = Some(requested.run_id.clone());
                // Its result opens at once, in the window every run's result opens in, and
                // follows the run from there.
                self.perform(Action::Window {
                    act: WindowAction::OpenResult {
                        run_id: requested.run_id,
                    },
                })
            }
            Err(ClientError::Refused(refusal)) => {
                self.setup_mut()?.example_message = Some(refusal.message.clone());
                Err(ClientError::Refused(refusal).into())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// The targets and the default terminal the shell found.
    pub(crate) fn fix_targets_found(
        &mut self,
        targets: Vec<FixTarget>,
        terminal: Option<TerminalApp>,
    ) {
        self.model.fix_targets = Some(FoundTargets { targets, terminal });
    }

    /// Writes one line of the settings file, and holds what the runtime answered as the value
    /// in force until the next `runtime.status` reads it.
    fn write_setting(&mut self, change: SettingChange) -> Result<(), ActionError> {
        let written = self.channel.set_setting(change)?;
        if let Some(runtime) = self.model.runtime.as_mut() {
            let settings = &mut runtime.settings;
            match written {
                SettingChange::Appearance(value) => settings.appearance = value,
                SettingChange::AgentUse(value) => settings.agent.agent = Some(value),
                SettingChange::AgentOpenIn(value) => settings.agent.open_in = value,
                SettingChange::AskEachTime(value) => settings.fix_failed_runs.ask_each_time = value,
                // The updater's switch reads `update.status`, which the next read brings.
                SettingChange::AutoUpdate(_) => {}
                // Its value in force is the signed chain's, which `runtime.status` reports.
                SettingChange::AskForAccess(_) => {}
            }
        }
        Ok(())
    }

    /// A target picked from an agent menu: `agent.use`, then `agent.open_in`, one line each.
    pub(crate) fn pick_agent(&mut self, target: FixTarget) -> Result<(), ActionError> {
        self.write_setting(SettingChange::AgentUse(agent_of(target.host)))?;
        self.write_setting(SettingChange::AgentOpenIn(open_in_of(target.open_in)))
    }

    pub(crate) fn set_ask_each_time(&mut self, on: bool) -> Result<(), ActionError> {
        self.write_setting(SettingChange::AskEachTime(on))
    }

    pub(crate) fn set_appearance(
        &mut self,
        appearance: AppearanceChoice,
    ) -> Result<(), ActionError> {
        self.write_setting(SettingChange::Appearance(match appearance {
            AppearanceChoice::System => Appearance::System,
            AppearanceChoice::Light => Appearance::Light,
            AppearanceChoice::Dark => Appearance::Dark,
        }))
    }

    /// After the app connects an agent host: the first one connected, while the settings file
    /// names no valid agent, becomes `agent.use`. A write the runtime refuses leaves the file to
    /// the person; the connection stands either way.
    pub(crate) fn first_agent_connected(&mut self, host: AgentHost) {
        let names_one = self
            .model
            .runtime
            .as_ref()
            .is_none_or(|runtime| runtime.settings.agent.agent.is_some());
        if names_one {
            return;
        }
        if let Err(error) = self.write_setting(SettingChange::AgentUse(agent_of(host))) {
            self.notice_for(&error);
        }
    }
}

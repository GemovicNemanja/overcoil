//! Connecting from the Connections window (`spec/design/core-screens.md`, the Connections window)
//! against the fake runtime and approval channel, with credential files written to a disposable
//! support directory: the window lists Claude Code, Codex, Raycast and Stream Deck in setup's
//! order, each connected or offering setup's Connect, Stream Deck only while its app is on this
//! Mac or it is connected, and every other connected client after them; each Connect is setup's
//! own press: an agent host's connects in one press with Touch ID and grants nothing setup's
//! switch would, one not on this Mac is installed first, Raycast's and Stream Deck's open the
//! decision window at their Connect page, Stream Deck's plugin's own request opens its page, and a
//! request of an agent host's name begun elsewhere is offered for rejection.

use crate::support;

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use overcoil_app::client::Paths;
use overcoil_app::core::{
    Action, ActionError, AgentConfiguration, AgentHost, AppWindow, ConnectionRowView, Decision,
    DecisionBody, DecisionPage, Effect, InstallOutcome, PresenceResult, StreamDeckFound, Tone,
    WindowAction, bundled_stream_deck_version, strings,
};
use overcoil_protocol::capabilities;
use overcoil_protocol::decisions::PendingEnrollment;
use overcoil_protocol::ops::{Capability, ClientKind};
use overcoil_protocol::presence::PresenceMethod;
use support::{Core, World, core_in, shared};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// A short-lived support directory, mode 0700 as the runtime makes it, named apart from every
    /// other module's.
    pub struct Support(pub PathBuf);

    impl Support {
        pub fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "oc-connecting-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }

        pub fn credential(&self, name: &str) -> PathBuf {
            Paths::new(&self.0).credential(name)
        }
    }

    impl Drop for Support {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A world whose runtime lists no client but the app, and a core over `support` with the
    /// Connections window open; setup stays closed, since a folder is registered.
    pub fn opened(support: &Support) -> (Rc<RefCell<World>>, Core) {
        let world = shared();
        world.borrow_mut().clients = Some(vec![crate::windows::helpers::client(
            "app",
            ClientKind::App,
            "prn_01j8x3p0a2b4c6d8e0f2g4h6c9",
        )]);
        let mut app = core_in(&world, &support.0);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::from(WindowAction::OpenConnectionsWindow))
            .unwrap();
        assert!(app.state().setup.is_none(), "setup is closed");
        (world, app)
    }

    pub fn stream_deck(app: &mut Core, app_installed: bool, plugin_version: Option<String>) {
        app.dispatch(Action::StreamDeckChecked {
            found: StreamDeckFound {
                app_installed,
                plugin_version,
            },
        })
        .unwrap();
    }

    pub fn rows(app: &Core) -> Vec<ConnectionRowView> {
        app.state()
            .connections_window
            .clone()
            .expect("the Connections window is open")
            .rows
    }

    pub fn names(app: &Core) -> Vec<String> {
        rows(app).into_iter().map(|row| row.name).collect()
    }

    pub fn row(app: &Core, name: &str) -> ConnectionRowView {
        crate::windows::helpers::connection(app, name)
    }

    /// The row's button, pressed.
    pub fn press(app: &mut Core, name: &str) {
        let button = row(app, name).button.expect("the row's button");
        assert!(!button.off);
        app.dispatch(button.action).unwrap();
    }

    pub fn presence(app: &Core) -> Action {
        Action::ConfirmPresence {
            presence: PresenceResult {
                method: PresenceMethod::Biometry,
                authenticated_at: "2026-09-15T08:31:00.000Z".to_owned(),
            },
            token: support::ask(app),
        }
    }

    /// The decisions sent, each with whether it carried presence.
    pub fn sent(world: &Rc<RefCell<World>>) -> Vec<(Decision, bool)> {
        world
            .borrow()
            .decisions
            .iter()
            .map(|(decision, assertion)| (decision.clone(), assertion.is_some()))
            .collect()
    }

    /// The decision window's page, while it shows one.
    pub fn page(app: &Core) -> Option<DecisionPage> {
        app.state()
            .decision_window
            .clone()
            .map(|window| window.page)
            .map(|page| page.key)
    }

    /// The plugin's own request, begun with `client enroll`, waiting with its pairing code.
    pub fn plugins_request() -> PendingEnrollment {
        PendingEnrollment {
            enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7p1".to_owned(),
            principal_id: "prn_01j8x3n1b3c5d7e9f1g3h5j7p1".to_owned(),
            name: "stream-deck".to_owned(),
            kind: ClientKind::StreamDeck,
            display_name: "Stream Deck".to_owned(),
            client_version: "0.5.0".to_owned(),
            claimed_info: serde_json::Map::new(),
            pairing_code: "7KQ2-M9XD".to_owned(),
            proposed_capabilities: capabilities::proposed(ClientKind::StreamDeck).unwrap(),
            begun_at: "2026-09-15T08:00:00.000Z".to_owned(),
            expires_at: "2026-09-15T08:10:00.000Z".to_owned(),
        }
    }

    /// A waiting `mcp` request of `name` a host's session began itself.
    pub fn request_elsewhere(name: &str) -> PendingEnrollment {
        PendingEnrollment {
            enrollment_id: "enr_01j8x3m0a2b4c6d8e0f2g4h6e1".to_owned(),
            principal_id: "prn_01j8x3m0a2b4c6d8e0f2g4h6e1".to_owned(),
            name: name.to_owned(),
            kind: ClientKind::Mcp,
            display_name: name.to_owned(),
            client_version: "0.1.0".to_owned(),
            claimed_info: serde_json::Map::new(),
            pairing_code: "K7F3-QX9M".to_owned(),
            proposed_capabilities: capabilities::proposed(ClientKind::Mcp).unwrap(),
            begun_at: "2026-09-15T08:30:00.000Z".to_owned(),
            expires_at: "2026-09-15T08:40:00.000Z".to_owned(),
        }
    }
}

use helpers::*;

/// With nothing connected the window offers Connect for Claude Code, Codex and Raycast, and for
/// Stream Deck once the shell finds its app; opening it asks which hosts and what Stream Deck are
/// on this Mac. Connected tools keep their rows in the same order, with every other connected
/// client after them, and a connected Stream Deck stays listed without its app.
#[test]
fn every_tool_is_listed_in_setups_order_connected_or_offering_connect() {
    let support = Support::new();
    let (world, mut app) = opened(&support);
    let effects = app.state().effects.clone();
    assert!(effects.contains(&Effect::DetectAgents));
    assert!(effects.contains(&Effect::CheckStreamDeck));
    assert_eq!(names(&app), ["Claude Code", "Codex", "Raycast"]);
    stream_deck(&mut app, false, None);
    assert_eq!(
        names(&app),
        ["Claude Code", "Codex", "Raycast"],
        "no Stream Deck row without its app"
    );
    stream_deck(&mut app, true, None);
    assert_eq!(
        names(&app),
        ["Claude Code", "Codex", "Raycast", "Stream Deck"]
    );

    for (name, line, action) in [
        (
            "Claude Code",
            strings::CONNECTIONS_WINDOW_AGENT_LINE,
            Action::from(WindowAction::ConnectionsConnectAgent {
                host: AgentHost::ClaudeCode,
            }),
        ),
        (
            "Codex",
            strings::CONNECTIONS_WINDOW_AGENT_LINE,
            Action::from(WindowAction::ConnectionsConnectAgent {
                host: AgentHost::Codex,
            }),
        ),
        (
            "Raycast",
            "Puts commands with a Raycast button in Raycast",
            Action::ConnectSetupRaycast,
        ),
        (
            "Stream Deck",
            "Puts commands with a Stream Deck button on its keys",
            Action::ConnectSetupStreamDeck,
        ),
    ] {
        let shown = row(&app, name);
        assert_eq!(shown.principal_id, None, "{name}");
        assert_eq!(shown.pill, "Not connected", "{name}");
        assert_eq!(shown.pill_tone, Tone::Neutral, "{name}");
        assert_eq!(shown.line, line, "{name}");
        assert_eq!(shown.detail, None, "{name}");
        assert!(shown.grants.is_empty(), "{name}");
        let button = shown.button.expect("Connect");
        assert_eq!(button.label, "Connect", "{name}");
        assert!(button.touch_id, "{name}'s Connect asks for Touch ID");
        assert_eq!(button.action, action, "{name}");
    }

    {
        let mut held = world.borrow_mut();
        let clients = held.clients.as_mut().unwrap();
        clients.push(crate::windows::helpers::client(
            "cli",
            ClientKind::Cli,
            "prn_01j8x3p0a2b4c6d8e0f2g4h6d2",
        ));
        clients.push(crate::windows::helpers::client(
            "raycast",
            ClientKind::Raycast,
            crate::windows::helpers::RAYCAST,
        ));
        clients.push(crate::windows::helpers::client(
            "codex",
            ClientKind::Mcp,
            crate::windows::helpers::CODEX,
        ));
    }
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(
        names(&app),
        ["Claude Code", "Codex", "Raycast", "Stream Deck", "Terminal"]
    );
    let codex = row(&app, "Codex");
    assert_eq!(
        codex.principal_id.as_deref(),
        Some(crate::windows::helpers::CODEX)
    );
    assert_eq!(
        (codex.pill.as_str(), codex.pill_tone),
        ("Connected", Tone::Success)
    );
    assert_eq!(codex.button, None);
    assert_eq!(codex.folder, None, "only Raycast's row has a folder");
    assert_eq!(codex.disconnect.unwrap().label, "Disconnect");
    assert_eq!(
        codex.grants[0].label,
        strings::CONNECTIONS_WINDOW_RUNS_ONLY_APPROVED
    );
    assert_eq!(
        row(&app, "Raycast").line,
        strings::CONNECTIONS_WINDOW_RAYCAST_LINE
    );
    assert_eq!(row(&app, "Claude Code").pill, "Not connected");
    assert_eq!(row(&app, "Stream Deck").pill, "Not connected");
    // The menu counts the connected clients only.
    assert_eq!(
        app.state()
            .menu
            .as_ref()
            .unwrap()
            .connections
            .detail
            .as_deref(),
        Some("3")
    );

    world
        .borrow_mut()
        .clients
        .as_mut()
        .unwrap()
        .push(crate::windows::helpers::client(
            "stream-deck",
            ClientKind::StreamDeck,
            "prn_01j8x3p0a2b4c6d8e0f2g4h6d1",
        ));
    stream_deck(&mut app, false, None);
    app.dispatch(Action::Refresh).unwrap();
    let deck = row(&app, "Stream Deck");
    assert_eq!(
        deck.pill, "Connected",
        "a connected Stream Deck stays listed"
    );
    assert_eq!(deck.line, strings::CONNECTIONS_WINDOW_STREAM_DECK_LINE);
}

/// Every row has a key of its own that a read again keeps, so a row that joins or leaves the
/// list moves alone: a tool not connected by the tool, a connected client by its principal, and
/// a tool once connected under its client's key in place of the tool's.
#[test]
fn every_row_keeps_a_key_of_its_own_across_reads() {
    fn keys(app: &Core) -> Vec<String> {
        rows(app).into_iter().map(|row| row.key).collect()
    }
    let support = Support::new();
    let (world, mut app) = opened(&support);
    stream_deck(&mut app, true, None);
    let offered = keys(&app);
    assert_eq!(
        offered,
        [
            "tool:claude-code",
            "tool:codex",
            "tool:raycast",
            "tool:stream-deck"
        ]
    );
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(keys(&app), offered, "a read again keeps every key");

    {
        let mut held = world.borrow_mut();
        let clients = held.clients.as_mut().unwrap();
        clients.push(crate::windows::helpers::client(
            "codex",
            ClientKind::Mcp,
            crate::windows::helpers::CODEX,
        ));
        clients.push(crate::windows::helpers::client(
            "cli",
            ClientKind::Cli,
            "prn_01j8x3p0a2b4c6d8e0f2g4h6d2",
        ));
    }
    app.dispatch(Action::Refresh).unwrap();
    let connected = keys(&app);
    assert_eq!(
        connected,
        [
            "tool:claude-code".to_owned(),
            format!("client:{}", crate::windows::helpers::CODEX),
            "tool:raycast".to_owned(),
            "tool:stream-deck".to_owned(),
            "client:prn_01j8x3p0a2b4c6d8e0f2g4h6d2".to_owned(),
        ]
    );
    let mut unique = connected.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), connected.len(), "no two rows share a key");
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(keys(&app), connected, "a read again keeps every key");
}

/// An agent host's Connect is setup's one press: the shell configures the host, the app begins
/// exactly its enrollment and approves it with Touch ID, granting the whole `mcp` set and every
/// registered folder. The row's own switch starts on whatever setup's says, so the same Touch
/// ID lets the host run low-risk commands, and the connected row offers Withdraw.
#[test]
fn an_agent_hosts_connect_is_setups_press_and_grants_what_its_own_switch_says() {
    let support = Support::new();
    let (world, mut app) = opened(&support);
    app.dispatch(Action::SetAgentRuns { on: false }).unwrap();
    let root_ids: Vec<String> = world
        .borrow()
        .roots
        .iter()
        .map(|root| root.root_id.clone())
        .collect();

    press(&mut app, "Claude Code");
    assert_eq!(
        app.state().effects,
        [Effect::ConfigureAgent {
            host: AgentHost::ClaudeCode
        }]
    );
    let connecting = row(&app, "Claude Code");
    assert_eq!(connecting.pill, strings::AGENT_CONNECTING);
    assert_eq!(
        connecting.button, None,
        "nothing to press while it connects"
    );
    assert!(world.borrow().begun.is_empty());

    app.dispatch(Action::AgentConfigured {
        host: AgentHost::ClaudeCode,
        configuration: AgentConfiguration::Added {
            file: "/Users/someone/.claude.json".to_owned(),
        },
    })
    .unwrap();
    let begun = world.borrow().begun.clone();
    assert_eq!(begun.len(), 1);
    assert_eq!(
        (begun[0].kind, begun[0].name.as_str()),
        (ClientKind::Mcp, "claude-code")
    );
    assert!(support.credential("claude-code").exists());
    let Some(Decision::EnrollClient(decision)) = world.borrow().challenges.last().cloned() else {
        panic!("the challenge binds the enrollment");
    };
    assert_eq!(
        decision.capabilities,
        capabilities::proposed(ClientKind::Mcp).unwrap()
    );
    assert_eq!(decision.writable_roots, root_ids);
    assert_eq!(
        decision.grants,
        [Capability::RunsWithoutApproval],
        "the row's own switch, on, whatever setup's was"
    );
    assert_eq!(row(&app, "Claude Code").pill, strings::PRESENCE_WAITING);
    assert!(sent(&world).is_empty(), "nothing goes before presence");

    app.dispatch(presence(&app)).unwrap();
    assert!(matches!(
        sent(&world).as_slice(),
        [(Decision::EnrollClient(enroll), true)] if *enroll == decision
    ));
    let connected = row(&app, "Claude Code");
    assert_eq!(connected.pill, "Connected", "the row says so at once");
    assert!(connected.principal_id.is_some());
    assert_eq!(connected.button, None);
    assert_eq!(connected.disconnect.unwrap().label, "Disconnect");
    assert_eq!(connected.agent_runs, None, "the grant's line says it now");
    let grant = connected.grants[0].clone();
    assert_eq!(
        grant.label,
        strings::CONNECTIONS_WINDOW_RUNS_WITHOUT_APPROVAL
    );
    assert_eq!(grant.button.label, "Withdraw");
    assert_eq!(
        names(&app),
        ["Claude Code", "Codex", "Raycast"],
        "the row keeps its place"
    );
}

/// An agent host that isn't on this Mac offers setup's Install, with no Touch ID mark: the shell
/// runs its installer, and the press goes straight on to configure and connect it.
#[test]
fn install_runs_setups_installer_for_an_absent_host_and_goes_on_to_connect() {
    let support = Support::new();
    let (_world, mut app) = opened(&support);
    app.dispatch(Action::AgentsDetected {
        found: vec![AgentHost::Codex],
    })
    .unwrap();
    let absent = row(&app, "Claude Code");
    assert_eq!(
        (absent.pill.as_str(), absent.pill_tone),
        ("Not on this Mac", Tone::Neutral)
    );
    let install = absent.button.expect("Install");
    assert_eq!(install.label, "Install");
    assert!(!install.touch_id);
    assert_eq!(
        install.action,
        Action::from(WindowAction::ConnectionsInstallAgent {
            host: AgentHost::ClaudeCode
        })
    );
    assert_eq!(row(&app, "Codex").button.unwrap().label, "Connect");

    app.dispatch(install.action).unwrap();
    assert_eq!(
        app.state().effects,
        [Effect::InstallAgent {
            host: AgentHost::ClaudeCode
        }]
    );
    let installing = row(&app, "Claude Code");
    assert_eq!(installing.pill, strings::agent_installing("Claude Code"));
    assert_eq!(installing.button, None);

    app.dispatch(Action::AgentInstalled {
        host: AgentHost::ClaudeCode,
        outcome: InstallOutcome::Installed,
    })
    .unwrap();
    assert_eq!(
        app.state().effects,
        [Effect::ConfigureAgent {
            host: AgentHost::ClaudeCode
        }]
    );
}

/// Raycast's Connect is setup's: it begins Raycast's enrollment, writes its credential file and
/// opens the decision window at the Connect page, whose Touch ID connects it.
#[test]
fn raycasts_connect_opens_its_connect_page_as_setups_does() {
    let support = Support::new();
    let (world, mut app) = opened(&support);
    assert_eq!(
        row(&app, "Raycast").folder,
        None,
        "no folder before it connects"
    );
    press(&mut app, "Raycast");
    let begun = world.borrow().begun.clone();
    assert_eq!(begun.len(), 1);
    assert_eq!(
        (begun[0].kind, begun[0].name.as_str()),
        (ClientKind::Raycast, "raycast")
    );
    assert!(support.credential("raycast").exists());
    let request = world.borrow().pending_enrollments[0].clone();
    assert_eq!(
        page(&app),
        Some(DecisionPage::Connect {
            enrollment_id: request.enrollment_id.clone()
        })
    );
    // What connecting gives stays true: commands appear once the folder is added in Raycast.
    let Some(DecisionBody::Connect { connect }) = app
        .state()
        .decision_window
        .clone()
        .map(|window| window.page.body)
    else {
        panic!("Raycast's Connect page");
    };
    assert_eq!(
        connect.line,
        "Once connected and its folder added in Raycast, commands with a Raycast button appear there."
    );
    app.dispatch(Action::Decide).unwrap();
    app.dispatch(presence(&app)).unwrap();
    assert!(matches!(
        sent(&world).as_slice(),
        [(Decision::EnrollClient(enroll), true)]
            if enroll.enrollment_id == request.enrollment_id && enroll.name == "raycast"
    ));
    app.dispatch(Action::Refresh).unwrap();
    let connected = row(&app, "Raycast");
    assert_eq!(connected.pill, "Connected");
    // Once connected, the row shows the folder Raycast is to read and the step that adds it
    // there, with a copy control holding the whole path; a support directory outside the login
    // home is shown as it is.
    let folder = connected.folder.expect("Raycast's folder");
    let path = support
        .0
        .join("exports")
        .join("raycast")
        .to_string_lossy()
        .into_owned();
    assert_eq!(folder.path, path);
    assert_eq!(folder.step, strings::RAYCAST_FOLDER_STEP);
    assert_eq!(folder.hint, strings::RAYCAST_FOLDER_HINT);
    assert_eq!(folder.copy_label, "Copy path");
    assert!(!folder.copied);
    app.dispatch(folder.copy).unwrap();
    assert!(
        app.state()
            .effects
            .contains(&overcoil_app::core::Effect::CopyText {
                text: path,
                request: Some(crate::copied::helpers::request(&app))
            })
    );
}

/// Stream Deck's Connect is setup's: it begins the plugin's enrollment and opens its Connect
/// page, and once approved the app opens the plugin's installer for a missing plugin, which the
/// connected row then offers too.
#[test]
fn stream_decks_connect_opens_its_page_then_the_installer() {
    let support = Support::new();
    let (world, mut app) = opened(&support);
    stream_deck(&mut app, true, None);
    press(&mut app, "Stream Deck");
    let begun = world.borrow().begun.clone();
    assert_eq!(begun.len(), 1);
    assert_eq!(begun[0].kind, ClientKind::StreamDeck);
    assert!(support.credential("stream-deck").exists());
    let request = world.borrow().pending_enrollments[0].clone();
    assert_eq!(
        page(&app),
        Some(DecisionPage::Connect {
            enrollment_id: request.enrollment_id.clone()
        })
    );
    app.dispatch(Action::Decide).unwrap();
    app.dispatch(presence(&app)).unwrap();
    let enrolled: Vec<_> = sent(&world)
        .into_iter()
        .filter_map(|(decision, presence)| match decision {
            Decision::EnrollClient(enroll) => Some((enroll, presence)),
            _ => None,
        })
        .collect();
    assert_eq!(enrolled.len(), 1);
    assert!(enrolled[0].1);
    assert!(enrolled[0].0.capabilities.contains(&Capability::KeysRecord));
    assert!(
        app.state()
            .effects
            .contains(&Effect::OpenStreamDeckInstaller),
        "the installer opens once the connection is approved"
    );
    let deck = row(&app, "Stream Deck");
    assert_eq!(deck.pill, "Connected");
    assert_eq!(deck.grants[0].button.label, "Install plugin");

    // The installer says nothing when the person installs the plugin, so each refresh reads
    // Stream Deck again until it holds the bundle's plugin, and the line goes.
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(app.state().effects.contains(&Effect::CheckStreamDeck));
    stream_deck(&mut app, true, Some(bundled_stream_deck_version()));
    assert!(
        !row(&app, "Stream Deck")
            .grants
            .iter()
            .any(|grant| grant.button.label == "Install plugin")
    );
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(!app.state().effects.contains(&Effect::CheckStreamDeck));
}

/// While the plugin's own request holds the name, the row says so and its Connect opens that
/// request's page, with the plugin's pairing code, beginning nothing.
#[test]
fn stream_decks_connect_opens_the_plugins_own_request() {
    let support = Support::new();
    let (world, mut app) = opened(&support);
    world.borrow_mut().pending_enrollments = vec![plugins_request()];
    app.dispatch(Action::Refresh).unwrap();
    stream_deck(&mut app, true, None);
    let deck = row(&app, "Stream Deck");
    assert_eq!(
        deck.detail.as_deref(),
        Some(strings::STREAM_DECK_ALREADY_ASKED)
    );
    press(&mut app, "Stream Deck");
    assert!(world.borrow().begun.is_empty(), "nothing is begun again");
    let shown = app
        .state()
        .decision_window
        .clone()
        .map(|window| window.page)
        .expect("the request's page");
    assert_eq!(
        shown.key,
        DecisionPage::Connect {
            enrollment_id: plugins_request().enrollment_id
        }
    );
    let DecisionBody::Connect { connect } = shown.body else {
        panic!("a Connect page");
    };
    assert!(
        connect.code.is_some_and(|code| code.code.contains("7KQ2")),
        "the page shows the plugin's code"
    );
}

/// Raycast's and Stream Deck's Connect bring the decision window forward with the keyboard even
/// when it was already open at another page, and once their touch connects them the window moves
/// back to that page; with nothing else waiting it closes by itself.
#[test]
fn raycast_and_stream_deck_bring_the_decision_window_forward_and_it_closes_once_connected() {
    for (name, others) in [("Raycast", true), ("Stream Deck", true), ("Raycast", false)] {
        let support = Support::new();
        let (world, mut app) = opened(&support);
        if others {
            crate::decision_window::helpers::proposed(&world);
            app.dispatch(Action::Refresh).unwrap();
            assert!(
                app.state().decision_window.is_some(),
                "{name}: the proposal opened it"
            );
        }
        stream_deck(&mut app, true, None);
        press(&mut app, name);
        assert!(
            matches!(page(&app), Some(DecisionPage::Connect { .. })),
            "{name}: its Connect page"
        );
        assert!(
            app.state().effects.contains(&Effect::RaiseWindow {
                window: AppWindow::Decisions
            }),
            "{name}: {:?}",
            app.state().effects
        );
        app.dispatch(Action::Decide).unwrap();
        app.dispatch(presence(&app)).unwrap();
        if others {
            assert!(
                matches!(page(&app), Some(DecisionPage::Command { .. })),
                "{name}: back at the proposal"
            );
        } else {
            assert_eq!(page(&app), None, "{name}: the window closed");
            assert!(app.state().effects.contains(&Effect::CloseWindow {
                window: AppWindow::Decisions
            }));
        }
    }
}

/// A host's own request waits on its page in the decision window; rejecting it from its row in the
/// Connections window, which reads only the clients again, closes the decision window by itself,
/// since nothing else waits.
#[test]
fn a_request_rejected_in_the_connections_window_closes_the_decision_window() {
    let support = Support::new();
    let (world, mut app) = opened(&support);
    world.borrow_mut().pending_enrollments = vec![request_elsewhere("codex")];
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        page(&app),
        Some(DecisionPage::Connect {
            enrollment_id: request_elsewhere("codex").enrollment_id
        }),
        "the request opens its page by itself"
    );
    let reject = row(&app, "Codex").button.expect("Reject request");
    app.dispatch(reject.action).unwrap();
    assert_eq!(page(&app), None);
    assert!(app.state().effects.contains(&Effect::CloseWindow {
        window: AppWindow::Decisions
    }));
    assert!(
        app.state().connections_window.is_some(),
        "the Connections window stays"
    );
}

/// A request of an agent host's name begun elsewhere holds the name: its row says so and offers
/// setup's Reject request, which declines it with no Touch ID and never approves it.
#[test]
fn a_request_begun_elsewhere_is_offered_for_rejection() {
    let support = Support::new();
    let (world, mut app) = opened(&support);
    world.borrow_mut().pending_enrollments = vec![request_elsewhere("codex")];
    app.dispatch(Action::Refresh).unwrap();
    let codex = row(&app, "Codex");
    assert!(codex.detail.is_some());
    let reject = codex.button.expect("Reject request");
    assert_eq!(reject.label, strings::AGENT_REJECT_REQUEST);
    assert!(!reject.touch_id);
    app.dispatch(reject.action).unwrap();
    assert!(matches!(
        sent(&world).as_slice(),
        [(Decision::RejectClient(reject), false)]
            if reject.enrollment_id == request_elsewhere("codex").enrollment_id
    ));
}

/// With neither setup's connect step nor the Connections window showing, no Connect is offered,
/// so none goes.
#[test]
fn connect_is_refused_where_nothing_offers_it() {
    let support = Support::new();
    let (world, mut app) = opened(&support);
    stream_deck(&mut app, true, None);
    app.dispatch(Action::from(WindowAction::CloseConnectionsWindow))
        .unwrap();
    assert_eq!(
        app.dispatch(Action::from(WindowAction::ConnectionsConnectAgent {
            host: AgentHost::Codex
        })),
        Err(ActionError::AgentConnectionNotOffered)
    );
    assert_eq!(
        app.dispatch(Action::from(WindowAction::ConnectionsInstallAgent {
            host: AgentHost::Codex
        })),
        Err(ActionError::AgentConnectionNotOffered)
    );
    assert_eq!(
        app.dispatch(Action::ConnectSetupRaycast),
        Err(ActionError::RaycastConnectionNotOffered)
    );
    assert_eq!(
        app.dispatch(Action::ConnectSetupStreamDeck),
        Err(ActionError::StreamDeckConnectionNotOffered)
    );
    assert!(world.borrow().begun.is_empty());
}

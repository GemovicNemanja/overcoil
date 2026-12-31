//! Setup's window (`spec/design/core-screens.md`, onboarding; `flows.md`, set Overcoil up)
//! against the fake runtime and approval channel: it opens by itself once while no folder is
//! registered, in the engine app only; while none is, its steps only record the person's choices
//! and the review's Set up sends them as one `decision.setup` under one Touch ID, and anything
//! that stops it sets nothing up and withdraws what it began; once a folder is registered, the
//! connect step connects Raycast through the decision window and writes the first agent
//! connected and the agent picked to the settings file; the permissions follow the runtime; the
//! last step runs the example only while it needs no approval. The settings file lines the app
//! writes (`settings.set`) go out one member at a time, with no presence.

use crate::support;

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use overcoil_app::core::{
    Action, ActionError, AgentConfiguration, AgentHost, AppearanceChoice, Clock, DecisionPage,
    Effect, FixTarget, OpenIn, PresenceResult, SettingsPane, SetupBody, SetupPage, SetupTool,
    SetupWindowView, StreamDeckFound, TerminalApp, Tone, strings,
};
use overcoil_protocol::capabilities;
use overcoil_protocol::decisions::SettingChange;
use overcoil_protocol::ops::{
    AgentName, AgentOpenIn, AgentTerminal, Appearance, ClientEntry, ClientKind, EnrollmentState,
    FullDiskAccess, Notifications, OperationName,
};
use overcoil_protocol::presence::{PresenceMethod, PresenceSettings};
use support::{Core, FakeChannel, FakeClient, ROOT_ID, World, refusal, shared};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;
    use overcoil_app::client::Paths;
    use overcoil_app::core::{AppCore, Config};

    /// A short-lived login home holding the support directory, named apart from every other
    /// module's temporary directories.
    pub struct Home(pub PathBuf);

    impl Home {
        pub fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "oc-setup-{}-{}",
                std::process::id() % 100_000,
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&root);
            let support = root
                .join("home")
                .join("Library")
                .join("Application Support");
            fs::create_dir_all(&support).unwrap();
            fs::DirBuilder::new()
                .mode(0o700)
                .create(support.join("Overcoil"))
                .unwrap();
            Self(root)
        }

        pub fn home(&self) -> PathBuf {
            self.0.join("home")
        }

        pub fn support(&self) -> PathBuf {
            self.home()
                .join("Library")
                .join("Application Support")
                .join("Overcoil")
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A core over `home`, the engine app's when `engine`.
    pub fn core_in(world: &Rc<RefCell<World>>, home: &Home) -> Core {
        core_with_clock(world, home, support::stopped_clock())
    }

    pub fn core_with_clock(world: &Rc<RefCell<World>>, home: &Home, clock: Clock) -> Core {
        AppCore::new(
            FakeClient {
                world: Rc::clone(world),
            },
            FakeChannel {
                world: Rc::clone(world),
            },
            Config {
                paths: Paths::new(home.support()),
                instance: "instance".to_owned(),
                clock,
                placement: Default::default(),
                time_zone: None,
            },
        )
    }

    /// A world with no folder and no client, and the engine app opened over it.
    pub fn first_run(home: &Home) -> (Rc<RefCell<World>>, Core) {
        first_run_with_clock(home, support::stopped_clock())
    }

    fn first_run_with_clock(home: &Home, clock: Clock) -> (Rc<RefCell<World>>, Core) {
        let world = shared();
        {
            let mut world = world.borrow_mut();
            world.roots.clear();
            world.clients = Some(Vec::new());
            world.runtime.settings.agent.agent = None;
        }
        let mut app = core_with_clock(&world, home, clock);
        app.dispatch(Action::Refresh).unwrap();
        (world, app)
    }

    /// The engine app opened on setup's page, with a folder already registered.
    pub fn at_page(home: &Home, page: SetupPage) -> (Rc<RefCell<World>>, Core) {
        at_page_with_clock(home, page, support::stopped_clock())
    }

    pub fn at_page_with_clock(
        home: &Home,
        page: SetupPage,
        clock: Clock,
    ) -> (Rc<RefCell<World>>, Core) {
        let (world, mut app) = first_run_with_clock(home, clock);
        world.borrow_mut().roots = shared().borrow().roots.clone();
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::SetupGetStarted).unwrap();
        while window(&app).page != page {
            app.dispatch(Action::SetupForward).unwrap();
        }
        (world, app)
    }

    pub fn window(app: &Core) -> SetupWindowView {
        app.state().setup.clone().unwrap()
    }

    pub fn presence() -> PresenceResult {
        PresenceResult {
            method: PresenceMethod::Biometry,
            authenticated_at: "2026-09-15T08:00:30.000Z".to_owned(),
        }
    }

    pub fn enrolled(name: &str, kind: ClientKind) -> ClientEntry {
        ClientEntry {
            principal_id: format!("prn_01j8x3p0a2b4c6d8e0f2g4h6{}", &name[..2]),
            name: name.to_owned(),
            kind,
            display_name: name.to_owned(),
            state: EnrollmentState::Enrolled,
            capabilities: capabilities::proposed(kind).unwrap(),
            capability_grants: Vec::new(),
            writable_roots: Vec::new(),
            created_at: "2026-09-15T08:31:00.000Z".to_owned(),
            last_seen_at: None,
            claimed_info: serde_json::Map::new(),
        }
    }

    pub fn no_straight_apostrophes(app: &Core) {
        let state = serde_json::to_value(app.state()).unwrap();
        let mut found = Vec::new();
        support::straight_apostrophes(&state["setup"], &mut found);
        assert!(found.is_empty(), "{found:?}");
    }
}

use helpers::*;

#[test]
fn setup_opens_by_itself_once_without_a_folder() {
    let home = Home::new();
    let (_world, mut app) = first_run(&home);
    let opened = window(&app);
    assert_eq!(opened.page, SetupPage::Welcome);
    assert_eq!(opened.activated, None, "only the connect step looks again");
    assert_eq!(opened.step_label, None);
    assert!(opened.stepper.is_empty());
    assert_eq!(opened.footer, None);
    let SetupBody::Welcome { welcome } = opened.body else {
        panic!("the welcome");
    };
    assert_eq!(welcome.title, "Welcome to Overcoil");
    // The heading reads "Welcome to" before the lockup, whose two parts spell the rest.
    assert_eq!(welcome.lead, "Welcome to");
    assert_eq!(
        format!(
            "{} {}{}",
            welcome.lead, welcome.wordmark.strong, welcome.wordmark.rest
        ),
        welcome.title
    );
    assert_eq!(
        welcome
            .steps
            .iter()
            .map(|step| step.number.as_str())
            .collect::<Vec<_>>(),
        ["1", "2", "3", "4"]
    );
    assert!(welcome.steps.iter().all(|step| !step.text.is_empty()));
    assert_eq!(welcome.start_label, "Get started");
    assert_eq!(welcome.start, Action::SetupGetStarted);
    no_straight_apostrophes(&app);

    // Closed, it stays closed for the session.
    app.dispatch(Action::CloseSetup).unwrap();
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(app.state().setup, None);

    // With a folder registered, nothing opens.
    let world = shared();
    let mut engine = core_in(&world, &home);
    engine.dispatch(Action::Refresh).unwrap();
    assert_eq!(engine.state().setup, None);
}

/// What the Set up tests read and make.
#[cfg(test)]
mod set_up {
    use super::*;

    pub fn review_message(app: &Core) -> Option<String> {
        let SetupBody::Review { review } = window(app).body else {
            panic!("the review");
        };
        review.message
    }

    pub fn rejected(world: &Rc<RefCell<World>>) -> usize {
        world
            .borrow()
            .decisions
            .iter()
            .filter(|(decision, _)| {
                matches!(decision, overcoil_app::core::Decision::RejectClient(_))
            })
            .count()
    }

    /// A waiting request of a host's name that no press of the app began, which holds the name.
    pub fn request_named(name: &str) -> overcoil_protocol::decisions::PendingEnrollment {
        overcoil_protocol::decisions::PendingEnrollment {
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

use set_up::*;

#[test]
fn the_folder_step_records_the_choices_and_registers_nothing() {
    let home = Home::new();
    let (world, mut app) = first_run(&home);
    app.dispatch(Action::SetupGetStarted).unwrap();
    let shown = window(&app);
    assert_eq!(shown.step_label.as_deref(), Some("Step 1 of 4"));
    assert_eq!(shown.stepper, vec![true, false, false, false]);
    let SetupBody::Folder { folder } = shown.body else {
        panic!("the folder step");
    };
    assert_eq!(folder.heading.title, "Where should commands live?");
    assert_eq!(folder.name, "Overcoil");
    assert_eq!(folder.path, "~/Overcoil");
    assert_eq!(folder.state.as_deref(), Some("\u{b7} new folder"));
    assert!(folder.example.as_ref().unwrap().checked);
    assert!(folder.auto_update.as_ref().unwrap().checked);
    // The step only records the choices, so going on asks for no Touch ID.
    let forward = shown.footer.clone().unwrap().forward;
    assert_eq!(forward.label, strings::SETUP_CONTINUE);
    assert!(!forward.touch_id);
    assert!(forward.enabled);

    // Change asks the shell's folder panel, whose answer the window takes.
    app.dispatch(Action::ChooseSetupFolder).unwrap();
    assert_eq!(
        app.state().effects.clone(),
        vec![Effect::ChooseFolder {
            path: home.home().join("Overcoil").to_string_lossy().into_owned()
        }]
    );
    let chosen = home.home().join("work");
    fs::create_dir(&chosen).unwrap();
    app.dispatch(Action::OnboardingFolderChosen {
        path: chosen.to_string_lossy().into_owned(),
    })
    .unwrap();
    app.dispatch(Action::ToggleSetupExample).unwrap();
    app.dispatch(Action::ToggleSetupAutoUpdate).unwrap();
    let SetupBody::Folder { folder } = window(&app).body else {
        panic!("the folder step");
    };
    assert_eq!(
        (folder.name.as_str(), folder.path.as_str()),
        ("work", "~/work")
    );
    assert_eq!(folder.state, None, "the folder is there");
    assert!(!folder.example.unwrap().checked);
    assert!(!folder.auto_update.unwrap().checked);

    // Continue goes on to connect and registers nothing, writes nothing and asks nothing.
    app.dispatch(Action::SetupForward).unwrap();
    assert_eq!(window(&app).page, SetupPage::Connect);
    let effects = app.state().effects.clone();
    assert!(effects.contains(&Effect::DetectAgents), "{effects:?}");
    assert!(effects.contains(&Effect::FindFixTargets), "{effects:?}");
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. }))
    );
    {
        let world = world.borrow();
        assert!(world.root_challenges.is_empty());
        assert!(world.registrations.is_empty());
        assert!(world.setups.is_empty());
        assert!(world.settings_sets.is_empty());
    }
    no_straight_apostrophes(&app);
}

/// On the connect step while no folder is registered, Connect chooses a tool and asks for no
/// Touch ID, the chosen card says it connects when setup finishes, and its check takes the
/// choice back. Nothing is begun or connected; Install keeps its card.
#[test]
fn connect_chooses_a_tool_and_its_check_takes_it_back() {
    let home = Home::new();
    let (world, mut app) = first_run(&home);
    world
        .borrow_mut()
        .runtime
        .settings
        .connections
        .install_missing_hosts = true;
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::SetupGetStarted).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::AgentsDetected {
        found: vec![AgentHost::ClaudeCode],
    })
    .unwrap();
    let cards = |app: &Core| {
        let SetupBody::Connect { connect } = window(app).body else {
            panic!("the connect step");
        };
        connect.cards
    };
    let shown = cards(&app);
    assert_eq!(shown[0].name, "Claude Code");
    let connect = shown[0].button.clone().unwrap();
    assert_eq!(connect.label, "Connect");
    assert!(!connect.touch_id, "Connect only chooses");
    assert_eq!(
        connect.action,
        Action::ChooseSetupTool {
            tool: SetupTool::ClaudeCode
        }
    );
    // Codex, not on this Mac, still offers Install.
    assert_eq!(
        shown[1].button.as_ref().map(|button| &button.action),
        Some(&Action::InstallAgent {
            host: AgentHost::Codex
        })
    );
    assert_eq!(
        shown[2].button.as_ref().map(|button| &button.action),
        Some(&Action::ChooseSetupTool {
            tool: SetupTool::Raycast
        })
    );
    // A one-press connection from setup's card is not offered while setup decides at once.
    assert_eq!(
        app.dispatch(Action::ConnectAgent {
            host: AgentHost::ClaudeCode
        }),
        Err(ActionError::AgentConnectionNotOffered)
    );

    app.dispatch(Action::ChooseSetupTool {
        tool: SetupTool::ClaudeCode,
    })
    .unwrap();
    let chosen = cards(&app)[0].clone();
    assert_eq!(chosen.status, "Connects when you finish");
    assert_eq!(chosen.tone, Tone::Neutral);
    assert_eq!(chosen.button, None);
    assert!(!chosen.connected);
    let unchoose = chosen.unchoose.unwrap();
    assert_eq!(unchoose.label, "Don\u{2019}t connect");
    assert!(!unchoose.touch_id);
    let SetupBody::Connect { connect } = window(&app).body else {
        panic!("the connect step");
    };
    assert_eq!(
        connect.heading.line,
        "Choose what to connect. One Touch ID at the end connects them all."
    );
    // A host chosen needs the same restart as one connected.
    assert_eq!(
        connect.notes,
        [strings::onboard_restart_note(AgentHost::ClaudeCode)]
    );
    assert!(world.borrow().begun.is_empty(), "nothing is begun");
    assert!(world.borrow().decisions.is_empty());

    // The check takes the choice back.
    app.dispatch(unchoose.action).unwrap();
    let back = cards(&app)[0].clone();
    assert_eq!(back.status, strings::CLIENT_NOT_CONNECTED);
    assert_eq!(back.unchoose, None);
    assert!(back.button.is_some());
    no_straight_apostrophes(&app);
}

/// The review lists every choice, and Set up sends them as one `decision.setup` under one
/// Touch ID: the folder with the example, Claude Code granted runs without approval and the
/// folder writable, Raycast with nothing writable. Nothing is set up before the person's
/// presence; then the settings file lines the person chose are written and the last step shows.
#[test]
fn set_up_sends_every_choice_with_one_touch_id() {
    let home = Home::new();
    let (world, mut app) = first_run(&home);
    app.dispatch(Action::SetupGetStarted).unwrap();
    app.dispatch(Action::ToggleSetupAutoUpdate).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::AgentsDetected {
        found: vec![AgentHost::ClaudeCode],
    })
    .unwrap();
    let target = FixTarget {
        host: AgentHost::ClaudeCode,
        open_in: OpenIn::Terminal,
    };
    app.dispatch(Action::FixTargetsFound {
        targets: vec![target],
        terminal: Some(TerminalApp::Iterm),
    })
    .unwrap();
    app.dispatch(Action::ChooseSetupTool {
        tool: SetupTool::ClaudeCode,
    })
    .unwrap();
    app.dispatch(Action::ChooseSetupTool {
        tool: SetupTool::Raycast,
    })
    .unwrap();
    app.dispatch(Action::ChooseSetupAgent { target }).unwrap();
    assert!(
        world.borrow().settings_sets.is_empty(),
        "a pick is only recorded"
    );
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::SetupForward).unwrap();

    let shown = window(&app);
    assert_eq!(shown.page, SetupPage::Review);
    assert_eq!(shown.step_label.as_deref(), Some("Step 4 of 4"));
    assert_eq!(shown.stepper, vec![true, true, true, true]);
    let SetupBody::Review { review } = shown.body else {
        panic!("the review");
    };
    assert_eq!(review.heading.title, "Ready to set up");
    assert_eq!(
        review.heading.line,
        "One Touch ID sets up everything you chose."
    );
    let rows: Vec<(&str, &str, bool)> = review
        .rows
        .iter()
        .map(|row| {
            (
                row.label.as_str(),
                row.values[0].text.as_str(),
                row.values[0].code,
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("Command folder", "~/Overcoil", true),
            ("Example command", "Print a message", false),
            ("Connect", "Claude Code, Raycast", false),
            ("Low-risk commands", "Run without asking", false),
            ("Agents can start them", "Yes", false),
            ("Your agent", "Claude Code in iTerm", false),
        ],
        "updates were turned off, so the review leaves them out"
    );
    let forward = shown.footer.unwrap().forward;
    assert_eq!(forward.label, "Set up");
    assert!(forward.touch_id && forward.enabled);

    // Set up has the shell add Overcoil's server to Claude Code's file first.
    app.dispatch(Action::SetupForward).unwrap();
    assert_eq!(
        app.state().effects,
        vec![Effect::ConfigureAgent {
            host: AgentHost::ClaudeCode
        }]
    );
    assert!(world.borrow().begun.is_empty());
    assert!(!window(&app).footer.unwrap().forward.enabled);
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::ClaudeCode,
        configuration: AgentConfiguration::Added {
            file: "/Users/someone/.claude.json".to_owned(),
        },
    })
    .unwrap();

    // Both enrollments are begun as the app's own, and one challenge binds the whole decision.
    let begun: Vec<(String, ClientKind)> = world
        .borrow()
        .begun
        .iter()
        .map(|begun| (begun.name.clone(), begun.kind))
        .collect();
    assert_eq!(
        begun,
        [
            ("claude-code".to_owned(), ClientKind::Mcp),
            ("raycast".to_owned(), ClientKind::Raycast)
        ]
    );
    let decision = world.borrow().setup_challenges[0].clone();
    assert_eq!(world.borrow().setup_challenges.len(), 1);
    assert_eq!(decision.root_id, ROOT_ID);
    assert_eq!(decision.register_root.name, "Overcoil");
    assert!(decision.register_root.create);
    let claude = &decision.enrollments[0];
    assert_eq!(claude.name, "claude-code");
    assert_eq!(
        claude.capabilities,
        capabilities::proposed(ClientKind::Mcp).unwrap()
    );
    assert_eq!(claude.writable_roots, [ROOT_ID]);
    assert_eq!(
        claude.grants,
        [overcoil_protocol::ops::Capability::RunsWithoutApproval]
    );
    let raycast = &decision.enrollments[1];
    assert_eq!(raycast.name, "raycast");
    assert!(raycast.writable_roots.is_empty());
    assert!(raycast.grants.is_empty());
    assert_eq!(
        app.state().effects,
        vec![Effect::AuthenticatePresence {
            reason: strings::SETUP_PRESENCE_REASON.to_owned(),
            token: support::ask(&app),
            seconds: 60,
            password: true,
        }]
    );
    // Neither request is a Needs you page while the person is asked.
    let token = support::ask(&app);
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(app.state().decision_window.is_none());
    assert!(world.borrow().setups.is_empty(), "nothing before presence");
    assert!(world.borrow().decisions.is_empty());

    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token,
    })
    .unwrap();
    let (sent, example, assertion) = world.borrow().setups[0].clone();
    assert_eq!(sent, decision);
    assert!(example);
    assert_eq!(assertion.unwrap().challenge, support::CHALLENGE);
    assert_eq!(world.borrow().setups.len(), 1, "one decision");
    assert!(
        world.borrow().decisions.is_empty(),
        "no decision of its own"
    );
    // The settings file lines the person chose follow, with no Touch ID.
    assert_eq!(
        world.borrow().settings_sets,
        [
            SettingChange::AutoUpdate(false),
            SettingChange::AgentUse(AgentName::ClaudeCode),
            SettingChange::AgentOpenIn(AgentOpenIn::Terminal),
        ]
    );
    let shown = window(&app);
    assert_eq!(shown.page, SetupPage::Ready);
    let SetupBody::Ready { ready } = shown.body else {
        panic!("the last step");
    };
    assert_eq!(
        ready.ideas.len(),
        2,
        "Claude Code and Raycast are connected"
    );
    // Back from the last step skips the review, since everything is set up.
    app.dispatch(Action::SetupBack).unwrap();
    assert_eq!(window(&app).page, SetupPage::Permissions);
    app.dispatch(Action::SetupForward).unwrap();
    assert_eq!(window(&app).page, SetupPage::Ready);
    no_straight_apostrophes(&app);
}

/// With only the folder chosen and the settings file asking no Touch ID of a folder, Set up
/// goes at once with no challenge and no dialog.
#[test]
fn set_up_with_nothing_asked_goes_at_once() {
    let home = Home::new();
    let (world, mut app) = first_run(&home);
    world.borrow_mut().runtime.settings.presence = PresenceSettings {
        asks_for: Vec::new(),
        allow_password: true,
    };
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::SetupGetStarted).unwrap();
    while window(&app).page != SetupPage::Review {
        app.dispatch(Action::SetupForward).unwrap();
    }
    assert!(!window(&app).footer.unwrap().forward.touch_id);
    app.dispatch(Action::SetupForward).unwrap();
    assert!(world.borrow().setup_challenges.is_empty());
    let (sent, _, assertion) = world.borrow().setups[0].clone();
    assert!(sent.enrollments.is_empty());
    assert_eq!(assertion, None);
    assert_eq!(window(&app).page, SetupPage::Ready);
}

/// A cancelled dialog, a failed one and a refused decision set nothing up: every enrollment Set
/// up began is withdrawn with its credential file, the review stays with why, and Set up can be
/// pressed again.
#[test]
fn a_cancelled_failed_or_refused_set_up_sets_nothing_up_and_can_be_retried() {
    let home = Home::new();
    let (world, mut app) = first_run(&home);
    app.dispatch(Action::SetupGetStarted).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::ChooseSetupTool {
        tool: SetupTool::Raycast,
    })
    .unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::SetupForward).unwrap();

    // Cancelled: Raycast's request is withdrawn and its file deleted, with no message.
    app.dispatch(Action::SetupForward).unwrap();
    assert!(raycast_file(&home).exists(), "the press writes the file");
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();
    assert_eq!(rejected(&world), 1);
    assert!(!raycast_file(&home).exists());
    assert_eq!(review_message(&app), None);
    assert_eq!(window(&app).page, SetupPage::Review);
    assert!(window(&app).footer.unwrap().forward.enabled);

    // Failed: the same, and the review says why.
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::PresenceFailed {
        token: support::ask(&app),
    })
    .unwrap();
    assert_eq!(rejected(&world), 2);
    assert!(!raycast_file(&home).exists());
    assert_eq!(
        review_message(&app),
        Some(format!("{} Nothing was set up.", strings::PRESENCE_FAILED))
    );

    // Refused by the runtime: the runtime's sentence, and nothing set up.
    world.borrow_mut().setup_refusal = Some(refusal(
        "invalid_params",
        "That folder overlaps a folder Overcoil reads.",
    ));
    app.dispatch(Action::SetupForward).unwrap();
    assert!(
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .is_err()
    );
    assert_eq!(rejected(&world), 3);
    assert!(!raycast_file(&home).exists());
    assert_eq!(
        review_message(&app).as_deref(),
        Some("That folder overlaps a folder Overcoil reads. Nothing was set up.")
    );
    assert!(world.borrow().roots.is_empty());

    // Pressed again once the cause is gone, it sets everything up.
    world.borrow_mut().setup_refusal = None;
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert_eq!(world.borrow().setups.len(), 1);
    assert!(
        raycast_file(&home).exists(),
        "the connected client keeps its file"
    );
    assert_eq!(window(&app).page, SetupPage::Ready);
}

/// A chosen host whose configuration file can't be edited stops Set up before anything is
/// begun, and one whose enrollment can't begin stops it before anything is decided, withdrawing
/// what began: the review names the tool and why, and leaving it out on the connect step lets
/// the rest be set up.
#[test]
fn a_tool_that_cant_be_made_ready_sets_nothing_up_and_is_named() {
    let home = Home::new();
    let (world, mut app) = first_run(&home);
    app.dispatch(Action::SetupGetStarted).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    for tool in [SetupTool::ClaudeCode, SetupTool::Codex] {
        app.dispatch(Action::ChooseSetupTool { tool }).unwrap();
    }
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    assert_eq!(
        app.state().effects,
        vec![
            Effect::ConfigureAgent {
                host: AgentHost::ClaudeCode
            },
            Effect::ConfigureAgent {
                host: AgentHost::Codex
            }
        ]
    );
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::ClaudeCode,
        configuration: AgentConfiguration::Added {
            file: "/Users/someone/.claude.json".to_owned(),
        },
    })
    .unwrap();
    assert!(
        world.borrow().begun.is_empty(),
        "Set up waits for every host"
    );
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::Codex,
        configuration: AgentConfiguration::Failed {
            file: home
                .home()
                .join(".codex/config.toml")
                .to_string_lossy()
                .into_owned(),
            message: "expected a table".to_owned(),
        },
    })
    .unwrap();
    assert!(world.borrow().begun.is_empty(), "nothing is begun");
    assert!(world.borrow().setup_challenges.is_empty());
    let message = review_message(&app).unwrap();
    assert!(
        message.starts_with("Codex couldn\u{2019}t be connected: "),
        "{message}"
    );
    assert!(message.contains("~/.codex/config.toml"), "{message}");
    assert!(
        message.ends_with("Nothing was set up. Try again, or go back and leave it out."),
        "{message}"
    );

    // A begin the runtime refuses names its tool too, and withdraws the one begun before it.
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::ClaudeCode,
        configuration: AgentConfiguration::AlreadyPresent {
            file: "/Users/someone/.claude.json".to_owned(),
        },
    })
    .unwrap();
    world
        .borrow_mut()
        .pending_enrollments
        .push(request_named("codex"));
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::Codex,
        configuration: AgentConfiguration::AlreadyPresent {
            file: "/Users/someone/.codex/config.toml".to_owned(),
        },
    })
    .unwrap();
    let message = review_message(&app).unwrap();
    assert!(
        message.starts_with("Codex couldn\u{2019}t be connected: "),
        "{message}"
    );
    assert_eq!(rejected(&world), 1, "Claude Code's request is withdrawn");
    assert!(world.borrow().setups.is_empty());
    world
        .borrow_mut()
        .pending_enrollments
        .retain(|request| request.name != "codex");

    // Left out on the connect step, the rest is set up.
    app.dispatch(Action::SetupBack).unwrap();
    app.dispatch(Action::SetupBack).unwrap();
    app.dispatch(Action::ChooseSetupTool {
        tool: SetupTool::Codex,
    })
    .unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    assert_eq!(review_message(&app), None, "going back clears it");
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::ClaudeCode,
        configuration: AgentConfiguration::AlreadyPresent {
            file: "/Users/someone/.claude.json".to_owned(),
        },
    })
    .unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let (sent, _, _) = world.borrow().setups[0].clone();
    assert_eq!(sent.enrollments.len(), 1);
    assert_eq!(sent.enrollments[0].name, "claude-code");
}

/// Closing the window while Set up waits for Touch ID withdraws what it began.
#[test]
fn closing_setup_while_set_up_waits_withdraws_what_it_began() {
    let home = Home::new();
    let (world, mut app) = first_run(&home);
    app.dispatch(Action::SetupGetStarted).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::ChooseSetupTool {
        tool: SetupTool::Raycast,
    })
    .unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    assert!(raycast_file(&home).exists());
    app.dispatch(Action::CloseSetup).unwrap();
    assert!(!raycast_file(&home).exists());
    assert_eq!(rejected(&world), 1);
    assert!(world.borrow().setups.is_empty());
}

#[test]
fn the_connect_step_shows_each_tool_and_no_stream_deck() {
    let home = Home::new();
    let (world, mut app) = at_page(&home, SetupPage::Connect);
    app.dispatch(Action::AgentsDetected {
        found: vec![AgentHost::Codex],
    })
    .unwrap();
    let shown = window(&app);
    assert_eq!(shown.step_label.as_deref(), Some("Step 2 of 4"));
    let SetupBody::Connect { connect } = shown.body else {
        panic!("the connect step");
    };
    assert_eq!(connect.heading.title, "Connect your tools");
    assert_eq!(
        connect.heading.line,
        "Each one connects in one press with Touch ID. Overcoil installs what\u{2019}s missing."
    );
    let names: Vec<&str> = connect
        .cards
        .iter()
        .map(|card| card.name.as_str())
        .collect();
    assert_eq!(names, ["Claude Code", "Codex", "Raycast"]);
    let claude = &connect.cards[0];
    assert_eq!(claude.status, "Not on this Mac");
    let install = claude.button.clone().unwrap();
    assert_eq!(install.label, "Install");
    assert_eq!(
        install.action,
        Action::InstallAgent {
            host: AgentHost::ClaudeCode
        }
    );
    let codex = &connect.cards[1];
    assert_eq!(codex.status, "Not connected");
    let press = codex.button.clone().unwrap();
    assert_eq!(press.label, "Connect");
    assert!(press.touch_id);
    assert_eq!(
        press.action,
        Action::ConnectAgent {
            host: AgentHost::Codex
        }
    );
    assert_eq!(connect.cards[2].status, "Not connected");
    assert!(connect.notes.is_empty());
    assert_eq!(connect.agent, None, "no target found yet");
    // Every card can be skipped.
    assert!(window(&app).footer.unwrap().forward.enabled);

    // Connected, Claude Code's card says what the connection covers, with its restart note.
    world.borrow_mut().clients = Some(vec![
        enrolled("claude-code", ClientKind::Mcp),
        enrolled("raycast", ClientKind::Raycast),
    ]);
    app.dispatch(Action::SetupBack).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    let SetupBody::Connect { connect } = window(&app).body else {
        panic!("the connect step");
    };
    assert_eq!(
        connect.cards[0].status,
        "Connected \u{b7} Claude app and Terminal"
    );
    assert!(connect.cards[0].connected);
    assert_eq!(connect.cards[0].tone, Tone::Success);
    assert_eq!(connect.cards[0].button, None);
    assert_eq!(connect.cards[2].status, "Connected");
    assert_eq!(connect.cards[2].button, None);
    assert_eq!(
        connect.notes,
        ["Restart open Claude Code sessions and the Claude app to use it."]
    );
    no_straight_apostrophes(&app);
}

#[test]
fn raycast_connects_from_its_card_through_the_decision_window() {
    let home = Home::new();
    let (world, mut app) = at_page(&home, SetupPage::Connect);
    app.dispatch(Action::ConnectSetupRaycast).unwrap();
    let begun = world.borrow().begun[0].clone();
    assert_eq!(begun.kind, ClientKind::Raycast);
    assert_eq!(begun.name, "raycast");
    let enrollment_id = world
        .borrow()
        .pending_enrollments
        .iter()
        .find(|request| request.name == "raycast")
        .unwrap()
        .enrollment_id
        .clone();
    let decisions = app.state().decision_window.clone().unwrap();
    let page = decisions.page;
    assert_eq!(page.key, DecisionPage::Connect { enrollment_id });
    let overcoil_app::core::DecisionBody::Connect { connect } = page.body else {
        panic!("a connect page");
    };
    assert_eq!(
        connect.code, None,
        "the app began the request, so nothing else shows a code to match"
    );
    assert!(
        world.borrow().decisions.is_empty(),
        "nothing is approved until its page is"
    );
    // A second press while the first waits is refused.
    assert!(app.dispatch(Action::ConnectSetupRaycast).is_err());
}

/// The credential file Raycast's Connect wrote, under the home's support directory.
fn raycast_file(home: &Home) -> PathBuf {
    overcoil_app::client::Paths::new(home.support()).credential("raycast")
}

/// A Raycast request setup began and the person declined on its Connect page, or that expired
/// unanswered, leaves no credential file naming a principal never enrolled; an approved one
/// keeps it for Raycast to authenticate with.
#[test]
fn a_declined_or_expired_raycast_request_leaves_no_credential_file() {
    // Declined on the decision window's Connect page.
    let home = Home::new();
    let (world, mut app) = at_page(&home, SetupPage::Connect);
    app.dispatch(Action::ConnectSetupRaycast).unwrap();
    assert!(raycast_file(&home).exists(), "the press writes the file");
    let begun = world.borrow().pending_enrollments[0].clone();
    app.dispatch(Action::DismissDecision).unwrap();
    assert!(
        !world
            .borrow()
            .pending_enrollments
            .iter()
            .any(|request| request.enrollment_id == begun.enrollment_id),
        "the request is declined"
    );
    assert!(
        !raycast_file(&home).exists(),
        "a declined request leaves no file"
    );

    // Expired unanswered: the next read of what waits settles it.
    let home = Home::new();
    let (world, mut app) = at_page(&home, SetupPage::Connect);
    app.dispatch(Action::ConnectSetupRaycast).unwrap();
    app.dispatch(Action::CloseDecisions).unwrap();
    assert!(raycast_file(&home).exists());
    world.borrow_mut().pending_enrollments.clear();
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(
        !raycast_file(&home).exists(),
        "an expired request leaves no file"
    );

    // Approved: the file stays.
    let home = Home::new();
    let (world, mut app) = at_page(&home, SetupPage::Connect);
    app.dispatch(Action::ConnectSetupRaycast).unwrap();
    let begun = world.borrow().pending_enrollments[0].clone();
    world.borrow_mut().pending_enrollments.clear();
    world.borrow_mut().clients = Some(vec![ClientEntry {
        principal_id: begun.principal_id.clone(),
        ..enrolled("raycast", ClientKind::Raycast)
    }]);
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(
        raycast_file(&home).exists(),
        "an approved request keeps its file"
    );
}

#[test]
fn the_first_agent_connected_becomes_agent_use() {
    let home = Home::new();
    let (world, mut app) = at_page(&home, SetupPage::Connect);
    let connect = |app: &mut Core, world: &Rc<RefCell<World>>, host: AgentHost, name: &str| {
        app.dispatch(Action::ConnectAgent { host }).unwrap();
        app.dispatch(Action::AgentConfigured {
            host,
            configuration: AgentConfiguration::Added {
                file: "/Users/someone/.claude.json".to_owned(),
            },
        })
        .unwrap();
        let mut entries = world.borrow().clients.clone().unwrap_or_default();
        entries.push(enrolled(name, ClientKind::Mcp));
        world.borrow_mut().clients = Some(entries);
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(app),
        })
        .unwrap();
    };
    connect(&mut app, &world, AgentHost::Codex, "codex");
    assert_eq!(
        world.borrow().settings_sets,
        [SettingChange::AgentUse(AgentName::Codex)]
    );
    // The ChatGPT app and Codex's program share one configuration, which its card names.
    let SetupBody::Connect { connect: shown } = window(&app).body else {
        panic!("the connect step");
    };
    let codex = shown
        .cards
        .iter()
        .find(|card| card.name == "Codex")
        .expect("Codex's card");
    assert!(codex.connected);
    assert_eq!(codex.status, "Connected \u{b7} ChatGPT app and Terminal");
    assert_eq!(
        world.borrow().runtime.settings.agent.agent,
        Some(AgentName::Codex)
    );
    // The second agent leaves the file's choice alone.
    connect(&mut app, &world, AgentHost::ClaudeCode, "claude-code");
    assert_eq!(world.borrow().settings_sets.len(), 1);
}

#[test]
fn your_agent_lists_the_targets_found_and_a_pick_writes_both_lines() {
    let home = Home::new();
    let (world, mut app) = at_page(&home, SetupPage::Connect);
    let targets = vec![
        FixTarget {
            host: AgentHost::ClaudeCode,
            open_in: OpenIn::Terminal,
        },
        FixTarget {
            host: AgentHost::ClaudeCode,
            open_in: OpenIn::App,
        },
        FixTarget {
            host: AgentHost::Codex,
            open_in: OpenIn::Terminal,
        },
    ];
    app.dispatch(Action::FixTargetsFound {
        targets: targets.clone(),
        terminal: Some(TerminalApp::Iterm),
    })
    .unwrap();
    let choice = |app: &Core| {
        let SetupBody::Connect { connect } = window(app).body else {
            panic!("the connect step");
        };
        connect.agent.unwrap()
    };
    let shown = choice(&app);
    assert_eq!(shown.title, "Your agent");
    assert_eq!(shown.value, "Choose");
    assert_eq!(shown.line, "Pick the agent a failed run is handed to.");
    let labels: Vec<&str> = shown
        .options
        .iter()
        .map(|option| option.label.as_str())
        .collect();
    assert_eq!(
        labels,
        ["Claude Code in iTerm", "Claude app", "Codex in iTerm"]
    );
    assert!(shown.options.iter().all(|option| !option.default));
    // The menu opening and the window becoming active find the targets again, on this step.
    assert_eq!(shown.opened, Action::RefreshFixTargets);
    assert_eq!(window(&app).activated, Some(Action::RefreshFixTargets));
    app.dispatch(shown.opened.clone()).unwrap();
    assert!(
        app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, overcoil_app::core::Effect::FindFixTargets))
    );

    app.dispatch(shown.options[2].action.clone()).unwrap();
    assert_eq!(
        world.borrow().settings_sets,
        [
            SettingChange::AgentUse(AgentName::Codex),
            SettingChange::AgentOpenIn(AgentOpenIn::Terminal)
        ]
    );
    let shown = choice(&app);
    assert_eq!(shown.value, "Codex in iTerm");
    assert_eq!(
        shown.line,
        "Fixes and anything Overcoil hands an agent go here. It starts in iTerm, your default terminal."
    );
    assert!(shown.options[2].default);

    // A terminal the file names wins over the default and is the person's own, and an app
    // target names its app.
    world.borrow_mut().runtime.settings.agent.terminal = AgentTerminal::Kitty;
    app.dispatch(Action::Refresh).unwrap();
    let shown = choice(&app);
    assert_eq!(
        shown.line,
        "Fixes and anything Overcoil hands an agent go here. It starts in kitty."
    );
    app.dispatch(Action::PickAgent { target: targets[1] })
        .unwrap();
    app.dispatch(Action::Refresh).unwrap();
    let shown = choice(&app);
    assert_eq!(shown.value, "Claude app");
    assert_eq!(
        shown.line,
        "Fixes and anything Overcoil hands an agent go here. It opens in the Claude app."
    );
    assert_eq!(shown.options[0].label, "Claude Code in kitty");
}

#[test]
fn your_agent_names_the_agent_the_settings_file_uses_while_it_is_found() {
    // The walk's Mac: Claude Code connected first, so the file says `use: claude-code`,
    // `open_in: terminal`, `terminal: default`; both programs found and iTerm the default.
    let home = Home::new();
    let (world, mut app) = at_page(&home, SetupPage::Connect);
    {
        let mut world = world.borrow_mut();
        world.runtime.settings.agent.agent = Some(AgentName::ClaudeCode);
        world.runtime.settings.agent.open_in = AgentOpenIn::Terminal;
        world.runtime.settings.agent.terminal = AgentTerminal::Default;
    }
    app.dispatch(Action::Refresh).unwrap();
    let terminal = |host| FixTarget {
        host,
        open_in: OpenIn::Terminal,
    };
    let codex_app = FixTarget {
        host: AgentHost::Codex,
        open_in: OpenIn::App,
    };
    let choice = |app: &Core| {
        let SetupBody::Connect { connect } = window(app).body else {
            panic!("the connect step");
        };
        connect.agent
    };
    app.dispatch(Action::FixTargetsFound {
        targets: vec![terminal(AgentHost::ClaudeCode), terminal(AgentHost::Codex)],
        terminal: Some(TerminalApp::Iterm),
    })
    .unwrap();
    let shown = choice(&app).unwrap();
    assert_eq!(shown.value, "Claude Code in iTerm");
    assert_eq!(
        shown.line,
        "Fixes and anything Overcoil hands an agent go here. It starts in iTerm, your default terminal."
    );
    let options: Vec<(&str, bool)> = shown
        .options
        .iter()
        .map(|option| (option.label.as_str(), option.default))
        .collect();
    assert_eq!(
        options,
        [("Claude Code in iTerm", true), ("Codex in iTerm", false)]
    );

    // The file's agent isn't installed: the menu offers what is, with none of it the default.
    app.dispatch(Action::FixTargetsFound {
        targets: vec![codex_app],
        terminal: Some(TerminalApp::Iterm),
    })
    .unwrap();
    let shown = choice(&app).unwrap();
    assert_eq!(shown.value, "Choose");
    assert_eq!(shown.line, "Pick the agent a failed run is handed to.");
    assert!(shown.options.iter().all(|option| !option.default));

    // With nothing found the row isn't shown.
    app.dispatch(Action::FixTargetsFound {
        targets: Vec::new(),
        terminal: Some(TerminalApp::Iterm),
    })
    .unwrap();
    assert!(choice(&app).is_none());
}

#[test]
fn your_agent_defaults_to_the_first_agent_chosen_to_connect_until_one_is_picked() {
    let home = Home::new();
    // No folder registered, so the choices are recorded for Set up.
    let (world, mut app) = first_run(&home);
    app.dispatch(Action::SetupGetStarted).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    assert_eq!(window(&app).page, SetupPage::Connect);
    app.dispatch(Action::AgentsDetected {
        found: vec![AgentHost::ClaudeCode, AgentHost::Codex],
    })
    .unwrap();
    let terminal = |host| FixTarget {
        host,
        open_in: OpenIn::Terminal,
    };
    app.dispatch(Action::FixTargetsFound {
        targets: vec![
            terminal(AgentHost::ClaudeCode),
            FixTarget {
                host: AgentHost::ClaudeCode,
                open_in: OpenIn::App,
            },
            terminal(AgentHost::Codex),
        ],
        terminal: Some(TerminalApp::Iterm),
    })
    .unwrap();
    let value = |app: &Core| {
        let SetupBody::Connect { connect } = window(app).body else {
            panic!("the connect step");
        };
        connect.agent.unwrap().value
    };
    let choose = |app: &mut Core, tool| {
        app.dispatch(Action::ChooseSetupTool { tool }).unwrap();
    };
    assert_eq!(value(&app), "Choose", "nothing chosen, nothing picked");

    choose(&mut app, SetupTool::Codex);
    assert_eq!(value(&app), "Codex in iTerm");
    choose(&mut app, SetupTool::ClaudeCode);
    assert_eq!(
        value(&app),
        "Claude Code in iTerm",
        "the first chosen host in the cards' order"
    );
    choose(&mut app, SetupTool::ClaudeCode);
    assert_eq!(
        value(&app),
        "Codex in iTerm",
        "taking it back falls to the next"
    );
    choose(&mut app, SetupTool::Codex);
    assert_eq!(value(&app), "Choose", "none chosen");

    // A pick from the menu wins over every chosen host.
    choose(&mut app, SetupTool::ClaudeCode);
    app.dispatch(Action::ChooseSetupAgent {
        target: terminal(AgentHost::Codex),
    })
    .unwrap();
    assert_eq!(value(&app), "Codex in iTerm");
    choose(&mut app, SetupTool::Codex);
    assert_eq!(value(&app), "Codex in iTerm");

    // The review names the agent as its own row.
    while window(&app).page != SetupPage::Review {
        app.dispatch(Action::SetupForward).unwrap();
    }
    let SetupBody::Review { review } = window(&app).body else {
        panic!("the review");
    };
    assert!(
        review
            .rows
            .iter()
            .any(|row| row.label == "Your agent" && row.values[0].text == "Codex in iTerm")
    );
    assert!(
        world.borrow().settings_sets.is_empty(),
        "nothing is written before Set up"
    );
}

#[test]
fn the_permissions_follow_the_runtime() {
    let home = Home::new();
    let (now, clock) = support::hand_moved_clock();
    let (world, mut app) = at_page_with_clock(&home, SetupPage::Permissions, clock);
    let rows = |app: &Core| {
        let SetupBody::Permissions { permissions } = window(app).body else {
            panic!("the permissions step");
        };
        permissions.rows
    };
    {
        let mut world = world.borrow_mut();
        world.runtime.full_disk_access = FullDiskAccess::Missing;
        world.runtime.notifications = Notifications::NotAsked;
        world.notification_answer = Notifications::Asking;
    }
    app.dispatch(Action::Refresh).unwrap();
    let shown = rows(&app);
    assert_eq!(shown[0].title, "Full Disk Access");
    assert_eq!(
        shown[0].detail,
        "Lets commands reach Documents, Desktop, Downloads and iCloud Drive, including low-risk ones that run without asking you."
    );
    assert_eq!(shown[0].state, None);
    assert_eq!(
        shown[0].button.clone().unwrap().action,
        Action::OpenSystemSettings {
            pane: SettingsPane::FullDiskAccess
        }
    );
    assert_eq!(shown[1].title, "Notifications");
    let allow = shown[1].button.clone().unwrap();
    assert_eq!(allow.label, "Allow");
    // Allow asks in place; only Open System Settings leaves Overcoil.
    assert!(shown[0].opens_settings && !shown[1].opens_settings);
    app.dispatch(allow.action).unwrap();
    assert_eq!(world.borrow().notification_requests, 1);
    let shown = rows(&app);
    assert_eq!(shown[1].state.as_deref(), Some("Asking"));
    assert_eq!(shown[1].button, None);

    // macOS refused it at once: "Asking" keeps its second and its usual caption, a second press
    // asks nothing, and then the row says so and asks again.
    let usual = "How Overcoil tells you a run finished or something needs you.";
    world.borrow_mut().runtime.notifications = Notifications::Refused;
    for requests in [1, 2] {
        now.fetch_add(999, Ordering::SeqCst);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::AskingEnded).unwrap();
        app.dispatch(Action::RequestNotifications).unwrap();
        assert_eq!(world.borrow().notification_requests, requests);
        let shown = rows(&app);
        assert_eq!(shown[1].state.as_deref(), Some("Asking"));
        assert_eq!(shown[1].detail, usual);
        assert_eq!(shown[1].button, None);

        now.fetch_add(1, Ordering::SeqCst);
        app.dispatch(Action::AskingEnded).unwrap();
        let shown = rows(&app);
        assert_eq!(shown[1].state, None);
        assert_eq!(
            shown[1].detail,
            "macOS refused the request. Try again now, or later from the menu bar."
        );
        assert!(!shown[1].opens_settings);
        let again = shown[1].button.clone().unwrap();
        assert_eq!(again.label, "Try again");
        world.borrow_mut().notification_answer = Notifications::Refused;
        app.dispatch(again.action).unwrap();
    }
    now.fetch_add(1000, Ordering::SeqCst);

    {
        let mut world = world.borrow_mut();
        world.runtime.full_disk_access = FullDiskAccess::Granted;
        world.runtime.notifications = Notifications::Off;
    }
    app.dispatch(Action::Refresh).unwrap();
    let shown = rows(&app);
    assert_eq!(shown[0].state.as_deref(), Some("On"));
    assert_eq!(shown[0].tone, Tone::Success);
    assert_eq!(shown[0].button, None);
    assert_eq!(shown[1].state.as_deref(), Some("Off"));
    assert_eq!(shown[1].detail, usual);
    assert_eq!(
        shown[1].button.clone().unwrap().action,
        Action::OpenSystemSettings {
            pane: SettingsPane::Notifications
        }
    );
    no_straight_apostrophes(&app);
}

#[test]
fn the_timer_reads_the_notification_settings_again_only_while_the_permissions_step_shows() {
    let home = Home::new();
    let (world, mut app) = at_page(&home, SetupPage::Connect);
    // How each status since the last look asked for the helper's notification settings.
    let asked = |world: &Rc<RefCell<World>>| -> Vec<String> {
        let mut world = world.borrow_mut();
        let asked = world
            .calls_of(OperationName::RuntimeStatus)
            .iter()
            .map(|call| call.params["notifications"].as_str().unwrap().to_owned())
            .collect();
        world.calls.clear();
        asked
    };
    asked(&world);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(asked(&world), ["last_read"], "nothing shows them");

    // The step reads them as it opens, and the timer reads them again while it shows.
    app.dispatch(Action::SetupForward).unwrap();
    assert_eq!(window(&app).page, SetupPage::Permissions);
    assert_eq!(asked(&world), ["read"]);
    world.borrow_mut().runtime.notifications = Notifications::Authorized;
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(asked(&world), ["read"]);
    let SetupBody::Permissions { permissions } = window(&app).body else {
        panic!("the permissions step");
    };
    assert_eq!(permissions.rows[1].state.as_deref(), Some("On"));

    // Past the step the timer takes them as last read. A refresh the app makes otherwise, as
    // after the person's decisions, reads them once, and the pending reads it ends with take
    // that read as the last.
    app.dispatch(Action::SetupForward).unwrap();
    asked(&world);
    app.dispatch(Action::RefreshPending).unwrap();
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(asked(&world), ["last_read", "read", "last_read"]);
}

#[test]
fn the_last_step_runs_the_example_only_while_it_needs_no_approval() {
    let home = Home::new();
    let (world, mut app) = at_page(&home, SetupPage::Ready);
    {
        let mut world = world.borrow_mut();
        let (entry, _) = world.command_mut();
        entry.core.name = Some("print-message".to_owned());
        entry.core.needs_approval = Some(true);
        world.clients = Some(vec![enrolled("codex", ClientKind::Mcp)]);
    }
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::SetupBack).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    let ready = |app: &Core| {
        let SetupBody::Ready { ready } = window(app).body else {
            panic!("the last step");
        };
        ready
    };
    let shown = ready(&app);
    assert_eq!(shown.heading.title, "You\u{2019}re set");
    assert_eq!(shown.example, None, "a card that would claim no approval");
    assert_eq!(shown.then_label.as_deref(), Some("Then"));
    assert_eq!(
        shown
            .ideas
            .iter()
            .map(|idea| idea.text.as_str())
            .collect::<Vec<_>>(),
        ["Tell Codex: \u{201c}Save what we just did as an Overcoil command.\u{201d}"]
    );
    assert_eq!(
        app.dispatch(Action::TrySetupExample),
        Err(ActionError::ExampleNotReady)
    );

    world.borrow_mut().command_mut().0.core.needs_approval = Some(false);
    app.dispatch(Action::Refresh).unwrap();
    let card = ready(&app).example.unwrap();
    assert_eq!(
        card.line,
        "Runs as soon as you press it. It needs no approval."
    );
    assert_eq!(card.try_it.label, "Try it");
    assert!(!card.try_it.touch_id);
    assert_eq!(app.state().result_window, None);
    app.dispatch(card.try_it.action).unwrap();
    assert_eq!(world.borrow().calls_of(OperationName::RunRequest).len(), 1);
    // Its result opens at once, in the result window, for the run Try it requested.
    let requested: overcoil_protocol::ops::RunRequestResult =
        world.borrow().examples.result(OperationName::RunRequest);
    let opened = app.state().result_window.clone().unwrap();
    assert_eq!(opened.run_id, requested.run_id);
    assert_eq!(opened.window_title, "Result");

    // Finish closes setup; the menu bar icon is the app then.
    let finish = window(&app).footer.unwrap().forward;
    assert_eq!(finish.label, "Finish");
    app.dispatch(finish.action).unwrap();
    assert_eq!(app.state().setup, None);
}

#[test]
fn each_settings_line_goes_out_alone_with_no_presence() {
    let home = Home::new();
    let world = shared();
    let mut app = core_in(&world, &home);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::SetAppearance {
        appearance: AppearanceChoice::Dark,
    })
    .unwrap();
    app.dispatch(Action::SetAskEachTime { on: true }).unwrap();
    assert_eq!(
        world.borrow().settings_sets,
        [
            SettingChange::Appearance(Appearance::Dark),
            SettingChange::AskEachTime(true)
        ]
    );
    assert!(world.borrow().challenges.is_empty());
    assert!(app.state().effects.is_empty(), "no Touch ID is asked");

    // A file the runtime can't change is left as it was, and the runtime's sentence says why.
    let message = "The settings file isn\u{2019}t YAML Overcoil reads, so it was left as it was.";
    world.borrow_mut().channel_refusal = Some(refusal("settings_file_unwritable", message));
    assert!(
        app.dispatch(Action::SetAppearance {
            appearance: AppearanceChoice::Light
        })
        .is_err()
    );
    assert_eq!(app.state().notice.clone().unwrap().text, message);
}

/// Setup's pages as the design canvas draws them (the artboards "Setup Welcome", "Setup Command
/// Folder", "Setup Connect", "Setup Permissions", "Setup Review" and "Setup Ready" on the pages "Engine app" and
/// "Engine app (dark)"), each recorded for `make snapshots`, which draws it in light and dark
/// beside its artboard. Each sample also says what the shell reads of it, so a state the shell
/// can't draw fails here.
#[cfg(test)]
mod canvas {
    use super::*;
    use overcoil_app::core::SetupIdeaIcon;

    #[test]
    fn welcome() {
        let home = Home::new();
        let (_world, app) = first_run(&home);
        let shown = window(&app);
        assert!(matches!(shown.body, SetupBody::Welcome { .. }));
        assert_eq!(shown.footer, None, "Get started is the welcome's own");
        support::record_screen("engine-setup-welcome", &app);
    }

    #[test]
    fn command_folder() {
        let home = Home::new();
        let (_world, mut app) = first_run(&home);
        app.dispatch(Action::SetupGetStarted).unwrap();
        let shown = window(&app);
        assert_eq!(shown.stepper, [true, false, false, false]);
        let SetupBody::Folder { folder } = shown.body else {
            panic!("the folder step");
        };
        assert_eq!(folder.name, "Overcoil");
        assert_eq!(folder.path, "~/Overcoil");
        assert_eq!(folder.state.as_deref(), Some("\u{b7} new folder"));
        assert!(folder.change.is_some());
        assert!(folder.example.unwrap().checked);
        assert!(folder.auto_update.unwrap().checked);
        let low_risk = folder.low_risk.unwrap();
        assert!(low_risk.checked);
        assert_eq!(low_risk.title, "Run low-risk commands without asking");
        assert_eq!(
            low_risk.line,
            "The default for everyone, even when a command uses your saved secrets or protected \
             folders. High-risk commands always ask. Whoever writes a command sets its risk, and \
             Overcoil doesn\u{2019}t check it."
        );
        assert_eq!(
            low_risk.note.as_deref(),
            Some(
                "Turn it off if other people can edit this folder. They could add a command that \
                 uses your secrets, and Overcoil wouldn\u{2019}t ask you."
            )
        );
        let forward = shown.footer.unwrap().forward;
        assert_eq!(forward.label, "Continue");
        assert!(!forward.touch_id && forward.enabled);
        support::record_screen("engine-setup-folder", &app);
    }

    /// The choices the canvas's "Setup Connect" and "Setup Review" artboards show: Claude Code
    /// chosen, Codex not on this Mac, Raycast and Stream Deck not chosen, and Claude Code in
    /// iTerm as the agent.
    fn choosing(home: &Home) -> (Rc<RefCell<World>>, Core) {
        let (world, mut app) = first_run(home);
        world
            .borrow_mut()
            .runtime
            .settings
            .connections
            .install_missing_hosts = true;
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::SetupGetStarted).unwrap();
        app.dispatch(Action::SetupForward).unwrap();
        app.dispatch(Action::AgentsDetected {
            found: vec![AgentHost::ClaudeCode],
        })
        .unwrap();
        let terminal = FixTarget {
            host: AgentHost::ClaudeCode,
            open_in: OpenIn::Terminal,
        };
        app.dispatch(Action::FixTargetsFound {
            targets: vec![
                terminal,
                FixTarget {
                    host: AgentHost::ClaudeCode,
                    open_in: OpenIn::App,
                },
            ],
            terminal: Some(TerminalApp::Iterm),
        })
        .unwrap();
        app.dispatch(Action::StreamDeckChecked {
            found: StreamDeckFound {
                app_installed: true,
                plugin_version: None,
            },
        })
        .unwrap();
        app.dispatch(Action::ChooseSetupTool {
            tool: SetupTool::ClaudeCode,
        })
        .unwrap();
        (world, app)
    }

    #[test]
    fn connect() {
        let home = Home::new();
        let (_world, app) = choosing(&home);
        let SetupBody::Connect { connect } = window(&app).body else {
            panic!("the connect step");
        };
        assert_eq!(
            connect.heading.line,
            "Choose what to connect. One Touch ID at the end connects them all."
        );
        let shown: Vec<(&str, &str, Option<&str>, bool)> = connect
            .cards
            .iter()
            .map(|card| {
                (
                    card.name.as_str(),
                    card.status.as_str(),
                    card.button.as_ref().map(|button| button.label.as_str()),
                    card.unchoose.is_some(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("Claude Code", "Connects when you finish", None, true),
                ("Codex", "Not on this Mac", Some("Install"), false),
                ("Raycast", "Not connected", Some("Connect"), false),
                ("Stream Deck", "Not connected", Some("Connect"), false),
            ]
        );
        assert!(
            connect
                .cards
                .iter()
                .filter_map(|card| card.button.as_ref())
                .all(|button| !button.touch_id),
            "no card asks for Touch ID"
        );
        assert_eq!(connect.notes.len(), 1);
        assert!(connect.agent_runs.on);
        let agent = connect.agent.unwrap();
        assert_eq!(agent.value, "Claude Code in iTerm");
        assert_eq!(
            agent.line,
            "Fixes and anything Overcoil hands an agent go here. It starts in iTerm, your default terminal."
        );
        assert_eq!(agent.options.len(), 2);
        support::record_screen("engine-setup-connect", &app);
    }

    #[test]
    fn review() {
        let home = Home::new();
        let (_world, mut app) = choosing(&home);
        app.dispatch(Action::SetupForward).unwrap();
        app.dispatch(Action::SetupForward).unwrap();
        let shown = window(&app);
        assert_eq!(shown.step_label.as_deref(), Some("Step 4 of 4"));
        let SetupBody::Review { review } = shown.body else {
            panic!("the review");
        };
        let rows: Vec<(&str, &str)> = review
            .rows
            .iter()
            .map(|row| (row.label.as_str(), row.values[0].text.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("Command folder", "~/Overcoil"),
                ("Example command", "Print a message"),
                ("Updates", "Keep Overcoil up to date"),
                ("Connect", "Claude Code"),
                ("Low-risk commands", "Run without asking"),
                ("Agents can start them", "Yes"),
                ("Your agent", "Claude Code in iTerm"),
            ]
        );
        assert_eq!(review.message, None);
        let footer = shown.footer.unwrap();
        assert_eq!(footer.back_label, "Back");
        assert_eq!(footer.forward.label, "Set up");
        assert!(footer.forward.touch_id && footer.forward.enabled);
        support::record_screen("engine-setup-review", &app);

        // The same steps with the choice to be asked.
        app.dispatch(Action::SetupBack).unwrap();
        app.dispatch(Action::SetupBack).unwrap();
        app.dispatch(Action::SetupBack).unwrap();
        app.dispatch(Action::ToggleSetupLowRisk).unwrap();
        for screen in ["folder", "connect", "permissions", "review"] {
            support::record_screen(&format!("engine-setup-{screen}-asking"), &app);
            if screen != "review" {
                app.dispatch(Action::SetupForward).unwrap();
            }
        }
    }

    /// Every tool connected, with Stream Deck's plugin not installed: each card says what its
    /// connection covers, and Stream Deck's offers Install plugin in its check's place.
    #[test]
    fn connect_connected() {
        let home = Home::new();
        let (world, mut app) = at_page(&home, SetupPage::Connect);
        world.borrow_mut().clients = Some(vec![
            enrolled("claude-code", ClientKind::Mcp),
            enrolled("codex", ClientKind::Mcp),
            enrolled("raycast", ClientKind::Raycast),
            enrolled("stream-deck", ClientKind::StreamDeck),
        ]);
        app.dispatch(Action::AgentsDetected {
            found: vec![AgentHost::ClaudeCode, AgentHost::Codex],
        })
        .unwrap();
        app.dispatch(Action::SetupBack).unwrap();
        app.dispatch(Action::SetupForward).unwrap();
        app.dispatch(Action::StreamDeckChecked {
            found: StreamDeckFound {
                app_installed: true,
                plugin_version: None,
            },
        })
        .unwrap();
        let SetupBody::Connect { connect } = window(&app).body else {
            panic!("the connect step");
        };
        let shown: Vec<(&str, &str, bool)> = connect
            .cards
            .iter()
            .map(|card| (card.name.as_str(), card.status.as_str(), card.connected))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "Claude Code",
                    "Connected \u{b7} Claude app and Terminal",
                    true
                ),
                ("Codex", "Connected \u{b7} ChatGPT app and Terminal", true),
                ("Raycast", "Connected", true),
                ("Stream Deck", "Connected \u{b7} no plugin", true),
            ]
        );
        assert_eq!(
            connect.cards[3]
                .button
                .as_ref()
                .map(|button| button.label.as_str()),
            Some("Install plugin")
        );
        support::record_screen("engine-setup-connect-connected", &app);
    }

    /// Setup Connect with Raycast connected: Raycast's folder below the cards, its path under the
    /// sample home written with `~`, above the restart note.
    #[test]
    fn connect_with_raycast() {
        let world = shared();
        let roots = {
            let mut held = world.borrow_mut();
            held.clients = Some(vec![
                enrolled("claude-code", ClientKind::Mcp),
                enrolled("raycast", ClientKind::Raycast),
            ]);
            held.runtime.settings.agent.agent = Some(AgentName::ClaudeCode);
            held.runtime.settings.agent.open_in = AgentOpenIn::Terminal;
            std::mem::take(&mut held.roots)
        };
        let mut app = support::core_at_home(&world);
        app.dispatch(Action::Refresh).unwrap();
        world.borrow_mut().roots = roots;
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::SetupGetStarted).unwrap();
        while window(&app).page != SetupPage::Connect {
            app.dispatch(Action::SetupForward).unwrap();
        }
        app.dispatch(Action::AgentsDetected {
            found: vec![AgentHost::ClaudeCode],
        })
        .unwrap();
        let SetupBody::Connect { connect } = window(&app).body else {
            panic!("the connect step");
        };
        assert!(
            connect
                .cards
                .iter()
                .any(|card| card.name == "Raycast" && card.connected)
        );
        let folder = connect.raycast_folder.expect("Raycast's folder");
        assert_eq!(
            folder.path,
            "~/Library/Application Support/Overcoil/exports/raycast"
        );
        support::record_screen("engine-setup-connect-raycast", &app);
    }

    #[test]
    fn permissions() {
        let home = Home::new();
        let (world, mut app) = at_page(&home, SetupPage::Permissions);
        {
            let mut world = world.borrow_mut();
            world.runtime.full_disk_access = FullDiskAccess::Missing;
            world.runtime.notifications = Notifications::Authorized;
        }
        app.dispatch(Action::Refresh).unwrap();
        let SetupBody::Permissions { permissions } = window(&app).body else {
            panic!("the permissions step");
        };
        assert_eq!(permissions.rows[0].state, None);
        assert_eq!(
            permissions.rows[0].button.clone().unwrap().label,
            "Open System Settings"
        );
        assert_eq!(permissions.rows[1].state.as_deref(), Some("On"));
        assert_eq!(permissions.rows[1].tone, Tone::Success);
        assert_eq!(permissions.rows[1].button, None);
        // Only the button that opens System Settings leaves Overcoil.
        assert!(permissions.rows[0].opens_settings);
        assert!(!permissions.rows[1].opens_settings);
        support::record_screen("engine-setup-permissions", &app);

        world.borrow_mut().runtime.notifications = Notifications::Refused;
        app.dispatch(Action::Refresh).unwrap();
        support::record_screen("engine-setup-permissions-refused", &app);
        // Continue works as before.
        app.dispatch(Action::SetupForward).unwrap();
        assert_ne!(window(&app).page, SetupPage::Permissions);
    }

    #[test]
    fn ready() {
        let home = Home::new();
        let (world, mut app) = at_page(&home, SetupPage::Ready);
        {
            let mut world = world.borrow_mut();
            let (entry, show) = world.command_mut();
            entry.core.name = Some("print-message".to_owned());
            entry.core.needs_approval = Some(false);
            if let Some(authored) = entry.authored.as_mut() {
                authored.title = "Print a message".to_owned();
            }
            if let Some(authored) = show.authored.as_mut() {
                authored.title = "Print a message".to_owned();
            }
            world.clients = Some(vec![
                enrolled("claude-code", ClientKind::Mcp),
                enrolled("raycast", ClientKind::Raycast),
                enrolled("stream-deck", ClientKind::StreamDeck),
            ]);
        }
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::SetupBack).unwrap();
        app.dispatch(Action::SetupForward).unwrap();
        let SetupBody::Ready { ready } = window(&app).body else {
            panic!("the last step");
        };
        assert_eq!(ready.example.unwrap().title, "Print a message");
        assert_eq!(
            ready.ideas.iter().map(|idea| idea.icon).collect::<Vec<_>>(),
            [
                SetupIdeaIcon::Agent,
                SetupIdeaIcon::Raycast,
                SetupIdeaIcon::StreamDeck
            ]
        );
        support::record_screen("engine-setup-ready", &app);
    }
}

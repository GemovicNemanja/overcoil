//! Connecting an agent host in one press against the fake runtime and approval channel, with the
//! host's credential file written to a disposable support directory (`spec/protocol/principals.md`,
//! connecting an agent host in the app; decision 0023): each card says where its host stands;
//! Connect has the shell configure the host, begins the host's enrollment, writes its credential
//! file and approves exactly that enrollment with presence, granting the whole `mcp` set and every
//! registered folder; a host that isn't on this Mac is installed first and connected in the same
//! press; whatever isn't approved is withdrawn; a request begun elsewhere is never approved here;
//! and the key reaches no state, notice or recorded call but the one begin that carries it. Below
//! them, detection over a fake disk and the installer over fake processes.

use crate::support;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use overcoil_app::client::{Paths, load_credential};
use overcoil_app::core::{
    Action, ActionError, AgentConfiguration, AgentHost, AppWindow, Decision, Effect, EnrollClient,
    InstallFailure, InstallOutcome, InstallPhase, PresenceResult, RejectClient, SetupBody,
    SetupPage, Tone, strings,
};
use overcoil_app::hosts::{self, HostFiles};
use overcoil_app::installer::{self, AgentInstaller, Official, ProcessInstaller};
use overcoil_protocol::capabilities;
use overcoil_protocol::credential::CREDENTIAL_VERSION;
use overcoil_protocol::decisions::PendingEnrollment;
use overcoil_protocol::ops::{ClientEntry, ClientKind, EnrollmentState};
use overcoil_protocol::presence::PresenceMethod;
use support::{CHALLENGE, Core, World, core_in, refusal, shared};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// A short-lived login home with the support directory inside it, mode 0700 as the runtime
    /// makes it, named apart from every other module's temporary directories.
    pub struct Home(pub PathBuf);

    impl Home {
        pub fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "oc-agents-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(
                root.join("home")
                    .join("Library")
                    .join("Application Support"),
            )
            .unwrap();
            let home = Self(root);
            fs::DirBuilder::new()
                .mode(0o700)
                .create(home.support())
                .unwrap();
            home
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

        pub fn credential(&self, name: &str) -> PathBuf {
            Paths::new(self.support()).credential(name)
        }

        pub fn uid(&self) -> u32 {
            fs::metadata(self.support()).unwrap().uid()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A world whose runtime lists no client, its first folder "personal" at `~/commands`, and
    /// the core over `home` on setup's connect step.
    pub fn opened(home: &Home) -> (Rc<RefCell<World>>, Core) {
        let world = shared();
        {
            let mut world = world.borrow_mut();
            world.clients = Some(Vec::new());
            world.roots[0].name = "personal".to_owned();
            world.roots[0].path = home.home().join("commands").to_string_lossy().into_owned();
        }
        let app = on_connect(&world, home);
        (world, app)
    }

    /// The core over `home` on setup's connect step, with `world`'s folders. Setup opens by
    /// itself while no folder is registered; the folders then come back, as its folder step
    /// would register them.
    pub fn on_connect(world: &Rc<RefCell<World>>, home: &Home) -> Core {
        let roots = std::mem::take(&mut world.borrow_mut().roots);
        let mut app = core_in(world, &home.support());
        app.dispatch(Action::Refresh).unwrap();
        world.borrow_mut().roots = roots;
        app.dispatch(Action::Refresh).unwrap();
        to_connect(&mut app);
        app
    }

    /// Moves the open setup window on to its connect step.
    pub fn to_connect(app: &mut Core) {
        if app.state().setup.as_ref().map(|setup| setup.page) == Some(SetupPage::Welcome) {
            app.dispatch(Action::SetupGetStarted).unwrap();
        }
        while app.state().setup.as_ref().map(|setup| setup.page) != Some(SetupPage::Connect) {
            app.dispatch(Action::SetupForward).unwrap();
        }
    }

    /// A host's card on setup's connect step, as the tests read it.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Card {
        pub status: String,
        pub tone: Tone,
        pub detail: Option<String>,
        pub progress: Option<u32>,
        pub button: Option<(String, Action)>,
        pub connected: bool,
    }

    /// The host's card on setup's connect step.
    pub fn card(app: &Core, host: AgentHost) -> Card {
        let setup = app.state().setup.clone().expect("setup is open");
        let SetupBody::Connect { connect } = setup.body else {
            panic!("setup's connect step");
        };
        let shown = connect
            .cards
            .into_iter()
            .find(|card| card.name == strings::agent_host_label(host))
            .expect("the host's card");
        Card {
            status: shown.status,
            tone: shown.tone,
            detail: shown.detail,
            progress: shown.progress,
            button: shown.button.map(|button| (button.label, button.action)),
            connected: shown.connected,
        }
    }

    /// The card's button, as its label and action.
    pub fn button(card: &Card) -> Option<(String, Action)> {
        card.button.clone()
    }

    pub fn presence() -> PresenceResult {
        PresenceResult {
            method: PresenceMethod::Biometry,
            authenticated_at: "2026-09-15T08:31:00.000Z".to_owned(),
        }
    }

    /// The host's enrolled client, as `client.list` would list it after the decision.
    pub fn host_client(name: &str, principal_id: &str, roots: Vec<String>) -> ClientEntry {
        ClientEntry {
            principal_id: principal_id.to_owned(),
            name: name.to_owned(),
            kind: ClientKind::Mcp,
            display_name: name.to_owned(),
            state: EnrollmentState::Enrolled,
            capabilities: capabilities::proposed(ClientKind::Mcp).unwrap(),
            capability_grants: Vec::new(),
            writable_roots: roots,
            created_at: "2026-09-15T08:31:00.000Z".to_owned(),
            last_seen_at: None,
            claimed_info: serde_json::Map::new(),
        }
    }

    /// A waiting request a host's session began itself, as `overcoil mcp` started by hand does.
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

    pub fn enrollments(world: &Rc<RefCell<World>>) -> Vec<EnrollClient> {
        world
            .borrow()
            .decisions
            .iter()
            .filter_map(|(decision, _)| match decision {
                Decision::EnrollClient(enroll) => Some(enroll.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn rejections(world: &Rc<RefCell<World>>) -> Vec<RejectClient> {
        world
            .borrow()
            .decisions
            .iter()
            .filter_map(|(decision, _)| match decision {
                Decision::RejectClient(reject) => Some(reject.clone()),
                _ => None,
            })
            .collect()
    }

    /// Asserts that the key appears nowhere a person, a shell or a log could read it: the state
    /// in both forms, every protocol call, and every decision and challenge the channel carried.
    pub fn key_absent(app: &Core, world: &Rc<RefCell<World>>, key: &str) {
        assert!(
            !app.state_json().unwrap().contains(key),
            "the state holds the key"
        );
        assert!(
            !format!("{:?}", app.state()).contains(key),
            "the state's debug form holds the key"
        );
        let world = world.borrow();
        assert!(
            !world
                .calls
                .iter()
                .any(|call| serde_json::Value::Object(call.params.clone())
                    .to_string()
                    .contains(key)),
            "a protocol call carried the key"
        );
        assert!(
            !format!("{:?} {:?}", world.decisions, world.challenges).contains(key),
            "a decision carried the key"
        );
    }

    /// Asserts that words a person reads name no tool, exit status, signal or raw output.
    pub fn plain_words(text: &str) {
        for internal in [
            "curl",
            "exit status",
            "status ",
            "signal",
            "/bin/",
            "bash",
            " sh ",
            "os error",
            "stderr",
            "stdout",
            "unavailable:",
            "line 1",
            "column",
        ] {
            assert!(!text.contains(internal), "{internal:?} in {text:?}");
        }
    }

    /// Connect, and the shell's answer that the server is in the host's configuration.
    pub fn connect(app: &mut Core, host: AgentHost) {
        app.dispatch(Action::ConnectAgent { host }).unwrap();
        assert_eq!(app.state().effects, vec![Effect::ConfigureAgent { host }]);
        app.dispatch(Action::AgentConfigured {
            host,
            configuration: AgentConfiguration::Added {
                file: "/Users/someone/.claude.json".to_owned(),
            },
        })
        .unwrap();
    }

    /// A disk detection reads, whose files a fake installer can add to.
    #[derive(Default)]
    pub struct FakeFiles {
        pub files: RefCell<BTreeSet<PathBuf>>,
        pub executables: RefCell<BTreeSet<PathBuf>>,
        pub texts: BTreeMap<PathBuf, String>,
        pub folders: BTreeMap<PathBuf, Vec<PathBuf>>,
    }

    impl HostFiles for FakeFiles {
        fn is_file(&self, path: &Path) -> bool {
            self.files.borrow().contains(path) || self.executables.borrow().contains(path)
        }

        fn is_executable(&self, path: &Path) -> bool {
            self.executables.borrow().contains(path)
        }

        fn read(&self, path: &Path) -> Option<String> {
            self.texts.get(path).cloned()
        }

        fn entries(&self, path: &Path) -> Vec<PathBuf> {
            self.folders.get(path).cloned().unwrap_or_default()
        }
    }

    /// An installer that reports `phases`, then puts `creates` on the fake disk and answers
    /// `result`.
    pub struct FakeInstaller<'a> {
        pub files: &'a FakeFiles,
        pub phases: Vec<InstallPhase>,
        pub creates: Option<PathBuf>,
        pub result: Result<(), InstallFailure>,
    }

    impl AgentInstaller for FakeInstaller<'_> {
        fn install(
            &self,
            _host: AgentHost,
            _home: &Path,
            progress: &mut dyn FnMut(InstallPhase),
        ) -> Result<(), InstallFailure> {
            for phase in &self.phases {
                progress(*phase);
            }
            if let Some(created) = &self.creates {
                self.files.executables.borrow_mut().insert(created.clone());
            }
            self.result
        }
    }

    /// A folder of stand-ins for the installer's processes: a `curl` that records its arguments
    /// and prints `script`, or exits with `curl_status`.
    pub struct Stand {
        pub root: PathBuf,
    }

    impl Stand {
        pub fn new(script: &str, curl_status: i32) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "oc-agents-installer-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("home")).unwrap();
            fs::write(root.join("script.sh"), script).unwrap();
            let curl = format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{args}'\nif [ {curl_status} -ne 0 ]; then exit {curl_status}; fi\ncat '{script}'\n",
                args = root.join("args").display(),
                script = root.join("script.sh").display(),
            );
            overcoil_fixtures::executable::write(&root.join("curl"), &curl, 0o755).unwrap();
            Self { root }
        }

        pub fn home(&self) -> PathBuf {
            self.root.join("home")
        }

        pub fn installer(&self) -> ProcessInstaller {
            ProcessInstaller {
                curl: self.root.join("curl"),
                official: stand_in,
                download_bound: Duration::from_secs(600),
                install_bound: Duration::from_secs(600),
                passed: vec![("LANG".to_owned(), "en_US.UTF-8".to_owned())],
                starter: overcoil_app::programs::Disclaimed::shared(),
            }
        }

        pub fn args(&self) -> Vec<String> {
            fs::read_to_string(self.root.join("args"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    impl Drop for Stand {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// The stand-in vendor: a script at an address no test reaches, run by `sh`, with a variable
    /// of its own.
    pub fn stand_in(_host: AgentHost) -> Official {
        Official {
            url: "https://installer.invalid/install.sh",
            shell: "/bin/sh",
            env: &[("OVERCOIL_STAND_IN_VENDOR", "1")],
        }
    }

    /// Runs the installer over the stand-ins, collecting the phases it reports.
    pub fn run(
        installer: &ProcessInstaller,
        home: &Path,
    ) -> (Result<(), InstallFailure>, Vec<InstallPhase>) {
        let mut phases = Vec::new();
        let result = installer.install(AgentHost::Codex, home, &mut |phase| phases.push(phase));
        (result, phases)
    }
}

use helpers::*;

// The cards.

#[test]
fn connect_configures_begins_and_approves_with_presence_exactly_its_enrollment() {
    let home = Home::new();
    let (world, mut app) = opened(&home);
    let root_ids: Vec<String> = world
        .borrow()
        .roots
        .iter()
        .map(|root| root.root_id.clone())
        .collect();
    assert!(!root_ids.is_empty());

    // Connect asks the shell to configure the host first; until it answers, nothing is begun.
    app.dispatch(Action::ConnectAgent {
        host: AgentHost::ClaudeCode,
    })
    .unwrap();
    assert_eq!(
        app.state().effects,
        vec![Effect::ConfigureAgent {
            host: AgentHost::ClaudeCode
        }]
    );
    let connecting = card(&app, AgentHost::ClaudeCode);
    assert_eq!(connecting.status, strings::AGENT_CONNECTING);
    assert_eq!(connecting.button, None);
    assert!(world.borrow().begun.is_empty());
    // A second press while the first is under way is refused.
    assert_eq!(
        app.dispatch(Action::ConnectAgent {
            host: AgentHost::ClaudeCode
        }),
        Err(ActionError::AgentConnectionNotOffered)
    );

    // The server is in the file: the app begins the host's enrollment as an MCP client under the
    // name its server selects, writes the credential file and asks for presence.
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::ClaudeCode,
        configuration: AgentConfiguration::Added {
            file: "/Users/someone/.claude.json".to_owned(),
        },
    })
    .unwrap();
    let begun = world.borrow().begun[0].clone();
    assert_eq!(world.borrow().begun.len(), 1);
    assert_eq!(begun.name, "claude-code");
    assert_eq!(begun.kind, ClientKind::Mcp);
    assert_eq!(begun.display_name, "Claude Code");
    assert!(begun.claimed_info.is_empty());
    let key = begun.key.clone();
    let ours = world
        .borrow()
        .pending_enrollments
        .iter()
        .find(|request| request.name == "claude-code")
        .cloned()
        .unwrap();
    let file = home.credential("claude-code");
    assert_eq!(
        fs::symlink_metadata(file.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        fs::symlink_metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let written = load_credential(&file, home.uid()).unwrap();
    assert_eq!(written.overcoil_credential, CREDENTIAL_VERSION);
    assert_eq!(written.name, "claude-code");
    assert_eq!(written.principal_id, ours.principal_id);
    assert_eq!(written.enrollment_id, ours.enrollment_id);
    assert!(written.key == key, "the file holds the key that was sent");
    // The decision is fixed now: the whole mcp set, every registered folder, the server's name.
    let expected = EnrollClient {
        enrollment_id: ours.enrollment_id.clone(),
        name: "claude-code".to_owned(),
        capabilities: capabilities::proposed(ClientKind::Mcp).unwrap(),
        writable_roots: root_ids,
        // Setup's switch is on until the person turns it off.
        grants: vec![overcoil_protocol::ops::Capability::RunsWithoutApproval],
    };
    assert_eq!(
        world.borrow().challenges,
        vec![Decision::EnrollClient(expected.clone())]
    );
    assert_eq!(
        app.state().effects,
        vec![Effect::AuthenticatePresence {
            reason: strings::agent_presence_reason(strings::AGENT_CLAUDE_CODE),
            token: support::ask(&app),
            // The fake challenge expires a minute after the clock's instant.
            seconds: 60,
            password: true,
        }]
    );
    let token = support::ask(&app);
    let waiting = card(&app, AgentHost::ClaudeCode);
    assert_eq!(waiting.status, strings::PRESENCE_WAITING);
    assert_eq!(waiting.status, "Waiting for Touch ID");
    assert_eq!(waiting.button, None);
    assert!(
        enrollments(&world).is_empty(),
        "nothing is approved before presence"
    );
    key_absent(&app, &world, &key);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        card(&app, AgentHost::ClaudeCode).status,
        strings::PRESENCE_WAITING
    );

    // The person's presence approves that request, with the assertion, and nothing else.
    world.borrow_mut().clients = Some(vec![host_client(
        "claude-code",
        &ours.principal_id,
        expected.writable_roots.clone(),
    )]);
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token,
    })
    .unwrap();
    let (decision, assertion) = world.borrow().decisions[0].clone();
    assert_eq!(decision, Decision::EnrollClient(expected));
    assert_eq!(assertion.unwrap().challenge, CHALLENGE);
    assert!(rejections(&world).is_empty());
    key_absent(&app, &world, &key);
    // The card is connected, and the note under the cards says open sessions need a restart.
    let connected = card(&app, AgentHost::ClaudeCode);
    assert!(connected.connected);
    assert_eq!(connected.status, strings::ONBOARD_CLAUDE_CONNECTED);
    assert_eq!(connected.tone, Tone::Success);
    assert_eq!(connected.button, None);
    let SetupBody::Connect { connect } = app.state().setup.clone().unwrap().body else {
        panic!("setup's connect step");
    };
    assert_eq!(
        connect.notes,
        [strings::onboard_restart_note(AgentHost::ClaudeCode)]
    );
    // The credential file stays for the host's server to authenticate with.
    assert!(file.exists());
}

/// With no folder registered, setup's card only chooses the host (`tests/it/setup.rs`), and
/// the Connections window's Connect connects it with no folder writable.
#[test]
fn with_no_folder_the_host_connects_without_one() {
    let home = Home::new();
    let (world, mut app) = opened(&home);
    world.borrow_mut().roots.clear();
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::from(
        overcoil_app::core::WindowAction::OpenConnectionsWindow,
    ))
    .unwrap();
    app.dispatch(Action::from(
        overcoil_app::core::WindowAction::ConnectionsConnectAgent {
            host: AgentHost::Codex,
        },
    ))
    .unwrap();
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::Codex,
        configuration: AgentConfiguration::Added {
            file: "/Users/someone/.codex/config.toml".to_owned(),
        },
    })
    .unwrap();
    let challenged = world.borrow().challenges[0].clone();
    let Decision::EnrollClient(decision) = challenged else {
        panic!("the challenge binds the enrollment");
    };
    assert!(decision.writable_roots.is_empty());
    assert_eq!(world.borrow().begun.len(), 1);
    let ours = world.borrow().pending_enrollments[0].clone();
    world.borrow_mut().clients = Some(vec![host_client("codex", &ours.principal_id, Vec::new())]);
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(card(&app, AgentHost::Codex).connected);
}

#[test]
fn a_cancelled_or_failed_presence_withdraws_the_request_and_deletes_the_file() {
    let home = Home::new();
    let (world, mut app) = opened(&home);
    connect(&mut app, AgentHost::ClaudeCode);
    let first = world.borrow().pending_enrollments[0].clone();
    assert!(home.credential("claude-code").exists());

    // Cancelled: the request is rejected, the file deleted, and the card is as before.
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();
    assert_eq!(
        rejections(&world),
        vec![RejectClient {
            enrollment_id: first.enrollment_id.clone(),
            note: None,
        }]
    );
    assert!(enrollments(&world).is_empty());
    assert!(!home.credential("claude-code").exists());
    let card_now = card(&app, AgentHost::ClaudeCode);
    assert_eq!(card_now.status, strings::CLIENT_NOT_CONNECTED);
    assert_eq!(
        button(&card_now),
        Some((
            strings::CONNECT.to_owned(),
            Action::ConnectAgent {
                host: AgentHost::ClaudeCode
            }
        ))
    );

    // Failed: the same withdrawal, and the card says why with Try again.
    connect(&mut app, AgentHost::ClaudeCode);
    let second = world
        .borrow()
        .pending_enrollments
        .iter()
        .find(|request| request.name == "claude-code")
        .cloned()
        .unwrap();
    assert_ne!(second.enrollment_id, first.enrollment_id);
    app.dispatch(Action::PresenceFailed {
        token: support::ask(&app),
    })
    .unwrap();
    assert_eq!(rejections(&world).len(), 2);
    assert_eq!(rejections(&world)[1].enrollment_id, second.enrollment_id);
    assert!(!home.credential("claude-code").exists());
    let failed = card(&app, AgentHost::ClaudeCode);
    assert_eq!(failed.status, "Couldn\u{2019}t connect Claude Code");
    assert_eq!(failed.tone, Tone::Failure);
    assert_eq!(failed.detail.as_deref(), Some(strings::PRESENCE_FAILED));
    assert_eq!(
        button(&failed),
        Some((
            strings::TRY_AGAIN.to_owned(),
            Action::ConnectAgent {
                host: AgentHost::ClaudeCode
            }
        ))
    );
    // A late answer for the withdrawn request sends nothing.
    assert_eq!(
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        }),
        Err(ActionError::NoPresenceAsked)
    );
    assert!(enrollments(&world).is_empty());
}

#[test]
fn a_refused_decision_withdraws_the_file_and_says_why() {
    let home = Home::new();
    let (world, mut app) = opened(&home);
    connect(&mut app, AgentHost::Codex);
    // The request expired while the dialog was up: the runtime lists it no more.
    world.borrow_mut().pending_enrollments.clear();
    world.borrow_mut().channel_refusal = Some(refusal(
        "enrollment_expired",
        "The request expired before it was approved.",
    ));
    assert!(
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .is_err()
    );
    assert!(enrollments(&world).is_empty());
    assert!(!home.credential("codex").exists());
    let failed = card(&app, AgentHost::Codex);
    assert_eq!(failed.status, "Couldn\u{2019}t connect Codex");
    assert_eq!(
        failed.detail.as_deref(),
        Some("The request expired before it was approved.")
    );
}

/// The enrollment a card's Connect begins is the app's own (`spec/protocol/principals.md`,
/// connecting an agent host in the app): while its Touch ID dialog is up, through the timer's
/// reads, once connected, and after a cancel whose withdrawal the runtime refused, which leaves it
/// waiting until it expires, it is no Needs you row or page, opens no decision window and badges
/// no menu bar icon. A request the host's own session began is a Needs you page.
#[test]
fn a_cards_own_enrollment_is_never_a_needs_you_request() {
    let home = Home::new();
    let (world, mut app) = opened(&home);
    #[track_caller]
    fn nothing_waits(app: &Core, what: &str) {
        assert!(support::waiting(app).is_empty(), "{what}: a Needs you row");
        assert_eq!(
            app.state().decision_window,
            None,
            "{what}: a decision window"
        );
        assert!(
            !app.state()
                .menu
                .as_ref()
                .is_some_and(|menu| menu.icon.needs_you),
            "{what}: the menu bar icon's badge"
        );
    }

    connect(&mut app, AgentHost::Codex);
    assert_eq!(
        world.borrow().pending_enrollments.len(),
        1,
        "the press's enrollment waits"
    );
    let token = support::ask(&app);
    assert_ne!(token, 0, "the press asks for Touch ID");
    nothing_waits(&app, "the dialog up");
    app.dispatch(Action::RefreshPending).unwrap();
    nothing_waits(&app, "the timer's read");
    app.dispatch(Action::Refresh).unwrap();
    nothing_waits(&app, "a read again");
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token,
    })
    .unwrap();
    assert_eq!(enrollments(&world).len(), 1, "the touch connects it");
    nothing_waits(&app, "connected");

    connect(&mut app, AgentHost::ClaudeCode);
    world.borrow_mut().channel_refusal = Some(refusal("unavailable", "Overcoil isn't running."));
    app.dispatch(Action::PresenceCancelled {
        token: support::ask(&app),
    })
    .unwrap();
    world.borrow_mut().channel_refusal = None;
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(
        world
            .borrow()
            .pending_enrollments
            .iter()
            .any(|request| request.name == "claude-code"),
        "the withdrawal didn't reach the runtime"
    );
    nothing_waits(&app, "withdrawn");

    let home = Home::new();
    let world = shared();
    world.borrow_mut().clients = Some(Vec::new());
    let other = request_elsewhere("codex");
    world.borrow_mut().pending_enrollments.push(other.clone());
    let app = on_connect(&world, &home);
    assert_eq!(
        support::waiting(&app)
            .into_iter()
            .map(|row| row.page)
            .collect::<Vec<_>>(),
        [overcoil_app::core::DecisionPage::Connect {
            enrollment_id: other.enrollment_id
        }]
    );
    assert!(
        app.state()
            .menu
            .as_ref()
            .is_some_and(|menu| menu.icon.needs_you)
    );
}

#[test]
fn a_request_begun_elsewhere_is_never_approved_and_can_be_rejected() {
    let home = Home::new();
    let world = shared();
    world.borrow_mut().clients = Some(Vec::new());
    let other = request_elsewhere("claude-code");
    world.borrow_mut().pending_enrollments.push(other.clone());
    let mut app = on_connect(&world, &home);

    // Setup draws no request pane: the card says the request holds the name and offers to
    // reject it, never to approve it.
    let held = card(&app, AgentHost::ClaudeCode);
    assert_eq!(held.status, "Another Claude Code request is waiting");
    assert_eq!(
        held.detail,
        Some(strings::agent_request_elsewhere_detail(
            strings::AGENT_CLAUDE_CODE
        ))
    );
    assert_eq!(
        button(&held),
        Some((
            strings::AGENT_REJECT_REQUEST.to_owned(),
            Action::RejectEnrollment {
                enrollment_id: other.enrollment_id.clone()
            }
        ))
    );
    assert_eq!(
        app.dispatch(Action::ConnectAgent {
            host: AgentHost::ClaudeCode
        }),
        Err(ActionError::AgentConnectionNotOffered)
    );
    assert!(world.borrow().begun.is_empty());
    assert!(world.borrow().challenges.is_empty());
    // It waits on its own page in the decision window, where the person decides it.
    assert!(support::waiting(&app).iter().any(|row| matches!(
        &row.page,
        overcoil_app::core::DecisionPage::Connect { enrollment_id } if *enrollment_id == other.enrollment_id
    )));

    // Rejecting it from the card frees the name, and Connect is offered again.
    app.dispatch(button(&held).unwrap().1).unwrap();
    assert_eq!(
        rejections(&world),
        vec![RejectClient {
            enrollment_id: other.enrollment_id,
            note: None,
        }]
    );
    assert_eq!(
        card(&app, AgentHost::ClaudeCode).status,
        strings::CLIENT_NOT_CONNECTED
    );
}

#[test]
fn a_request_begun_while_configuring_refuses_the_begin_and_the_card_says_so() {
    let home = Home::new();
    let (world, mut app) = opened(&home);
    app.dispatch(Action::ConnectAgent {
        host: AgentHost::Codex,
    })
    .unwrap();
    // A session of Codex asks by itself before the app begins.
    world
        .borrow_mut()
        .pending_enrollments
        .push(request_elsewhere("codex"));
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::Codex,
        configuration: AgentConfiguration::AlreadyPresent {
            file: "/Users/someone/.codex/config.toml".to_owned(),
        },
    })
    .unwrap();
    // The begin was refused with already_exists: nothing written, nothing asked.
    assert_eq!(world.borrow().begun.len(), 1);
    assert!(world.borrow().challenges.is_empty());
    assert!(!home.credential("codex").exists());
    assert!(
        !app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::AuthenticatePresence { .. }))
    );
    let held = card(&app, AgentHost::Codex);
    assert_eq!(
        held.status,
        strings::agent_request_elsewhere(strings::AGENT_CODEX)
    );
}

#[test]
fn a_configuration_that_cant_be_edited_ends_the_press_with_why() {
    let home = Home::new();
    let (world, mut app) = opened(&home);
    app.dispatch(Action::ConnectAgent {
        host: AgentHost::Codex,
    })
    .unwrap();
    let file = home.home().join(".codex").join("config.toml");
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::Codex,
        configuration: AgentConfiguration::Failed {
            file: file.to_string_lossy().into_owned(),
            message: "the file is not valid JSON: expected value at line 1 column 1".to_owned(),
        },
    })
    .unwrap();
    assert!(world.borrow().begun.is_empty());
    let failed = card(&app, AgentHost::Codex);
    assert_eq!(
        failed.status,
        strings::agent_connect_failed(strings::AGENT_CODEX)
    );
    assert_eq!(failed.tone, Tone::Failure);
    // The file, written from the home folder, and nothing of the parser's own text.
    assert_eq!(
        failed.detail.as_deref(),
        Some(
            "Overcoil couldn\u{2019}t add itself to ~/.codex/config.toml safely, so it left the file as it was."
        )
    );
    plain_words(failed.detail.as_deref().unwrap());
    assert!(!app.state_json().unwrap().contains("line 1 column 1"));
    assert_eq!(
        button(&failed).map(|(_, action)| action),
        Some(Action::ConnectAgent {
            host: AgentHost::Codex
        })
    );
    // The other card keeps its own state.
    assert_eq!(
        card(&app, AgentHost::ClaudeCode).status,
        strings::CLIENT_NOT_CONNECTED
    );
}

/// While the settings file keeps Overcoil from installing agents, as the runtime reports it in
/// force, a missing host's card says so and offers no install, and a press installs nothing; once
/// the runtime reports it allowed again, the card offers it as before.
#[test]
fn a_missing_host_is_installed_only_while_the_settings_allow_it() {
    let home = Home::new();
    let (world, mut app) = opened(&home);
    world
        .borrow_mut()
        .runtime
        .settings
        .connections
        .install_missing_hosts = false;
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::AgentsDetected { found: Vec::new() })
        .unwrap();
    let missing = card(&app, AgentHost::Codex);
    assert_eq!(missing.status, strings::ONBOARD_NOT_ON_MAC);
    assert_eq!(missing.button, None);
    assert_eq!(
        missing.detail,
        Some(strings::agent_install_off(strings::AGENT_CODEX))
    );
    plain_words(missing.detail.as_deref().unwrap());
    assert_eq!(
        app.dispatch(Action::InstallAgent {
            host: AgentHost::Codex,
        }),
        Err(ActionError::AgentConnectionNotOffered)
    );
    assert!(app.state().effects.is_empty(), "nothing is installed");

    world
        .borrow_mut()
        .runtime
        .settings
        .connections
        .install_missing_hosts = true;
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(
        button(&card(&app, AgentHost::Codex)).map(|(_, action)| action),
        Some(Action::InstallAgent {
            host: AgentHost::Codex
        })
    );
}

#[test]
fn install_runs_the_official_installer_and_goes_straight_on_to_connect() {
    let home = Home::new();
    let (world, mut app) = opened(&home);
    app.dispatch(Action::AgentsDetected { found: Vec::new() })
        .unwrap();
    app.dispatch(Action::InstallAgent {
        host: AgentHost::Codex,
    })
    .unwrap();
    assert_eq!(
        app.state().effects,
        vec![Effect::InstallAgent {
            host: AgentHost::Codex
        }]
    );
    let installing = card(&app, AgentHost::Codex);
    assert_eq!(installing.status, "Installing Codex");
    assert_eq!(installing.progress, Some(15));
    assert_eq!(installing.button, None);

    // Each phase moves the bar on, and each line the script prints a little more, up to a
    // ceiling below the check.
    for (phase, percent) in [
        (InstallPhase::Installing { lines: 0 }, 45),
        (InstallPhase::Installing { lines: 2 }, 55),
        (InstallPhase::Installing { lines: 400 }, 85),
        (InstallPhase::Checking, 90),
    ] {
        app.dispatch(Action::AgentInstallProgress {
            host: AgentHost::Codex,
            phase,
        })
        .unwrap();
        assert!(app.state().effects.is_empty());
        assert_eq!(card(&app, AgentHost::Codex).progress, Some(percent));
        assert_eq!(card(&app, AgentHost::Codex).status, "Installing Codex");
    }

    // Installed and found: the same press goes on to configure, begin and ask for presence.
    app.dispatch(Action::AgentInstalled {
        host: AgentHost::Codex,
        outcome: InstallOutcome::Installed,
    })
    .unwrap();
    assert_eq!(
        app.state().effects,
        vec![Effect::ConfigureAgent {
            host: AgentHost::Codex
        }]
    );
    assert_eq!(
        card(&app, AgentHost::Codex).status,
        strings::AGENT_CONNECTING
    );
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::Codex,
        configuration: AgentConfiguration::Added {
            file: "/Users/someone/.codex/config.toml".to_owned(),
        },
    })
    .unwrap();
    assert_eq!(world.borrow().begun[0].name, "codex");
    assert_eq!(
        app.state().effects,
        vec![Effect::AuthenticatePresence {
            reason: strings::agent_presence_reason(strings::AGENT_CODEX),
            token: support::ask(&app),
            // The fake challenge expires a minute after the clock's instant.
            seconds: 60,
            password: true,
        }]
    );
    assert_eq!(
        card(&app, AgentHost::Codex).status,
        strings::PRESENCE_WAITING
    );
    assert!(home.credential("codex").exists());
}

#[test]
fn a_failed_install_says_why_in_one_sentence_and_offers_try_again() {
    let home = Home::new();
    let (world, mut app) = opened(&home);
    app.dispatch(Action::AgentsDetected { found: Vec::new() })
        .unwrap();
    for (failure, reason) in [
        (
            InstallFailure::NotStarted,
            strings::INSTALL_NOT_STARTED.to_owned(),
        ),
        (
            InstallFailure::Download { status: 6 },
            "The installer couldn\u{2019}t be downloaded. Check the internet connection and try again.".to_owned(),
        ),
        (
            InstallFailure::Installer { status: 137 },
            "The installer stopped before it finished.".to_owned(),
        ),
        (InstallFailure::TimedOut, strings::INSTALL_TIMED_OUT.to_owned()),
        (
            InstallFailure::NotFound,
            "The installer finished, but Claude Code still isn\u{2019}t where Overcoil looks for it."
                .to_owned(),
        ),
        (
            InstallFailure::Unsupported,
            strings::INSTALL_UNSUPPORTED.to_owned(),
        ),
    ] {
        app.dispatch(Action::InstallAgent {
            host: AgentHost::ClaudeCode,
        })
        .unwrap();
        app.dispatch(Action::AgentInstalled {
            host: AgentHost::ClaudeCode,
            outcome: InstallOutcome::Failed { failure },
        })
        .unwrap();
        assert!(app.state().effects.is_empty(), "{failure:?} goes no further");
        let failed = card(&app, AgentHost::ClaudeCode);
        assert_eq!(failed.status, "Couldn\u{2019}t install Claude Code");
        assert_eq!(failed.tone, Tone::Failure);
        assert_eq!(failed.detail, Some(reason), "{failure:?}");
        plain_words(failed.detail.as_deref().unwrap());
        assert!(
            !app.state_json().unwrap().contains("137"),
            "no exit status in the state"
        );
        assert_eq!(failed.progress, None);
        assert_eq!(
            button(&failed),
            Some((
                strings::TRY_AGAIN.to_owned(),
                Action::InstallAgent {
                    host: AgentHost::ClaudeCode
                }
            ))
        );
    }
    assert!(world.borrow().begun.is_empty());
}

#[test]
fn a_press_under_way_refuses_another_and_answers_nothing_waits_for_change_nothing() {
    let home = Home::new();
    let (world, mut app) = opened(&home);
    // Answers with no press under way change nothing.
    app.dispatch(Action::AgentInstalled {
        host: AgentHost::Codex,
        outcome: InstallOutcome::Installed,
    })
    .unwrap();
    app.dispatch(Action::AgentInstallProgress {
        host: AgentHost::Codex,
        phase: InstallPhase::Checking,
    })
    .unwrap();
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::Codex,
        configuration: AgentConfiguration::Added {
            file: "/Users/someone/.codex/config.toml".to_owned(),
        },
    })
    .unwrap();
    assert!(app.state().effects.is_empty());
    assert!(world.borrow().begun.is_empty());
    assert_eq!(
        card(&app, AgentHost::Codex).status,
        strings::CLIENT_NOT_CONNECTED
    );

    // While the installer runs, neither another install nor Connect is taken.
    app.dispatch(Action::InstallAgent {
        host: AgentHost::Codex,
    })
    .unwrap();
    for action in [
        Action::InstallAgent {
            host: AgentHost::Codex,
        },
        Action::ConnectAgent {
            host: AgentHost::Codex,
        },
    ] {
        assert_eq!(
            app.dispatch(action),
            Err(ActionError::AgentConnectionNotOffered)
        );
    }
    // The configuration's answer while the installer runs begins nothing.
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::Codex,
        configuration: AgentConfiguration::Added {
            file: "/Users/someone/.codex/config.toml".to_owned(),
        },
    })
    .unwrap();
    assert!(world.borrow().begun.is_empty());
    // A connected host offers nothing to press.
    world.borrow_mut().clients = Some(vec![host_client(
        "claude-code",
        "prn_01j8x3m0a2b4c6d8e0f2g4h6c2",
        Vec::new(),
    )]);
    app.dispatch(Action::SetupBack).unwrap();
    app.dispatch(Action::SetupForward).unwrap();
    assert_eq!(card(&app, AgentHost::ClaudeCode).button, None);
    assert_eq!(
        app.dispatch(Action::ConnectAgent {
            host: AgentHost::ClaudeCode
        }),
        Err(ActionError::AgentConnectionNotOffered)
    );
    // With setup closed, a card's press is refused.
    app.dispatch(Action::CloseSetup).unwrap();
    assert_eq!(
        app.dispatch(Action::ConnectAgent {
            host: AgentHost::Codex
        }),
        Err(ActionError::NoSetupOpen)
    );
}

// Detection.

#[test]
fn detection_finds_a_host_by_its_configuration_or_its_executable_where_it_is_installed() {
    let home = PathBuf::from("/Users/someone");
    let nothing = FakeFiles::default();
    assert!(hosts::detect_all(&nothing, &home).is_empty());

    // Its own configuration file is enough.
    let configured = FakeFiles::default();
    configured
        .files
        .borrow_mut()
        .insert(home.join(".codex/config.toml"));
    assert_eq!(
        hosts::detect_all(&configured, &home),
        vec![AgentHost::Codex]
    );

    // Each usual install location of each executable, and only an executable file there.
    for (host, path) in [
        (AgentHost::ClaudeCode, home.join(".local/bin/claude")),
        (AgentHost::ClaudeCode, home.join(".claude/local/claude")),
        (
            AgentHost::ClaudeCode,
            PathBuf::from("/opt/homebrew/bin/claude"),
        ),
        (
            AgentHost::ClaudeCode,
            PathBuf::from("/usr/local/bin/claude"),
        ),
        (AgentHost::Codex, home.join(".local/bin/codex")),
        (AgentHost::Codex, PathBuf::from("/opt/homebrew/bin/codex")),
        (AgentHost::Codex, PathBuf::from("/usr/local/bin/codex")),
    ] {
        let files = FakeFiles::default();
        files.executables.borrow_mut().insert(path.clone());
        assert_eq!(hosts::detect_all(&files, &home), vec![host], "{path:?}");
        let plain = FakeFiles::default();
        plain.files.borrow_mut().insert(path.clone());
        assert!(
            hosts::detect_all(&plain, &home).is_empty(),
            "{path:?} not executable"
        );
    }
    // Claude Code's older local folder is Claude Code's alone.
    let files = FakeFiles::default();
    files
        .executables
        .borrow_mut()
        .insert(home.join(".claude/local/codex"));
    assert!(hosts::detect_all(&files, &home).is_empty());
}

#[test]
fn detection_reads_npms_global_folder_without_running_npm() {
    let home = PathBuf::from("/Users/someone");
    for (npmrc, bin) in [
        ("prefix=~/.npm-global\n", home.join(".npm-global/bin/codex")),
        (
            "color=false\nprefix = \"$HOME/npm\"\n",
            home.join("npm/bin/codex"),
        ),
        ("prefix=${HOME}/n\n", home.join("n/bin/codex")),
        ("prefix=/opt/npm\n", PathBuf::from("/opt/npm/bin/codex")),
    ] {
        let mut files = FakeFiles::default();
        files.texts.insert(home.join(".npmrc"), npmrc.to_owned());
        files.executables.borrow_mut().insert(bin.clone());
        assert_eq!(
            hosts::detect_all(&files, &home),
            vec![AgentHost::Codex],
            "{npmrc}"
        );
    }
    // A relative prefix names no folder.
    let mut files = FakeFiles::default();
    files
        .texts
        .insert(home.join(".npmrc"), "prefix=npm\n".to_owned());
    files
        .executables
        .borrow_mut()
        .insert(PathBuf::from("npm/bin/codex"));
    assert!(hosts::detect_all(&files, &home).is_empty());
    // Each Node version nvm keeps.
    let mut files = FakeFiles::default();
    let versions = home.join(".nvm/versions/node");
    files.folders.insert(
        versions.clone(),
        vec![versions.join("v20.11.0"), versions.join("v22.3.0")],
    );
    files
        .executables
        .borrow_mut()
        .insert(versions.join("v22.3.0/bin/claude"));
    assert_eq!(
        hosts::detect_all(&files, &home),
        vec![AgentHost::ClaudeCode]
    );
}

/// The folders the Node version managers and Bun and pnpm put global commands in are looked in
/// too, so Connect never installs a second copy of a host the person has.
#[test]
fn detection_reads_the_node_version_managers_folders() {
    let home = PathBuf::from("/Users/someone");
    for path in [
        home.join(".volta/bin/codex"),
        home.join(".local/share/mise/shims/codex"),
        home.join(".asdf/shims/codex"),
        home.join(".bun/bin/codex"),
        home.join("Library/pnpm/codex"),
    ] {
        let files = FakeFiles::default();
        files.executables.borrow_mut().insert(path.clone());
        assert_eq!(
            hosts::detect_all(&files, &home),
            vec![AgentHost::Codex],
            "{path:?}"
        );
    }
    // Each Node version fnm keeps, under either of its base folders.
    for base in [
        home.join(".local/share/fnm"),
        home.join("Library/Application Support/fnm"),
    ] {
        let mut files = FakeFiles::default();
        let versions = base.join("node-versions");
        files.folders.insert(
            versions.clone(),
            vec![versions.join("v20.11.0"), versions.join("v22.3.0")],
        );
        files
            .executables
            .borrow_mut()
            .insert(versions.join("v20.11.0/installation/bin/claude"));
        assert_eq!(
            hosts::detect_all(&files, &home),
            vec![AgentHost::ClaudeCode],
            "{base:?}"
        );
    }
}

// The installer.

#[test]
fn installing_looks_for_the_host_again_once_the_installer_ends() {
    let home = PathBuf::from("/Users/someone");
    let installed = home.join(".local/bin/claude");
    for (result, creates, outcome) in [
        (Ok(()), Some(installed.clone()), InstallOutcome::Installed),
        (
            Ok(()),
            None,
            InstallOutcome::Failed {
                failure: InstallFailure::NotFound,
            },
        ),
        (
            Err(InstallFailure::Installer { status: 2 }),
            None,
            InstallOutcome::Failed {
                failure: InstallFailure::Installer { status: 2 },
            },
        ),
    ] {
        let files = FakeFiles::default();
        let fake = FakeInstaller {
            files: &files,
            phases: vec![
                InstallPhase::Downloading,
                InstallPhase::Installing { lines: 1 },
            ],
            creates,
            result,
        };
        let mut phases = Vec::new();
        let answer = installer::install_and_detect(
            &fake,
            &files,
            &home,
            AgentHost::ClaudeCode,
            &mut |phase| phases.push(phase),
        );
        assert_eq!(answer, outcome);
        let mut expected = vec![
            InstallPhase::Downloading,
            InstallPhase::Installing { lines: 1 },
        ];
        if result.is_ok() {
            expected.push(InstallPhase::Checking);
        }
        assert_eq!(phases, expected);
    }
}

#[test]
fn the_official_installers_are_the_vendors_documented_ones() {
    let claude = installer::official(AgentHost::ClaudeCode);
    assert_eq!(claude.url, "https://claude.ai/install.sh");
    assert_eq!(claude.shell, "/bin/bash");
    assert!(claude.env.is_empty());
    let codex = installer::official(AgentHost::Codex);
    assert_eq!(codex.url, "https://chatgpt.com/codex/install.sh");
    assert_eq!(codex.shell, "/bin/sh");
    // Told not to ask whether to start Codex or remove another install of it.
    assert_eq!(codex.env, &[("CODEX_NON_INTERACTIVE", "1")]);
    let system = ProcessInstaller::system();
    assert_eq!(system.curl, PathBuf::from(installer::CURL));
    assert_eq!(system.install_bound, installer::TIME_BOUND);
}

#[test]
fn the_installer_fetches_over_https_only_and_runs_the_script_in_a_short_environment() {
    let stand = Stand::new(
        "echo one\necho two >&2\necho three\nenv > \"$HOME/env\"\nexit 0\n",
        0,
    );
    let (result, phases) = run(&stand.installer(), &stand.home());
    assert_eq!(result, Ok(()));
    assert_eq!(phases.first(), Some(&InstallPhase::Downloading));
    assert_eq!(phases.get(1), Some(&InstallPhase::Installing { lines: 0 }));
    assert_eq!(phases.last(), Some(&InstallPhase::Installing { lines: 3 }));
    // The downloader is told to read no configuration file of its own, which it must hear first,
    // to fail on an error, follow redirects and refuse anything but HTTPS for the address and
    // every redirect.
    let args = stand.args();
    assert_eq!(args.first().map(String::as_str), Some("--disable"));
    for pair in [["--proto", "=https"], ["--proto-redir", "=https"]] {
        assert!(
            args.windows(2).any(|window| window == pair),
            "{pair:?} in {args:?}"
        );
    }
    assert!(args.contains(&"--fail".to_owned()));
    assert!(args.contains(&"--location".to_owned()));
    assert_eq!(
        args.last().map(String::as_str),
        Some("https://installer.invalid/install.sh")
    );
    // The script ran as the person in their home with the system's PATH, the vendor's own
    // variable and what was passed through, and nothing else of this process's.
    let env = fs::read_to_string(stand.home().join("env")).unwrap();
    let home = stand.home();
    for line in [
        format!("HOME={}", home.display()),
        "PATH=/usr/bin:/bin:/usr/sbin:/sbin".to_owned(),
        "OVERCOIL_STAND_IN_VENDOR=1".to_owned(),
        "LANG=en_US.UTF-8".to_owned(),
    ] {
        assert!(env.lines().any(|seen| seen == line), "{line} in {env}");
    }
    assert!(
        !env.lines().any(|line| line.starts_with("CARGO")),
        "the test process's variables stay out: {env}"
    );
}

#[test]
fn a_failed_download_runs_no_script_and_a_failed_script_says_its_status() {
    let stand = Stand::new("touch \"$HOME/ran\"\n", 22);
    let (result, phases) = run(&stand.installer(), &stand.home());
    assert_eq!(result, Err(InstallFailure::Download { status: 22 }));
    assert_eq!(phases, vec![InstallPhase::Downloading]);
    assert!(!stand.home().join("ran").exists());

    let empty = Stand::new("", 0);
    assert_eq!(
        run(&empty.installer(), &empty.home()).0,
        Err(InstallFailure::Download { status: 0 })
    );

    let failing = Stand::new("echo trying\nexit 3\n", 0);
    assert_eq!(
        run(&failing.installer(), &failing.home()).0,
        Err(InstallFailure::Installer { status: 3 })
    );

    let mut missing = failing.installer();
    missing.curl = failing.root.join("no-curl-here");
    assert_eq!(
        run(&missing, &failing.home()).0,
        Err(InstallFailure::NotStarted)
    );
}

#[test]
fn an_installer_past_its_bound_is_stopped() {
    // A bound the first look already passes: the script is still running then, so it is
    // stopped, whatever the machine's speed.
    let stand = Stand::new("sleep 30\n", 0);
    let mut bounded = stand.installer();
    bounded.install_bound = Duration::ZERO;
    let (result, _) = run(&bounded, &stand.home());
    assert_eq!(result, Err(InstallFailure::TimedOut));
}

// The states the shell's offscreen snapshots draw.

#[test]
fn an_unreachable_runtime_says_so_in_plain_words() {
    let home = Home::new();
    let (world, mut app) = opened(&home);
    app.dispatch(Action::ConnectAgent {
        host: AgentHost::ClaudeCode,
    })
    .unwrap();
    world.borrow_mut().transport_down = true;
    app.dispatch(Action::AgentConfigured {
        host: AgentHost::ClaudeCode,
        configuration: AgentConfiguration::Added {
            file: "/Users/someone/.claude.json".to_owned(),
        },
    })
    .unwrap();
    let failed = card(&app, AgentHost::ClaudeCode);
    assert_eq!(failed.status, "Couldn\u{2019}t connect Claude Code");
    assert_eq!(
        failed.detail.as_deref(),
        Some(strings::AGENT_RUNTIME_UNREACHABLE)
    );
    plain_words(failed.detail.as_deref().unwrap());
    assert!(!app.state_json().unwrap().contains("connection refused"));
    assert!(!home.credential("claude-code").exists());
}

/// Setup's switch "Let agents run low-risk commands" (`spec/design/core-screens.md`, step 2 of
/// 4): on until the person turns it off, read when an agent host's Connect is pressed, and
/// granted by that press's one Touch ID as `runs.without_approval` beside the enrollment.
#[test]
fn the_agent_runs_switch_is_on_until_turned_off_and_its_connect_grants_it() {
    use overcoil_protocol::ops::Capability;
    let home = Home::new();
    let (world, mut app) = opened(&home);
    let switch = |app: &Core| {
        let Some(SetupBody::Connect { connect }) =
            app.state().setup.clone().map(|setup| setup.body)
        else {
            panic!("setup's connect step");
        };
        connect.agent_runs
    };
    let on = switch(&app);
    assert!(on.on && on.enabled);
    assert_eq!(on.title, "Let agents run low-risk commands");
    assert_eq!(
        on.detail,
        "Lets Claude Code and Codex run your low-risk commands without asking you, including ones \
         that use your saved secrets or protected folders. They run outside the agent\u{2019}s own \
         sandbox."
    );
    assert_eq!(on.toggle, Action::SetAgentRuns { on: false });

    connect(&mut app, AgentHost::Codex);
    let Decision::EnrollClient(decision) = world.borrow().challenges[0].clone() else {
        panic!("the challenge binds the enrollment");
    };
    assert_eq!(decision.grants, [Capability::RunsWithoutApproval]);
    // Turning it off changes nothing already pressed, and the next press grants nothing.
    app.dispatch(Action::SetAgentRuns { on: false }).unwrap();
    assert!(!switch(&app).on);
    connect(&mut app, AgentHost::ClaudeCode);
    let Some(Decision::EnrollClient(decision)) = world.borrow().challenges.last().cloned() else {
        panic!("the challenge binds the enrollment");
    };
    assert_eq!(decision.name, "claude-code");
    assert!(decision.grants.is_empty());
}

/// The Touch ID dialog took the keyboard from setup, whose card asked for it, so setup comes
/// forward again however the dialog answered.
#[test]
fn a_hosts_card_brings_setup_forward_again_whatever_the_dialog_answered() {
    let raised = |app: &Core| -> Vec<AppWindow> {
        app.state()
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::RaiseWindow { window } => Some(*window),
                _ => None,
            })
            .collect()
    };
    let home = Home::new();
    let (world, mut app) = opened(&home);
    for host in [AgentHost::ClaudeCode, AgentHost::Codex] {
        connect(&mut app, host);
        app.dispatch(Action::PresenceCancelled {
            token: support::ask(&app),
        })
        .unwrap();
        assert_eq!(raised(&app), [AppWindow::Setup]);
        connect(&mut app, host);
        app.dispatch(Action::PresenceFailed {
            token: support::ask(&app),
        })
        .unwrap();
        assert_eq!(raised(&app), [AppWindow::Setup]);
    }
    connect(&mut app, AgentHost::Codex);
    let ours = world
        .borrow()
        .pending_enrollments
        .iter()
        .find(|request| request.name == "codex")
        .cloned()
        .unwrap();
    world.borrow_mut().clients = Some(vec![host_client("codex", &ours.principal_id, Vec::new())]);
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    assert!(card(&app, AgentHost::Codex).connected);
    assert_eq!(raised(&app), [AppWindow::Setup]);
}

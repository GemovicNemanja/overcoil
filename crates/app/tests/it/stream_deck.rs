//! Connecting Stream Deck from setup against the fake runtime and approval channel, with the
//! credential file written to a disposable support directory (`spec/export/stream-deck.md`,
//! connecting and installing): the card shows only while the Stream Deck app is on this Mac; its
//! Connect begins the plugin's enrollment, writes its credential file and opens the decision
//! window's Connect page, which approves exactly that enrollment with presence and then opens the
//! bundle's installer when Stream Deck needs it; the plugin's own request is approved by its code,
//! never by the card; and below that, what the app reads of Stream Deck's files.

use crate::support;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use overcoil_app::client::{Paths, load_credential};
use overcoil_app::core::{
    Action, ActionError, Decision, DecisionBody, DecisionPage, Effect, PresenceResult, SetupBody,
    SetupIdeaIcon, SetupPage, SetupToolCardView, StreamDeckFound, bundled_stream_deck_version,
};
use overcoil_app::hosts::HostFiles;
use overcoil_app::stream_deck;
use overcoil_protocol::decisions::PendingEnrollment;
use overcoil_protocol::ops::{Capability, ClientKind};
use overcoil_protocol::presence::PresenceMethod;
use support::{Core, World, core_in, shared};

#[cfg(test)]
mod helpers {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// A short-lived support directory, mode 0700 as the runtime makes it, named apart from every
    /// other module's.
    pub struct Support(pub PathBuf);

    impl Support {
        pub fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "ocsd{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }

        pub fn credential(&self) -> PathBuf {
            Paths::new(&self.0).credential("stream-deck")
        }

        pub fn uid(&self) -> u32 {
            fs::metadata(&self.0).unwrap().uid()
        }
    }

    impl Drop for Support {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A core at setup's connect step, with `client.list` answered.
    pub fn at_connect(world: &Rc<RefCell<World>>, support: &Path) -> Core {
        let roots = {
            let mut held = world.borrow_mut();
            held.clients = Some(Vec::new());
            std::mem::take(&mut held.roots)
        };
        let mut app = core_in(world, support);
        app.dispatch(Action::Refresh).unwrap();
        world.borrow_mut().roots = roots;
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::SetupGetStarted).unwrap();
        while app.state().setup.as_ref().map(|setup| setup.page) != Some(SetupPage::Connect) {
            app.dispatch(Action::SetupForward).unwrap();
        }
        app
    }

    pub fn checked(app: &mut Core, app_installed: bool, plugin_version: Option<String>) {
        app.dispatch(Action::StreamDeckChecked {
            found: StreamDeckFound {
                app_installed,
                plugin_version,
            },
        })
        .unwrap();
    }

    pub fn card(app: &Core) -> Option<SetupToolCardView> {
        let setup = app.state().setup.clone()?;
        let SetupBody::Connect { connect } = setup.body else {
            panic!("setup is at its connect step");
        };
        connect
            .cards
            .into_iter()
            .find(|card| card.name == "Stream Deck")
    }

    pub fn presence(app: &Core) -> Action {
        Action::ConfirmPresence {
            presence: PresenceResult {
                method: PresenceMethod::Biometry,
                authenticated_at: "2026-09-15T08:00:30.000Z".to_owned(),
            },
            token: support::ask(app),
        }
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
            proposed_capabilities: overcoil_protocol::capabilities::proposed(
                ClientKind::StreamDeck,
            )
            .unwrap(),
            begun_at: "2026-09-15T08:00:00.000Z".to_owned(),
            expires_at: "2026-09-15T08:10:00.000Z".to_owned(),
        }
    }

    /// Files a test lays out, read as detection reads the disk.
    #[derive(Default)]
    pub struct Files(pub BTreeMap<PathBuf, String>);

    impl HostFiles for Files {
        fn is_file(&self, path: &Path) -> bool {
            self.0.contains_key(path)
        }
        fn is_executable(&self, _path: &Path) -> bool {
            false
        }
        fn read(&self, path: &Path) -> Option<String> {
            self.0.get(path).cloned()
        }
        fn entries(&self, _path: &Path) -> Vec<PathBuf> {
            Vec::new()
        }
    }
}

use helpers::*;

/// The connect step asks what Stream Deck holds, and shows Stream Deck's card only while its app
/// is on this Mac: Not connected, with Connect and its Touch ID mark.
#[test]
fn the_card_shows_only_while_the_stream_deck_app_is_installed() {
    let support = Support::new();
    let world = shared();
    let mut app = at_connect(&world, &support.0);
    assert!(app.state().effects.contains(&Effect::CheckStreamDeck));
    assert_eq!(card(&app), None, "no card before the shell looks");
    checked(&mut app, false, None);
    assert_eq!(card(&app), None, "no card without the Stream Deck app");
    checked(&mut app, true, None);
    let shown = card(&app).expect("Stream Deck's card");
    assert_eq!(shown.status, "Not connected");
    assert!(!shown.connected);
    assert_eq!(shown.detail, None);
    let button = shown.button.expect("Connect");
    assert_eq!(button.label, "Connect");
    assert!(button.touch_id);
    assert_eq!(button.action, Action::ConnectSetupStreamDeck);
}

/// Connect begins exactly one `stream_deck` enrollment and writes its credential file; its Connect
/// page shows no pairing code, since the app began it, and approves it with presence; once
/// approved the installer opens for a missing plugin, the card offers it again, and with the
/// bundle's plugin the card says Connected and setup's last step suggests a key.
#[test]
fn connecting_approves_the_enrollment_it_began_and_opens_the_installer() {
    let support = Support::new();
    let world = shared();
    let mut app = at_connect(&world, &support.0);
    checked(&mut app, true, None);

    app.dispatch(Action::ConnectSetupStreamDeck).unwrap();
    let begun = world.borrow().begun.clone();
    assert_eq!(begun.len(), 1);
    assert_eq!(
        (
            begun[0].kind,
            begun[0].name.as_str(),
            begun[0].display_name.as_str()
        ),
        (ClientKind::StreamDeck, "stream-deck", "Stream Deck")
    );
    let stored = load_credential(&support.credential(), support.uid()).unwrap();
    assert_eq!(
        stored.key, begun[0].key,
        "the file holds the key the begin carried"
    );
    assert!(
        !app.state_json().unwrap().contains(&begun[0].key),
        "the state holds the key"
    );
    let request = world.borrow().pending_enrollments[0].clone();
    let page = app
        .state()
        .decision_window
        .clone()
        .map(|window| window.page)
        .expect("its Connect page shows");
    assert_eq!(
        page.key,
        DecisionPage::Connect {
            enrollment_id: request.enrollment_id.clone()
        }
    );
    let DecisionBody::Connect { connect } = page.body else {
        panic!("a Connect page");
    };
    assert_eq!(connect.code, None, "the app began it, so no code is shown");
    assert_eq!(
        connect.line,
        "Once connected, commands with a Stream Deck button can be put on keys in the Stream Deck app.",
        "the plugin didn\u{2019}t ask, so the page says only what connecting gives"
    );
    assert_eq!(connect.can.len(), 3);
    assert_eq!(connect.cannot.len(), 2);
    assert!(
        connect.can.contains(
            &"Record which commands its keys name, so each needs your approval".to_owned()
        )
    );

    app.dispatch(Action::Decide).unwrap();
    app.dispatch(presence(&app)).unwrap();
    let approved: Vec<_> = world
        .borrow()
        .decisions
        .iter()
        .filter_map(|(decision, _)| match decision {
            Decision::EnrollClient(enroll) => Some(enroll.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(approved.len(), 1);
    assert_eq!(approved[0].enrollment_id, request.enrollment_id);
    assert_eq!(approved[0].name, "stream-deck");
    assert!(approved[0].capabilities.contains(&Capability::KeysRecord));
    assert!(approved[0].writable_roots.is_empty());
    assert!(
        app.state()
            .effects
            .contains(&Effect::OpenStreamDeckInstaller),
        "the installer opens once the connection is approved"
    );
    assert!(
        support.credential().exists(),
        "an approved request keeps its file"
    );

    app.dispatch(Action::Refresh).unwrap();
    assert!(
        !app.state()
            .effects
            .contains(&Effect::OpenStreamDeckInstaller),
        "the installer opens once"
    );
    let shown = card(&app).unwrap();
    assert_eq!(shown.status, "Connected \u{b7} no plugin");
    assert!(shown.connected);
    let button = shown.button.unwrap();
    assert_eq!(
        (button.label.as_str(), button.touch_id),
        ("Install plugin", false)
    );
    app.dispatch(button.action).unwrap();
    assert_eq!(app.state().effects, [Effect::OpenStreamDeckInstaller]);

    checked(&mut app, true, Some("0.4.4.0".to_owned()));
    let shown = card(&app).unwrap();
    assert_eq!(shown.status, "Connected \u{b7} old plugin");
    assert_eq!(shown.button.unwrap().label, "Update plugin");

    checked(&mut app, true, Some(bundled_stream_deck_version()));
    let shown = card(&app).unwrap();
    assert_eq!((shown.status.as_str(), shown.button), ("Connected", None));

    while app.state().setup.as_ref().map(|setup| setup.page) != Some(SetupPage::Ready) {
        app.dispatch(Action::SetupForward).unwrap();
    }
    let SetupBody::Ready { ready } = app.state().setup.clone().unwrap().body else {
        panic!("setup's last step");
    };
    assert!(
        ready
            .ideas
            .iter()
            .any(|idea| idea.icon == SetupIdeaIcon::StreamDeck
                && idea.text == "Put a command on a key in the Stream Deck app.")
    );
}

/// Once the app opened the installer, setup's step reads Stream Deck again on each refresh and as
/// its window becomes active, since the installer says nothing when the person installs the
/// plugin, and stops once Stream Deck holds the bundle's plugin; with the step left, it reads
/// nothing.
#[test]
fn the_card_follows_the_installer_it_opened() {
    let support = Support::new();
    let world = shared();
    let mut app = at_connect(&world, &support.0);
    checked(&mut app, true, None);
    app.dispatch(Action::ConnectSetupStreamDeck).unwrap();
    app.dispatch(Action::Decide).unwrap();
    app.dispatch(presence(&app)).unwrap();
    assert!(
        app.state()
            .effects
            .contains(&Effect::OpenStreamDeckInstaller)
    );
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(card(&app).unwrap().status, "Connected \u{b7} no plugin");

    // Before the person installs it, every refresh and every return to the window looks again.
    for action in [Action::RefreshPending, Action::RefreshFixTargets] {
        app.dispatch(action).unwrap();
        assert!(app.state().effects.contains(&Effect::CheckStreamDeck));
    }
    // Away from the step, nothing shows Stream Deck, so nothing is read.
    app.dispatch(Action::SetupForward).unwrap();
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(!app.state().effects.contains(&Effect::CheckStreamDeck));
    app.dispatch(Action::SetupBack).unwrap();

    // Installed, the card says so, and the step stops looking.
    checked(&mut app, true, Some(bundled_stream_deck_version()));
    let shown = card(&app).unwrap();
    assert_eq!((shown.status.as_str(), shown.button), ("Connected", None));
    for action in [Action::RefreshPending, Action::RefreshFixTargets] {
        app.dispatch(action).unwrap();
        assert!(!app.state().effects.contains(&Effect::CheckStreamDeck));
    }
}

/// A request the press began that is declined leaves no credential file and opens no installer.
#[test]
fn a_declined_request_leaves_nothing_behind() {
    let support = Support::new();
    let world = shared();
    let mut app = at_connect(&world, &support.0);
    checked(&mut app, true, None);
    app.dispatch(Action::ConnectSetupStreamDeck).unwrap();
    assert!(support.credential().exists());
    world.borrow_mut().pending_enrollments.clear();
    app.dispatch(Action::Refresh).unwrap();
    assert!(
        !support.credential().exists(),
        "the file goes with its request"
    );
    assert!(
        !app.state()
            .effects
            .contains(&Effect::OpenStreamDeckInstaller)
    );
    assert_eq!(card(&app).unwrap().status, "Not connected");
}

/// While the plugin's own request holds the name, the card says so, and Connect opens that
/// request's page, which shows its pairing code, instead of beginning another.
#[test]
fn the_plugins_own_request_is_approved_by_its_code() {
    let support = Support::new();
    let world = shared();
    world
        .borrow_mut()
        .pending_enrollments
        .push(plugins_request());
    let mut app = at_connect(&world, &support.0);
    checked(&mut app, true, None);
    let shown = card(&app).unwrap();
    assert_eq!(
        shown.detail.as_deref(),
        Some(
            "Stream Deck already asked to connect. Approve that request by its code, or decline it to connect here in one press."
        )
    );
    app.dispatch(Action::ConnectSetupStreamDeck).unwrap();
    assert!(world.borrow().begun.is_empty(), "nothing new is begun");
    assert!(!support.credential().exists());
    let page = app
        .state()
        .decision_window
        .clone()
        .map(|window| window.page)
        .unwrap();
    assert_eq!(
        page.key,
        DecisionPage::Connect {
            enrollment_id: plugins_request().enrollment_id
        }
    );
    let DecisionBody::Connect { connect } = page.body else {
        panic!("a Connect page");
    };
    assert_eq!(
        connect.code.map(|code| code.code).as_deref(),
        Some("7KQ2-M9XD")
    );
}

/// Connect is offered only at setup's connect step, with the Stream Deck app installed and the
/// plugin not connected.
#[test]
fn connect_is_refused_where_the_card_offers_none() {
    let support = Support::new();
    let world = shared();
    let mut app = at_connect(&world, &support.0);
    assert_eq!(
        app.dispatch(Action::ConnectSetupStreamDeck),
        Err(ActionError::StreamDeckConnectionNotOffered)
    );
    checked(&mut app, false, None);
    assert_eq!(
        app.dispatch(Action::ConnectSetupStreamDeck),
        Err(ActionError::StreamDeckConnectionNotOffered)
    );
    assert_eq!(
        app.dispatch(Action::InstallStreamDeckPlugin),
        Err(ActionError::StreamDeckInstallNotOffered)
    );
    assert!(world.borrow().begun.is_empty());
}

/// Detection reads the app's property list where the Mac installs apps and the installed
/// plugin's manifest version, and nothing else.
#[test]
fn detection_reads_the_app_and_the_plugins_manifest_version() {
    let home = Path::new("/Users/someone");
    let mut files = Files::default();
    assert_eq!(
        stream_deck::detect(&files, home),
        StreamDeckFound {
            app_installed: false,
            plugin_version: None
        }
    );
    files.0.insert(
        home.join("Applications/Elgato Stream Deck.app/Contents/Info.plist"),
        String::new(),
    );
    let manifest = home.join(
        "Library/Application Support/com.elgato.StreamDeck/Plugins/dev.overcoil.streamdeck.sdPlugin/manifest.json",
    );
    files.0.insert(
        manifest.clone(),
        r#"{"UUID": "dev.overcoil.streamdeck", "Version": "0.5.0.0"}"#.to_owned(),
    );
    assert_eq!(
        stream_deck::detect(&files, home),
        StreamDeckFound {
            app_installed: true,
            plugin_version: Some("0.5.0.0".to_owned())
        }
    );
    assert_eq!(
        stream_deck::app_candidates(home)[0],
        Path::new("/Applications/Elgato Stream Deck.app/Contents/Info.plist")
    );
    for unreadable in ["not json", "[]", r#"{"Version": 5}"#] {
        files.0.insert(manifest.clone(), unreadable.to_owned());
        assert_eq!(
            stream_deck::detect(&files, home).plugin_version,
            None,
            "{unreadable}"
        );
    }
}

/// The bundle's plugin carries the product version followed by `.0`.
#[test]
fn the_bundled_plugin_is_the_product_version() {
    assert_eq!(
        bundled_stream_deck_version(),
        format!("{}.0", env!("CARGO_PKG_VERSION"))
    );
}

//! Connecting Raycast from setup against the fake runtime and approval channel, with the
//! credential file written to a disposable support directory (`spec/protocol/principals.md`,
//! connecting Raycast in the app): the app begins Raycast's enrollment, writes its credential
//! file, and its Connect page in the decision window approves exactly that enrollment with
//! presence, while the key reaches no state, notice or recorded call but the one begin that
//! carries it. Below that, the words each capability reads in, and the credential writer.

use crate::support;

use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use overcoil_app::client::{
    ClientKey, Paths, load_credential, remove_credential, write_credential,
};
use overcoil_app::core::labels::capability_sentence;
use overcoil_app::core::{
    Action, AppWindow, Decision, DecisionPage, Effect, EnrollClient, PresenceResult, SetupBody,
    SetupConnectView, SetupPage,
};
use overcoil_protocol::capabilities;
use overcoil_protocol::credential::{CREDENTIAL_VERSION, Credential};
use overcoil_protocol::ops::{Capability, ClientKind};
use overcoil_protocol::presence::PresenceMethod;
use support::{CHALLENGE, Core, World, core_in, shared};

#[cfg(test)]
mod helpers {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// A short-lived support directory, mode 0700 as the runtime makes it.
    pub struct Support(pub PathBuf);

    impl Support {
        pub fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "ocr{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }

        pub fn credential(&self) -> PathBuf {
            Paths::new(&self.0).credential("raycast")
        }

        pub fn clients(&self) -> PathBuf {
            Paths::new(&self.0).clients()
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

    /// The key the one begin carried, in the form it crossed in.
    pub fn sent_key(world: &Rc<RefCell<World>>) -> String {
        let world = world.borrow();
        assert_eq!(world.begun.len(), 1, "one begin");
        world.begun[0].key.clone()
    }

    /// The enrollment decisions the channel carried, in order.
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
        assert!(
            !format!("{:?}", world.begun).contains(key),
            "the begin's debug form shows the key"
        );
    }
}

use helpers::*;

/// Every capability reads in one sentence, the one `spec/design/core-screens.md` (Capabilities)
/// gives it, on the Raycast sheet as on a client's request, and the Raycast sheet lists one for
/// each capability of the `raycast` set.
/// Setup's Connect on Raycast's card begins exactly one enrollment and writes its credential
/// file; the decision window's Connect page then approves that enrollment and no other, with
/// presence; the key reaches nothing a person, a shell or a log reads.
#[test]
fn connecting_from_setup_approves_with_presence_exactly_the_enrollment_it_began() {
    let support = Support::new();
    let world = shared();
    let roots = {
        let mut held = world.borrow_mut();
        held.clients = Some(Vec::new());
        std::mem::take(&mut held.roots)
    };
    let mut app = core_in(&world, &support.0);
    app.dispatch(Action::Refresh).unwrap();
    world.borrow_mut().roots = roots;
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::SetupGetStarted).unwrap();
    while app.state().setup.as_ref().map(|setup| setup.page) != Some(SetupPage::Connect) {
        app.dispatch(Action::SetupForward).unwrap();
    }

    app.dispatch(Action::ConnectSetupRaycast).unwrap();
    let key = sent_key(&world);
    let stored = load_credential(&support.credential(), support.uid()).unwrap();
    assert_eq!(stored.key, key, "the file holds the key the begin carried");
    let begun = world.borrow().pending_enrollments[0].clone();
    assert_eq!(begun.name, "raycast");
    key_absent(&app, &world, &key);
    assert!(
        enrollments(&world).is_empty(),
        "nothing is approved by the press"
    );

    let page = app
        .state()
        .decision_window
        .clone()
        .map(|window| window.page)
        .expect("its Connect page shows");
    assert_eq!(
        page.key,
        DecisionPage::Connect {
            enrollment_id: begun.enrollment_id.clone()
        }
    );
    app.dispatch(Action::Decide).unwrap();
    assert!(enrollments(&world).is_empty(), "nothing before presence");
    app.dispatch(Action::ConfirmPresence {
        presence: PresenceResult {
            method: PresenceMethod::Biometry,
            authenticated_at: "2026-09-15T08:00:30.000Z".to_owned(),
        },
        token: support::ask(&app),
    })
    .unwrap();
    let approved = enrollments(&world);
    assert_eq!(approved.len(), 1);
    assert_eq!(approved[0].enrollment_id, begun.enrollment_id);
    let (_, assertion) = world.borrow().decisions[0].clone();
    assert_eq!(assertion.unwrap().challenge, CHALLENGE);
    key_absent(&app, &world, &key);
    // With nothing else waiting, the window closes by itself once the touch connects Raycast.
    assert_eq!(app.state().decision_window, None);
    assert!(app.state().effects.contains(&Effect::CloseWindow {
        window: AppWindow::Decisions
    }));
}

/// Setup's Connect on Raycast's card brings the decision window in front of setup with the
/// keyboard even when it was open already behind setup, here at a proposal that opened it by
/// itself; once the touch connects Raycast the window moves on to the proposal and stays open.
#[test]
fn connecting_from_setup_brings_an_open_decision_window_forward() {
    let support = Support::new();
    let world = shared();
    crate::decision_window::helpers::proposed(&world);
    let roots = {
        let mut held = world.borrow_mut();
        held.clients = Some(Vec::new());
        std::mem::take(&mut held.roots)
    };
    let mut app = core_in(&world, &support.0);
    app.dispatch(Action::Refresh).unwrap();
    world.borrow_mut().roots = roots;
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::SetupGetStarted).unwrap();
    while app.state().setup.as_ref().map(|setup| setup.page) != Some(SetupPage::Connect) {
        app.dispatch(Action::SetupForward).unwrap();
    }
    assert!(
        app.state().decision_window.is_some(),
        "the proposal opened the window behind setup"
    );

    app.dispatch(Action::ConnectSetupRaycast).unwrap();
    let begun = world.borrow().pending_enrollments[0].clone();
    assert_eq!(
        app.state()
            .decision_window
            .clone()
            .map(|window| window.page.key),
        Some(DecisionPage::Connect {
            enrollment_id: begun.enrollment_id
        })
    );
    assert!(
        app.state().effects.contains(&Effect::RaiseWindow {
            window: AppWindow::Decisions
        }),
        "{:?}",
        app.state().effects
    );

    app.dispatch(Action::Decide).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: PresenceResult {
            method: PresenceMethod::Biometry,
            authenticated_at: "2026-09-15T08:00:30.000Z".to_owned(),
        },
        token: support::ask(&app),
    })
    .unwrap();
    assert_eq!(enrollments(&world).len(), 1);
    assert!(matches!(
        app.state()
            .decision_window
            .clone()
            .map(|window| window.page.key),
        Some(DecisionPage::Command { .. })
    ));
}

/// Setup's connect step shows Raycast's folder below the cards, with `~` for the login home, and
/// the one step that adds it in Raycast's settings only once Raycast is connected; its copy
/// control holds the whole path. No Raycast data is read: the step shows whether or not it was
/// taken.
#[test]
fn setups_connect_step_shows_raycasts_folder_once_connected() {
    let connect = |clients: Vec<overcoil_protocol::ops::ClientEntry>| -> SetupConnectView {
        let world = shared();
        let roots = {
            let mut held = world.borrow_mut();
            held.clients = Some(clients);
            std::mem::take(&mut held.roots)
        };
        let mut app = core_in(
            &world,
            Path::new("/Users/example/Library/Application Support/Overcoil"),
        );
        app.dispatch(Action::Refresh).unwrap();
        world.borrow_mut().roots = roots;
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::SetupGetStarted).unwrap();
        while app.state().setup.as_ref().map(|setup| setup.page) != Some(SetupPage::Connect) {
            app.dispatch(Action::SetupForward).unwrap();
        }
        let Some(SetupBody::Connect { connect }) =
            app.state().setup.clone().map(|setup| setup.body)
        else {
            panic!("the connect step");
        };
        connect
    };
    assert_eq!(
        connect(Vec::new()).raycast_folder,
        None,
        "no folder before it connects"
    );

    let shown = connect(vec![crate::windows::helpers::client(
        "raycast",
        ClientKind::Raycast,
        crate::windows::helpers::RAYCAST,
    )]);
    assert!(
        shown
            .cards
            .iter()
            .any(|card| card.name == "Raycast" && card.connected)
    );
    let folder = shown.raycast_folder.expect("Raycast's folder");
    assert_eq!(
        folder.path,
        "~/Library/Application Support/Overcoil/exports/raycast"
    );
    assert_eq!(
        folder.copy_text,
        "/Users/example/Library/Application Support/Overcoil/exports/raycast"
    );
    // One sentence per line, as the canvas sets them.
    assert_eq!(
        folder.step,
        "One step in Raycast: Settings, Extensions, the + button, Add Script Directory.\nThen choose this folder."
    );
    assert_eq!(
        folder.hint,
        "In the folder panel, press \u{21e7}\u{2318}G and paste the path."
    );
    assert_eq!(folder.copy_label, "Copy path");
    assert!(!folder.step.contains('\u{2026}') && !folder.hint.contains('\u{2026}'));
}

#[test]
fn every_capability_reads_in_the_one_sentence_the_design_gives_it() {
    let text = overcoil_fixtures::spec_text("design/core-screens.md").unwrap();
    let section = text
        .split("\n### Capabilities\n")
        .nth(1)
        .and_then(|rest| rest.split("\n### ").next())
        .unwrap();
    let mut listed = 0;
    for row in section.lines().filter(|line| line.starts_with("| `")) {
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        let identifier = cells[1].trim_matches('`');
        let capability = Capability::ALL
            .iter()
            .find(|capability| capability.as_str() == identifier)
            .unwrap_or_else(|| panic!("{identifier} is a capability"));
        // The design writes a straight apostrophe where the app sets a curly one.
        assert_eq!(
            capability_sentence(*capability),
            cells[2].replace('\'', "\u{2019}"),
            "{identifier}"
        );
        listed += 1;
    }
    assert_eq!(listed, Capability::ALL.len());
    // Raycast and Stream Deck read `runs.request` in the sentence the section gives buttons.
    let button = overcoil_app::core::labels::capability_sentence_for(Capability::RunsRequest, true);
    assert!(section.replace('\n', " ").contains(button), "{button}");
    // The connection is never described as limited to the exported commands.
    for capability in capabilities::proposed(ClientKind::Raycast).unwrap() {
        let text = capability_sentence(capability);
        assert!(!text.contains("export"), "{text}");
    }
}

#[test]
fn the_credential_writer_keeps_the_clients_modes_and_deletes_only_its_own() {
    let support = Support::new();
    let credential = |principal_id: &str, key: &ClientKey| Credential {
        overcoil_credential: CREDENTIAL_VERSION,
        principal_id: principal_id.to_owned(),
        name: "raycast".to_owned(),
        key: key.encoded(),
        enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        created_at: "2026-09-15T08:30:00.000Z".to_owned(),
    };
    let first = ClientKey::draw().unwrap();
    let second = ClientKey::draw().unwrap();
    assert!(
        first.encoded() != second.encoded(),
        "each key is drawn anew"
    );
    assert_eq!(format!("{first:?}"), "ClientKey(..)");
    write_credential(&support.clients(), &credential("prn_a", &first)).unwrap();
    write_credential(&support.clients(), &credential("prn_b", &second)).unwrap();
    let read = load_credential(&support.credential(), support.uid()).unwrap();
    assert_eq!(
        read.principal_id, "prn_b",
        "a later file replaces the earlier"
    );
    assert!(read.key == second.encoded());
    assert_eq!(
        fs::read_dir(support.clients()).unwrap().count(),
        1,
        "no temporary file is left"
    );
    // Deleting names the principal: another's file stays.
    remove_credential(&support.clients(), "raycast", "prn_a");
    assert!(support.credential().exists());
    remove_credential(&support.clients(), "raycast", "prn_b");
    assert!(!support.credential().exists());
    // A link stands where the file would be: it is never followed to be read or deleted.
    let elsewhere = Support::new();
    write_credential(&elsewhere.clients(), &credential("prn_c", &first)).unwrap();
    std::os::unix::fs::symlink(elsewhere.credential(), support.credential()).unwrap();
    remove_credential(&support.clients(), "raycast", "prn_c");
    assert!(elsewhere.credential().exists());
    // A folder that is a link is refused, and nothing is written through it.
    let linked = Support::new();
    std::os::unix::fs::symlink(elsewhere.clients(), linked.clients()).unwrap();
    assert!(write_credential(&linked.clients(), &credential("prn_d", &second)).is_err());
    let kept = load_credential(&elsewhere.credential(), elsewhere.uid()).unwrap();
    assert_eq!(kept.principal_id, "prn_c");
    // A name that would leave the folder is refused.
    let mut escaping = credential("prn_e", &second);
    escaping.name = "../raycast".to_owned();
    assert!(write_credential(&support.clients(), &escaping).is_err());
    assert!(!Path::new(&support.0).join("raycast.json").exists());
}

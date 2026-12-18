//! The runtime helper's background item (decision 0004): what the core asks for while the
//! runtime can't be reached, the cause the menu names from the item's status, the steps a
//! shell performs over a fake [`BackgroundItem`], and the uninstall's unregistration and its
//! removal of the commands' privacy records and of the keychain items over a fake
//! [`CommandPrivacy`] and [`KeychainItems`]. Nothing here reaches ServiceManagement, launchctl,
//! LaunchServices, `tccutil` or a keychain; the real item and the real removals are the owner's
//! runs from a signed build, and the adapters outside the app's bundle refuse before reaching
//! any.

use crate::support;

use std::cell::RefCell;
use std::rc::Rc;

use overcoil_app::background::{
    self, AppLoginItem, BackgroundItem, CommandPrivacy, DEFAULT_STOP_WAIT_SECONDS, Drain,
    KeychainItemKind, KeychainItems, LaunchOutcome, NoKeychain, NoPrivacy,
    REMOVE_KEYCHAIN_ITEMS_OPTION, UNREGISTER_OPTION, Unsupported,
};
use overcoil_app::bindings;
use overcoil_app::copies::NoOtherCopy;
use overcoil_app::core::placement::Placement;
use overcoil_app::core::{Action, BackgroundStatus, Effect, Tone, strings};
use support::{Core, World, core, shared};

#[cfg(test)]
mod fake {
    use super::*;

    /// A background item that records every step and answers with the status the test set.
    /// Registering or starting it can bring the fake runtime up, as launchd would.
    pub struct FakeItem {
        pub status: RefCell<BackgroundStatus>,
        pub steps: RefCell<Vec<&'static str>>,
        pub fail: bool,
        /// The fake runtime a step brings up, if any.
        pub world: Option<Rc<RefCell<World>>>,
    }

    impl FakeItem {
        pub fn new(status: BackgroundStatus) -> Self {
            Self {
                status: RefCell::new(status),
                steps: RefCell::new(Vec::new()),
                fail: false,
                world: None,
            }
        }

        fn bring_up(&self) {
            if let Some(world) = &self.world {
                world.borrow_mut().transport_down = false;
            }
        }
    }

    impl BackgroundItem for FakeItem {
        fn status(&self) -> BackgroundStatus {
            self.steps.borrow_mut().push("status");
            *self.status.borrow()
        }

        fn claim(&self) -> BackgroundStatus {
            self.steps.borrow_mut().push("claim");
            *self.status.borrow()
        }

        fn register(&self) -> Result<(), String> {
            self.steps.borrow_mut().push("register");
            if self.fail {
                return Err("refused".to_owned());
            }
            *self.status.borrow_mut() = BackgroundStatus::Enabled;
            self.bring_up();
            Ok(())
        }

        fn unregister(&self) -> Result<(), String> {
            self.steps.borrow_mut().push("unregister");
            if self.fail {
                return Err("refused".to_owned());
            }
            *self.status.borrow_mut() = BackgroundStatus::NotRegistered;
            Ok(())
        }

        fn start(&self) -> Result<(), String> {
            self.steps.borrow_mut().push("start");
            if self.fail {
                return Err("refused".to_owned());
            }
            self.bring_up();
            Ok(())
        }
    }

    /// The same fake stands for the app's own login item, which has no job to start.
    impl AppLoginItem for FakeItem {
        fn status(&self) -> BackgroundStatus {
            BackgroundItem::status(self)
        }

        fn register(&self) -> Result<(), String> {
            BackgroundItem::register(self)
        }

        fn unregister(&self) -> Result<(), String> {
            BackgroundItem::unregister(self)
        }
    }

    /// Performs the background effects the last action left, as a shell does, and dispatches
    /// what each step returns, until none is left.
    pub fn settle(app: &mut Core, item: &FakeItem) {
        loop {
            let steps: Vec<Action> = app
                .state()
                .effects
                .iter()
                .filter_map(|effect| match effect {
                    Effect::CheckBackground => Some(background::check(item)),
                    Effect::RegisterBackground => Some(background::register(item)),
                    Effect::RestartRuntime => Some(background::restart(item)),
                    _ => None,
                })
                .collect();
            if steps.is_empty() {
                return;
            }
            for action in steps {
                app.dispatch(action).unwrap();
            }
        }
    }

    /// A runtime that answers the drain with `answer` and then the running counts in turn,
    /// the last one repeated.
    pub struct FakeDrain {
        pub answer: Result<Option<u64>, String>,
        pub counts: Vec<u64>,
        pub drained: bool,
        /// What each hello on a new session answers, in order, the last one repeated; no
        /// runtime when empty.
        pub hellos: Vec<Result<Option<String>, String>>,
        pub hellos_said: u64,
        /// What `undrain` answers.
        pub undrained: Result<Option<bool>, String>,
        /// What `check_for_update` answers.
        pub checked:
            Result<Option<overcoil_protocol::decisions::DecisionCheckForUpdateResult>, String>,
    }

    impl FakeDrain {
        /// A serving runtime holding `counts[0]` runs at the drain, then each later count.
        pub fn serving(counts: Vec<u64>) -> Self {
            Self {
                answer: Ok(Some(counts.first().copied().unwrap_or(0))),
                counts: counts.into_iter().skip(1).collect(),
                drained: false,
                hellos: Vec::new(),
                hellos_said: 0,
                undrained: Ok(Some(true)),
                checked: Ok(None),
            }
        }

        /// A runtime whose hellos answer as `hellos` says, in order.
        pub fn answering(hellos: Vec<Result<Option<String>, String>>) -> Self {
            Self {
                hellos,
                ..Self::serving(vec![])
            }
        }
    }

    impl Drain for FakeDrain {
        fn drain(&mut self) -> Result<Option<u64>, String> {
            self.drained = true;
            self.answer.clone()
        }

        fn running(&mut self) -> Result<u64, String> {
            if self.counts.len() > 1 {
                Ok(self.counts.remove(0))
            } else {
                Ok(self.counts.first().copied().unwrap_or(0))
            }
        }

        fn answering(&mut self) -> Result<Option<String>, String> {
            self.hellos_said += 1;
            if self.hellos.len() > 1 {
                self.hellos.remove(0)
            } else {
                self.hellos.first().cloned().unwrap_or(Ok(None))
            }
        }

        fn undrain(&mut self) -> Result<Option<bool>, String> {
            self.undrained.clone()
        }

        fn check_for_update(
            &mut self,
        ) -> Result<Option<overcoil_protocol::decisions::DecisionCheckForUpdateResult>, String>
        {
            self.checked.clone()
        }
    }

    /// The uninstall step over the fakes: its outcome, the lines it said on the way and how
    /// many one-second waits it slept.
    pub fn uninstall(
        item: &dyn BackgroundItem,
        runtime: &mut FakeDrain,
        wait_seconds: u64,
    ) -> (LaunchOutcome, Vec<String>, u64) {
        uninstall_with_app(
            item,
            &FakeItem::new(BackgroundStatus::NotRegistered),
            runtime,
            wait_seconds,
        )
    }

    /// The uninstall step over the fakes with the app's own login item standing as `app_item`.
    pub fn uninstall_with_app(
        item: &dyn BackgroundItem,
        app_item: &dyn AppLoginItem,
        runtime: &mut FakeDrain,
        wait_seconds: u64,
    ) -> (LaunchOutcome, Vec<String>, u64) {
        let mut said = Vec::new();
        let mut slept = 0;
        let outcome = background::unregister_for_uninstall(
            item,
            app_item,
            runtime,
            wait_seconds,
            &mut |pause| {
                assert_eq!(pause, std::time::Duration::from_secs(1));
                slept += 1;
            },
            &mut |line| said.push(line.to_owned()),
        );
        (outcome, said, slept)
    }

    /// Keychain items that record each kind removed, answer `count` for it, and fail for
    /// `fail_on`.
    pub struct FakeKeychain {
        pub removed: RefCell<Vec<KeychainItemKind>>,
        pub count: usize,
        pub fail_on: Option<KeychainItemKind>,
    }

    impl FakeKeychain {
        pub fn holding(count: usize) -> Self {
            Self {
                removed: RefCell::new(Vec::new()),
                count,
                fail_on: None,
            }
        }
    }

    impl KeychainItems for FakeKeychain {
        fn remove_all(&self, kind: KeychainItemKind) -> Result<usize, String> {
            if self.fail_on == Some(kind) {
                return Err("keychain status -25308".to_owned());
            }
            self.removed.borrow_mut().push(kind);
            Ok(self.count)
        }
    }

    /// Commands' bundles that record each bundle whose records were removed, and fail for
    /// `fail_on`.
    #[derive(Default)]
    pub struct FakePrivacy {
        pub bundles: Vec<(std::path::PathBuf, String)>,
        pub forgotten: RefCell<Vec<String>>,
        pub fail_on: Option<String>,
    }

    impl FakePrivacy {
        pub fn holding(ids: &[&str]) -> Self {
            Self {
                bundles: ids
                    .iter()
                    .map(|id| {
                        (
                            std::path::PathBuf::from(format!("/support/bash/commands/{id}.app")),
                            format!("dev.overcoil.run.{id}"),
                        )
                    })
                    .collect(),
                ..Self::default()
            }
        }
    }

    impl CommandPrivacy for FakePrivacy {
        fn bundles(&self) -> Vec<(std::path::PathBuf, String)> {
            self.bundles.clone()
        }

        fn forget(&self, _bundle: &std::path::Path, identifier: &str) -> Result<(), String> {
            if self.fail_on.as_deref() == Some(identifier) {
                return Err("tccutil failed".to_owned());
            }
            self.forgotten.borrow_mut().push(identifier.to_owned());
            Ok(())
        }
    }

    /// The uninstall step with its keychain removal over the fakes: its outcome, the lines it
    /// said on the way and how many one-second waits it slept.
    pub fn uninstall_removing(
        item: &dyn BackgroundItem,
        runtime: &mut FakeDrain,
        keychain: &FakeKeychain,
        remove: bool,
    ) -> (LaunchOutcome, Vec<String>, u64) {
        uninstall_removing_with(item, runtime, keychain, &FakePrivacy::default(), remove)
    }

    /// [`uninstall_removing`] over the commands' bundles `privacy` holds.
    pub fn uninstall_removing_with(
        item: &dyn BackgroundItem,
        runtime: &mut FakeDrain,
        keychain: &FakeKeychain,
        privacy: &FakePrivacy,
        remove: bool,
    ) -> (LaunchOutcome, Vec<String>, u64) {
        let mut said = Vec::new();
        let mut slept = 0;
        let outcome = background::uninstall(
            item,
            &FakeItem::new(BackgroundStatus::NotRegistered),
            runtime,
            keychain,
            privacy,
            10,
            remove,
            &mut |pause| {
                assert_eq!(pause, std::time::Duration::from_secs(1));
                slept += 1;
            },
            &mut |line| said.push(line.to_owned()),
        );
        (outcome, said, slept)
    }

    pub fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    /// What the menu says of the runtime: nothing while it runs, its chip with no word or help
    /// of its own; else why it is away, under a chip in the failure's tone.
    pub fn away_line(app: &Core) -> Option<String> {
        let menu = app.state().menu.clone().expect("the menu shows");
        menu.chip.map(|chip| {
            assert_eq!(chip.tone, Tone::Failure);
            assert!(
                [
                    strings::ENGINE_MENU_STOPPED,
                    strings::ENGINE_MENU_NOT_RESPONDING
                ]
                .contains(&chip.word.as_str())
            );
            chip.help
        })
    }

    /// A core whose first refresh found no runtime.
    pub fn away() -> (Rc<RefCell<World>>, Core) {
        let world = shared();
        world.borrow_mut().transport_down = true;
        let mut app = core(&world);
        app.dispatch(Action::Refresh).unwrap_err();
        (world, app)
    }
}

use fake::{
    FakeDrain, FakeItem, FakeKeychain, FakePrivacy, args, away, away_line, settle, uninstall,
    uninstall_removing, uninstall_removing_with, uninstall_with_app,
};

#[test]
fn an_unreachable_runtime_asks_for_the_items_status_and_says_only_that_it_is_away() {
    let (_world, app) = away();
    // The first refresh also asks, once, for the app's own login item (decision 0015).
    assert_eq!(
        app.state().effects,
        vec![Effect::CheckAppLoginItem, Effect::CheckBackground]
    );
    assert_eq!(
        away_line(&app).as_deref(),
        Some(strings::ITEM_RUNTIME_UNREACHABLE_DETAIL)
    );
}

#[test]
fn an_item_switched_off_is_named_and_left_as_the_person_set_it() {
    let (_world, mut app) = away();
    app.dispatch(Action::BackgroundChecked {
        status: BackgroundStatus::RequiresApproval,
    })
    .unwrap();
    assert!(app.state().effects.is_empty());
    assert_eq!(
        app.state().menu.clone().unwrap().chip.unwrap().word,
        strings::ENGINE_MENU_STOPPED
    );
    assert_eq!(
        away_line(&app).as_deref(),
        Some(strings::ITEM_RUNTIME_DETAIL)
    );
}

#[test]
fn an_item_that_isnt_registered_is_registered_once_per_outage() {
    for status in [BackgroundStatus::NotRegistered, BackgroundStatus::NotFound] {
        let (_world, mut app) = away();
        app.dispatch(Action::BackgroundChecked { status }).unwrap();
        assert_eq!(app.state().effects, vec![Effect::RegisterBackground]);
        // The registration failed: the status is read again and nothing is asked twice.
        app.dispatch(Action::BackgroundChecked { status }).unwrap();
        assert!(app.state().effects.is_empty());
        assert_eq!(
            away_line(&app).as_deref(),
            Some(strings::ITEM_RUNTIME_NOT_REGISTERED_DETAIL)
        );
        // Registering starts the helper, so an enabled item then asks for no restart.
        app.dispatch(Action::BackgroundChecked {
            status: BackgroundStatus::Enabled,
        })
        .unwrap();
        assert!(app.state().effects.is_empty());
    }
}

#[test]
fn a_stopped_helper_is_started_once_per_outage() {
    let (world, mut app) = away();
    let enabled = Action::BackgroundChecked {
        status: BackgroundStatus::Enabled,
    };
    app.dispatch(enabled.clone()).unwrap();
    assert_eq!(app.state().effects, vec![Effect::RestartRuntime]);
    assert_eq!(
        away_line(&app).as_deref(),
        Some(strings::ITEM_RUNTIME_NOT_RUNNING_DETAIL)
    );
    // A helper that doesn't come up is not started in a loop.
    app.dispatch(Action::RefreshPending).unwrap_err();
    assert_eq!(app.state().effects, vec![Effect::CheckBackground]);
    app.dispatch(enabled.clone()).unwrap();
    assert!(app.state().effects.is_empty());
    // Once the runtime was reached, the next outage may start it again.
    world.borrow_mut().transport_down = false;
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(away_line(&app), None);
    world.borrow_mut().transport_down = true;
    app.dispatch(Action::Refresh).unwrap_err();
    assert_eq!(app.state().effects, vec![Effect::CheckBackground]);
    app.dispatch(enabled).unwrap();
    assert_eq!(app.state().effects, vec![Effect::RestartRuntime]);
}

#[test]
fn a_reachable_runtime_takes_no_step_whatever_the_item_says() {
    let world = shared();
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(app.state().effects, vec![Effect::CheckAppLoginItem]);
    app.dispatch(Action::Refresh).unwrap();
    assert!(
        app.state().effects.is_empty(),
        "asked once since the app opened"
    );
    for status in [
        BackgroundStatus::NotRegistered,
        BackgroundStatus::NotFound,
        BackgroundStatus::Enabled,
        BackgroundStatus::RequiresApproval,
        BackgroundStatus::Unknown,
    ] {
        app.dispatch(Action::BackgroundChecked { status }).unwrap();
        assert!(app.state().effects.is_empty(), "{status:?}");
        assert_eq!(away_line(&app), None);
    }
}

#[test]
fn an_unknown_status_takes_no_step() {
    let (_world, mut app) = away();
    app.dispatch(Action::BackgroundChecked {
        status: BackgroundStatus::Unknown,
    })
    .unwrap();
    assert!(app.state().effects.is_empty());
    assert_eq!(
        away_line(&app).as_deref(),
        Some(strings::ITEM_RUNTIME_UNREACHABLE_DETAIL)
    );
}

#[test]
fn the_pending_timer_reads_an_unreachable_runtime_again() {
    let (world, mut app) = away();
    world.borrow_mut().transport_down = false;
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(away_line(&app), None);
}

#[test]
fn a_first_launch_registers_the_item_and_the_menu_follows_the_runtime_it_starts() {
    let (world, mut app) = away();
    let mut item = FakeItem::new(BackgroundStatus::NotFound);
    item.world = Some(Rc::clone(&world));
    settle(&mut app, &item);
    assert_eq!(*item.steps.borrow(), ["status", "register", "status"]);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(away_line(&app), None);
}

#[test]
fn a_helper_that_exited_cleanly_is_started_and_the_menu_follows_it() {
    let (world, mut app) = away();
    let mut item = FakeItem::new(BackgroundStatus::Enabled);
    item.world = Some(Rc::clone(&world));
    settle(&mut app, &item);
    assert_eq!(*item.steps.borrow(), ["status", "start", "status"]);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(away_line(&app), None);
}

#[test]
fn a_switched_off_item_is_only_read() {
    let (_world, mut app) = away();
    let item = FakeItem::new(BackgroundStatus::RequiresApproval);
    settle(&mut app, &item);
    for _ in 0..3 {
        app.dispatch(Action::RefreshPending).unwrap_err();
        settle(&mut app, &item);
    }
    assert!(item.steps.borrow().iter().all(|step| *step == "status"));
    assert_eq!(
        away_line(&app).as_deref(),
        Some(strings::ITEM_RUNTIME_DETAIL)
    );
}

#[test]
fn failed_steps_report_the_status_that_holds_and_are_not_repeated() {
    let (_world, mut app) = away();
    let mut item = FakeItem::new(BackgroundStatus::NotRegistered);
    item.fail = true;
    settle(&mut app, &item);
    for _ in 0..3 {
        app.dispatch(Action::RefreshPending).unwrap_err();
        settle(&mut app, &item);
    }
    let steps = item.steps.borrow();
    assert_eq!(steps.iter().filter(|step| **step == "register").count(), 1);
    assert!(!steps.contains(&"start"));
    assert_eq!(
        away_line(&app).as_deref(),
        Some(strings::ITEM_RUNTIME_NOT_REGISTERED_DETAIL)
    );
}

/// A copy run from a build folder, as LaunchServices may open one from Spotlight.
fn stray() -> Placement {
    Placement::Build {
        bundle: "/Users/someone/src/overcoil/dist/build/Overcoil.app".to_owned(),
    }
}

#[test]
fn a_copy_outside_the_installed_locations_never_touches_the_items_and_says_so() {
    // The runtime is away: the installed copy would read both items; this one reads neither.
    let world = shared();
    world.borrow_mut().transport_down = true;
    let mut app = support::core_placed(&world, stray());
    app.dispatch(Action::Refresh).unwrap_err();
    assert!(app.state().effects.is_empty(), "{:?}", app.state().effects);
    let menu = app.state().menu.clone().unwrap();
    assert_eq!(menu.stray_copy, Some(strings::stray_copy_note()));
    // The installed copy may be in either Applications folder, so the note names neither path.
    assert!(
        strings::stray_copy_note().contains("the Applications folder")
            && !strings::stray_copy_note().contains('/'),
        "{}",
        strings::stray_copy_note()
    );
    assert_eq!(
        away_line(&app).as_deref(),
        Some(strings::ITEM_RUNTIME_UNREACHABLE_DETAIL)
    );
    // Even a status that reached it some other way asks for no step.
    let item = FakeItem::new(BackgroundStatus::NotFound);
    for status in [BackgroundStatus::NotFound, BackgroundStatus::Enabled] {
        app.dispatch(Action::BackgroundChecked { status }).unwrap();
        settle(&mut app, &item);
        assert!(app.state().effects.is_empty(), "{status:?}");
    }
    for _ in 0..3 {
        app.dispatch(Action::RefreshPending).unwrap_err();
        settle(&mut app, &item);
    }
    assert!(item.steps.borrow().is_empty(), "{:?}", item.steps.borrow());

    // With the runtime reached, the app's own login item is neither read nor brought in step
    // with the settings file, and the note stays.
    for open_at_login in [true, false] {
        let world = shared();
        world.borrow_mut().runtime.settings.menu_bar.open_at_login = open_at_login;
        let mut app = support::core_placed(&world, stray());
        app.dispatch(Action::Refresh).unwrap();
        assert!(app.state().effects.is_empty(), "{:?}", app.state().effects);
        for status in [BackgroundStatus::NotRegistered, BackgroundStatus::Enabled] {
            app.dispatch(Action::AppLoginItemChecked {
                status,
                refused: false,
            })
            .unwrap();
            assert!(app.state().effects.is_empty(), "{status:?}");
        }
        assert_eq!(away_line(&app), None);
        assert_eq!(
            app.state().menu.clone().unwrap().stray_copy,
            Some(strings::stray_copy_note())
        );
    }
}

#[test]
fn the_installed_copy_reads_the_items_and_shows_no_note() {
    let world = shared();
    world.borrow_mut().transport_down = true;
    let mut app = support::core_placed(&world, Placement::Installed);
    app.dispatch(Action::Refresh).unwrap_err();
    assert_eq!(
        app.state().effects,
        vec![Effect::CheckAppLoginItem, Effect::CheckBackground]
    );
    assert_eq!(app.state().menu.clone().unwrap().stray_copy, None);
    let item = FakeItem::new(BackgroundStatus::Enabled);
    settle(&mut app, &item);
    assert_eq!(*item.steps.borrow(), ["status", "start", "status"]);
}

#[test]
fn the_claim_reads_the_item_from_the_installed_copy_only() {
    use background::CLAIM_OPTION;
    let exe = "/Users/someone/Applications/Overcoil.app/Contents/MacOS/Overcoil";
    assert_eq!(
        background::launch_request(&args(&[exe, CLAIM_OPTION])),
        background::LaunchRequest::Claim
    );
    for usage in [
        args(&[exe, CLAIM_OPTION, "--wait", "5"]),
        args(&[exe, CLAIM_OPTION, CLAIM_OPTION]),
        args(&[exe, "--wait", "5", CLAIM_OPTION]),
        args(&[exe, UNREGISTER_OPTION, CLAIM_OPTION]),
    ] {
        assert_eq!(
            background::launch_request(&usage),
            background::LaunchRequest::Usage,
            "{usage:?}"
        );
    }

    let run = |status: BackgroundStatus, placement: &Placement, arguments: &[&str]| {
        let item = FakeItem::new(status);
        let app_item = FakeItem::new(BackgroundStatus::Enabled);
        let mut runtime = FakeDrain::serving(vec![]);
        let keychain = FakeKeychain::holding(1);
        let mut words = vec![exe];
        words.extend_from_slice(arguments);
        let outcome = background::launch_command(
            &item,
            &app_item,
            &mut runtime,
            &keychain,
            &FakePrivacy::default(),
            placement,
            &NoOtherCopy,
            &args(&words),
            "1.2.3",
            &mut |_| panic!("nothing is waited for"),
            &mut |line| panic!("nothing is said on the way: {line}"),
        );
        assert!(app_item.steps.borrow().is_empty(), "the app's own item");
        assert!(!runtime.drained, "the runtime");
        assert!(keychain.removed.borrow().is_empty(), "the keychain");
        let steps = item.steps.borrow().clone();
        (outcome.unwrap(), steps)
    };

    // From the installed copy: one read, which points the item at this copy, and nothing else.
    for status in [
        BackgroundStatus::Enabled,
        BackgroundStatus::RequiresApproval,
        BackgroundStatus::NotRegistered,
        BackgroundStatus::NotFound,
    ] {
        let (outcome, steps) = run(status, &Placement::Installed, &[CLAIM_OPTION]);
        assert_eq!(
            outcome,
            LaunchOutcome {
                code: 0,
                message: strings::background_claimed(status)
            }
        );
        assert_eq!(steps, ["claim"], "{status:?}");
    }
    // A status the platform can't read fails the step, so the update says so.
    let (outcome, steps) = run(
        BackgroundStatus::Unknown,
        &Placement::Installed,
        &[CLAIM_OPTION],
    );
    assert_eq!(
        outcome,
        LaunchOutcome {
            code: 1,
            message: strings::BACKGROUND_CLAIM_UNREAD.to_owned()
        }
    );
    assert_eq!(steps, ["claim"]);
    assert_eq!(
        background::claim(&Unsupported, &Placement::Installed).code,
        1
    );

    // From anywhere else, the claim and the uninstall's step refuse with nothing read, drained
    // or unregistered.
    let refused = LaunchOutcome {
        code: 1,
        message: strings::stray_copy_refused("/Users/someone/src/overcoil/dist/build/Overcoil.app"),
    };
    for arguments in [
        &[CLAIM_OPTION][..],
        &[UNREGISTER_OPTION][..],
        &[UNREGISTER_OPTION, REMOVE_KEYCHAIN_ITEMS_OPTION][..],
    ] {
        let (outcome, steps) = run(BackgroundStatus::Enabled, &stray(), arguments);
        assert_eq!(outcome, refused, "{arguments:?}");
        assert!(steps.is_empty(), "{arguments:?}: {steps:?}");
    }
    assert!(
        refused
            .message
            .contains("not from ~/Applications or /Applications"),
        "{}",
        refused.message
    );
}

#[test]
fn the_uninstall_unregisters_whatever_is_registered_and_leaves_the_rest() {
    for status in [BackgroundStatus::NotRegistered, BackgroundStatus::NotFound] {
        let item = FakeItem::new(status);
        let mut runtime = FakeDrain::serving(vec![]);
        let (outcome, said, slept) = uninstall(&item, &mut runtime, 10);
        assert_eq!(
            outcome,
            LaunchOutcome {
                code: 0,
                message: strings::BACKGROUND_WAS_NOT_REGISTERED.to_owned()
            }
        );
        assert_eq!(*item.steps.borrow(), ["status"]);
        assert!(
            said.is_empty() && slept == 0 && !runtime.drained,
            "nothing is drained"
        );
    }
    for status in [
        BackgroundStatus::Enabled,
        BackgroundStatus::RequiresApproval,
        BackgroundStatus::Unknown,
    ] {
        let item = FakeItem::new(status);
        let mut runtime = FakeDrain::serving(vec![]);
        let (outcome, said, _) = uninstall(&item, &mut runtime, 10);
        assert_eq!(
            outcome,
            LaunchOutcome {
                code: 0,
                message: strings::UNREGISTERED_BACKGROUND.to_owned()
            }
        );
        assert_eq!(said, [strings::DRAINED]);
        assert_eq!(*item.steps.borrow(), ["status", "unregister"]);
        // A second run finds nothing registered and succeeds too.
        assert_eq!(uninstall(&item, &mut runtime, 10).0.code, 0);
    }
    let mut item = FakeItem::new(BackgroundStatus::Enabled);
    item.fail = true;
    assert_eq!(
        uninstall(&item, &mut FakeDrain::serving(vec![]), 10).0,
        LaunchOutcome {
            code: 1,
            message: format!("{} refused", strings::UNREGISTER_BACKGROUND_FAILED)
        }
    );
}

#[test]
fn the_uninstall_waits_for_running_runs_before_it_unregisters() {
    // Two runs at the drain, one after a second, none after two.
    let item = FakeItem::new(BackgroundStatus::Enabled);
    let mut runtime = FakeDrain::serving(vec![2, 1, 0]);
    let (outcome, said, slept) = uninstall(&item, &mut runtime, 10);
    assert_eq!(outcome.code, 0);
    assert_eq!(outcome.message, strings::UNREGISTERED_BACKGROUND);
    assert_eq!(
        said,
        [strings::drain_waiting(2, 10), strings::DRAINED.to_owned()]
    );
    assert_eq!(slept, 2);
    assert_eq!(*item.steps.borrow(), ["status", "unregister"]);
}

#[test]
fn runs_still_running_at_the_bound_stop_the_uninstall_before_anything_is_unregistered() {
    let item = FakeItem::new(BackgroundStatus::Enabled);
    let mut runtime = FakeDrain::serving(vec![1, 1, 1, 1]);
    let (outcome, _, slept) = uninstall(&item, &mut runtime, 3);
    assert_eq!(
        outcome,
        LaunchOutcome {
            code: 1,
            message: strings::drain_timed_out(1)
        }
    );
    assert_eq!(slept, 3, "the wait is bounded");
    assert_eq!(*item.steps.borrow(), ["status"]);
    // A terminal prints the line as it is, so the command it names is written with its own
    // characters, never escaped for HTML.
    for line in [
        strings::drain_timed_out(2),
        strings::drain_for_update_timed_out(2),
    ] {
        assert!(
            line.contains("Cancel them with `overcoil run cancel <run id>`,"),
            "{line}"
        );
        assert!(!line.contains("&lt;") && !line.contains("&gt;"), "{line}");
    }
    // A bound of zero waits for nothing.
    let mut runtime = FakeDrain::serving(vec![1]);
    let (outcome, _, slept) = uninstall(&item, &mut runtime, 0);
    assert_eq!((outcome.code, slept), (1, 0));
}

#[test]
fn a_runtime_that_isnt_serving_is_not_waited_for_and_one_that_refuses_stops_the_uninstall() {
    let item = FakeItem::new(BackgroundStatus::RequiresApproval);
    let mut runtime = FakeDrain {
        answer: Ok(None),
        ..FakeDrain::serving(vec![])
    };
    let (outcome, said, slept) = uninstall(&item, &mut runtime, 10);
    assert_eq!(outcome.code, 0);
    assert_eq!(said, [strings::DRAIN_NO_RUNTIME]);
    assert_eq!(slept, 0);

    let item = FakeItem::new(BackgroundStatus::Enabled);
    let mut runtime = FakeDrain {
        answer: Err("approval_channel_rejected".to_owned()),
        ..FakeDrain::serving(vec![])
    };
    let (outcome, _, _) = uninstall(&item, &mut runtime, 10);
    assert_eq!(
        outcome,
        LaunchOutcome {
            code: 1,
            message: format!("{} approval_channel_rejected", strings::DRAIN_FAILED)
        }
    );
    assert_eq!(*item.steps.borrow(), ["status"], "nothing is unregistered");
}

#[test]
fn only_the_option_runs_the_uninstall_step_and_its_wait_is_bounded() {
    use background::{DEFAULT_WAIT_SECONDS, LaunchRequest, MAX_WAIT_SECONDS, WAIT_OPTION};
    let exe = "/Applications/Overcoil.app/Contents/MacOS/Overcoil";
    for window in [
        args(&[exe]),
        vec![],
        args(&[exe, "-NSDocumentRevisionsDebugMode", "YES"]),
        args(&[UNREGISTER_OPTION]),
    ] {
        assert_eq!(background::launch_request(&window), LaunchRequest::Window);
    }
    assert_eq!(
        background::launch_request(&args(&[exe, UNREGISTER_OPTION])),
        LaunchRequest::Unregister {
            wait_seconds: DEFAULT_WAIT_SECONDS,
            remove_keychain_items: false
        }
    );
    assert_eq!(
        background::launch_request(&args(&[exe, UNREGISTER_OPTION, WAIT_OPTION, "3600"])),
        LaunchRequest::Unregister {
            wait_seconds: MAX_WAIT_SECONDS,
            remove_keychain_items: false
        }
    );
    for removing in [
        args(&[
            exe,
            UNREGISTER_OPTION,
            REMOVE_KEYCHAIN_ITEMS_OPTION,
            WAIT_OPTION,
            "5",
        ]),
        args(&[
            exe,
            UNREGISTER_OPTION,
            WAIT_OPTION,
            "5",
            REMOVE_KEYCHAIN_ITEMS_OPTION,
        ]),
    ] {
        assert_eq!(
            background::launch_request(&removing),
            LaunchRequest::Unregister {
                wait_seconds: 5,
                remove_keychain_items: true
            }
        );
    }
    for usage in [
        args(&[exe, UNREGISTER_OPTION, "extra"]),
        args(&[exe, UNREGISTER_OPTION, WAIT_OPTION]),
        args(&[exe, UNREGISTER_OPTION, WAIT_OPTION, "3601"]),
        args(&[exe, UNREGISTER_OPTION, WAIT_OPTION, "-1"]),
        args(&[exe, WAIT_OPTION, "5", UNREGISTER_OPTION]),
        args(&[exe, REMOVE_KEYCHAIN_ITEMS_OPTION, UNREGISTER_OPTION]),
        args(&[
            exe,
            UNREGISTER_OPTION,
            REMOVE_KEYCHAIN_ITEMS_OPTION,
            REMOVE_KEYCHAIN_ITEMS_OPTION,
        ]),
    ] {
        assert_eq!(
            background::launch_request(&usage),
            LaunchRequest::Usage,
            "{usage:?}"
        );
    }

    let item = FakeItem::new(BackgroundStatus::Enabled);
    let mut runtime = FakeDrain::serving(vec![]);
    let keychain = FakeKeychain::holding(1);
    let mut run = |arguments: &[&str]| {
        background::launch_command(
            &item,
            &FakeItem::new(BackgroundStatus::NotRegistered),
            &mut runtime,
            &keychain,
            &FakePrivacy::default(),
            &Placement::Installed,
            &NoOtherCopy,
            &args(arguments),
            "1.2.3",
            &mut |_| {},
            &mut |_| {},
        )
    };
    assert_eq!(run(&[exe]), None);
    assert_eq!(
        run(&[exe, UNREGISTER_OPTION, "extra"]),
        Some(LaunchOutcome {
            code: 2,
            message: strings::LAUNCH_USAGE.to_owned()
        })
    );
    assert!(item.steps.borrow().is_empty());
    assert_eq!(run(&[exe, UNREGISTER_OPTION]).map(|o| o.code), Some(0));
    assert_eq!(*item.steps.borrow(), ["status", "unregister"]);
    assert!(
        keychain.removed.borrow().is_empty(),
        "nothing leaves the keychain unless asked"
    );
    assert_eq!(
        run(&[exe, UNREGISTER_OPTION, REMOVE_KEYCHAIN_ITEMS_OPTION]),
        Some(LaunchOutcome {
            code: 0,
            message: strings::KEYCHAIN_ITEMS_REMOVED.to_owned()
        })
    );
    assert_eq!(*keychain.removed.borrow(), KeychainItemKind::ALL);
}

#[test]
fn the_uninstall_removes_the_keychain_items_only_when_asked_and_once_unregistered() {
    let item = FakeItem::new(BackgroundStatus::Enabled);
    let keychain = FakeKeychain::holding(2);
    let (outcome, said, slept) =
        uninstall_removing(&item, &mut FakeDrain::serving(vec![]), &keychain, false);
    assert_eq!(outcome.message, strings::UNREGISTERED_BACKGROUND);
    assert_eq!(said, [strings::DRAINED]);
    assert_eq!(slept, 0);
    assert!(keychain.removed.borrow().is_empty());

    let item = FakeItem::new(BackgroundStatus::Enabled);
    let mut runtime = FakeDrain::serving(vec![]);
    let (outcome, said, slept) = uninstall_removing(&item, &mut runtime, &keychain, true);
    assert_eq!(
        outcome,
        LaunchOutcome {
            code: 0,
            message: strings::KEYCHAIN_ITEMS_REMOVED.to_owned()
        }
    );
    assert_eq!(
        said,
        [
            strings::DRAINED.to_owned(),
            strings::UNREGISTERED_BACKGROUND.to_owned(),
            strings::privacy_records_removed(0),
            strings::keychain_items_removed(KeychainItemKind::SecretSlots, 2),
            strings::keychain_items_removed(KeychainItemKind::Chain, 2),
        ]
    );
    assert_eq!(slept, 0, "no runtime answers, so nothing is waited for");
    assert_eq!(runtime.hellos_said, 1, "the runtime is asked once");
    assert_eq!(*item.steps.borrow(), ["status", "unregister"]);
    assert_eq!(*keychain.removed.borrow(), KeychainItemKind::ALL);

    // Run again with nothing registered and nothing left, it succeeds and says so.
    let keychain = FakeKeychain::holding(0);
    let (outcome, said, _) = uninstall_removing(&item, &mut runtime, &keychain, true);
    assert_eq!(outcome.code, 0);
    assert_eq!(
        said,
        [
            strings::BACKGROUND_WAS_NOT_REGISTERED.to_owned(),
            strings::privacy_records_removed(0),
            strings::keychain_items_removed(KeychainItemKind::SecretSlots, 0),
            strings::keychain_items_removed(KeychainItemKind::Chain, 0),
        ]
    );
    assert_eq!(
        strings::keychain_items_removed(KeychainItemKind::Chain, 1),
        "Removed 1 policy chain item from the login keychain."
    );
}

/// With `--remove-data`, the step removes the privacy records macOS keeps for each command's
/// bundle once no runtime answers and before the keychain items, so no command's grant outlives
/// the support directory (`spec/storage/layout.md`, uninstalling); a bundle whose records stay is
/// named and stops nothing. Without it, and when the step stops earlier, none is touched.
#[test]
fn the_uninstall_removes_each_commands_privacy_records_before_the_keychain_items() {
    const FIRST: &str = "0b1c2d3e-4f50-4612-8734-956a7b8c9d0e";
    const SECOND: &str = "1f2e3d4c-5b6a-4798-8a9b-0c1d2e3f4a5b";
    let keychain = FakeKeychain::holding(1);
    let privacy = FakePrivacy::holding(&[FIRST, SECOND]);
    let item = FakeItem::new(BackgroundStatus::Enabled);
    let (outcome, _, _) = uninstall_removing_with(
        &item,
        &mut FakeDrain::serving(vec![]),
        &keychain,
        &privacy,
        false,
    );
    assert_eq!(outcome.code, 0);
    assert!(
        privacy.forgotten.borrow().is_empty(),
        "only with --remove-data"
    );
    let mut refusing = FakeDrain {
        answer: Err("approval_channel_rejected".to_owned()),
        ..FakeDrain::serving(vec![])
    };
    let item = FakeItem::new(BackgroundStatus::Enabled);
    let (outcome, _, _) = uninstall_removing_with(&item, &mut refusing, &keychain, &privacy, true);
    assert_eq!(outcome.code, 1);
    assert!(
        privacy.forgotten.borrow().is_empty(),
        "never while a runtime could write one"
    );

    let item = FakeItem::new(BackgroundStatus::Enabled);
    let (outcome, said, _) = uninstall_removing_with(
        &item,
        &mut FakeDrain::serving(vec![]),
        &keychain,
        &privacy,
        true,
    );
    assert_eq!(outcome.code, 0);
    assert_eq!(
        *privacy.forgotten.borrow(),
        [
            format!("dev.overcoil.run.{FIRST}"),
            format!("dev.overcoil.run.{SECOND}")
        ]
    );
    assert_eq!(
        &said[2..],
        [
            strings::privacy_records_removed(2),
            strings::keychain_items_removed(KeychainItemKind::SecretSlots, 1),
            strings::keychain_items_removed(KeychainItemKind::Chain, 1),
        ]
    );

    // A bundle whose records can't be removed is named, and the step goes on.
    let failing = FakePrivacy {
        fail_on: Some(format!("dev.overcoil.run.{FIRST}")),
        ..FakePrivacy::holding(&[FIRST, SECOND])
    };
    let item = FakeItem::new(BackgroundStatus::Enabled);
    let (outcome, said, _) = uninstall_removing_with(
        &item,
        &mut FakeDrain::serving(vec![]),
        &keychain,
        &failing,
        true,
    );
    assert_eq!(outcome.code, 0);
    assert_eq!(
        &said[2..4],
        [
            strings::privacy_records_kept(
                &format!("/support/bash/commands/{FIRST}.app"),
                "tccutil failed"
            ),
            strings::privacy_records_removed(1),
        ]
    );
    assert_eq!(
        strings::privacy_records_removed(1),
        "Removed the privacy records macOS kept for 1 command\u{2019}s bundle."
    );
}

/// The removal list: every command's bundle under `<support>/bash/commands`, and those waiting
/// under its `.removing` folder, each with the identifier its records are kept by; a link, a
/// file and a folder not named after a command id are none of them.
#[test]
fn the_uninstall_finds_every_commands_bundle_under_the_support_folder() {
    const FIRST: &str = "0b1c2d3e-4f50-4612-8734-956a7b8c9d0e";
    const SECOND: &str = "1f2e3d4c-5b6a-4798-8a9b-0c1d2e3f4a5b";
    let dir = std::env::temp_dir().join(format!(
        "overcoil-app-command-bundles-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let commands = dir.join("bash/commands");
    std::fs::create_dir_all(commands.join(format!("{FIRST}.app/Contents/MacOS"))).unwrap();
    std::fs::create_dir_all(commands.join(format!(".removing/{SECOND}.app"))).unwrap();
    std::fs::create_dir_all(commands.join("Other.app")).unwrap();
    std::fs::write(
        commands.join("1111aaaa-2222-4333-8444-555566667777.app"),
        b"",
    )
    .unwrap();
    std::os::unix::fs::symlink(
        commands.join(format!("{FIRST}.app")),
        commands.join("2222bbbb-3333-4444-8555-666677778888.app"),
    )
    .unwrap();
    assert_eq!(
        background::command_bundles(&dir),
        [
            (
                commands.join(format!(".removing/{SECOND}.app")),
                format!("dev.overcoil.run.{SECOND}")
            ),
            (
                commands.join(format!("{FIRST}.app")),
                format!("dev.overcoil.run.{FIRST}")
            ),
        ]
    );
    assert!(background::command_bundles(&dir.join("missing")).is_empty());
    // Outside the app's bundle, as a test binary is, nothing reaches LaunchServices or tccutil.
    for privacy in [
        background::platform_privacy(Some(dir.clone())),
        Box::new(NoPrivacy(Some(dir.clone()))),
    ] {
        assert_eq!(privacy.bundles().len(), 2);
        let mut said = Vec::new();
        background::remove_privacy_records(&*privacy, &mut |line| said.push(line.to_owned()));
        assert_eq!(said.last().unwrap(), &strings::privacy_records_removed(0));
        assert_eq!(said.len(), 3);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn nothing_leaves_the_keychain_when_the_uninstall_stops_or_a_runtime_still_answers() {
    let keychain = FakeKeychain::holding(2);
    // The drain refuses, runs outlast the bound, or the item can't be unregistered.
    let refusing = FakeDrain {
        answer: Err("approval_channel_rejected".to_owned()),
        ..FakeDrain::serving(vec![])
    };
    let mut failing = FakeItem::new(BackgroundStatus::Enabled);
    failing.fail = true;
    for (item, mut runtime) in [
        (FakeItem::new(BackgroundStatus::Enabled), refusing),
        (
            FakeItem::new(BackgroundStatus::Enabled),
            FakeDrain::serving(vec![1; 20]),
        ),
        (failing, FakeDrain::serving(vec![])),
    ] {
        let (outcome, _, _) = uninstall_removing(&item, &mut runtime, &keychain, true);
        assert_eq!(outcome.code, 1);
        assert_eq!(runtime.hellos_said, 0, "the keychain step is never reached");
    }
    assert!(keychain.removed.borrow().is_empty());

    // A runtime that still answers after the bound, or answers and refuses the app, is in the
    // way: the items stay where it could use them.
    for hello in [
        Ok(Some("1.2.3".to_owned())),
        Err("incompatible_runtime".to_owned()),
    ] {
        let item = FakeItem::new(BackgroundStatus::Enabled);
        let mut runtime = FakeDrain::answering(vec![hello]);
        let (outcome, _, slept) = uninstall_removing(&item, &mut runtime, &keychain, true);
        assert_eq!(
            outcome,
            LaunchOutcome {
                code: 1,
                message: strings::keychain_kept_while_runtime_answers(DEFAULT_STOP_WAIT_SECONDS)
            }
        );
        assert_eq!(slept, DEFAULT_STOP_WAIT_SECONDS, "the wait is bounded");
        assert_eq!(*item.steps.borrow(), ["status", "unregister"]);
    }
    assert!(keychain.removed.borrow().is_empty());

    // A runtime that stops within the bound is waited for.
    let item = FakeItem::new(BackgroundStatus::Enabled);
    let mut runtime = FakeDrain::answering(vec![Ok(Some("1.2.3".to_owned())), Ok(None)]);
    let (outcome, _, slept) = uninstall_removing(&item, &mut runtime, &keychain, true);
    assert_eq!((outcome.code, slept), (0, 1));
    assert_eq!(*keychain.removed.borrow(), KeychainItemKind::ALL);
}

#[test]
fn a_kind_that_cant_be_removed_stops_the_step_and_a_second_run_takes_up_the_rest() {
    let mut keychain = FakeKeychain::holding(3);
    keychain.fail_on = Some(KeychainItemKind::Chain);
    let item = FakeItem::new(BackgroundStatus::Enabled);
    let mut runtime = FakeDrain::serving(vec![]);
    let (outcome, said, _) = uninstall_removing(&item, &mut runtime, &keychain, true);
    assert_eq!(
        outcome,
        LaunchOutcome {
            code: 1,
            message: format!(
                "{} keychain status -25308",
                strings::KEYCHAIN_REMOVAL_FAILED
            )
        }
    );
    assert_eq!(
        said.last().unwrap(),
        &strings::keychain_items_removed(KeychainItemKind::SecretSlots, 3)
    );
    assert_eq!(
        *keychain.removed.borrow(),
        [KeychainItemKind::SecretSlots],
        "what went before the failure stays gone"
    );
    keychain.fail_on = None;
    let (outcome, _, _) = uninstall_removing(&item, &mut runtime, &keychain, true);
    assert_eq!(outcome.code, 0);
    assert_eq!(
        *keychain.removed.borrow(),
        [
            KeychainItemKind::SecretSlots,
            KeychainItemKind::SecretSlots,
            KeychainItemKind::Chain
        ]
    );
}

#[test]
fn without_the_apps_bundle_the_platform_item_is_unknown_and_every_step_fails() {
    // A test binary is not the app's bundle on macOS, and no other platform has an item, so
    // the platform's steps read Unknown and change nothing.
    let unknown = Action::BackgroundChecked {
        status: BackgroundStatus::Unknown,
    };
    assert_eq!(bindings::check_background(), unknown);
    assert_eq!(background::check(&Unsupported), unknown);
    assert_eq!(background::register(&Unsupported), unknown);
    assert_eq!(background::restart(&Unsupported), unknown);
    let mut runtime = FakeDrain::serving(vec![]);
    assert_eq!(uninstall(&Unsupported, &mut runtime, 0).0.code, 1);
    assert_eq!(bindings::launch_command(args(&["test"])), None);
    // A test binary is no installed copy on macOS, so the claim refuses before any read; no
    // other platform has an item, so the claim reads Unknown there.
    assert_eq!(
        bindings::launch_command(args(&["test", background::CLAIM_OPTION])),
        Some(1)
    );
    if cfg!(target_os = "macos") {
        assert!(!background::this_copy().is_installed());
    } else {
        assert_eq!(background::this_copy(), Placement::Installed);
    }
    // Nor does a test binary reach a keychain: the platform's removal refuses before it.
    for keychain in [background::platform_keychain(), Box::new(NoKeychain)] {
        for kind in KeychainItemKind::ALL {
            assert!(keychain.remove_all(kind).is_err(), "{kind:?}");
        }
        let outcome = background::remove_keychain_items(&*keychain, &mut |_| {});
        assert_eq!(outcome.code, 1);
    }
}

#[test]
fn the_background_forms_cross_as_json() {
    let action: Action =
        serde_json::from_str(r#"{"action": "background_checked", "status": "requires_approval"}"#)
            .unwrap();
    assert_eq!(
        action,
        Action::BackgroundChecked {
            status: BackgroundStatus::RequiresApproval
        }
    );
    for (effect, kind) in [
        (Effect::CheckBackground, "check_background"),
        (Effect::RegisterBackground, "register_background"),
        (Effect::RestartRuntime, "restart_runtime"),
    ] {
        assert_eq!(
            serde_json::to_value(&effect).unwrap(),
            serde_json::json!({ "kind": kind })
        );
    }
}

#[cfg(test)]
mod update {
    use super::*;

    /// A step's outcome over the fake runtime, and how many one-second waits it slept.
    pub fn step(
        runtime: &mut FakeDrain,
        arguments: &[&str],
    ) -> (Option<LaunchOutcome>, Vec<String>, u64) {
        let item = FakeItem::new(BackgroundStatus::Enabled);
        let mut said = Vec::new();
        let mut slept = 0;
        let mut words = vec!["/tmp/.Overcoil.app.updating.1/Contents/MacOS/Overcoil"];
        words.extend_from_slice(arguments);
        let keychain = FakeKeychain::holding(1);
        let outcome = background::launch_command(
            &item,
            &item,
            runtime,
            &keychain,
            &FakePrivacy::default(),
            &Placement::Installed,
            &NoOtherCopy,
            &args(&words),
            "1.2.3",
            &mut |pause| {
                assert_eq!(pause, std::time::Duration::from_secs(1));
                slept += 1;
            },
            &mut |line| said.push(line.to_owned()),
        );
        assert!(
            item.steps.borrow().is_empty(),
            "no update step touches the background item"
        );
        assert!(
            keychain.removed.borrow().is_empty(),
            "no update step touches the keychain"
        );
        (outcome, said, slept)
    }

    pub fn ok(message: &str) -> Option<LaunchOutcome> {
        Some(LaunchOutcome {
            code: 0,
            message: message.to_owned(),
        })
    }

    pub fn failed(message: String) -> Option<LaunchOutcome> {
        Some(LaunchOutcome { code: 1, message })
    }
}

#[test]
fn the_update_drains_and_waits_for_running_runs_within_the_bound() {
    use background::DRAIN_FOR_UPDATE_OPTION;
    let mut runtime = FakeDrain::serving(vec![2, 1, 0]);
    let (outcome, said, slept) = update::step(&mut runtime, &[DRAIN_FOR_UPDATE_OPTION]);
    assert_eq!(outcome, update::ok(strings::DRAINED));
    assert_eq!(said, [strings::drain_waiting(2, 120)]);
    assert_eq!(slept, 2);
    assert!(runtime.drained);

    // No runtime serving: nothing runs, and the update goes on.
    let mut runtime = FakeDrain {
        answer: Ok(None),
        ..FakeDrain::serving(vec![])
    };
    let (outcome, said, _) = update::step(&mut runtime, &[DRAIN_FOR_UPDATE_OPTION]);
    assert_eq!(outcome, update::ok(strings::DRAIN_NO_RUNTIME));
    assert!(
        said.is_empty(),
        "the update ends on the line that says nothing runs"
    );

    // Runs outlasting the bound, or a refused drain, stop the update.
    let mut runtime = FakeDrain::serving(vec![1, 1]);
    let (outcome, _, slept) = update::step(&mut runtime, &[DRAIN_FOR_UPDATE_OPTION, "--wait", "3"]);
    assert_eq!(
        outcome,
        update::failed(strings::drain_for_update_timed_out(1))
    );
    assert_eq!(slept, 3);
    let mut runtime = FakeDrain {
        answer: Err("integrity_lockdown: fake".to_owned()),
        ..FakeDrain::serving(vec![])
    };
    let (outcome, _, _) = update::step(&mut runtime, &[DRAIN_FOR_UPDATE_OPTION]);
    assert_eq!(
        outcome,
        update::failed(format!(
            "{} integrity_lockdown: fake",
            strings::DRAIN_FOR_UPDATE_FAILED
        ))
    );
}

/// Everything a step prints: its lines as they happen, then its outcome's, as the app's
/// executable prints them.
fn printed(outcome: &LaunchOutcome, said: &[String]) -> Vec<String> {
    let mut lines = said.to_vec();
    lines.push(outcome.message.clone());
    lines
}

/// The update and the uninstall each say once that nothing runs, whether no run was running, no
/// runtime served, or the runs they waited for ended; the line that waits only while runs run.
#[test]
fn the_update_and_the_uninstall_say_once_that_nothing_runs() {
    use background::DRAIN_FOR_UPDATE_OPTION;
    let no_runtime = || FakeDrain {
        answer: Ok(None),
        ..FakeDrain::serving(vec![])
    };
    let update = |mut runtime: FakeDrain| {
        let (outcome, said, _) = update::step(&mut runtime, &[DRAIN_FOR_UPDATE_OPTION]);
        printed(&outcome.expect("the update's drain is a step"), &said)
    };
    let uninstall = |mut runtime: FakeDrain| {
        let item = FakeItem::new(BackgroundStatus::Enabled);
        let (outcome, said, _) =
            uninstall_removing(&item, &mut runtime, &FakeKeychain::holding(0), false);
        printed(&outcome, &said)
    };

    assert_eq!(
        update(FakeDrain::serving(vec![])),
        [strings::DRAINED],
        "no run running"
    );
    assert_eq!(update(no_runtime()), [strings::DRAIN_NO_RUNTIME]);
    assert_eq!(
        update(FakeDrain::serving(vec![1, 0])),
        [strings::drain_waiting(1, 120), strings::DRAINED.to_owned()]
    );
    assert_eq!(
        update(FakeDrain::serving(vec![2, 1, 0])),
        [strings::drain_waiting(2, 120), strings::DRAINED.to_owned()]
    );

    assert_eq!(
        uninstall(FakeDrain::serving(vec![])),
        [strings::DRAINED, strings::UNREGISTERED_BACKGROUND],
        "no run running"
    );
    assert_eq!(
        uninstall(no_runtime()),
        [strings::DRAIN_NO_RUNTIME, strings::UNREGISTERED_BACKGROUND]
    );
    assert_eq!(
        uninstall(FakeDrain::serving(vec![2, 1, 0])),
        [
            strings::drain_waiting(2, 10),
            strings::DRAINED.to_owned(),
            strings::UNREGISTERED_BACKGROUND.to_owned(),
        ]
    );
}

#[test]
fn the_update_waits_for_the_stopped_runtime_to_go_away() {
    use background::AWAIT_STOP_OPTION;
    let version = || Ok(Some("1.0.0".to_owned()));
    let mut runtime = FakeDrain::answering(vec![version(), version(), Ok(None)]);
    let (outcome, _, slept) = update::step(&mut runtime, &[AWAIT_STOP_OPTION]);
    assert_eq!(outcome, update::ok(strings::RUNTIME_STOPPED));
    assert_eq!(slept, 2);

    // One that keeps answering, even refusing this app, has not stopped.
    for hello in [version(), Err("approval_channel_rejected".to_owned())] {
        let mut runtime = FakeDrain::answering(vec![hello]);
        let (outcome, _, slept) = update::step(&mut runtime, &[AWAIT_STOP_OPTION, "--wait", "4"]);
        assert_eq!(outcome, update::failed(strings::runtime_still_answers(4)));
        assert_eq!(slept, 4);
        assert_eq!(runtime.hellos_said, 5);
    }
}

#[test]
fn the_update_waits_for_the_new_runtime_to_answer_as_this_build() {
    use background::{ANY_VERSION_OPTION, AWAIT_RUNTIME_OPTION};
    let new = || Ok(Some("1.2.3".to_owned()));
    let old = || Ok(Some("1.0.0".to_owned()));

    // It answers once launchd has started it.
    let mut runtime = FakeDrain::answering(vec![Ok(None), Ok(None), new()]);
    let (outcome, _, slept) = update::step(&mut runtime, &[AWAIT_RUNTIME_OPTION]);
    assert_eq!(outcome, update::ok(&strings::runtime_answers("1.2.3")));
    assert_eq!(slept, 2);

    // Another version answering is not this build, whatever the wait.
    let mut runtime = FakeDrain::answering(vec![old()]);
    let (outcome, _, slept) = update::step(&mut runtime, &[AWAIT_RUNTIME_OPTION, "--wait", "2"]);
    assert_eq!(
        outcome,
        update::failed(strings::runtime_version_differs("1.0.0", "1.2.3"))
    );
    assert_eq!(slept, 2);

    // After a rollback any version will do.
    let mut runtime = FakeDrain::answering(vec![old()]);
    let (outcome, _, _) = update::step(
        &mut runtime,
        &[AWAIT_RUNTIME_OPTION, ANY_VERSION_OPTION, "--wait", "2"],
    );
    assert_eq!(outcome, update::ok(&strings::runtime_answers("1.0.0")));

    // No runtime within the bound fails; a refusal ends the wait at once.
    let mut runtime = FakeDrain::answering(vec![]);
    let (outcome, _, slept) = update::step(&mut runtime, &[AWAIT_RUNTIME_OPTION, "--wait", "0"]);
    assert_eq!(outcome, update::failed(strings::runtime_did_not_answer(0)));
    assert_eq!(slept, 0);
    let mut runtime =
        FakeDrain::answering(vec![Ok(None), Err("incompatible_runtime: fake".to_owned())]);
    let (outcome, _, slept) = update::step(&mut runtime, &[AWAIT_RUNTIME_OPTION]);
    assert_eq!(
        outcome,
        update::failed(format!(
            "{} incompatible_runtime: fake",
            strings::RUNTIME_REFUSED_THE_APP
        ))
    );
    assert_eq!(slept, 1);
}

#[test]
fn the_update_steps_take_only_their_own_flags() {
    use background::{
        ANY_VERSION_OPTION, AWAIT_RUNTIME_OPTION, AWAIT_STOP_OPTION, DEFAULT_START_WAIT_SECONDS,
        DEFAULT_STOP_WAIT_SECONDS, DEFAULT_WAIT_SECONDS, DRAIN_FOR_UPDATE_OPTION, LaunchRequest,
        WAIT_OPTION,
    };
    let exe = "/Applications/Overcoil.app/Contents/MacOS/Overcoil";
    let request = |words: &[&str]| {
        let mut all = vec![exe];
        all.extend_from_slice(words);
        background::launch_request(&args(&all))
    };
    assert_eq!(
        request(&[DRAIN_FOR_UPDATE_OPTION]),
        LaunchRequest::DrainForUpdate {
            wait_seconds: DEFAULT_WAIT_SECONDS
        }
    );
    assert_eq!(
        request(&[AWAIT_STOP_OPTION]),
        LaunchRequest::AwaitStop {
            wait_seconds: DEFAULT_STOP_WAIT_SECONDS
        }
    );
    assert_eq!(
        request(&[AWAIT_RUNTIME_OPTION]),
        LaunchRequest::AwaitRuntime {
            wait_seconds: DEFAULT_START_WAIT_SECONDS,
            any_version: false
        }
    );
    assert_eq!(
        request(&[AWAIT_RUNTIME_OPTION, WAIT_OPTION, "9", ANY_VERSION_OPTION]),
        LaunchRequest::AwaitRuntime {
            wait_seconds: 9,
            any_version: true
        }
    );
    for usage in [
        &[DRAIN_FOR_UPDATE_OPTION, ANY_VERSION_OPTION][..],
        &[AWAIT_STOP_OPTION, WAIT_OPTION, "1", WAIT_OPTION, "2"],
        &[AWAIT_RUNTIME_OPTION, ANY_VERSION_OPTION, ANY_VERSION_OPTION],
        &[AWAIT_RUNTIME_OPTION, WAIT_OPTION, "3601"],
        &[AWAIT_RUNTIME_OPTION, DRAIN_FOR_UPDATE_OPTION],
        &[DRAIN_FOR_UPDATE_OPTION, REMOVE_KEYCHAIN_ITEMS_OPTION],
        &[AWAIT_STOP_OPTION, REMOVE_KEYCHAIN_ITEMS_OPTION],
        &["-NSDocumentRevisionsDebugMode", AWAIT_STOP_OPTION],
    ] {
        assert_eq!(request(usage), LaunchRequest::Usage, "{usage:?}");
    }
    let mut runtime = FakeDrain::serving(vec![]);
    let (outcome, _, _) = update::step(&mut runtime, &[AWAIT_STOP_OPTION, "extra"]);
    assert_eq!(
        outcome,
        Some(LaunchOutcome {
            code: 2,
            message: strings::LAUNCH_USAGE.to_owned()
        })
    );
    assert!(!runtime.drained);
}

#[test]
fn the_uninstall_unregisters_the_apps_own_login_item_once_the_runtime_is_drained() {
    // Registered, whether or not the person switched it off in System Settings.
    for status in [
        BackgroundStatus::Enabled,
        BackgroundStatus::RequiresApproval,
    ] {
        let item = FakeItem::new(BackgroundStatus::Enabled);
        let app_item = FakeItem::new(status);
        let mut runtime = FakeDrain::serving(vec![1, 0]);
        let (outcome, said, _) = uninstall_with_app(&item, &app_item, &mut runtime, 10);
        assert_eq!(outcome.code, 0, "{outcome:?}");
        assert_eq!(*app_item.steps.borrow(), ["status", "unregister"]);
        assert_eq!(*item.steps.borrow(), ["status", "unregister"]);
        assert_eq!(
            said,
            [
                strings::drain_waiting(1, 10),
                strings::DRAINED.to_owned(),
                strings::UNREGISTERED_APP_LOGIN_ITEM.to_owned()
            ]
        );
        assert!(runtime.drained);
    }

    // An app login item that isn't registered, or whose status can't be read, is left alone.
    for status in [
        BackgroundStatus::NotRegistered,
        BackgroundStatus::NotFound,
        BackgroundStatus::Unknown,
    ] {
        let item = FakeItem::new(BackgroundStatus::Enabled);
        let app_item = FakeItem::new(status);
        let mut runtime = FakeDrain::serving(vec![0]);
        let (outcome, said, _) = uninstall_with_app(&item, &app_item, &mut runtime, 10);
        assert_eq!(outcome.code, 0);
        assert_eq!(*app_item.steps.borrow(), ["status"], "{status:?}");
        assert!(!said.contains(&strings::UNREGISTERED_APP_LOGIN_ITEM.to_owned()));
    }

    // The helper's item already gone: the app's own item still goes, and nothing is drained.
    let item = FakeItem::new(BackgroundStatus::NotRegistered);
    let app_item = FakeItem::new(BackgroundStatus::Enabled);
    let mut runtime = FakeDrain::serving(vec![0]);
    let (outcome, said, _) = uninstall_with_app(&item, &app_item, &mut runtime, 10);
    assert_eq!(outcome.code, 0);
    assert_eq!(outcome.message, strings::BACKGROUND_WAS_NOT_REGISTERED);
    assert_eq!(said, [strings::UNREGISTERED_APP_LOGIN_ITEM]);
    assert_eq!(*app_item.steps.borrow(), ["status", "unregister"]);
    assert!(!runtime.drained);
}

#[test]
fn an_uninstall_refused_at_the_drain_leaves_the_apps_own_login_item_registered() {
    // Runs still running at the bound.
    let item = FakeItem::new(BackgroundStatus::Enabled);
    let app_item = FakeItem::new(BackgroundStatus::Enabled);
    let mut runtime = FakeDrain::serving(vec![1, 1]);
    let (outcome, said, slept) = uninstall_with_app(&item, &app_item, &mut runtime, 5);
    assert_eq!(
        outcome,
        LaunchOutcome {
            code: 1,
            message: strings::drain_timed_out(1)
        }
    );
    assert_eq!(slept, 5);
    assert_eq!(said, [strings::drain_waiting(1, 5)]);
    assert!(
        app_item.steps.borrow().is_empty(),
        "the app's own login item is untouched"
    );
    assert_eq!(*app_item.status.borrow(), BackgroundStatus::Enabled);
    assert_eq!(*item.steps.borrow(), ["status"]);

    // A runtime that can't be drained.
    let item = FakeItem::new(BackgroundStatus::Enabled);
    let app_item = FakeItem::new(BackgroundStatus::Enabled);
    let mut runtime = FakeDrain {
        answer: Err("approval_channel_rejected".to_owned()),
        ..FakeDrain::serving(vec![])
    };
    let (outcome, said, _) = uninstall_with_app(&item, &app_item, &mut runtime, 5);
    assert_eq!(outcome.code, 1);
    assert!(said.is_empty(), "{said:?}");
    assert!(app_item.steps.borrow().is_empty());
    assert_eq!(*item.steps.borrow(), ["status"]);

    // Once the runs end, running the step again unregisters both.
    let item = FakeItem::new(BackgroundStatus::Enabled);
    let app_item = FakeItem::new(BackgroundStatus::Enabled);
    let mut runtime = FakeDrain::serving(vec![1]);
    assert_eq!(
        uninstall_with_app(&item, &app_item, &mut runtime, 0).0.code,
        1
    );
    let mut runtime = FakeDrain::serving(vec![0]);
    assert_eq!(
        uninstall_with_app(&item, &app_item, &mut runtime, 0).0.code,
        0
    );
    assert_eq!(*app_item.steps.borrow(), ["status", "unregister"]);
    assert_eq!(*item.steps.borrow(), ["status", "status", "unregister"]);
}

#[test]
fn a_refused_app_login_item_stops_the_uninstall_before_the_helpers_item_is_unregistered() {
    let item = FakeItem::new(BackgroundStatus::Enabled);
    let mut app_item = FakeItem::new(BackgroundStatus::Enabled);
    app_item.fail = true;
    let mut runtime = FakeDrain::serving(vec![0]);
    let (outcome, _, slept) = uninstall_with_app(&item, &app_item, &mut runtime, 10);
    assert_eq!(outcome.code, 1);
    assert!(
        outcome
            .message
            .starts_with(strings::UNREGISTER_APP_LOGIN_ITEM_FAILED),
        "{}",
        outcome.message
    );
    // The drain came first, so the runtime takes no new runs until it stops, as after any
    // refusal of the step's.
    assert!(runtime.drained);
    assert_eq!(
        *item.steps.borrow(),
        ["status"],
        "the helper's item stays registered"
    );
    assert_eq!(slept, 0);
}

#[test]
fn the_apps_login_item_steps_report_what_the_platform_says() {
    let item = FakeItem::new(BackgroundStatus::NotRegistered);
    assert_eq!(
        background::check_app_item(&item),
        Action::AppLoginItemChecked {
            status: BackgroundStatus::NotRegistered,
            refused: false
        }
    );
    assert_eq!(
        background::register_app_item(&item),
        Action::AppLoginItemChecked {
            status: BackgroundStatus::Enabled,
            refused: false
        }
    );
    assert_eq!(
        background::unregister_app_item(&item),
        Action::AppLoginItemChecked {
            status: BackgroundStatus::NotRegistered,
            refused: false
        }
    );
    let mut refusing = FakeItem::new(BackgroundStatus::NotRegistered);
    refusing.fail = true;
    assert_eq!(
        background::register_app_item(&refusing),
        Action::AppLoginItemChecked {
            status: BackgroundStatus::NotRegistered,
            refused: true
        }
    );

    // A test binary is not the app's bundle, and no other platform has the item: it reads
    // Unknown, every step fails, and nothing reaches ServiceManagement.
    let unknown = Action::AppLoginItemChecked {
        status: BackgroundStatus::Unknown,
        refused: false,
    };
    assert_eq!(bindings::check_app_login_item(), unknown);
    assert_eq!(background::check_app_item(&Unsupported), unknown);
    assert_eq!(
        background::register_app_item(&Unsupported),
        Action::AppLoginItemChecked {
            status: BackgroundStatus::Unknown,
            refused: true
        }
    );
    let platform = background::platform_app_item();
    assert_eq!(platform.status(), BackgroundStatus::Unknown);
    assert!(platform.register().is_err());
    assert!(platform.unregister().is_err());
}

/// The update's end of a drain it lost (`scripts/update.sh`): it takes nothing after it, and
/// answers whether the runtime took runs again.
#[test]
fn the_undrain_step_returns_the_runtime_to_service() {
    use background::UNDRAIN_OPTION;
    let exe =
        "/Users/someone/Library/Caches/Overcoil/staged/1.2.4/Overcoil.app/Contents/MacOS/Overcoil";
    assert_eq!(
        background::launch_request(&args(&[exe, UNDRAIN_OPTION])),
        background::LaunchRequest::Undrain
    );
    assert_eq!(
        background::launch_request(&args(&[exe, UNDRAIN_OPTION, "--wait", "5"])),
        background::LaunchRequest::Usage
    );
    let mut runtime = FakeDrain::serving(vec![]);
    let outcome = background::undrain(&mut runtime);
    assert_eq!(outcome.code, 0);
    assert_eq!(outcome.message, strings::UNDRAINED);
    runtime.undrained = Ok(Some(false));
    assert_eq!(
        background::undrain(&mut runtime).message,
        strings::NOT_DRAINED
    );
    runtime.undrained = Err("refused".to_owned());
    let outcome = background::undrain(&mut runtime);
    assert_eq!(outcome.code, 1);
    assert_eq!(
        outcome.message,
        format!("{} refused", strings::UNDRAIN_FAILED)
    );
}

/// The person's check for an update now, from Terminal: it takes nothing after it, and its exit
/// and line say whether a check started and otherwise why not.
#[test]
fn the_check_for_update_step_says_whether_a_check_started() {
    use background::CHECK_FOR_UPDATE_OPTION;
    use overcoil_protocol::decisions::{CheckRefusal, DecisionCheckForUpdateResult};
    let exe = "/Applications/Overcoil.app/Contents/MacOS/Overcoil";
    assert_eq!(
        background::launch_request(&args(&[exe, CHECK_FOR_UPDATE_OPTION])),
        background::LaunchRequest::CheckForUpdate
    );
    assert_eq!(
        background::launch_request(&args(&[exe, CHECK_FOR_UPDATE_OPTION, "--wait", "5"])),
        background::LaunchRequest::Usage
    );
    let mut runtime = FakeDrain::serving(vec![]);
    runtime.checked = Ok(Some(DecisionCheckForUpdateResult {
        started: true,
        refused: None,
    }));
    let started = background::check_for_update(&mut runtime);
    assert_eq!(
        (started.code, started.message.as_str()),
        (0, strings::UPDATE_CHECK_STARTED)
    );
    for (refusal, words) in [
        (CheckRefusal::AutoUpdateOff, strings::UPDATE_CHECK_OFF),
        (
            CheckRefusal::NotInstalled,
            strings::UPDATE_CHECK_NOT_INSTALLED,
        ),
        (CheckRefusal::Draining, strings::UPDATE_CHECK_DRAINING),
        (CheckRefusal::Checking, strings::UPDATE_CHECK_CHECKING),
    ] {
        runtime.checked = Ok(Some(DecisionCheckForUpdateResult {
            started: false,
            refused: Some(refusal),
        }));
        let refused = background::check_for_update(&mut runtime);
        assert_eq!(
            (refused.code, refused.message.as_str()),
            (1, words),
            "{refusal}"
        );
    }
    // The opening's own refusals never answer the person's check; one that comes anyway is
    // named, and the step fails.
    for refusal in [CheckRefusal::InstallFailure, CheckRefusal::CheckedRecently] {
        runtime.checked = Ok(Some(DecisionCheckForUpdateResult {
            started: false,
            refused: Some(refusal),
        }));
        let refused = background::check_for_update(&mut runtime);
        assert_eq!(refused.code, 1);
        assert_eq!(
            refused.message,
            format!("{} {}", strings::UPDATE_CHECK_FAILED, refusal.as_str())
        );
    }
    runtime.checked = Ok(None);
    assert_eq!(
        background::check_for_update(&mut runtime).message,
        strings::UPDATE_CHECK_NO_RUNTIME
    );
}

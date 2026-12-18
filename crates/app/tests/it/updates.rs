//! The updater as the app sees it (`spec/scheduling/auto-update.md`, `spec/design/core-screens.md`,
//! updates): the check the app's opening asks for, the failure's row and its words, setup's
//! checkbox and what it writes, the start of a
//! staged update only when nothing runs, waits or is open and only once, the app's quit once it
//! started, the install's notification opening the menu, the program the start runs, and the
//! installed copy's own sealed checks judging the staged bundle.

use crate::support;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;

use overcoil_app::core::{Action, Effect};
use overcoil_app::programs::{Program, Started, Starter};
use overcoil_app::updating::{self, UpdateStart};
use overcoil_protocol::decisions::{
    SettingChange, StagedRelease, UpdateFailure, UpdateOutcome, UpdateStatusResult,
};
use support::{Core, World, core, shared};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn status(auto_update: bool) -> UpdateStatusResult {
        UpdateStatusResult {
            auto_update,
            staged: None,
            last_check: None,
            failure: None,
            next_check_at: Some("2026-12-17T02:00:00Z".to_owned()),
        }
    }

    pub fn failure(reason: UpdateOutcome, version: Option<&str>) -> UpdateFailure {
        UpdateFailure {
            reason,
            version: version.map(str::to_owned),
            at: "2026-12-16T02:05:00Z".to_owned(),
        }
    }

    pub fn app_with(update: Option<UpdateStatusResult>) -> (Rc<RefCell<World>>, Core) {
        let world = shared();
        world.borrow_mut().update = update;
        let mut app = core(&world);
        app.dispatch(Action::Refresh).unwrap();
        (world, app)
    }

    pub fn installs(app: &Core) -> Vec<Effect> {
        app.state()
            .effects
            .iter()
            .filter(|effect| matches!(effect, Effect::InstallUpdate { .. }))
            .cloned()
            .collect()
    }

    /// A verifier that answers as `accepts` says.
    pub struct Verifier(pub bool);

    impl updating::ReleaseVerifier for Verifier {
        fn verify(&self, _staged: &Path, _installed: &Path) -> Result<(), String> {
            if self.0 {
                Ok(())
            } else {
                Err("refused in a test".to_owned())
            }
        }
    }

    /// A starter that records what it was asked to start and starts nothing.
    #[derive(Default)]
    pub struct Recording(pub Mutex<Vec<Program>>);

    impl Starter for Recording {
        fn start(&self, program: &Program) -> std::io::Result<Started> {
            self.0.lock().unwrap().push(program.clone());
            Err(std::io::Error::other("nothing starts in a test"))
        }
    }
}

use helpers::*;

#[test]
fn every_failure_has_its_row_and_words_and_none_shows_while_the_setting_is_off() {
    let mut update = status(true);
    update.failure = Some(failure(UpdateOutcome::HashMismatch, Some("1.2.5")));
    let (world, mut app) = app_with(Some(update));
    let row = app.update_failure().expect("a failure row");
    assert_eq!(row.title, "Overcoil couldn\u{2019}t update");
    assert_eq!(row.detail, "Download doesn\u{2019}t match its checksum");
    assert_eq!(
        row.line,
        "The download of Overcoil 1.2.5 doesn\u{2019}t match its checksum, so it wasn\u{2019}t installed. Overcoil tries again tomorrow."
    );

    // Every reason the updater can name has its own words, a release named where it has one,
    // and "tries again" only where the next check may find it changed.
    for reason in UpdateOutcome::ALL {
        if !reason.is_failure() {
            continue;
        }
        let mut update = status(true);
        update.failure = Some(failure(*reason, Some("1.2.5")));
        world.borrow_mut().update = Some(update);
        app.dispatch(Action::Refresh).unwrap();
        let row = app.update_failure().unwrap();
        assert!(!row.line.contains('\''), "{reason}: {}", row.line);
        assert!(!row.detail.contains('\''), "{reason}: {}", row.detail);
        assert!(
            !row.detail.contains("tries again"),
            "{reason}: {}",
            row.detail
        );
        assert!(!row.line.contains('\u{2026}'), "{reason}: {}", row.line);
        let again = !matches!(
            reason,
            UpdateOutcome::ReleaseKeyMissing
                | UpdateOutcome::InstallFailed
                | UpdateOutcome::InstallRolledBack
        );
        assert_eq!(
            row.line.ends_with("Overcoil tries again tomorrow."),
            again,
            "{reason}: {}",
            row.line
        );
        if matches!(
            reason,
            UpdateOutcome::TagNotSigned
                | UpdateOutcome::TagInconsistent
                | UpdateOutcome::TagMissingHash
                | UpdateOutcome::DownloadFailed
                | UpdateOutcome::HashMismatch
                | UpdateOutcome::VerificationFailed
                | UpdateOutcome::StageFailed
                | UpdateOutcome::TimedOut
                | UpdateOutcome::InstallFailed
                | UpdateOutcome::InstallRolledBack
        ) {
            assert!(
                row.line.contains("Overcoil 1.2.5"),
                "{reason}: {}",
                row.line
            );
        }
    }

    // Off, the updater shows nothing.
    let mut update = status(false);
    update.failure = Some(failure(UpdateOutcome::DiskFull, None));
    world.borrow_mut().update = Some(update);
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(app.update_failure(), None);

    // A runtime that doesn't serve `update.status` reports nothing of the updater.
    let (_, app) = app_with(None);
    assert_eq!(app.update_failure(), None);
}

#[test]
fn setups_switch_writes_the_setting_off_and_on() {
    use overcoil_app::core::state::SetupBody;
    let world = shared();
    {
        let mut world = world.borrow_mut();
        world.update = Some(status(true));
        world.roots.clear();
        world.clients = Some(Vec::new());
    }
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::SetupGetStarted).unwrap();
    let folder = |app: &Core| match app.state().setup.clone().unwrap().body {
        SetupBody::Folder { folder } => folder,
        _ => panic!("the folder step"),
    };
    let switch = folder(&app).auto_update.expect("the switch");
    assert_eq!(switch.title, "Keep Overcoil up to date");
    assert_eq!(
        switch.line,
        "Each night it installs the newest signed release, once nothing is running."
    );
    assert!(switch.checked);
    assert_eq!(switch.toggle, Action::ToggleSetupAutoUpdate);

    // While no folder is registered, the switch only records the choice, which Set up writes.
    app.dispatch(Action::ToggleSetupAutoUpdate).unwrap();
    assert!(!folder(&app).auto_update.unwrap().checked);
    app.dispatch(Action::ToggleSetupAutoUpdate).unwrap();
    assert!(folder(&app).auto_update.unwrap().checked);
    assert!(world.borrow().settings_sets.is_empty());

    // Once a folder is registered, it writes the setting at once.
    world.borrow_mut().roots = shared().borrow().roots.clone();
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::ToggleSetupAutoUpdate).unwrap();
    assert!(!folder(&app).auto_update.unwrap().checked);
    app.dispatch(Action::ToggleSetupAutoUpdate).unwrap();
    assert_eq!(
        world.borrow().settings_sets,
        [
            SettingChange::AutoUpdate(false),
            SettingChange::AutoUpdate(true)
        ]
    );
}

#[test]
fn a_staged_release_starts_its_update_only_when_nothing_runs_waits_or_is_open_and_once() {
    let mut update = status(true);
    update.staged = Some(StagedRelease {
        version: "1.2.5".to_owned(),
        app: "/Users/someone/Library/Caches/Overcoil/staged/1.2.5/Overcoil.app".to_owned(),
    });
    // A run under way holds it back.
    let world = shared();
    world.borrow_mut().update = Some(update.clone());
    world.borrow_mut().runtime.runs.running = 1;
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    assert!(installs(&app).is_empty());
    // So does an open window.
    world.borrow_mut().runtime.runs.running = 0;
    app.dispatch(Action::from(
        overcoil_app::core::WindowAction::OpenCommandsWindow,
    ))
    .unwrap();
    app.dispatch(Action::Refresh).unwrap();
    assert!(installs(&app).is_empty());

    // With the setting off, nothing starts.
    let mut off = update.clone();
    off.auto_update = false;
    let idle = shared();
    idle.borrow_mut().update = Some(off);
    idle.borrow_mut().runtime.runs.running = 0;
    let mut app = core(&idle);
    app.dispatch(Action::Refresh).unwrap();
    assert!(installs(&app).is_empty());

    // Nothing running, waiting or open: the update starts, once.
    let world = shared();
    world.borrow_mut().update = Some(update);
    world.borrow_mut().runtime.runs.running = 0;
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(
        installs(&app),
        [Effect::InstallUpdate {
            staged_app: "/Users/someone/Library/Caches/Overcoil/staged/1.2.5/Overcoil.app"
                .to_owned()
        }]
    );
    app.dispatch(Action::Refresh).unwrap();
    assert!(installs(&app).is_empty());
    // Once it started, the app quits; otherwise it stays, and Needs you says the release is
    // downloaded but not installed, as the updater's `install_failed`.
    assert_eq!(app.update_failure(), None);
    app.dispatch(Action::UpdateStarted { started: false })
        .unwrap();
    assert!(!app.state().effects.contains(&Effect::QuitApp));
    assert!(app.state().effects.contains(&Effect::Log {
        line: "The staged update didn\u{2019}t start, so Overcoil stays as it is until it opens again."
            .to_owned()
    }));
    let row = app.update_failure().expect("a failure row");
    assert_eq!(
        row.line,
        "Overcoil 1.2.5 is downloaded but wasn\u{2019}t installed. It installs once nothing is running."
    );
    assert_eq!(row.detail, "Downloaded, not installed yet");
    app.dispatch(Action::Refresh).unwrap();
    assert!(app.update_failure().is_some(), "a refresh keeps it");
    assert!(installs(&app).is_empty(), "and starts nothing again");
    app.dispatch(Action::UpdateStarted { started: true })
        .unwrap();
    assert!(app.state().effects.contains(&Effect::QuitApp));
}

#[test]
fn the_installs_notification_opens_the_menu() {
    let (_, mut app) = app_with(Some(status(true)));
    app.dispatch(Action::OpenItem {
        url: "overcoil://item/update-installed".to_owned(),
    })
    .unwrap();
    assert!(app.state().effects.contains(&Effect::OpenMenu));
}

#[test]
fn the_update_runs_the_staged_bundles_own_script_only_once_the_verifier_accepts_it() {
    let home = std::env::temp_dir().join(format!("overcoil-updating-{}", std::process::id()));
    let start = UpdateStart {
        installed: PathBuf::from("/Users/someone/Applications/Overcoil.app"),
        staged_app: PathBuf::from(
            "/Users/someone/Library/Caches/Overcoil/staged/1.2.5/Overcoil.app",
        ),
        home: home.clone(),
        pid: 4242,
    };
    let program = updating::program(&start);
    assert_eq!(program.executable, Path::new("/bin/bash"));
    assert_eq!(
        program.args,
        [
            "-c",
            "exec \"$0\" \"$@\" >>\"$OC_UPDATE_LOG\" 2>&1",
            "/Users/someone/Library/Caches/Overcoil/staged/1.2.5/Overcoil.app/Contents/Resources/update/update.sh",
            "--app",
            "/Users/someone/Applications/Overcoil.app",
            "--source",
            "/Users/someone/Library/Caches/Overcoil/staged/1.2.5/Overcoil.app",
            "--after-app-quits",
            "4242",
            "--newer-only",
            "--reopen-app",
            "--outcome",
            &home
                .join("Library/Caches/Overcoil/updates/install.json")
                .to_string_lossy(),
        ]
    );
    assert_eq!(
        program.env.keys().map(String::as_str).collect::<Vec<_>>(),
        ["HOME", "OC_UPDATE_LOG", "PATH"]
    );

    // A staged bundle that isn't signed as the app is starts nothing.
    let starter = Recording::default();
    assert!(!updating::start(&starter, &Verifier(false), &start));
    assert!(!updating::start(&starter, &updating::Unverified, &start));
    assert!(starter.0.lock().unwrap().is_empty());
    // One that is starts the program; a refusal to start is no update.
    assert!(!updating::start(&starter, &Verifier(true), &start));
    assert_eq!(starter.0.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&home);
}

/// A check that accepts only when it is the installed bundle's own sealed copy that judges.
fn accepts_from_the_installed_copy(
    checks: &Path,
    staged: &Path,
    installed: &Path,
) -> Result<(), String> {
    if checks == installed.join("Contents/Resources/update/bundle-checks.sh")
        && !checks.starts_with(staged)
    {
        Ok(())
    } else {
        Err(format!("judged by {}", checks.display()))
    }
}

/// A check that refuses as `verify_release_bundle` does, with its last line.
fn refuses(_checks: &Path, staged: &Path, _installed: &Path) -> Result<(), String> {
    Err(format!("Gatekeeper rejects {}", staged.display()))
}

#[test]
fn the_installed_copys_own_checks_judge_the_staged_bundle_and_a_refusal_starts_nothing() {
    let home =
        std::env::temp_dir().join(format!("overcoil-updating-checks-{}", std::process::id()));
    let installed = PathBuf::from("/Users/someone/Applications/Overcoil.app");
    let staged_app =
        PathBuf::from("/Users/someone/Library/Caches/Overcoil/staged/1.2.5/Overcoil.app");
    assert_eq!(
        updating::sealed_checks(&installed),
        Path::new(
            "/Users/someone/Applications/Overcoil.app/Contents/Resources/update/bundle-checks.sh"
        )
    );
    use updating::ReleaseVerifier as _;
    assert_eq!(
        updating::SealedChecks::new(accepts_from_the_installed_copy)
            .verify(&staged_app, &installed),
        Ok(())
    );
    assert_eq!(
        updating::SealedChecks::new(refuses).verify(&staged_app, &installed),
        Err(format!("Gatekeeper rejects {}", staged_app.display()))
    );
    let start = UpdateStart {
        installed,
        staged_app,
        home: home.clone(),
        pid: 4242,
    };
    let starter = Recording::default();
    assert!(!updating::start(
        &starter,
        &updating::SealedChecks::new(refuses),
        &start
    ));
    assert!(starter.0.lock().unwrap().is_empty());
    assert!(!updating::start(
        &starter,
        &updating::SealedChecks::new(accepts_from_the_installed_copy),
        &start
    ));
    assert_eq!(
        starter.0.lock().unwrap().len(),
        1,
        "the accepted bundle's update starts"
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_failure_is_a_needs_you_row_whose_page_says_why_and_done_dismisses_it() {
    use overcoil_app::core::state::{DecisionBody, DecisionPage, WaitingIcon};
    let mut update = status(true);
    update.failure = Some(UpdateFailure {
        reason: UpdateOutcome::NetworkUnreachable,
        version: Some("0.10.1".to_owned()),
        at: "2026-09-15T01:00:00.000Z".to_owned(),
    });
    let world = shared();
    world.borrow_mut().update = Some(update);
    world.borrow_mut().runtime.runtime_version = "0.10.0".to_owned();
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    let menu = app.state().menu.clone().expect("a menu");
    let row = menu
        .needs_you
        .iter()
        .find(|row| row.page == DecisionPage::Update)
        .expect("the updater's row");
    assert_eq!(row.icon, WaitingIcon::Warning);
    assert_eq!(row.title, "Overcoil couldn\u{2019}t update");
    assert_eq!(row.words, "GitHub didn\u{2019}t answer");

    app.dispatch(row.open.clone()).unwrap();
    support::record_screen("engine-update-failed", &app);
    let window = app.state().decision_window.clone().expect("the window");
    let page = window.page;
    assert_eq!(page.key, DecisionPage::Update);
    assert_eq!(page.title, "Overcoil couldn\u{2019}t update");
    assert_eq!(
        page.footer,
        "Turn updates off with auto_update in Settings."
    );
    assert_eq!(page.dismiss.label, "Done");
    assert_eq!(page.decide, None);
    let DecisionBody::Update { update } = page.body else {
        panic!("the update page");
    };
    assert_eq!(
        update.line,
        "GitHub didn\u{2019}t answer. Overcoil tries again tomorrow."
    );
    let rows: Vec<(String, String)> = update
        .versions
        .iter()
        .map(|row| (row.label.clone(), row.values[0].text.clone()))
        .collect();
    assert_eq!(
        rows,
        [
            ("Installed".to_owned(), "0.10.0".to_owned()),
            ("Newest release".to_owned(), "0.10.1".to_owned())
        ]
    );
    support::record_screen("engine-menu-update-failed", &app);
    app.dispatch(Action::DismissDecision).unwrap();
    assert_eq!(app.state().decision_window, None);
    let update_rows = |app: &Core| {
        app.state()
            .menu
            .clone()
            .expect("a menu")
            .needs_you
            .iter()
            .filter(|row| row.page == DecisionPage::Update)
            .count()
    };
    assert_eq!(app.update_failure(), None, "Done dismisses the failure");
    assert_eq!(update_rows(&app), 0, "and its row goes");

    // The same check's failure, read again, stays dismissed, and so does an earlier one.
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(update_rows(&app), 0, "a refresh keeps it dismissed");
    let mut earlier = status(true);
    earlier.failure = Some(UpdateFailure {
        reason: UpdateOutcome::DownloadFailed,
        version: Some("0.10.1".to_owned()),
        at: "2026-09-14T01:00:00.000Z".to_owned(),
    });
    world.borrow_mut().update = Some(earlier);
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(
        app.update_failure(),
        None,
        "an earlier check's failure stays dismissed"
    );
    assert!(
        app.dispatch(Action::OpenDecisions {
            page: Some(DecisionPage::Update),
        })
        .is_err(),
        "a dismissed failure has no page"
    );

    // A later check that ends in a failure shows again, whatever its reason.
    let mut later = status(true);
    later.failure = Some(UpdateFailure {
        reason: UpdateOutcome::NetworkUnreachable,
        version: Some("0.10.1".to_owned()),
        at: "2026-09-16T01:00:00.000Z".to_owned(),
    });
    world.borrow_mut().update = Some(later);
    app.dispatch(Action::Refresh).unwrap();
    assert!(
        app.update_failure().is_some(),
        "a later failure shows again"
    );
    assert_eq!(update_rows(&app), 1);

    // A failure naming no release has no panel.
    let mut update = status(true);
    update.failure = Some(failure(UpdateOutcome::DiskFull, None));
    world.borrow_mut().update = Some(update);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::OpenDecisions {
        page: Some(DecisionPage::Update),
    })
    .unwrap();
    let page = app.state().decision_window.clone().unwrap().page;
    let DecisionBody::Update { update } = page.body else {
        panic!("the update page");
    };
    assert!(update.versions.is_empty());
}

/// The app's opening, at login too, asks the updater for its check once; the timer's reads and
/// a refresh never ask again. A refusal changes nothing the app shows, and a runtime that doesn't
/// serve the check leaves the launch as it was, with a line on the platform's log.
#[test]
fn the_apps_opening_asks_for_an_update_check_once() {
    use overcoil_app::core::strings;
    for at_login in [false, true] {
        let world = shared();
        let mut app = core(&world);
        assert_eq!(world.borrow().checks_on_open, 0);
        app.dispatch(Action::Launched { at_login }).unwrap();
        assert_eq!(world.borrow().checks_on_open, 1, "at_login {at_login}");
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::RefreshPending).unwrap();
        assert_eq!(world.borrow().checks_on_open, 1, "at_login {at_login}");
    }

    // With the setting off the runtime refuses it, as it refuses the person's check, and nothing
    // shows.
    let world = shared();
    world.borrow_mut().update = Some(status(false));
    let mut app = core(&world);
    app.dispatch(Action::Launched { at_login: false }).unwrap();
    assert_eq!(world.borrow().checks_on_open, 1);
    assert_eq!(app.update_failure(), None);
    assert!(
        !app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::Log { .. }))
    );

    // A runtime that serves no updater: the launch still reads everything, and says why on the
    // platform's log.
    let world = shared();
    world.borrow_mut().update = None;
    let mut app = core(&world);
    app.dispatch(Action::Launched { at_login: false }).unwrap();
    assert!(app.state().effects.iter().any(|effect| matches!(
        effect,
        Effect::Log { line } if line.starts_with(strings::UPDATE_OPEN_CHECK_FAILED)
    )));
}

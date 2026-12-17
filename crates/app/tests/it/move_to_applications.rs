//! The question a copy opened outside the Applications folders asks once a launch, over the
//! fakes, and the move behind it (`overcoil_app::moving`) over a fake system
//! (`spec/design/core-screens.md`, moving to Applications).

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use overcoil_app::core::placement::Placement;
use overcoil_app::core::{
    Action, ActionError, AppWindow, Effect, MoveFailure, MoveOutcome, strings,
};
use overcoil_app::moving::{BundleVersion, MoveRequest, MoveSystem, move_app};

use crate::support;

fn downloaded() -> Placement {
    Placement::Elsewhere {
        bundle: "/Users/someone/Downloads/Overcoil.app".to_owned(),
    }
}

#[test]
fn a_copy_elsewhere_asks_once_at_its_launch_and_brings_the_question_forward() {
    let world = support::shared();
    let mut app = support::core_placed(&world, downloaded());
    assert_eq!(app.state().move_question, None);
    app.dispatch(Action::Launched { at_login: false }).unwrap();
    let question = app.state().move_question.clone().unwrap();
    assert_eq!(question.title, "Move Overcoil to Applications?");
    assert_eq!(
        question.message,
        "Overcoil runs from your Applications folder, where it starts at login and keeps itself up to date."
    );
    assert_eq!(question.problem, None);
    assert_eq!(question.quit.label, "Quit");
    assert_eq!(question.quit.action, Action::QuitUnmoved);
    assert_eq!(question.move_app.label, "Move to Applications");
    assert_eq!(question.move_app.action, Action::MoveToApplications);
    for button in [&question.quit, &question.move_app] {
        assert!(!button.off && !button.touch_id, "{button:?}");
    }
    assert!(
        app.state().effects.contains(&Effect::RaiseWindow {
            window: AppWindow::MoveQuestion
        }),
        "{:?}",
        app.state().effects
    );
    // A later read asks nothing more and keeps it.
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(app.state().move_question, Some(question));
    // The menu's note names no path, so it is never the wrong one.
    let note = app.state().menu.clone().unwrap().stray_copy.unwrap();
    assert_eq!(note, strings::stray_copy_note());
    assert!(!note.contains('/'), "{note}");
}

#[test]
fn a_login_launch_asks_without_the_keyboard() {
    let world = support::shared();
    let mut app = support::core_placed(&world, downloaded());
    app.dispatch(Action::Launched { at_login: true }).unwrap();
    assert!(app.state().move_question.is_some());
    assert!(
        !app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::RaiseWindow { .. })),
        "{:?}",
        app.state().effects
    );
}

#[test]
fn the_installed_copy_and_a_build_folder_never_ask() {
    for placement in [
        Placement::Installed,
        Placement::Build {
            bundle: "/Users/someone/Code/overcoil/apps/macos/build/Overcoil.app".to_owned(),
        },
    ] {
        let world = support::shared();
        let mut app = support::core_placed(&world, placement.clone());
        app.dispatch(Action::Launched { at_login: false }).unwrap();
        assert_eq!(app.state().move_question, None, "{placement:?}");
        assert_eq!(
            app.dispatch(Action::MoveToApplications),
            Err(ActionError::NoMoveQuestion)
        );
        assert_eq!(
            app.dispatch(Action::QuitUnmoved),
            Err(ActionError::NoMoveQuestion)
        );
    }
}

#[test]
fn quit_quits_and_moves_nothing() {
    let world = support::shared();
    let mut app = support::core_placed(&world, downloaded());
    app.dispatch(Action::Launched { at_login: false }).unwrap();
    app.dispatch(Action::QuitUnmoved).unwrap();
    assert_eq!(app.state().effects, vec![Effect::QuitApp]);
    assert!(app.state().move_question.clone().unwrap().quit.off);
}

#[test]
fn move_asks_the_platform_and_quits_once_a_copy_in_applications_will_open() {
    for outcome in [
        MoveOutcome::Moved {
            app: "/Applications/Overcoil.app".to_owned(),
        },
        MoveOutcome::NewerInstalled {
            app: "/Applications/Overcoil.app".to_owned(),
        },
    ] {
        let world = support::shared();
        let mut app = support::core_placed(&world, downloaded());
        app.dispatch(Action::Launched { at_login: false }).unwrap();
        app.dispatch(Action::MoveToApplications).unwrap();
        assert_eq!(app.state().effects, vec![Effect::MoveToApplications]);
        let question = app.state().move_question.clone().unwrap();
        assert!(question.quit.off && question.move_app.off);
        // A second press while it moves does nothing.
        assert_eq!(
            app.dispatch(Action::MoveToApplications),
            Err(ActionError::NoMoveQuestion)
        );
        app.dispatch(Action::MoveFinished {
            outcome: outcome.clone(),
        })
        .unwrap();
        assert_eq!(app.state().effects, vec![Effect::QuitApp], "{outcome:?}");
    }
}

#[test]
fn a_failed_move_says_why_and_asks_again() {
    let failures = [
        MoveFailure::NoFolder,
        MoveFailure::InstalledOpen,
        MoveFailure::CopyFailed,
        MoveFailure::ReplaceFailed,
        MoveFailure::OpenFailed,
        MoveFailure::Unsupported,
    ];
    let mut sentences = BTreeSet::new();
    for failure in failures {
        let world = support::shared();
        let mut app = support::core_placed(&world, downloaded());
        app.dispatch(Action::Launched { at_login: false }).unwrap();
        app.dispatch(Action::MoveToApplications).unwrap();
        app.dispatch(Action::MoveFinished {
            outcome: MoveOutcome::Failed { failure },
        })
        .unwrap();
        assert!(app.state().effects.is_empty(), "{:?}", app.state().effects);
        let question = app.state().move_question.clone().unwrap();
        let problem = question.problem.clone().unwrap();
        assert_eq!(problem, strings::move_failure(failure));
        let mut straight = Vec::new();
        support::straight_apostrophes(&serde_json::Value::String(problem.clone()), &mut straight);
        assert!(straight.is_empty(), "{straight:?}");
        sentences.insert(problem);
        assert!(!question.quit.off && !question.move_app.off);
        // Move again tries again, and the problem goes while it does.
        app.dispatch(Action::MoveToApplications).unwrap();
        assert_eq!(app.state().move_question.clone().unwrap().problem, None);
    }
    assert_eq!(sentences.len(), failures.len());
    // An answer nothing asked for is refused.
    let world = support::shared();
    let mut app = support::core_placed(&world, downloaded());
    app.dispatch(Action::Launched { at_login: false }).unwrap();
    assert_eq!(
        app.dispatch(Action::MoveFinished {
            outcome: MoveOutcome::Failed {
                failure: MoveFailure::CopyFailed
            }
        }),
        Err(ActionError::NoMoveQuestion)
    );
}

/// Move To Applications Question, in light and dark, and the same question after a failure.
#[test]
fn canvas() {
    let world = support::shared();
    let mut app = support::core_placed(&world, downloaded());
    app.dispatch(Action::Launched { at_login: false }).unwrap();
    support::record_screen("engine-move-question", &app);
    app.dispatch(Action::MoveToApplications).unwrap();
    app.dispatch(Action::MoveFinished {
        outcome: MoveOutcome::Failed {
            failure: MoveFailure::ReplaceFailed,
        },
    })
    .unwrap();
    support::record_screen("engine-move-question-failed", &app);
}

// The move itself, over a fake system.

/// A file system of folders by path, with the tools' answers set per test. Every step is
/// recorded in order.
#[derive(Default)]
struct Fake {
    present: RefCell<BTreeSet<PathBuf>>,
    writable: BTreeSet<PathBuf>,
    versions: Vec<(PathBuf, BundleVersion)>,
    open: BTreeSet<PathBuf>,
    quarantined: BTreeSet<PathBuf>,
    gatekeeper_refuses: bool,
    copy_fails: bool,
    rename_fails: bool,
    open_fails: bool,
    steps: RefCell<Vec<String>>,
}

fn path(text: &str) -> PathBuf {
    PathBuf::from(text)
}

fn version(release: &[u64], build: u64) -> BundleVersion {
    BundleVersion {
        release: release.to_vec(),
        build,
    }
}

impl Fake {
    fn step(&self, text: String) {
        self.steps.borrow_mut().push(text);
    }

    fn steps(&self) -> Vec<String> {
        self.steps.borrow().clone()
    }

    fn with(mut self, present: &[&str]) -> Self {
        self.present = RefCell::new(present.iter().map(|text| path(text)).collect());
        self.writable = [path("/Applications"), path(HOME_APPS)].into();
        self
    }
}

fn refused() -> io::Error {
    io::Error::other("refused")
}

impl MoveSystem for Fake {
    fn exists(&self, path: &Path) -> bool {
        self.present.borrow().contains(path)
    }
    fn version(&self, bundle: &Path) -> Option<BundleVersion> {
        self.versions
            .iter()
            .find(|(at, _)| at == bundle)
            .map(|(_, version)| version.clone())
    }
    fn writable(&self, folder: &Path) -> bool {
        self.writable.contains(folder)
    }
    fn make_folder(&self, folder: &Path) -> io::Result<()> {
        self.step(format!("mkdir {}", folder.display()));
        self.present.borrow_mut().insert(folder.to_path_buf());
        Ok(())
    }
    fn open_from(&self, bundle: &Path) -> bool {
        self.open.contains(bundle)
    }
    fn copy(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.step(format!("ditto {} {}", from.display(), to.display()));
        if self.copy_fails {
            return Err(refused());
        }
        self.present.borrow_mut().insert(to.to_path_buf());
        Ok(())
    }
    fn quarantined(&self, bundle: &Path) -> bool {
        self.quarantined.iter().any(|from| {
            // The copy carries the attribute of the bundle it was made from.
            from == bundle || bundle.to_string_lossy().contains(".moving.")
        })
    }
    fn gatekeeper_accepts(&self, bundle: &Path) -> bool {
        self.step(format!("spctl {}", bundle.display()));
        !self.gatekeeper_refuses
    }
    fn remove_quarantine(&self, bundle: &Path) -> io::Result<()> {
        self.step(format!("unquarantine {}", bundle.display()));
        Ok(())
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.step(format!("mv {} {}", from.display(), to.display()));
        if self.rename_fails && from.to_string_lossy().contains(".moving.") {
            return Err(refused());
        }
        let mut present = self.present.borrow_mut();
        present.remove(from);
        present.insert(to.to_path_buf());
        Ok(())
    }
    fn trash(&self, path: &Path) -> io::Result<()> {
        self.step(format!("trash {}", path.display()));
        self.present.borrow_mut().remove(path);
        Ok(())
    }
    fn remove(&self, path: &Path) -> io::Result<()> {
        self.step(format!("rm {}", path.display()));
        self.present.borrow_mut().remove(path);
        Ok(())
    }
    fn open_after(&self, pid: u32, app: &Path) -> io::Result<()> {
        self.step(format!("open after {pid} {}", app.display()));
        if self.open_fails {
            return Err(refused());
        }
        Ok(())
    }
}

const HOME: &str = "/Users/someone";
const HOME_APPS: &str = "/Users/someone/Applications";
const DOWNLOADED: &str = "/Users/someone/Downloads/Overcoil.app";

fn request() -> MoveRequest {
    MoveRequest {
        bundle: path(DOWNLOADED),
        home: path(HOME),
        pid: 42,
    }
}

fn moved(fake: &Fake) -> (MoveOutcome, Vec<String>) {
    let mut lines = Vec::new();
    let outcome = move_app(fake, &request(), &mut |line| lines.push(line.to_owned()));
    (outcome, lines)
}

#[test]
fn a_download_moves_to_the_shared_folder_opens_from_there_and_goes_to_the_trash() {
    let mut fake = Fake::default().with(&[DOWNLOADED, "/Applications"]);
    fake.quarantined = [path(DOWNLOADED)].into();
    let (outcome, lines) = moved(&fake);
    assert_eq!(
        outcome,
        MoveOutcome::Moved {
            app: "/Applications/Overcoil.app".to_owned()
        }
    );
    assert_eq!(
        fake.steps(),
        [
            "ditto /Users/someone/Downloads/Overcoil.app /Applications/.Overcoil.app.moving.42",
            "spctl /Applications/.Overcoil.app.moving.42",
            "unquarantine /Applications/.Overcoil.app.moving.42",
            "mv /Applications/.Overcoil.app.moving.42 /Applications/Overcoil.app",
            "open after 42 /Applications/Overcoil.app",
            "trash /Users/someone/Downloads/Overcoil.app",
        ]
    );
    assert!(lines.is_empty(), "{lines:?}");
}

#[test]
fn a_copy_gatekeeper_refuses_keeps_its_quarantine_attribute() {
    let mut fake = Fake::default().with(&[DOWNLOADED]);
    fake.quarantined = [path(DOWNLOADED)].into();
    fake.gatekeeper_refuses = true;
    let (outcome, lines) = moved(&fake);
    assert!(matches!(outcome, MoveOutcome::Moved { .. }), "{outcome:?}");
    assert!(
        !fake
            .steps()
            .iter()
            .any(|step| step.starts_with("unquarantine")),
        "{:?}",
        fake.steps()
    );
    assert_eq!(
        lines,
        [strings::move_quarantine_kept(Path::new(
            "/Applications/.Overcoil.app.moving.42"
        ))]
    );
    // A copy that carries no attribute is never assessed.
    let fake = Fake::default().with(&[DOWNLOADED]);
    moved(&fake);
    assert!(!fake.steps().iter().any(|step| step.starts_with("spctl")));
}

#[test]
fn without_the_shared_folder_the_copy_goes_to_the_home_folder_made_for_it() {
    let mut fake = Fake::default().with(&[DOWNLOADED]);
    fake.writable = [path(HOME_APPS)].into();
    let (outcome, _) = moved(&fake);
    assert_eq!(
        outcome,
        MoveOutcome::Moved {
            app: "/Users/someone/Applications/Overcoil.app".to_owned()
        }
    );
    assert_eq!(fake.steps()[0], "mkdir /Users/someone/Applications");

    let mut fake = Fake::default().with(&[DOWNLOADED]);
    fake.writable = BTreeSet::new();
    assert_eq!(
        moved(&fake).0,
        MoveOutcome::Failed {
            failure: MoveFailure::NoFolder
        }
    );
    assert!(!fake.steps().iter().any(|step| step.starts_with("ditto")));
}

#[test]
fn an_installed_copy_is_replaced_when_older_or_the_same_and_opened_when_newer() {
    const INSTALLED: &str = "/Users/someone/Applications/Overcoil.app";
    for (theirs, replaced) in [
        (version(&[0, 9, 0], 900), true),
        (version(&[0, 10, 0], 1000), true),
        (version(&[0, 10, 0], 1001), false),
        (version(&[0, 11, 0], 1), false),
    ] {
        let mut fake = Fake::default().with(&[DOWNLOADED, INSTALLED]);
        fake.versions = vec![
            (path(DOWNLOADED), version(&[0, 10, 0], 1000)),
            (path(INSTALLED), theirs.clone()),
        ];
        let (outcome, lines) = moved(&fake);
        if replaced {
            // The installed copy is the one replaced, even with /Applications writable, so the
            // Mac never holds two; the old one goes to the Trash.
            assert_eq!(
                outcome,
                MoveOutcome::Moved {
                    app: INSTALLED.to_owned()
                },
                "{theirs:?}"
            );
            assert_eq!(
                fake.steps(),
                [
                    "ditto /Users/someone/Downloads/Overcoil.app /Users/someone/Applications/.Overcoil.app.moving.42",
                    "mv /Users/someone/Applications/Overcoil.app /Users/someone/Applications/.Overcoil.app.replaced.42",
                    "mv /Users/someone/Applications/.Overcoil.app.moving.42 /Users/someone/Applications/Overcoil.app",
                    "trash /Users/someone/Applications/.Overcoil.app.replaced.42",
                    "open after 42 /Users/someone/Applications/Overcoil.app",
                    "trash /Users/someone/Downloads/Overcoil.app",
                ]
            );
        } else {
            // A newer one is never replaced: it opens, and this copy stays.
            assert_eq!(
                outcome,
                MoveOutcome::NewerInstalled {
                    app: INSTALLED.to_owned()
                },
                "{theirs:?}"
            );
            assert_eq!(
                fake.steps(),
                ["open after 42 /Users/someone/Applications/Overcoil.app"]
            );
            assert_eq!(lines, [strings::move_newer_installed(Path::new(INSTALLED))]);
        }
    }
}

#[test]
fn an_open_installed_copy_is_left_alone() {
    const INSTALLED: &str = "/Applications/Overcoil.app";
    let mut fake = Fake::default().with(&[DOWNLOADED, INSTALLED]);
    fake.open = [path(INSTALLED)].into();
    assert_eq!(
        moved(&fake).0,
        MoveOutcome::Failed {
            failure: MoveFailure::InstalledOpen
        }
    );
    assert!(fake.steps().is_empty(), "{:?}", fake.steps());
}

#[test]
fn a_failed_step_changes_nothing_and_keeps_this_copy() {
    // The copy fails: what it left goes, and nothing else changes.
    let mut fake = Fake::default().with(&[DOWNLOADED]);
    fake.copy_fails = true;
    assert_eq!(
        moved(&fake).0,
        MoveOutcome::Failed {
            failure: MoveFailure::CopyFailed
        }
    );
    assert_eq!(
        fake.steps().last().unwrap(),
        "rm /Applications/.Overcoil.app.moving.42"
    );
    assert!(fake.exists(Path::new(DOWNLOADED)));

    // The rename into place fails: the installed copy is put back.
    const INSTALLED: &str = "/Applications/Overcoil.app";
    let mut fake = Fake::default().with(&[DOWNLOADED, INSTALLED]);
    fake.rename_fails = true;
    assert_eq!(
        moved(&fake).0,
        MoveOutcome::Failed {
            failure: MoveFailure::ReplaceFailed
        }
    );
    assert!(fake.exists(Path::new(INSTALLED)));
    assert!(fake.exists(Path::new(DOWNLOADED)));
    assert!(!fake.steps().iter().any(|step| step.starts_with("trash")));

    // Nothing can open the moved copy: this copy stays, to be quit and opened again by hand.
    let mut fake = Fake::default().with(&[DOWNLOADED]);
    fake.open_fails = true;
    assert_eq!(
        moved(&fake).0,
        MoveOutcome::Failed {
            failure: MoveFailure::OpenFailed
        }
    );
    assert!(fake.exists(Path::new("/Applications/Overcoil.app")));
    assert!(fake.exists(Path::new(DOWNLOADED)));
}

#[test]
fn a_translocated_copy_opened_from_its_place_only_loses_its_quarantine_attribute() {
    const INSTALLED: &str = "/Applications/Overcoil.app";
    let mut fake = Fake::default().with(&[INSTALLED]);
    fake.quarantined = [path(INSTALLED)].into();
    let request = MoveRequest {
        bundle: path(INSTALLED),
        home: path(HOME),
        pid: 42,
    };
    let outcome = move_app(&fake, &request, &mut |_| {});
    assert_eq!(
        outcome,
        MoveOutcome::Moved {
            app: INSTALLED.to_owned()
        }
    );
    assert_eq!(
        fake.steps(),
        [
            "spctl /Applications/Overcoil.app",
            "unquarantine /Applications/Overcoil.app",
            "open after 42 /Applications/Overcoil.app",
        ]
    );
}

#[test]
fn versions_compare_by_release_then_build() {
    let parse = |short: &str, build: Option<&str>| BundleVersion::parse(short, build).unwrap();
    assert!(parse("0.10.0", Some("1")) > parse("0.9.9", Some("900")));
    assert!(parse("0.10.0", Some("1001")) > parse("0.10.0", Some("1000")));
    assert_eq!(parse("0.10.0", None), parse("0.10.0", Some("not a number")));
    assert_eq!(BundleVersion::parse("0.10.beta", Some("1")), None);
}

#[test]
fn the_opener_waits_for_this_process_and_then_opens_the_app() {
    let script = overcoil_app::moving::open_script();
    assert!(script.contains("/bin/kill -0 \"$1\""), "{script}");
    assert!(script.contains("-lt 120"), "{script}");
    assert!(script.ends_with("exec /usr/bin/open \"$2\""), "{script}");
}

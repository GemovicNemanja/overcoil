//! Two copies in the two Applications folders (`overcoil_app::copies`, `spec/storage/layout.md`,
//! one installed copy): the rule that makes one of them the installed copy, what a launch reads
//! of the other over a fake system, and the launch steps over fakes: a launch gives way to the
//! other copy while it is open or installed, and a second copy's uninstall step and claim leave
//! both items to the installed copy. Nothing here reads a process list, a bundle or an item of
//! the Mac's.

// Its fakes are test code, so clippy treats them as such (ENGINEERING.md §5).
#![cfg(test)]

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};

use overcoil_app::background::{
    self, AppLoginItem, BackgroundItem, CLAIM_OPTION, Drain, LaunchOutcome, NoKeychain, NoPrivacy,
    REMOVE_KEYCHAIN_ITEMS_OPTION, UNREGISTER_OPTION,
};
use overcoil_app::copies::{
    CopySystem, NoOtherCopy, OtherCopies, OtherCopy, Seen, hands_over, other_copy,
    other_is_installed, other_location,
};
use overcoil_app::core::placement::Placement;
use overcoil_app::core::{BackgroundStatus, strings};
use overcoil_app::moving::BundleVersion;

const HOME: &str = "/Users/someone";
const OWN: &str = "/Users/someone/Applications/Overcoil.app";
const SHARED: &str = "/Applications/Overcoil.app";

fn version(short: &str, build: u64) -> Option<BundleVersion> {
    BundleVersion::parse(short, Some(&build.to_string()))
}

fn seen(short: &str, build: u64, runtime_runs: bool) -> Seen {
    Seen {
        version: version(short, build),
        runtime_runs,
    }
}

#[test]
fn the_runtime_then_the_later_version_then_the_shared_folder_makes_the_installed_copy() {
    let (own, shared) = (Path::new(OWN), Path::new(SHARED));
    // The copy the runtime runs from wins over a later version and over the shared folder, from
    // either side.
    assert!(!other_is_installed(
        &seen("0.10.1", 5, true),
        shared,
        &seen("0.10.2", 9, false)
    ));
    assert!(other_is_installed(
        &seen("0.10.2", 9, false),
        own,
        &seen("0.10.1", 5, true)
    ));
    assert!(!other_is_installed(
        &seen("0.10.1", 5, true),
        own,
        &seen("0.10.2", 9, false)
    ));
    // Running from neither, or from both, the later version wins, by its short version and then
    // its build.
    for runs in [false, true] {
        assert!(other_is_installed(
            &seen("0.10.1", 5, runs),
            own,
            &seen("0.10.2", 1, runs)
        ));
        assert!(!other_is_installed(
            &seen("0.10.2", 1, runs),
            shared,
            &seen("0.10.1", 9, runs)
        ));
        assert!(other_is_installed(
            &seen("0.10.1", 5, runs),
            own,
            &seen("0.10.1", 6, runs)
        ));
        assert!(!other_is_installed(
            &seen("0.10.1", 6, runs),
            shared,
            &seen("0.10.1", 5, runs)
        ));
    }
    // The same version, or one that can't be read, leaves it to the folder: /Applications wins,
    // so the two copies never both give way to each other.
    assert!(other_is_installed(
        &seen("0.10.1", 5, false),
        shared,
        &seen("0.10.1", 5, false)
    ));
    assert!(!other_is_installed(
        &seen("0.10.1", 5, false),
        own,
        &seen("0.10.1", 5, false)
    ));
    let unread = Seen::default();
    assert!(other_is_installed(
        &unread,
        shared,
        &seen("0.10.1", 5, false)
    ));
    assert!(!other_is_installed(&seen("0.10.1", 5, false), own, &unread));
}

#[test]
fn only_a_copy_in_one_applications_folder_has_another_in_the_other() {
    let home = Path::new(HOME);
    assert_eq!(
        other_location(Path::new(OWN), home),
        Some(PathBuf::from(SHARED))
    );
    assert_eq!(
        other_location(Path::new(SHARED), home),
        Some(PathBuf::from(OWN))
    );
    for elsewhere in [
        "/Users/someone/Downloads/Overcoil.app",
        "/Users/other/Applications/Overcoil.app",
        "/Applications/Other/Overcoil.app",
        "/Users/someone/Code/overcoil/apps/macos/build/Overcoil.app",
    ] {
        assert_eq!(
            other_location(Path::new(elsewhere), home),
            None,
            "{elsewhere}"
        );
    }
}

/// A Mac with the folders `present`, versions, open apps and runtimes as the test sets, and
/// every hand-over recorded.
#[derive(Default)]
struct Fake {
    present: Vec<PathBuf>,
    versions: Vec<(PathBuf, BundleVersion)>,
    open: Vec<PathBuf>,
    runtime: Vec<PathBuf>,
    opened: RefCell<Vec<(u32, PathBuf)>>,
    open_fails: bool,
}

impl Fake {
    /// Both copies there, at `own_version` and `shared_version`.
    fn both(own_version: &str, shared_version: &str) -> Self {
        let mut fake = Self::default();
        for (bundle, short) in [(OWN, own_version), (SHARED, shared_version)] {
            fake.present
                .push(Path::new(bundle).join("Contents/MacOS/Overcoil"));
            fake.versions
                .push((PathBuf::from(bundle), version(short, 1).unwrap()));
        }
        fake
    }
}

impl CopySystem for Fake {
    fn exists(&self, path: &Path) -> bool {
        self.present.iter().any(|present| present == path)
    }
    fn version(&self, bundle: &Path) -> Option<BundleVersion> {
        self.versions
            .iter()
            .find(|(at, _)| at == bundle)
            .map(|(_, version)| version.clone())
    }
    fn open_from(&self, bundle: &Path) -> bool {
        self.open.iter().any(|open| open == bundle)
    }
    fn runtime_runs_from(&self, bundle: &Path) -> bool {
        self.runtime.iter().any(|runs| runs == bundle)
    }
    fn open_after(&self, pid: u32, app: &Path) -> io::Result<()> {
        if self.open_fails {
            return Err(io::Error::other("open failed"));
        }
        self.opened.borrow_mut().push((pid, app.to_path_buf()));
        Ok(())
    }
}

#[test]
fn the_other_copy_is_read_only_when_its_app_is_there() {
    let home = Path::new(HOME);
    // Nothing, or a folder without the app's executable, in the other folder: no other copy.
    let mut fake = Fake::default();
    assert_eq!(other_copy(&fake, Path::new(OWN), home), None);
    fake.present.push(PathBuf::from(SHARED));
    assert_eq!(other_copy(&fake, Path::new(OWN), home), None);
    // A copy elsewhere has no other copy, whatever the folders hold.
    let fake = Fake::both("0.10.1", "0.10.1");
    assert_eq!(
        other_copy(
            &fake,
            Path::new("/Users/someone/Downloads/Overcoil.app"),
            home
        ),
        None
    );

    // The owner's case: 0.10.1 installed in ~/Applications with its runtime running, and the
    // cask's 0.10.1 in /Applications. From the cask's copy, the installed copy is the other one;
    // from the installed copy, the cask's is a second copy that isn't open.
    let mut fake = Fake::both("0.10.1", "0.10.1");
    fake.runtime.push(PathBuf::from(OWN));
    assert_eq!(
        other_copy(&fake, Path::new(SHARED), home),
        Some(OtherCopy {
            bundle: PathBuf::from(OWN),
            open: false,
            installed: true,
        })
    );
    assert_eq!(
        other_copy(&fake, Path::new(OWN), home),
        Some(OtherCopy {
            bundle: PathBuf::from(SHARED),
            open: false,
            installed: false,
        })
    );
    // With its app open too, the other copy is open.
    fake.open.push(PathBuf::from(OWN));
    assert!(other_copy(&fake, Path::new(SHARED), home).unwrap().open);
    // Nothing running: the same version leaves it to /Applications, a later one wins.
    let fake = Fake::both("0.10.1", "0.10.1");
    assert!(other_copy(&fake, Path::new(OWN), home).unwrap().installed);
    assert!(
        !other_copy(&fake, Path::new(SHARED), home)
            .unwrap()
            .installed
    );
    let fake = Fake::both("0.10.2", "0.10.1");
    assert!(!other_copy(&fake, Path::new(OWN), home).unwrap().installed);
    assert!(
        other_copy(&fake, Path::new(SHARED), home)
            .unwrap()
            .installed
    );
}

#[test]
fn a_launch_gives_way_to_another_copy_while_it_is_open_or_installed() {
    let copy = |open: bool, installed: bool| OtherCopy {
        bundle: PathBuf::from(OWN),
        open,
        installed,
    };
    assert!(hands_over(&copy(true, false)));
    assert!(hands_over(&copy(false, true)));
    assert!(hands_over(&copy(true, true)));
    assert!(!hands_over(&copy(false, false)));
}

/// A background item and an app login item that record every call, so a test sees that a step
/// touched neither.
struct Items {
    status: BackgroundStatus,
    calls: RefCell<Vec<&'static str>>,
}

impl Items {
    fn new(status: BackgroundStatus) -> Self {
        Self {
            status,
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl BackgroundItem for Items {
    fn status(&self) -> BackgroundStatus {
        self.calls.borrow_mut().push("status");
        self.status
    }
    fn claim(&self) -> BackgroundStatus {
        self.calls.borrow_mut().push("claim");
        self.status
    }
    fn register(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("register");
        Ok(())
    }
    fn unregister(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("unregister");
        Ok(())
    }
    fn start(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("start");
        Ok(())
    }
}

impl AppLoginItem for Items {
    fn status(&self) -> BackgroundStatus {
        self.calls.borrow_mut().push("app status");
        self.status
    }
    fn register(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("app register");
        Ok(())
    }
    fn unregister(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("app unregister");
        Ok(())
    }
}

/// A runtime that is never reached: every call fails the test.
struct Unreached;

impl Drain for Unreached {
    fn drain(&mut self) -> Result<Option<u64>, String> {
        panic!("the runtime was drained")
    }
    fn running(&mut self) -> Result<u64, String> {
        panic!("the runtime was asked")
    }
    fn answering(&mut self) -> Result<Option<String>, String> {
        panic!("the runtime was asked")
    }
    fn undrain(&mut self) -> Result<Option<bool>, String> {
        panic!("the runtime was undrained")
    }
    fn check_for_update(
        &mut self,
    ) -> Result<Option<overcoil_protocol::decisions::DecisionCheckForUpdateResult>, String> {
        panic!("the runtime was asked")
    }
}

/// The other copy the test sets, with every hand-over recorded and every look counted.
struct Other {
    copy: Option<OtherCopy>,
    fails: bool,
    looks: RefCell<u32>,
    handed: RefCell<Vec<PathBuf>>,
}

impl Other {
    fn new(copy: Option<OtherCopy>) -> Self {
        Self {
            copy,
            fails: false,
            looks: RefCell::new(0),
            handed: RefCell::new(Vec::new()),
        }
    }

    fn at_own(open: bool, installed: bool) -> Self {
        Self::new(Some(OtherCopy {
            bundle: PathBuf::from(OWN),
            open,
            installed,
        }))
    }
}

impl OtherCopies for Other {
    fn other(&self) -> Option<OtherCopy> {
        *self.looks.borrow_mut() += 1;
        self.copy.clone()
    }
    fn hand_over(&self, app: &Path) -> Result<(), String> {
        if self.fails {
            return Err("open failed".to_owned());
        }
        self.handed.borrow_mut().push(app.to_path_buf());
        Ok(())
    }
}

fn launch(
    items: &Items,
    placement: &Placement,
    copies: &dyn OtherCopies,
    arguments: &[&str],
) -> Option<LaunchOutcome> {
    let mut words = vec![format!("{SHARED}/Contents/MacOS/Overcoil")];
    words.extend(arguments.iter().map(|word| (*word).to_owned()));
    background::launch_command(
        items,
        items,
        &mut Unreached,
        &NoKeychain,
        &NoPrivacy(None),
        placement,
        copies,
        &words,
        "0.10.1",
        &mut |_| panic!("nothing is waited for"),
        &mut |line| panic!("nothing is said on the way: {line}"),
    )
}

#[test]
fn a_launch_beside_an_open_or_installed_copy_opens_it_and_quits_touching_nothing() {
    for (open, installed) in [(true, false), (false, true), (true, true)] {
        let items = Items::new(BackgroundStatus::Enabled);
        let other = Other::at_own(open, installed);
        let outcome = launch(&items, &Placement::Installed, &other, &[]);
        assert_eq!(
            outcome,
            Some(LaunchOutcome {
                code: 0,
                message: strings::handed_over(Path::new(OWN)),
            }),
            "open {open}, installed {installed}"
        );
        assert_eq!(*other.handed.borrow(), [PathBuf::from(OWN)]);
        assert!(
            items.calls.borrow().is_empty(),
            "{:?}",
            items.calls.borrow()
        );
    }

    // An open that fails still quits, touching nothing, and says why.
    let items = Items::new(BackgroundStatus::Enabled);
    let mut other = Other::at_own(false, true);
    other.fails = true;
    let outcome = launch(&items, &Placement::Installed, &other, &[]).unwrap();
    assert_eq!(outcome.code, 1);
    assert_eq!(
        outcome.message,
        strings::hand_over_failed(Path::new(OWN), "open failed")
    );
    assert!(items.calls.borrow().is_empty());
}

#[test]
fn a_launch_as_the_installed_copy_or_with_no_other_copy_opens_the_window() {
    let items = Items::new(BackgroundStatus::Enabled);
    // The other copy is neither open nor installed: this one is the installed copy.
    let other = Other::at_own(false, false);
    assert_eq!(launch(&items, &Placement::Installed, &other, &[]), None);
    assert!(other.handed.borrow().is_empty());
    assert_eq!(
        launch(&items, &Placement::Installed, &NoOtherCopy, &[]),
        None
    );
    // A copy outside the Applications folders never looks: it asks to move instead.
    let other = Other::at_own(true, true);
    for placement in [
        Placement::Elsewhere {
            bundle: "/Users/someone/Downloads/Overcoil.app".to_owned(),
        },
        Placement::Build {
            bundle: "/Users/someone/Code/overcoil/apps/macos/build/Overcoil.app".to_owned(),
        },
    ] {
        assert_eq!(launch(&items, &placement, &other, &[]), None);
    }
    assert_eq!(*other.looks.borrow(), 0);
    assert!(items.calls.borrow().is_empty());
}

#[test]
fn a_second_copys_uninstall_leaves_both_items_and_the_data_to_the_installed_copy() {
    let items = Items::new(BackgroundStatus::Enabled);
    let other = Other::at_own(true, true);
    assert_eq!(
        launch(&items, &Placement::Installed, &other, &[UNREGISTER_OPTION]),
        Some(LaunchOutcome {
            code: 0,
            message: strings::second_copy_leaves_items(Path::new(OWN)),
        })
    );
    assert_eq!(
        launch(
            &items,
            &Placement::Installed,
            &other,
            &[UNREGISTER_OPTION, REMOVE_KEYCHAIN_ITEMS_OPTION]
        ),
        Some(LaunchOutcome {
            code: 1,
            message: strings::second_copy_keeps_data(Path::new(OWN)),
        })
    );
    // Its claim refuses, with nothing read.
    assert_eq!(
        launch(&items, &Placement::Installed, &other, &[CLAIM_OPTION]),
        Some(LaunchOutcome {
            code: 1,
            message: strings::second_copy_claims_nothing(Path::new(OWN)),
        })
    );
    assert!(other.handed.borrow().is_empty());
    assert!(
        items.calls.borrow().is_empty(),
        "{:?}",
        items.calls.borrow()
    );
}

#[test]
fn the_installed_copys_uninstall_and_claim_reach_the_items_beside_a_second_copy() {
    // The other copy is open but not installed: the steps of the installed copy go on, and only
    // a launch for the window gives way.
    let other = Other::at_own(true, false);
    let items = Items::new(BackgroundStatus::NotRegistered);
    assert_eq!(
        launch(&items, &Placement::Installed, &other, &[UNREGISTER_OPTION]),
        Some(LaunchOutcome {
            code: 0,
            message: strings::BACKGROUND_WAS_NOT_REGISTERED.to_owned(),
        })
    );
    assert_eq!(*items.calls.borrow(), ["status", "app status"]);
    let items = Items::new(BackgroundStatus::Enabled);
    assert_eq!(
        launch(&items, &Placement::Installed, &other, &[CLAIM_OPTION]),
        Some(LaunchOutcome {
            code: 0,
            message: strings::background_claimed(BackgroundStatus::Enabled),
        })
    );
    assert_eq!(*items.calls.borrow(), ["claim"]);
    assert!(other.handed.borrow().is_empty());
}

#[test]
fn a_usage_error_never_looks_for_another_copy() {
    let items = Items::new(BackgroundStatus::Enabled);
    let other = Other::at_own(true, true);
    assert_eq!(
        launch(
            &items,
            &Placement::Installed,
            &other,
            &[UNREGISTER_OPTION, "extra"]
        )
        .map(|outcome| outcome.code),
        Some(2)
    );
    assert_eq!(*other.looks.borrow(), 0);
    assert!(other.handed.borrow().is_empty());
}

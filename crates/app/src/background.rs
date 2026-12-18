//! The runtime helper's background item (decision 0004): the steps a shell performs on the
//! core's behalf when the core asks with `Effect::CheckBackground`, `Effect::RegisterBackground`
//! or `Effect::RestartRuntime`, and the uninstall's unregistration, over the [`BackgroundItem`]
//! trait. The macOS implementation is `SMAppService` through the platform adapter; tests drive
//! the same steps with a fake, so what the app does with the item is tested on every platform.
//!
//! With [`REMOVE_KEYCHAIN_ITEMS_OPTION`], the uninstall's step also removes the privacy records
//! macOS keeps for each command's bundle, over the [`CommandPrivacy`] trait, and deletes the
//! keychain items Overcoil's runtime created, over the [`KeychainItems`] trait, once the item is
//! unregistered and no runtime answers (`scripts/uninstall.sh --remove-data`,
//! `spec/storage/layout.md`).
//!
//! The update's steps (`scripts/update.sh`) are here too: draining the runtime before the
//! bundles are swapped, and waiting for it to stop and, after the swap, to answer. They reach
//! only the approval endpoint, never the background item, so the new bundle's executable can run
//! them from wherever the update stages it; launchd's job is stopped and started by the script.
//! The one update step that reaches the item is [`CLAIM_OPTION`], which the installed bundle
//! runs after every swap, the rollback's included: it reads the item's status, which makes macOS
//! point the item at the bundle that read it, so launchd starts the helper from the installed
//! copy and not from a copy that was opened elsewhere and may be gone.
//!
//! Only the installed copy touches the background item or the app's own login item
//! (`core::placement`): the steps take the [`Placement`] of the copy they run in and refuse
//! from anywhere else, and the macOS items refuse to reach ServiceManagement from such a copy
//! too.
//!
//! Every step answers with the action that reports the status the platform reads afterwards, so
//! the core decides from what holds, not from what was attempted. A platform's error text goes
//! to the process's standard error and never into the state.

use std::time::Duration;

use crate::approval::{ApprovalClient, ClientError as ApprovalError};
use crate::client::Paths;
use crate::client::session::CLIENT_VERSION;
use crate::copies::OtherCopies;
use crate::core::placement::Placement;
use crate::core::{Action, BackgroundStatus, strings};

/// The app's bundle identifier: only this bundle can name the helper nested in it.
pub const APP_IDENTIFIER: &str = "dev.overcoil.app";

/// The helper's bundle identifier, which is also the label launchd gives its job.
pub const HELPER_IDENTIFIER: &str = "dev.overcoil.runtime";

/// The app executable's first argument that runs a step instead of opening the window: the
/// uninstall's unregistration.
pub const UNREGISTER_OPTION: &str = "--unregister-background";

/// With [`UNREGISTER_OPTION`]: once the item is unregistered and no runtime answers, delete the
/// keychain items Overcoil's runtime created.
pub const REMOVE_KEYCHAIN_ITEMS_OPTION: &str = "--remove-keychain-items";

/// The update's drain: the runtime takes no new runs and the running ones end, within the bound.
pub const DRAIN_FOR_UPDATE_OPTION: &str = "--drain-for-update";

/// The update's wait for the stopped runtime to stop answering.
pub const AWAIT_STOP_OPTION: &str = "--await-runtime-stop";

/// The update's wait for the started runtime to answer, as this build's version unless
/// [`ANY_VERSION_OPTION`] follows.
pub const AWAIT_RUNTIME_OPTION: &str = "--await-runtime";

/// With [`AWAIT_RUNTIME_OPTION`]: any version answering will do, as after a rollback.
pub const ANY_VERSION_OPTION: &str = "--any-version";

/// The update's claim of the background item for the installed copy, after a swap: the item's
/// status is read from the installed bundle, which points the item at that bundle, and nothing
/// else is done.
pub const CLAIM_OPTION: &str = "--claim-background";

/// The update's end of a drain it lost: a drain that found runs still running at its bound is
/// ended, so the runtime takes runs again (`decision.undrain`). It takes nothing after it.
pub const UNDRAIN_OPTION: &str = "--undrain";

/// The person's check for an update now (`decision.check_for_update`), from Terminal. It takes
/// nothing after it.
pub const CHECK_FOR_UPDATE_OPTION: &str = "--check-for-update";

/// Every option that runs a step.
const STEP_OPTIONS: [&str; 7] = [
    UNREGISTER_OPTION,
    DRAIN_FOR_UPDATE_OPTION,
    AWAIT_STOP_OPTION,
    AWAIT_RUNTIME_OPTION,
    CLAIM_OPTION,
    UNDRAIN_OPTION,
    CHECK_FOR_UPDATE_OPTION,
];

/// The helper's background item, as a platform provides it. On macOS a call on it, a status
/// read included, points the item at the bundle of the copy that made it, so only the installed
/// copy makes one (`core::placement`).
pub trait BackgroundItem {
    /// Where the item stands; `Unknown` when the platform can't say.
    fn status(&self) -> BackgroundStatus;
    /// Points the item at this copy's bundle by reading its status, and answers the status:
    /// the update's claim after a swap. It registers, starts and stops nothing.
    fn claim(&self) -> BackgroundStatus;
    /// Registers the item, which starts the helper now and at every login.
    fn register(&self) -> Result<(), String>;
    /// Unregisters the item, which stops the helper and removes its job.
    fn unregister(&self) -> Result<(), String>;
    /// Starts a helper whose job is held but not running.
    fn start(&self) -> Result<(), String>;
}

/// The app's own login item (decision 0015), as a platform provides it: while it is registered,
/// the platform opens the app at login without a window, to host the menu bar extra. The
/// platform's registration is the setting; the core keeps no copy of it.
pub trait AppLoginItem {
    /// Where the item stands; `Unknown` when the platform can't say.
    fn status(&self) -> BackgroundStatus;
    /// Registers the app as a login item.
    fn register(&self) -> Result<(), String>;
    /// Unregisters the app's login item.
    fn unregister(&self) -> Result<(), String>;
}

/// What a shell dispatches after `Effect::CheckAppLoginItem`.
pub fn check_app_item(item: &dyn AppLoginItem) -> Action {
    Action::AppLoginItemChecked {
        status: item.status(),
        refused: false,
    }
}

/// What a shell dispatches after `Effect::RegisterAppLoginItem`: the status once registering was
/// tried, and whether the platform refused it.
pub fn register_app_item(item: &dyn AppLoginItem) -> Action {
    let refused = match item.register() {
        Ok(()) => false,
        Err(reason) => {
            eprintln!("overcoil: registering the app's login item failed: {reason}");
            true
        }
    };
    Action::AppLoginItemChecked {
        status: item.status(),
        refused,
    }
}

/// What a shell dispatches after `Effect::UnregisterAppLoginItem`: the status once unregistering
/// was tried.
pub fn unregister_app_item(item: &dyn AppLoginItem) -> Action {
    if let Err(reason) = item.unregister() {
        eprintln!("overcoil: unregistering the app's login item failed: {reason}");
    }
    check_app_item(item)
}

/// The keychain items Overcoil's runtime creates (`spec/storage/layout.md`, the keychain), in
/// the order the uninstall removes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeychainItemKind {
    /// One item per secret slot, holding the slot's value.
    SecretSlots,
    /// The chain key and head.
    Chain,
}

impl KeychainItemKind {
    pub const ALL: [Self; 2] = [Self::SecretSlots, Self::Chain];
}

/// The keychain items Overcoil's runtime created, as a platform removes them.
pub trait KeychainItems {
    /// Deletes every item of the kind and answers how many it deleted, without reading any
    /// item's content. A failure leaves the items it had not reached.
    fn remove_all(&self, kind: KeychainItemKind) -> Result<usize, String>;
}

/// What every command bundle's identifier starts with, the command id following
/// (`spec/storage/layout.md`, under the application-support directory).
pub const COMMAND_BUNDLE_PREFIX: &str = "dev.overcoil.run.";

/// The bundles the runtime made for commands' runs without approval, each with the identifier
/// macOS keeps its privacy records by (decision 0028): every `<command id>.app` folder under
/// `<support>/bash/commands`, and under its `.removing` folder, where one waits while its records
/// can't be removed. A link or a name that isn't a command id is no bundle of the runtime's.
pub fn command_bundles(support: &std::path::Path) -> Vec<(std::path::PathBuf, String)> {
    let commands = support.join("bash").join("commands");
    let mut bundles: Vec<(std::path::PathBuf, String)> =
        [commands.clone(), commands.join(".removing")]
            .iter()
            .flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten())
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let id = name.strip_suffix(".app")?;
                is_command_id(id).then(|| (entry.path(), format!("{COMMAND_BUNDLE_PREFIX}{id}")))
            })
            .collect();
    bundles.sort();
    bundles
}

/// Whether `text` is a command id, a lowercase UUID (`spec/format/frontmatter.schema.json`).
fn is_command_id(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups.iter().all(|group| {
            group
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// The privacy records macOS keeps for the commands' bundles, as a platform removes them.
pub trait CommandPrivacy {
    /// Every command's bundle under the support directory, with its identifier
    /// ([`command_bundles`]).
    fn bundles(&self) -> Vec<(std::path::PathBuf, String)>;
    /// Removes the records macOS keeps for the bundle at `bundle`, whose identifier is
    /// `identifier`: the bundle registered with LaunchServices, every service reset for the
    /// identifier, and the bundle registered no more.
    fn forget(&self, bundle: &std::path::Path, identifier: &str) -> Result<(), String>;
}

/// The uninstall's removal of the commands' privacy records, before the support directory goes
/// (`spec/storage/layout.md`, uninstalling): each bundle's records removed, a line saying how
/// many went, and a line for each bundle whose records stay. It never stops the step: a record
/// that stays is the person's to remove in System Settings, like the shared copy's.
pub fn remove_privacy_records(privacy: &dyn CommandPrivacy, say: &mut dyn FnMut(&str)) {
    let mut removed = 0;
    for (bundle, identifier) in privacy.bundles() {
        match privacy.forget(&bundle, &identifier) {
            Ok(()) => removed += 1,
            Err(reason) => say(&strings::privacy_records_kept(
                &bundle.to_string_lossy(),
                &reason,
            )),
        }
    }
    say(&strings::privacy_records_removed(removed));
}

/// What a shell dispatches after `Effect::CheckBackground`.
pub fn check(item: &dyn BackgroundItem) -> Action {
    Action::BackgroundChecked {
        status: item.status(),
    }
}

/// What a shell dispatches after `Effect::RegisterBackground`: the status once registering was
/// tried.
pub fn register(item: &dyn BackgroundItem) -> Action {
    if let Err(reason) = item.register() {
        eprintln!("overcoil: registering the background item failed: {reason}");
    }
    check(item)
}

/// What a shell dispatches after `Effect::RestartRuntime`: the status once starting the helper
/// was tried.
pub fn restart(item: &dyn BackgroundItem) -> Action {
    if let Err(reason) = item.start() {
        eprintln!("overcoil: starting the runtime failed: {reason}");
    }
    check(item)
}

/// The update's claim: from the installed copy, the item's status read, which points the item
/// at this copy, and the line saying what macOS reports; from a copy anywhere else, a refusal
/// with nothing read. A status the platform can't read fails the step, so the update says the
/// item may still name another copy.
pub fn claim(item: &dyn BackgroundItem, placement: &Placement) -> LaunchOutcome {
    if let Some(refused) = elsewhere(placement) {
        return refused;
    }
    match item.claim() {
        BackgroundStatus::Unknown => LaunchOutcome {
            code: 1,
            message: strings::BACKGROUND_CLAIM_UNREAD.to_owned(),
        },
        status => LaunchOutcome {
            code: 0,
            message: strings::background_claimed(status),
        },
    }
}

/// The refusal of a step that would touch the background item from a copy outside the installed
/// locations; none for the installed copy.
fn elsewhere(placement: &Placement) -> Option<LaunchOutcome> {
    match placement {
        Placement::Installed => None,
        Placement::Build { bundle } | Placement::Elsewhere { bundle } => Some(LaunchOutcome {
            code: 1,
            message: strings::stray_copy_refused(bundle),
        }),
    }
}

/// How a step the app's executable ran from its arguments ended: the exit code and the line it
/// prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchOutcome {
    pub code: i32,
    pub message: String,
}

/// How long the uninstall and update steps wait for running runs by default, and at most.
pub const DEFAULT_WAIT_SECONDS: u64 = 120;
pub const MAX_WAIT_SECONDS: u64 = 3600;

/// How long the update waits by default for the stopped runtime to go away.
pub const DEFAULT_STOP_WAIT_SECONDS: u64 = 30;

/// How long the update waits by default for the started runtime to answer.
pub const DEFAULT_START_WAIT_SECONDS: u64 = 60;

/// Why the runtime was not drained with nothing running.
enum Undrained {
    /// The drain itself, or a read of the running count, failed.
    Failed(String),
    /// Runs were still running at the bound.
    Running(u64),
}

/// Drains the runtime and waits up to `wait_seconds` for its running runs to end, polling once
/// a second through `sleep`, saying the runs it waits for before it waits. Answers the line that
/// says nothing runs, unsaid, so the update can end on it and the uninstall say it before it
/// goes on, each once.
fn drain_and_wait(
    runtime: &mut dyn Drain,
    wait_seconds: u64,
    sleep: &mut dyn FnMut(Duration),
    say: &mut dyn FnMut(&str),
) -> Result<&'static str, Undrained> {
    match runtime.drain().map_err(Undrained::Failed)? {
        None => Ok(strings::DRAIN_NO_RUNTIME),
        Some(0) => Ok(strings::DRAINED),
        Some(mut running) => {
            say(&strings::drain_waiting(running, wait_seconds));
            let mut waited = 0;
            while running > 0 && waited < wait_seconds {
                sleep(Duration::from_secs(1));
                waited += 1;
                running = runtime.running().map_err(Undrained::Failed)?;
            }
            if running > 0 {
                return Err(Undrained::Running(running));
            }
            Ok(strings::DRAINED)
        }
    }
}

/// The runtime as the uninstall step drains it (`decision.drain`).
pub trait Drain {
    /// Stops the runtime taking runs and answers how many it holds running; `None` when no
    /// runtime serves, so nothing runs under it.
    fn drain(&mut self) -> Result<Option<u64>, String>;
    /// How many runs the drained runtime still holds running; 0 once it no longer serves.
    fn running(&mut self) -> Result<u64, String>;
    /// Says hello on a new session: the product version of the runtime that answers, `None`
    /// when none does, and an error when one answers but refuses this app.
    fn answering(&mut self) -> Result<Option<String>, String>;
    /// Ends a drain, so the runtime takes runs again: whether it was draining, `None` when no
    /// runtime serves.
    fn undrain(&mut self) -> Result<Option<bool>, String>;
    /// Has the updater check now: the runtime's answer, `None` when no runtime serves.
    fn check_for_update(
        &mut self,
    ) -> Result<Option<overcoil_protocol::decisions::DecisionCheckForUpdateResult>, String>;
}

/// Drains the runtime when the helper's item is registered and waits up to `wait_seconds` for
/// its running runs to end, polling once a second through `sleep`; only then unregisters the
/// app's own login item, when the platform reports it registered (decision 0015), and then the
/// helper's item (decision 0040). Each line on the way goes to `say` as it happens; the outcome
/// carries the last. An item that isn't registered is left as it is, and nothing is drained when
/// the helper's isn't, so running the step twice succeeds both times. A runtime that can't be
/// drained, or runs still running at the bound, stop the step before either item is
/// unregistered, and a platform that refuses to unregister the app's login item stops it before
/// the helper's item is; the runtime then keeps taking no runs until it stops.
pub fn unregister_for_uninstall(
    item: &dyn BackgroundItem,
    app_item: &dyn AppLoginItem,
    runtime: &mut dyn Drain,
    wait_seconds: u64,
    sleep: &mut dyn FnMut(Duration),
    say: &mut dyn FnMut(&str),
) -> LaunchOutcome {
    let fail = |message: String| LaunchOutcome { code: 1, message };
    let helper_registered = !matches!(
        item.status(),
        BackgroundStatus::NotRegistered | BackgroundStatus::NotFound
    );
    // The drain comes before anything is unregistered, so an uninstall refused for the runs
    // still running leaves both login items as they were.
    if helper_registered {
        match drain_and_wait(runtime, wait_seconds, sleep, say) {
            Ok(drained) => say(drained),
            Err(Undrained::Failed(reason)) => {
                return fail(format!("{} {reason}", strings::DRAIN_FAILED));
            }
            Err(Undrained::Running(running)) => return fail(strings::drain_timed_out(running)),
        }
    }
    // Registered, whether or not the person switched it off in System Settings. A status the
    // platform can't read is not one it reports registered.
    if matches!(
        app_item.status(),
        BackgroundStatus::Enabled | BackgroundStatus::RequiresApproval
    ) {
        match app_item.unregister() {
            Ok(()) => say(strings::UNREGISTERED_APP_LOGIN_ITEM),
            Err(reason) => {
                return fail(format!(
                    "{} {reason}",
                    strings::UNREGISTER_APP_LOGIN_ITEM_FAILED
                ));
            }
        }
    }
    if !helper_registered {
        return LaunchOutcome {
            code: 0,
            message: strings::BACKGROUND_WAS_NOT_REGISTERED.to_owned(),
        };
    }
    match item.unregister() {
        Ok(()) => LaunchOutcome {
            code: 0,
            message: strings::UNREGISTERED_BACKGROUND.to_owned(),
        },
        Err(reason) => fail(format!(
            "{} {reason}",
            strings::UNREGISTER_BACKGROUND_FAILED
        )),
    }
}

/// What the app executable's arguments ask for, after its own path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchRequest {
    /// Open the window.
    Window,
    /// The uninstall step, waiting up to the given seconds for running runs, and deleting the
    /// keychain items Overcoil's runtime created afterwards when `remove_keychain_items`.
    Unregister {
        wait_seconds: u64,
        remove_keychain_items: bool,
    },
    /// The update's drain, waiting up to the given seconds for running runs.
    DrainForUpdate { wait_seconds: u64 },
    /// The update's wait for the runtime to stop answering.
    AwaitStop { wait_seconds: u64 },
    /// The update's wait for the runtime to answer, as this build's version unless
    /// `any_version`.
    AwaitRuntime {
        wait_seconds: u64,
        any_version: bool,
    },
    /// The update's claim of the background item for the installed copy.
    Claim,
    /// The update's end of a drain it lost.
    Undrain,
    /// The person's check for an update now.
    CheckForUpdate,
    /// A step's option with arguments it doesn't take, or another option before it.
    Usage,
}

/// Reads the arguments. A step's option comes first, followed by `--wait <seconds>` up to
/// [`MAX_WAIT_SECONDS`], for [`AWAIT_RUNTIME_OPTION`] [`ANY_VERSION_OPTION`], and for
/// [`UNREGISTER_OPTION`] [`REMOVE_KEYCHAIN_ITEMS_OPTION`], each at most once and in any order;
/// [`CLAIM_OPTION`] takes nothing after it. Anything without a step's option, such as the
/// arguments a debugger or the system adds, opens the window.
pub fn launch_request(arguments: &[String]) -> LaunchRequest {
    let rest = arguments.get(1..).unwrap_or_default();
    let Some((option, flags)) = rest.split_first() else {
        return LaunchRequest::Window;
    };
    if [CLAIM_OPTION, UNDRAIN_OPTION, CHECK_FOR_UPDATE_OPTION].contains(&option.as_str()) {
        return match (option.as_str(), flags.is_empty()) {
            (CLAIM_OPTION, true) => LaunchRequest::Claim,
            (UNDRAIN_OPTION, true) => LaunchRequest::Undrain,
            (_, true) => LaunchRequest::CheckForUpdate,
            _ => LaunchRequest::Usage,
        };
    }
    let default_wait = match option.as_str() {
        UNREGISTER_OPTION | DRAIN_FOR_UPDATE_OPTION => DEFAULT_WAIT_SECONDS,
        AWAIT_STOP_OPTION => DEFAULT_STOP_WAIT_SECONDS,
        AWAIT_RUNTIME_OPTION => DEFAULT_START_WAIT_SECONDS,
        _ if rest
            .iter()
            .any(|argument| STEP_OPTIONS.contains(&argument.as_str())) =>
        {
            return LaunchRequest::Usage;
        }
        _ => return LaunchRequest::Window,
    };
    let mut wait_seconds = None;
    let mut any_version = false;
    let mut remove_keychain_items = false;
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            WAIT_OPTION if wait_seconds.is_none() => {
                match flags.next().map(|seconds| seconds.parse::<u64>()) {
                    Some(Ok(seconds)) if seconds <= MAX_WAIT_SECONDS => {
                        wait_seconds = Some(seconds);
                    }
                    _ => return LaunchRequest::Usage,
                }
            }
            ANY_VERSION_OPTION if option == AWAIT_RUNTIME_OPTION && !any_version => {
                any_version = true;
            }
            REMOVE_KEYCHAIN_ITEMS_OPTION
                if option == UNREGISTER_OPTION && !remove_keychain_items =>
            {
                remove_keychain_items = true;
            }
            _ => return LaunchRequest::Usage,
        }
    }
    let wait_seconds = wait_seconds.unwrap_or(default_wait);
    match option.as_str() {
        UNREGISTER_OPTION => LaunchRequest::Unregister {
            wait_seconds,
            remove_keychain_items,
        },
        DRAIN_FOR_UPDATE_OPTION => LaunchRequest::DrainForUpdate { wait_seconds },
        AWAIT_STOP_OPTION => LaunchRequest::AwaitStop { wait_seconds },
        _ => LaunchRequest::AwaitRuntime {
            wait_seconds,
            any_version,
        },
    }
}

/// The uninstall step: [`unregister_for_uninstall`], then, when `remove_keychain_items`, a wait
/// of up to [`DEFAULT_STOP_WAIT_SECONDS`] for no runtime to answer, [`remove_privacy_records`]
/// and [`remove_keychain_items`].
/// A failed unregistration, or a runtime that still answers, deletes nothing, so the keychain
/// items never go while a runtime could use them.
#[expect(
    clippy::too_many_arguments,
    reason = "each platform piece the step reaches is its own parameter, so a test passes a fake for each"
)]
pub fn uninstall(
    item: &dyn BackgroundItem,
    app_item: &dyn AppLoginItem,
    runtime: &mut dyn Drain,
    keychain: &dyn KeychainItems,
    privacy: &dyn CommandPrivacy,
    wait_seconds: u64,
    remove_keychain_items_too: bool,
    sleep: &mut dyn FnMut(Duration),
    say: &mut dyn FnMut(&str),
) -> LaunchOutcome {
    let unregistered = unregister_for_uninstall(item, app_item, runtime, wait_seconds, sleep, say);
    if unregistered.code != 0 || !remove_keychain_items_too {
        return unregistered;
    }
    say(&unregistered.message);
    if await_stop(runtime, DEFAULT_STOP_WAIT_SECONDS, sleep).code != 0 {
        return LaunchOutcome {
            code: 1,
            message: strings::keychain_kept_while_runtime_answers(DEFAULT_STOP_WAIT_SECONDS),
        };
    }
    // With no runtime left to write a bundle, every command's records go before the support
    // directory does.
    remove_privacy_records(privacy, say);
    remove_keychain_items(keychain, say)
}

/// Deletes the keychain items Overcoil's runtime created, kind by kind in
/// [`KeychainItemKind::ALL`]'s order, saying how many of each went. The first kind that fails
/// stops the step; what went before it stays gone, and running the step again takes up the
/// rest.
pub fn remove_keychain_items(
    keychain: &dyn KeychainItems,
    say: &mut dyn FnMut(&str),
) -> LaunchOutcome {
    for kind in KeychainItemKind::ALL {
        match keychain.remove_all(kind) {
            Ok(count) => say(&strings::keychain_items_removed(kind, count)),
            Err(reason) => {
                return LaunchOutcome {
                    code: 1,
                    message: format!("{} {reason}", strings::KEYCHAIN_REMOVAL_FAILED),
                };
            }
        }
    }
    LaunchOutcome {
        code: 0,
        message: strings::KEYCHAIN_ITEMS_REMOVED.to_owned(),
    }
}

/// The update's drain: the runtime takes no new runs and the running ones end within
/// `wait_seconds`, its last line the one that says nothing runs. Nothing is stopped or swapped
/// here; a failure leaves the runtime drained until it stops, as the uninstall's does.
pub fn drain_for_update(
    runtime: &mut dyn Drain,
    wait_seconds: u64,
    sleep: &mut dyn FnMut(Duration),
    say: &mut dyn FnMut(&str),
) -> LaunchOutcome {
    match drain_and_wait(runtime, wait_seconds, sleep, say) {
        Ok(drained) => LaunchOutcome {
            code: 0,
            message: drained.to_owned(),
        },
        Err(Undrained::Failed(reason)) => LaunchOutcome {
            code: 1,
            message: format!("{} {reason}", strings::DRAIN_FOR_UPDATE_FAILED),
        },
        Err(Undrained::Running(running)) => LaunchOutcome {
            code: 1,
            message: strings::drain_for_update_timed_out(running),
        },
    }
}

/// The update's end of a drain it lost (`decision.undrain`): the runtime takes runs again.
pub fn undrain(runtime: &mut dyn Drain) -> LaunchOutcome {
    match runtime.undrain() {
        Ok(Some(true)) => LaunchOutcome {
            code: 0,
            message: strings::UNDRAINED.to_owned(),
        },
        Ok(Some(false) | None) => LaunchOutcome {
            code: 0,
            message: strings::NOT_DRAINED.to_owned(),
        },
        Err(reason) => LaunchOutcome {
            code: 1,
            message: format!("{} {reason}", strings::UNDRAIN_FAILED),
        },
    }
}

/// The person's check for an update now (`decision.check_for_update`): its line, and exit 1 when
/// no check starts.
pub fn check_for_update(runtime: &mut dyn Drain) -> LaunchOutcome {
    use overcoil_protocol::decisions::CheckRefusal;
    let failed = |message: String| LaunchOutcome { code: 1, message };
    match runtime.check_for_update() {
        Ok(Some(answer)) => match answer.refused {
            None => LaunchOutcome {
                code: 0,
                message: strings::UPDATE_CHECK_STARTED.to_owned(),
            },
            Some(CheckRefusal::AutoUpdateOff) => failed(strings::UPDATE_CHECK_OFF.to_owned()),
            Some(CheckRefusal::NotInstalled) => {
                failed(strings::UPDATE_CHECK_NOT_INSTALLED.to_owned())
            }
            Some(CheckRefusal::Draining) => failed(strings::UPDATE_CHECK_DRAINING.to_owned()),
            Some(CheckRefusal::Checking) => failed(strings::UPDATE_CHECK_CHECKING.to_owned()),
            // These answer only the check the app's opening asks for, never the person's; a
            // runtime that sends one anyway is named as it said it.
            Some(refusal @ (CheckRefusal::InstallFailure | CheckRefusal::CheckedRecently)) => {
                failed(format!("{} {refusal}", strings::UPDATE_CHECK_FAILED))
            }
        },
        Ok(None) => failed(strings::UPDATE_CHECK_NO_RUNTIME.to_owned()),
        Err(reason) => failed(format!("{} {reason}", strings::UPDATE_CHECK_FAILED)),
    }
}

/// The update's wait, once the runtime was asked to stop, until no runtime answers, polling
/// once a second within `wait_seconds`.
pub fn await_stop(
    runtime: &mut dyn Drain,
    wait_seconds: u64,
    sleep: &mut dyn FnMut(Duration),
) -> LaunchOutcome {
    let mut waited = 0;
    loop {
        if let Ok(None) = runtime.answering() {
            return LaunchOutcome {
                code: 0,
                message: strings::RUNTIME_STOPPED.to_owned(),
            };
        }
        if waited >= wait_seconds {
            return LaunchOutcome {
                code: 1,
                message: strings::runtime_still_answers(wait_seconds),
            };
        }
        sleep(Duration::from_secs(1));
        waited += 1;
    }
}

/// The update's wait, once the runtime was started, until it answers as `expected`, or as any
/// version when that is `None`, polling once a second within `wait_seconds`. A runtime that
/// answers but refuses this app ends the wait at once.
pub fn await_runtime(
    runtime: &mut dyn Drain,
    expected: Option<&str>,
    wait_seconds: u64,
    sleep: &mut dyn FnMut(Duration),
) -> LaunchOutcome {
    let mut waited = 0;
    let mut seen: Option<String> = None;
    loop {
        match runtime.answering() {
            Ok(Some(version)) if expected.is_none_or(|expected| expected == version) => {
                return LaunchOutcome {
                    code: 0,
                    message: strings::runtime_answers(&version),
                };
            }
            Ok(Some(version)) => seen = Some(version),
            Ok(None) => {}
            Err(reason) => {
                return LaunchOutcome {
                    code: 1,
                    message: format!("{} {reason}", strings::RUNTIME_REFUSED_THE_APP),
                };
            }
        }
        if waited >= wait_seconds {
            let message = match (seen, expected) {
                (Some(seen), Some(expected)) => strings::runtime_version_differs(&seen, expected),
                _ => strings::runtime_did_not_answer(wait_seconds),
            };
            return LaunchOutcome { code: 1, message };
        }
        sleep(Duration::from_secs(1));
        waited += 1;
    }
}

/// The option that bounds the uninstall step's wait.
pub const WAIT_OPTION: &str = "--wait";

/// The step the app's executable runs instead of opening its window, or `None` to open it.
/// `placement` is where this copy runs from: the steps that reach the background item or the
/// app's own login item, the uninstall's and the claim, refuse from anywhere but an installed
/// location, with nothing drained, read or unregistered. `copies` is the copy in the other
/// Applications folder (`crate::copies`): a launch for the window gives way to it while it is open
/// or the installed copy, opening it once this process ends, and while it is the installed copy
/// the uninstall's step leaves both items to it and succeeds, refusing only to delete the
/// keychain items its runtime uses, and the claim refuses. `version` is this build's product
/// version, which [`AWAIT_RUNTIME_OPTION`] expects.
#[expect(
    clippy::too_many_arguments,
    reason = "each platform piece the step reaches is its own parameter, so a test passes a fake for each"
)]
pub fn launch_command(
    item: &dyn BackgroundItem,
    app_item: &dyn AppLoginItem,
    runtime: &mut dyn Drain,
    keychain: &dyn KeychainItems,
    privacy: &dyn CommandPrivacy,
    placement: &Placement,
    copies: &dyn OtherCopies,
    arguments: &[String],
    version: &str,
    sleep: &mut dyn FnMut(Duration),
    say: &mut dyn FnMut(&str),
) -> Option<LaunchOutcome> {
    let request = launch_request(arguments);
    // Only a copy in an Applications folder can have another in the other one, and only the
    // launch and the steps on the items ask about it.
    let other = match request {
        LaunchRequest::Window | LaunchRequest::Unregister { .. } | LaunchRequest::Claim
            if placement.is_installed() =>
        {
            copies.other()
        }
        _ => None,
    };
    let installed_elsewhere = other.as_ref().filter(|other| other.installed);
    match request {
        LaunchRequest::Window => other
            .filter(crate::copies::hands_over)
            .map(|other| hand_over(copies, &other.bundle)),
        LaunchRequest::Usage => Some(LaunchOutcome {
            code: 2,
            message: strings::LAUNCH_USAGE.to_owned(),
        }),
        LaunchRequest::Unregister { .. } if !placement.is_installed() => elsewhere(placement),
        LaunchRequest::Unregister {
            remove_keychain_items,
            ..
        } if installed_elsewhere.is_some() => installed_elsewhere.map(|installed| LaunchOutcome {
            code: i32::from(remove_keychain_items),
            message: if remove_keychain_items {
                strings::second_copy_keeps_data(&installed.bundle)
            } else {
                strings::second_copy_leaves_items(&installed.bundle)
            },
        }),
        LaunchRequest::Claim => Some(match installed_elsewhere {
            Some(installed) => LaunchOutcome {
                code: 1,
                message: strings::second_copy_claims_nothing(&installed.bundle),
            },
            None => claim(item, placement),
        }),
        LaunchRequest::Undrain => Some(undrain(runtime)),
        LaunchRequest::CheckForUpdate => Some(check_for_update(runtime)),
        LaunchRequest::Unregister {
            wait_seconds,
            remove_keychain_items,
        } => Some(uninstall(
            item,
            app_item,
            runtime,
            keychain,
            privacy,
            wait_seconds,
            remove_keychain_items,
            sleep,
            say,
        )),
        LaunchRequest::DrainForUpdate { wait_seconds } => {
            Some(drain_for_update(runtime, wait_seconds, sleep, say))
        }
        LaunchRequest::AwaitStop { wait_seconds } => Some(await_stop(runtime, wait_seconds, sleep)),
        LaunchRequest::AwaitRuntime {
            wait_seconds,
            any_version,
        } => Some(await_runtime(
            runtime,
            (!any_version).then_some(version),
            wait_seconds,
            sleep,
        )),
    }
}

/// A launch's hand-over to the copy at `app` in the other Applications folder: it opens once this
/// process ends, and this process ends with the line that says so, or with why it couldn't.
fn hand_over(copies: &dyn OtherCopies, app: &std::path::Path) -> LaunchOutcome {
    match copies.hand_over(app) {
        Ok(()) => LaunchOutcome {
            code: 0,
            message: strings::handed_over(app),
        },
        Err(reason) => LaunchOutcome {
            code: 1,
            message: strings::hand_over_failed(app, &reason),
        },
    }
}

/// The runtime reached over the approval endpoint as the app principal, connected on the
/// first call. A runtime that isn't there is one that runs nothing.
pub struct ChannelDrain {
    paths: Paths,
    uid: u32,
    client: Option<ApprovalClient>,
}

impl ChannelDrain {
    pub fn new(paths: Paths, uid: u32) -> Self {
        Self {
            paths,
            uid,
            client: None,
        }
    }
}

impl Drain for ChannelDrain {
    fn drain(&mut self) -> Result<Option<u64>, String> {
        let socket = self.paths.approval_socket();
        let mut client = match ApprovalClient::connect(&socket, self.uid, CLIENT_VERSION) {
            Ok(client) => client,
            Err(ApprovalError::Unavailable(_)) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let drained = client.drain().map_err(|error| error.to_string())?;
        self.client = Some(client);
        Ok(Some(drained.running))
    }

    fn answering(&mut self) -> Result<Option<String>, String> {
        let socket = self.paths.approval_socket();
        match ApprovalClient::connect(&socket, self.uid, CLIENT_VERSION) {
            Ok(client) => Ok(Some(client.runtime_version().to_owned())),
            // A runtime going away, or not there, answers nothing.
            Err(ApprovalError::Unavailable(_) | ApprovalError::Io(_)) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn check_for_update(
        &mut self,
    ) -> Result<Option<overcoil_protocol::decisions::DecisionCheckForUpdateResult>, String> {
        let socket = self.paths.approval_socket();
        let mut client = match ApprovalClient::connect(&socket, self.uid, CLIENT_VERSION) {
            Ok(client) => client,
            Err(ApprovalError::Unavailable(_)) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        client
            .check_for_update(false)
            .map(Some)
            .map_err(|error| error.to_string())
    }

    fn undrain(&mut self) -> Result<Option<bool>, String> {
        let socket = self.paths.approval_socket();
        let mut client = match ApprovalClient::connect(&socket, self.uid, CLIENT_VERSION) {
            Ok(client) => client,
            Err(ApprovalError::Unavailable(_)) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let undrained = client.undrain().map_err(|error| error.to_string())?;
        Ok(Some(undrained.draining))
    }

    fn running(&mut self) -> Result<u64, String> {
        let Some(client) = self.client.as_mut() else {
            return Ok(0);
        };
        match client.runtime_status() {
            // A service's run takes no place in the running limit, but the drain waits for it
            // as for any run past its boundary, as the drain's own count does.
            Ok(status) => Ok(status.runs.running + status.runs.serving),
            // A runtime that stopped serving runs nothing.
            Err(ApprovalError::Unavailable(_) | ApprovalError::Io(_) | ApprovalError::Unsent) => {
                Ok(0)
            }
            Err(error) => Err(error.to_string()),
        }
    }
}

/// A runtime that can't be reached for want of the platform's identity: draining fails, so
/// nothing is unregistered.
pub struct NoIdentity(pub String);

impl Drain for NoIdentity {
    fn drain(&mut self) -> Result<Option<u64>, String> {
        Err(self.0.clone())
    }

    fn running(&mut self) -> Result<u64, String> {
        Err(self.0.clone())
    }

    fn answering(&mut self) -> Result<Option<String>, String> {
        Err(self.0.clone())
    }

    fn undrain(&mut self) -> Result<Option<bool>, String> {
        Err(self.0.clone())
    }

    fn check_for_update(
        &mut self,
    ) -> Result<Option<overcoil_protocol::decisions::DecisionCheckForUpdateResult>, String> {
        Err(self.0.clone())
    }
}

/// A platform without a background item: every status is unknown and every step fails.
#[derive(Debug, Clone, Copy, Default)]
pub struct Unsupported;

impl BackgroundItem for Unsupported {
    fn status(&self) -> BackgroundStatus {
        BackgroundStatus::Unknown
    }

    fn claim(&self) -> BackgroundStatus {
        BackgroundStatus::Unknown
    }

    fn register(&self) -> Result<(), String> {
        Err(NO_ITEM.to_owned())
    }

    fn unregister(&self) -> Result<(), String> {
        Err(NO_ITEM.to_owned())
    }

    fn start(&self) -> Result<(), String> {
        Err(NO_ITEM.to_owned())
    }
}

impl AppLoginItem for Unsupported {
    fn status(&self) -> BackgroundStatus {
        BackgroundStatus::Unknown
    }

    fn register(&self) -> Result<(), String> {
        Err(NO_ITEM.to_owned())
    }

    fn unregister(&self) -> Result<(), String> {
        Err(NO_ITEM.to_owned())
    }
}

const NO_ITEM: &str = "this platform has no background item";

/// A platform without Overcoil's keychain: every removal fails.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoKeychain;

impl KeychainItems for NoKeychain {
    fn remove_all(&self, _kind: KeychainItemKind) -> Result<usize, String> {
        Err("this platform has no keychain".to_owned())
    }
}

/// The login keychain's items Overcoil's runtime created, for the process that is the app's
/// bundle. Any other process, such as a test binary, holds the refusal instead and reaches no
/// keychain.
#[cfg(target_os = "macos")]
pub struct LoginKeychain {
    bundle: Result<(), String>,
}

#[cfg(target_os = "macos")]
impl LoginKeychain {
    pub fn for_this_app() -> Self {
        let bundle = match overcoil_platform_macos::process::main_bundle_identifier() {
            Some(identifier) if identifier == APP_IDENTIFIER => Ok(()),
            Some(identifier) => Err(format!(
                "the process is the bundle {identifier}, not the app"
            )),
            None => Err("the process has no main bundle identifier".to_owned()),
        };
        Self { bundle }
    }
}

#[cfg(target_os = "macos")]
impl KeychainItems for LoginKeychain {
    fn remove_all(&self, kind: KeychainItemKind) -> Result<usize, String> {
        use overcoil_platform_macos::keychain::{
            CHAIN_KEYCHAIN_SERVICE, Keychain, SECRET_KEYCHAIN_SERVICE,
        };
        self.bundle.clone()?;
        let service = match kind {
            KeychainItemKind::SecretSlots => SECRET_KEYCHAIN_SERVICE,
            KeychainItemKind::Chain => CHAIN_KEYCHAIN_SERVICE,
        };
        Keychain::default_keychain(service)
            .and_then(|keychain| keychain.delete_all())
            .map_err(|error| error.to_string())
    }
}

/// The commands' bundles under `support`, whose records a platform can't remove: every removal
/// fails, so each bundle is reported as keeping its records.
#[derive(Debug, Clone)]
pub struct NoPrivacy(pub Option<std::path::PathBuf>);

impl CommandPrivacy for NoPrivacy {
    fn bundles(&self) -> Vec<(std::path::PathBuf, String)> {
        self.0.as_deref().map(command_bundles).unwrap_or_default()
    }

    fn forget(&self, _bundle: &std::path::Path, _identifier: &str) -> Result<(), String> {
        Err("this platform keeps no privacy records Overcoil can remove".to_owned())
    }
}

/// The commands' bundles under `support` and the privacy records macOS keeps for them, for the
/// process that is the app's bundle. Any other process, such as a test binary, holds the refusal
/// instead and reaches neither LaunchServices nor `tccutil`.
#[cfg(target_os = "macos")]
pub struct LaunchServicesPrivacy {
    support: Option<std::path::PathBuf>,
    bundle: Result<(), String>,
}

#[cfg(target_os = "macos")]
impl LaunchServicesPrivacy {
    pub fn for_this_app(support: Option<std::path::PathBuf>) -> Self {
        let bundle = match overcoil_platform_macos::process::main_bundle_identifier() {
            Some(identifier) if identifier == APP_IDENTIFIER => Ok(()),
            Some(identifier) => Err(format!(
                "the process is the bundle {identifier}, not the app"
            )),
            None => Err("the process has no main bundle identifier".to_owned()),
        };
        Self { support, bundle }
    }
}

#[cfg(target_os = "macos")]
impl CommandPrivacy for LaunchServicesPrivacy {
    fn bundles(&self) -> Vec<(std::path::PathBuf, String)> {
        self.support
            .as_deref()
            .map(command_bundles)
            .unwrap_or_default()
    }

    fn forget(&self, bundle: &std::path::Path, identifier: &str) -> Result<(), String> {
        self.bundle.clone()?;
        overcoil_platform_macos::privacy::forget(bundle, identifier)
    }
}

/// The commands' privacy records under `support`: LaunchServices' and `tccutil`'s on macOS,
/// [`NoPrivacy`] elsewhere.
pub fn platform_privacy(support: Option<std::path::PathBuf>) -> Box<dyn CommandPrivacy> {
    #[cfg(target_os = "macos")]
    {
        Box::new(LaunchServicesPrivacy::for_this_app(support))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Box::new(NoPrivacy(support))
    }
}

/// The platform's keychain items: the login keychain's on macOS, [`NoKeychain`] elsewhere.
pub fn platform_keychain() -> Box<dyn KeychainItems> {
    #[cfg(target_os = "macos")]
    {
        Box::new(LoginKeychain::for_this_app())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Box::new(NoKeychain)
    }
}

/// Where the copy this process is runs from: the folder its main bundle was opened from judged
/// against the login home's and the shared Applications folders (`core::placement`). A copy App
/// Translocation runs from a random read-only folder is never installed, wherever it was opened
/// from, since the item would point into a folder that goes away. On a platform without the
/// app's bundle there is no item to touch, so the copy counts as installed.
pub fn this_copy() -> Placement {
    #[cfg(target_os = "macos")]
    {
        let home = overcoil_platform_macos::process::login_home().ok();
        let origin = overcoil_platform_macos::process::main_bundle_origin();
        crate::core::placement::judged(&origin.path, home.as_deref(), origin.translocated)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Placement::Installed
    }
}

/// Whether App Translocation runs this process's bundle from a random read-only folder
/// (`overcoil_platform_macos::process::main_bundle_origin`); never off macOS.
pub fn running_translocated() -> bool {
    #[cfg(target_os = "macos")]
    {
        overcoil_platform_macos::process::main_bundle_origin().translocated
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// The refusal a macOS item holds for a copy outside the installed locations, so it never
/// reaches ServiceManagement from there, whatever asks it to.
#[cfg(target_os = "macos")]
fn installed_copy() -> Result<(), String> {
    match this_copy() {
        Placement::Installed => Ok(()),
        Placement::Build { bundle } | Placement::Elsewhere { bundle } => {
            Err(strings::stray_copy_refused(&bundle))
        }
    }
}

/// The helper's `SMAppService` login item, for the process that is the app's bundle at an
/// installed location. Any other process, such as a test binary or a copy run from a build
/// folder, holds the refusal instead, reads `Unknown` and reaches neither ServiceManagement nor
/// launchctl.
#[cfg(target_os = "macos")]
pub struct LoginItemService {
    item: Result<overcoil_platform_macos::background::LoginItem, String>,
}

#[cfg(target_os = "macos")]
impl LoginItemService {
    pub fn for_this_app() -> Self {
        Self {
            item: overcoil_platform_macos::background::LoginItem::for_app(
                APP_IDENTIFIER,
                HELPER_IDENTIFIER,
            )
            .map_err(|error| error.to_string())
            .and_then(|item| installed_copy().map(|()| item)),
        }
    }

    fn item(&self) -> Result<&overcoil_platform_macos::background::LoginItem, String> {
        self.item.as_ref().map_err(Clone::clone)
    }
}

#[cfg(target_os = "macos")]
impl BackgroundItem for LoginItemService {
    fn status(&self) -> BackgroundStatus {
        match self.item().map(|item| item.status()) {
            Ok(Ok(status)) => background_status(status),
            Ok(Err(_)) | Err(_) => BackgroundStatus::Unknown,
        }
    }

    fn claim(&self) -> BackgroundStatus {
        match self.item().map(|item| item.claim()) {
            Ok(Ok(status)) => background_status(status),
            Ok(Err(_)) | Err(_) => BackgroundStatus::Unknown,
        }
    }

    fn register(&self) -> Result<(), String> {
        self.item()?.register().map_err(|error| error.to_string())
    }

    fn unregister(&self) -> Result<(), String> {
        self.item()?.unregister().map_err(|error| error.to_string())
    }

    fn start(&self) -> Result<(), String> {
        self.item()?
            .start(overcoil_platform_macos::process::current_uid())
            .map_err(|error| error.to_string())
    }
}

/// The platform's background item: the login item on macOS, [`Unsupported`] elsewhere.
pub fn platform_item() -> Box<dyn BackgroundItem> {
    #[cfg(target_os = "macos")]
    {
        Box::new(LoginItemService::for_this_app())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Box::new(Unsupported)
    }
}

/// The app's own `SMAppService.mainApp` login item, for the process that is the app's bundle at
/// an installed location. Any other process, such as a test binary or a copy run from a build
/// folder, holds the refusal instead, reads `Unknown` and reaches no ServiceManagement.
#[cfg(target_os = "macos")]
pub struct MainAppLoginItem {
    item: Result<overcoil_platform_macos::background::AppItem, String>,
}

#[cfg(target_os = "macos")]
impl MainAppLoginItem {
    pub fn for_this_app() -> Self {
        Self {
            item: overcoil_platform_macos::background::AppItem::for_app(APP_IDENTIFIER)
                .map_err(|error| error.to_string())
                .and_then(|item| installed_copy().map(|()| item)),
        }
    }

    fn item(&self) -> Result<&overcoil_platform_macos::background::AppItem, String> {
        self.item.as_ref().map_err(Clone::clone)
    }
}

#[cfg(target_os = "macos")]
impl AppLoginItem for MainAppLoginItem {
    fn status(&self) -> BackgroundStatus {
        match self.item().map(|item| item.status()) {
            Ok(Ok(status)) => background_status(status),
            Ok(Err(_)) | Err(_) => BackgroundStatus::Unknown,
        }
    }

    fn register(&self) -> Result<(), String> {
        self.item()?.register().map_err(|error| error.to_string())
    }

    fn unregister(&self) -> Result<(), String> {
        self.item()?.unregister().map_err(|error| error.to_string())
    }
}

/// The platform's status in the core's words.
#[cfg(target_os = "macos")]
fn background_status(
    status: overcoil_platform_macos::background::ServiceStatus,
) -> BackgroundStatus {
    use overcoil_platform_macos::background::ServiceStatus;
    match status {
        ServiceStatus::NotRegistered => BackgroundStatus::NotRegistered,
        ServiceStatus::Enabled => BackgroundStatus::Enabled,
        ServiceStatus::RequiresApproval => BackgroundStatus::RequiresApproval,
        ServiceStatus::NotFound => BackgroundStatus::NotFound,
        ServiceStatus::Other(_) => BackgroundStatus::Unknown,
    }
}

/// The platform's own login item for the app: `SMAppService.mainApp` on macOS, [`Unsupported`]
/// elsewhere.
pub fn platform_app_item() -> Box<dyn AppLoginItem> {
    #[cfg(target_os = "macos")]
    {
        Box::new(MainAppLoginItem::for_this_app())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Box::new(Unsupported)
    }
}

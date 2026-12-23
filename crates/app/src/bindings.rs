//! The surface the native shells are generated from (decision 0007): an [`Application`] a shell
//! opens once, sends [`Action`]s to and reads [`State`] snapshots from, plus the two platform
//! steps a shell performs on the core's behalf, finding where the runtime is and asking the
//! person for their presence.
//!
//! The view models, the actions and the document model carry their own binding derives beside
//! their `serde` ones, so the Swift types are produced from the Rust ones by the generator at
//! build time and nothing is written twice. The identifiers the protocol and the format spell as
//! strings (`RunPolicy`, `RunState`, `TaskStatus`, `PresenceMethod`, `ParameterType`,
//! `RecoveryResolution`) cross the boundary as those strings, and a `Timestamp` as its RFC 3339
//! text; a shell echoes them and never interprets them.
//!
//! The macOS adapter is reached from here for the same three things the debug executable
//! needs: the process's user, the login home and the LocalAuthentication dialog. On any other
//! platform those two functions report that the platform has no such mechanism. The steps on
//! the runtime helper's background item go through [`crate::background`]'s trait.

use std::fmt;
use std::io::Read;
use std::sync::Mutex;

use serde_json::Value;

use overcoil_format::v2::ParameterType;
use overcoil_protocol::decisions::RecoveryResolution;
use overcoil_protocol::ops::{RunPolicy, RunState, TaskStatus};
use overcoil_protocol::presence::PresenceMethod;
use overcoil_protocol::time::to_time;

use crate::approval::SharedConnection;
use crate::background;
use crate::client::Paths;
#[cfg(target_os = "macos")]
use crate::core::PresenceResult;
use crate::core::{
    Action, AgentConfiguration, AgentHost, AppCore, Clock, Config, InstallFailure, InstallOutcome,
    InstallPhase, SecretInput, State, Timestamp,
};

/// Where the app finds the runtime and who it runs as, from the platform.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlatformIdentity {
    /// `~/Library/Application Support/Overcoil`, from the user database.
    pub support: String,
    /// The process's user ID.
    pub uid: u32,
    /// The folder of the bundle this process runs from, `.../Overcoil.app`, or the one it was
    /// opened from while App Translocation runs it from elsewhere, which [`Application::open`]
    /// judges against the installed locations (`core::placement`).
    pub bundle: String,
}

/// Why a call from a shell had no effect. The state still reflects everything that happened,
/// including a readable notice, so a shell shows the state and logs this.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum ShellError {
    /// The action was refused; `message` is the typed error's text.
    Action { message: String },
    /// The platform gave no answer: no user, no home, no random source.
    Platform { message: String },
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Action { message } => write!(f, "action refused: {message}"),
            Self::Platform { message } => write!(f, "platform: {message}"),
        }
    }
}

impl std::error::Error for ShellError {}

/// The application, as a shell holds it: one core behind a lock, its connection made on the
/// first action.
#[derive(uniffi::Object)]
pub struct Application {
    core: Mutex<AppCore<SharedConnection, SharedConnection>>,
}

#[uniffi::export]
impl Application {
    /// Opens the application for the user `uid` with the support directory `support` and the
    /// app's bundle at `bundle`, all from [`platform_identity`]. A bundle outside the installed
    /// locations is a copy that leaves the background item and the app's own login item alone
    /// and says so in the menu; without a bundle, as in a shell's tests, nothing is judged.
    /// Nothing is connected until the first action.
    #[uniffi::constructor(default(bundle = None))]
    pub fn open(support: String, uid: u32, bundle: Option<String>) -> Result<Self, ShellError> {
        let paths = Paths::new(support);
        let placement = bundle
            .map(|bundle| {
                crate::core::placement::judged(
                    std::path::Path::new(&bundle),
                    paths.login_home(),
                    background::running_translocated(),
                )
            })
            .unwrap_or_default();
        let connection = SharedConnection::new(paths.clone(), uid);
        let config = Config {
            paths,
            instance: instance_id()?,
            clock: Clock::system(),
            placement,
            time_zone: local_time_zone(),
        };
        Ok(Self {
            core: Mutex::new(AppCore::new(connection.clone(), connection, config)),
        })
    }

    /// Performs one action. The snapshot afterwards is [`state`](Self::state).
    pub fn dispatch(&self, action: Action) -> Result<(), ShellError> {
        self.with_core(|core| {
            core.dispatch(action).map_err(|error| ShellError::Action {
                message: error.to_string(),
            })
        })
    }

    /// Saves the secret slot the open slot sheet names with `value`, straight from the sheet's
    /// secure field (`decision.secret_set`). The value is not an [`Action`] and never enters a
    /// snapshot, a notice or an error; the snapshot afterwards is [`state`](Self::state).
    pub fn set_secret(&self, value: String) -> Result<(), ShellError> {
        self.with_core(|core| {
            core.set_secret(SecretInput::new(value))
                .map_err(|error| ShellError::Action {
                    message: error.to_string(),
                })
        })
    }

    /// Enters one sensitive input of the open offer again, `name` the input the sheet's secure
    /// field is for and `value` what the person typed. The value is not an [`Action`] and never
    /// enters a snapshot, a notice or an error; it leaves only in the decision that takes the
    /// offer and the preview of the run it requests.
    pub fn enter_offer_input(&self, name: String, value: String) -> Result<(), ShellError> {
        self.with_core(|core| {
            core.enter_offer_input(name, SecretInput::new(value))
                .map_err(|error| ShellError::Action {
                    message: error.to_string(),
                })
        })
    }

    /// The snapshot after the last action.
    pub fn state(&self) -> State {
        self.with_core(|core| core.state().clone())
    }

    /// The revision of the snapshot after the last action (`AppCore::revision`): a shell that
    /// holds the snapshot of this revision has nothing new to read, so it skips
    /// [`state`](Self::state) and publishes nothing.
    pub fn revision(&self) -> u64 {
        self.with_core(|core| core.revision())
    }

    /// The snapshot as JSON, for a shell that logs or compares one.
    pub fn state_json(&self) -> Result<String, ShellError> {
        self.with_core(|core| {
            core.state_json().map_err(|error| ShellError::Action {
                message: error.to_string(),
            })
        })
    }
}

impl Application {
    fn with_core<T>(
        &self,
        f: impl FnOnce(&mut AppCore<SharedConnection, SharedConnection>) -> T,
    ) -> T {
        // A panic while another call held the lock may have stopped a decision halfway, between
        // a stage it set and the one that ends it, which would refuse every later press. The
        // first call after it ends every wait and has everything read again (`AppCore::recover`).
        let mut guard = crate::core::waits::lock_recovering(&self.core, |core| core.recover());
        f(&mut guard)
    }
}

/// Sixteen random bytes as hex, drawn once per process start, so request IDs never repeat
/// across instances.
fn instance_id() -> Result<String, ShellError> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .map_err(|error| ShellError::Platform {
            message: format!("no random source: {error}"),
        })?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Reads a snapshot back from the JSON [`Application::state_json`] writes, for a shell that
/// draws a recorded snapshot instead of a live one, as the macOS shell's offscreen snapshots do.
/// The value is only data: nothing is connected, dispatched or decided.
#[uniffi::export]
pub fn state_from_json(json: String) -> Result<State, ShellError> {
    serde_json::from_str(&json).map_err(|error| ShellError::Action {
        message: format!("not a snapshot: {error}"),
    })
}

/// The platform clock now, in the protocol's RFC 3339 form, for a presence assertion and a
/// credential, and for the debug-only executable; no shell calls it, so it is not exported.
pub fn now() -> String {
    to_time(Clock::system().now())
}

/// The process's user and the support directory, from the platform adapter.
#[uniffi::export]
pub fn platform_identity() -> Result<PlatformIdentity, ShellError> {
    #[cfg(target_os = "macos")]
    {
        let home = overcoil_platform_macos::process::login_home().map_err(|error| {
            ShellError::Platform {
                message: error.to_string(),
            }
        })?;
        Ok(PlatformIdentity {
            support: Paths::in_login_home(&home)
                .support()
                .to_string_lossy()
                .into_owned(),
            uid: overcoil_platform_macos::process::current_uid(),
            bundle: overcoil_platform_macos::process::main_bundle_origin()
                .path
                .to_string_lossy()
                .into_owned(),
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(ShellError::Platform {
            message: "this platform has no adapter for the user and the support directory"
                .to_owned(),
        })
    }
}

/// The Mac's time zone, an IANA name: where `/etc/localtime`, the link System Settings keeps,
/// points inside a zoneinfo folder. None elsewhere, or when it points nowhere such.
fn local_time_zone() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let target = std::fs::read_link("/etc/localtime").ok()?;
        overcoil_protocol::time::zone_of_link(&target.to_string_lossy())
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Shows the platform's presence dialog for `reason`, the text the core's
/// `AuthenticatePresence` effect carries, closing it after the effect's `seconds` and offering
/// the account password only when the effect's `password` allows it, and returns
/// the action that answers it, carrying the effect's `token` back so the core gives the answer
/// only to the decision that asked:
/// `ConfirmPresence` with how the person authenticated, `PresenceCancelled` when they cancelled
/// the dialog or it timed out, and `PresenceFailed` for any other failure. The platform's error
/// text stays here, so a shell has nothing to show but what the core derives. This blocks the
/// calling thread until the person answers or the dialog times out, so a shell calls it off its
/// main thread and then dispatches what it returns.
#[uniffi::export]
pub fn authenticate_presence(reason: String, token: u64, seconds: u64, password: bool) -> Action {
    #[cfg(target_os = "macos")]
    {
        match overcoil_platform_macos::presence::authenticate(&reason, seconds, password) {
            Ok(method) => Action::ConfirmPresence {
                presence: PresenceResult {
                    method,
                    authenticated_at: now(),
                },
                token,
            },
            Err(error) if error.cancelled() => Action::PresenceCancelled { token },
            Err(_) => Action::PresenceFailed { token },
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        // No dialog exists here, so no presence can be confirmed.
        let _ = (reason, seconds, password);
        Action::PresenceFailed { token }
    }
}

/// The separator between two phrases on one line, " · ", for a shell that draws the phrases
/// apart: links side by side, a label and its summary. It is the core's, so the shell adds no
/// character of its own.
#[uniffi::export]
pub fn phrase_separator() -> String {
    crate::core::strings::SOURCE_SEPARATOR.to_owned()
}

/// The mark a toolbar's More menu shows, the design's three bullets, or the inspector's three
/// middle dots when `quiet`.
#[uniffi::export]
pub fn more_mark(quiet: bool) -> String {
    if quiet {
        crate::core::strings::MORE_MARK_QUIET
    } else {
        crate::core::strings::MORE_MARK
    }
    .to_owned()
}

/// The mark of a control that closes a pane, the multiplication sign.
#[uniffi::export]
pub fn close_mark() -> String {
    crate::core::strings::CLOSE_MARK.to_owned()
}

/// A radio choice's label with its mark before it, filled when chosen and open when not, as the
/// design sets them in the label's own text.
#[uniffi::export]
pub fn choice_label(label: String, chosen: bool) -> String {
    crate::core::strings::choice_label(&label, chosen)
}

/// A span from now in the design's short words, "in 4 min" or "2 h ago", for a shell drawing a
/// relative time: `seconds` is the instant less now.
#[uniffi::export]
pub fn relative_words(seconds: i64) -> String {
    crate::core::strings::relative_words(seconds)
}

/// What is left of a wait, on its own, "12 minutes left": `seconds` is its end less now.
#[uniffi::export]
pub fn remaining_words(seconds: i64) -> String {
    crate::core::strings::remaining_words(seconds)
}

/// What is left until an instant, "12 more min": `seconds` is the instant less now.
#[uniffi::export]
pub fn time_left(seconds: i64) -> String {
    crate::core::strings::time_left(seconds)
}

/// Reads the runtime helper's background item and returns the action that reports it, for the
/// core's `CheckBackground` effect. Reading it shows nothing and changes nothing. It waits on
/// the platform, so a shell calls it off its main thread and then dispatches what it returns.
#[uniffi::export]
pub fn check_background() -> Action {
    background::check(&*background::platform_item())
}

/// Registers the background item, for the core's `RegisterBackground` effect, and returns the
/// action that reports its status afterwards. On macOS this is `SMAppService`, and the system
/// shows its notice that a background item was added.
#[uniffi::export]
pub fn register_background() -> Action {
    background::register(&*background::platform_item())
}

/// Starts the helper launchd holds but that isn't running, for the core's `RestartRuntime`
/// effect, and returns the action that reports the item's status afterwards.
#[uniffi::export]
pub fn restart_runtime() -> Action {
    background::restart(&*background::platform_item())
}

/// Reads the app's own login item (decision 0015) and returns the action that reports it, for
/// the core's `CheckAppLoginItem` effect. Reading it shows nothing and changes nothing. It waits
/// on the platform, so a shell calls it off its main thread and then dispatches what it returns.
#[uniffi::export]
pub fn check_app_login_item() -> Action {
    background::check_app_item(&*background::platform_app_item())
}

/// Registers the app as its own login item, for the core's `RegisterAppLoginItem` effect, and
/// returns the action that reports its status afterwards and whether the platform refused.
#[uniffi::export]
pub fn register_app_login_item() -> Action {
    background::register_app_item(&*background::platform_app_item())
}

/// Unregisters the app's own login item, for the core's `UnregisterAppLoginItem` effect, and
/// returns the action that reports its status afterwards.
#[uniffi::export]
pub fn unregister_app_login_item() -> Action {
    background::unregister_app_item(&*background::platform_app_item())
}

/// Adds Overcoil's MCP server to the host's configuration in the login home, running the
/// command-line tool inside the app's bundle as `mcp --client <host>`, for the core's
/// `ConfigureAgent` effect, and returns the action that reports what happened. It writes one
/// file, so a shell calls it off its main thread.
#[uniffi::export]
pub fn configure_agent(host: AgentHost) -> Action {
    let configuration = agent_configuration(host);
    Action::AgentConfigured {
        host,
        configuration,
    }
}

/// Reads which agent hosts are on this Mac, their configuration file or their executable where
/// it is usually installed, starting nothing, for the core's `DetectAgents` effect, and returns
/// the action that reports them. It reads files, so a shell calls it off its main thread.
#[uniffi::export]
pub fn detect_agents() -> Action {
    #[cfg(target_os = "macos")]
    let found = overcoil_platform_macos::process::login_home()
        .map(|home| crate::hosts::detect_all(&crate::hosts::DiskFiles, &home))
        .unwrap_or_default();
    #[cfg(not(target_os = "macos"))]
    let found = Vec::new();
    Action::AgentsDetected { found }
}

/// Reads whether the Stream Deck app is on this Mac and the version of the Overcoil plugin
/// installed in it, two files read and nothing started, for the core's `CheckStreamDeck` effect,
/// and returns the action that reports them. It reads files, so a shell calls it off its main
/// thread.
#[uniffi::export]
pub fn check_stream_deck() -> Action {
    // Without the login home, or off macOS, nothing of Stream Deck is found.
    let not_found = || crate::core::StreamDeckFound {
        app_installed: false,
        plugin_version: None,
    };
    #[cfg(target_os = "macos")]
    let found = overcoil_platform_macos::process::login_home().map_or_else(
        |_| not_found(),
        |home| crate::stream_deck::detect(&crate::hosts::DiskFiles, &home),
    );
    #[cfg(not(target_os = "macos"))]
    let found = not_found();
    Action::StreamDeckChecked { found }
}

/// Reads the Fix with targets this Mac offers and the person's default terminal, at each use and
/// starting nothing but the login shell that prints its `PATH` and, for the Codex app's bundled
/// program, that program's version, for the core's `FindFixTargets` effect, and returns the
/// action that reports them (`spec/policy/fix-handoff.md`). It waits on the login shell for up
/// to its bound, so a shell calls it off its main thread.
#[uniffi::export]
pub fn find_fix_targets() -> Action {
    let detected = crate::fix_with::detect(&crate::fix_with::System::new());
    Action::FixTargetsFound {
        targets: detected.targets(),
        terminal: detected.terminal,
    }
}

/// Performs a Fix with press for the core's `HandOffFix` effect: finds the targets again,
/// plans the launch from the hand-off, which names the package file and nothing of the run, and
/// starts it with `/usr/bin/open`, a `.command` file written to the app's temporary folder for
/// Terminal and iTerm; then returns the action that reports what it started
/// (`spec/policy/fix-handoff.md`). It waits on the login shell and on `open`, so a shell calls it
/// off its main thread.
#[uniffi::export]
pub fn hand_off_fix(handoff: crate::core::FixHandoff) -> Action {
    let outcome = crate::fix_with::hand_off(
        &crate::fix_with::System::new(),
        &crate::fix_with::SystemLauncher::new(),
        &handoff,
    );
    Action::Window {
        act: crate::core::WindowAction::FixHandedOff { outcome },
    }
}

/// Performs a Fix with press on the settings file's problems for the core's `HandOffSettingsFix`
/// effect, as `hand_off_fix` performs a run's: the agent opens in the settings file's folder with
/// a prompt naming the file and each problem, and nothing the file holds. It returns the action
/// that reports what it started; a shell calls it off its main thread.
#[uniffi::export]
pub fn hand_off_settings_fix(handoff: crate::core::SettingsFixHandoff) -> Action {
    let outcome = crate::fix_with::hand_off_settings(
        &crate::fix_with::System::new(),
        &crate::fix_with::SystemLauncher::new(),
        &handoff,
    );
    Action::SettingsFixHandedOff { outcome }
}

/// Moves this copy into an Applications folder, for the core's `MoveToApplications` effect, and
/// returns the action that says how it ended (`crate::moving`). Only a copy the core asks from,
/// one outside the installed locations and the repository's build folders, moves: the bundle is
/// the folder the person opened, never App Translocation's.
#[uniffi::export]
pub fn move_to_applications() -> Action {
    Action::MoveFinished {
        outcome: move_this_copy(),
    }
}

fn move_this_copy() -> crate::core::MoveOutcome {
    let refused = crate::core::MoveOutcome::Failed {
        failure: crate::core::MoveFailure::Unsupported,
    };
    #[cfg(target_os = "macos")]
    {
        let Ok(home) = overcoil_platform_macos::process::login_home() else {
            return refused;
        };
        let origin = overcoil_platform_macos::process::main_bundle_origin();
        // Only the app's own bundle moves: never a test binary's folder or another program's.
        let ours = overcoil_platform_macos::process::main_bundle_identifier().as_deref()
            == Some(background::APP_IDENTIFIER)
            && origin.path.file_name() == Some(std::ffi::OsStr::new(crate::moving::APP));
        if !ours
            || !crate::core::placement::judged(&origin.path, Some(&home), origin.translocated)
                .offers_move()
        {
            eprintln!("overcoil: only a copy outside the Applications folders moves there");
            return refused;
        }
        crate::moving::move_app(
            &crate::moving::System,
            &crate::moving::MoveRequest {
                bundle: origin.path,
                home,
                pid: std::process::id(),
            },
            &mut |line| eprintln!("overcoil: {line}"),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        refused
    }
}

/// Starts the update of the release the updater staged at `staged_app`, for the core's
/// `InstallUpdate` effect, and returns the action that says whether it started; once it did, the
/// core asks the app to quit (`crate::updating`). Only the installed copy starts one, and only
/// for a staged bundle the release verifier accepts.
#[uniffi::export]
pub fn install_update(staged_app: String) -> Action {
    Action::UpdateStarted {
        started: start_update(std::path::Path::new(&staged_app)),
    }
}

fn start_update(staged_app: &std::path::Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        let Ok(home) = overcoil_platform_macos::process::login_home() else {
            return false;
        };
        let installed = overcoil_platform_macos::process::main_bundle_path();
        if !crate::core::placement::placement(&installed, Some(&home)).is_installed() {
            eprintln!("overcoil: only the installed copy of Overcoil installs an update");
            return false;
        }
        crate::updating::start(
            &crate::programs::Disclaimed,
            &crate::updating::SealedChecks::new(overcoil_platform_macos::release::verify_release),
            &crate::updating::UpdateStart {
                installed,
                staged_app: staged_app.to_path_buf(),
                home,
                pid: std::process::id(),
            },
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = staged_app;
        false
    }
}

/// What a shell hears while a host's installer runs: each phase, which it dispatches to the core
/// as `AgentInstallProgress`. Called on the installer's thread.
#[uniffi::export(callback_interface)]
pub trait InstallListener: Send + Sync {
    fn phase(&self, phase: InstallPhase);
}

/// Runs the host's official installer for the person's login home (`crate::installer`), telling
/// `listener` each phase, then looks for the host again, for the core's `InstallAgent` effect,
/// and returns the action that reports the outcome. It downloads and runs the vendor's script and
/// can take minutes, so a shell calls it off its main thread.
#[uniffi::export]
pub fn install_agent(host: AgentHost, listener: Box<dyn InstallListener>) -> Action {
    let outcome = agent_install(host, &mut |phase| listener.phase(phase));
    Action::AgentInstalled { host, outcome }
}

fn agent_install(host: AgentHost, progress: &mut dyn FnMut(InstallPhase)) -> InstallOutcome {
    #[cfg(target_os = "macos")]
    {
        match overcoil_platform_macos::process::login_home() {
            Ok(home) => crate::installer::install_and_detect(
                &crate::installer::ProcessInstaller::system(),
                &crate::hosts::DiskFiles,
                &home,
                host,
                progress,
            ),
            Err(_) => InstallOutcome::Failed {
                failure: InstallFailure::NotStarted,
            },
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (host, progress);
        InstallOutcome::Failed {
            failure: InstallFailure::Unsupported,
        }
    }
}

fn agent_configuration(host: AgentHost) -> AgentConfiguration {
    #[cfg(target_os = "macos")]
    {
        match overcoil_platform_macos::process::login_home() {
            Ok(home) => {
                let cli = overcoil_platform_macos::process::main_bundle_path()
                    .join("Contents")
                    .join("Helpers")
                    .join("overcoil");
                crate::hosts::configure(&crate::hosts::MacExchange, &home, host, &cli)
            }
            Err(error) => AgentConfiguration::Failed {
                file: String::new(),
                message: format!("the login home could not be read: {error}"),
            },
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        AgentConfiguration::Failed {
            file: String::new(),
            message: format!(
                "this platform has no adapter to configure {}",
                crate::hosts::client_name(host)
            ),
        }
    }
}

/// Runs the step the app's executable was started for instead of its window, and returns the
/// exit code; `None` means open the window, and from the installed copy the launch's
/// installation steps have started beside it (`crate::installation`). `arguments` is the process's whole argument list,
/// its own path first. The uninstall step drains the runtime over the approval endpoint, waits
/// for its running runs within the bound, then unregisters the helper and, when asked, removes the
/// privacy records of the commands' bundles and deletes the keychain items Overcoil's runtime
/// created; the update's steps
/// drain it, wait for it to stop, and wait for the new one to answer, and the installed bundle
/// claims the background item after a swap. Only the installed copy reaches the item
/// (`background::this_copy`), and a launch beside the copy in use in the other Applications folder
/// opens that copy once this process ends and exits instead (`crate::copies`). Progress lines go to
/// standard output as they happen; the last line goes to standard output when the step
/// succeeded and to standard error otherwise.
#[uniffi::export]
pub fn launch_command(arguments: Vec<String>) -> Option<i32> {
    let (mut runtime, support): (Box<dyn background::Drain>, _) = match platform_identity() {
        Ok(identity) => (
            Box::new(background::ChannelDrain::new(
                Paths::new(identity.support.clone()),
                identity.uid,
            )),
            Some(identity.support.into()),
        ),
        Err(error) => (Box::new(background::NoIdentity(error.to_string())), None),
    };
    let placement = background::this_copy();
    let Some(outcome) = background::launch_command(
        &*background::platform_item(),
        &*background::platform_app_item(),
        &mut *runtime,
        &*background::platform_keychain(),
        &*background::platform_privacy(support),
        &placement,
        &*platform_copies(),
        &arguments,
        crate::client::session::CLIENT_VERSION,
        &mut std::thread::sleep,
        &mut |line| println!("{line}"),
    ) else {
        settle_installation(&placement);
        return None;
    };
    if outcome.code == 0 {
        println!("{}", outcome.message);
    } else {
        eprintln!("{}", outcome.message);
    }
    Some(outcome.code)
}

/// The copy in the other Applications folder as this process sees it (`crate::copies`): from the
/// app's own bundle in an Applications folder, the platform's tools; from any other process, such
/// as a test's, none.
fn platform_copies() -> Box<dyn crate::copies::OtherCopies> {
    #[cfg(target_os = "macos")]
    {
        let ours = overcoil_platform_macos::process::main_bundle_identifier().as_deref()
            == Some(background::APP_IDENTIFIER);
        if let (true, Ok(home)) = (ours, overcoil_platform_macos::process::login_home()) {
            return Box::new(crate::copies::Copies {
                system: &crate::moving::System,
                this: overcoil_platform_macos::process::main_bundle_origin().path,
                home,
                pid: std::process::id(),
            });
        }
    }
    Box::new(crate::copies::NoOtherCopy)
}

/// The launch's installation steps for the installed copy (`crate::installation`), on a thread
/// of their own so the window never waits for them. A copy anywhere else, and a process with no
/// bundle of the app's, such as a test's, does none of them.
fn settle_installation(placement: &crate::core::placement::Placement) {
    #[cfg(target_os = "macos")]
    {
        if !placement.is_installed() {
            return;
        }
        let bundle = overcoil_platform_macos::process::main_bundle_path();
        let Ok(home) = overcoil_platform_macos::process::login_home() else {
            return;
        };
        if !crate::core::placement::installed_locations(Some(&home)).contains(&bundle) {
            return;
        }
        let started = std::thread::Builder::new()
            .name("installation".to_owned())
            .spawn(move || {
                crate::installation::settle(
                    &bundle,
                    &home,
                    &crate::installation::LsRegister::default(),
                    &mut |line| eprintln!("overcoil: {line}"),
                );
            });
        if let Err(error) = started {
            eprintln!("overcoil: the installation steps did not start: {error}");
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = placement;
    }
}

// The identifiers the contracts spell as strings cross the boundary as those strings, lifted
// through the same `serde` names the wire uses, so an unknown one is refused at the boundary.

macro_rules! string_identifier {
    ($type:ident) => {
        uniffi::custom_type!($type, String, {
            remote,
            lower: |value| value.as_str().to_owned(),
            try_lift: |text| {
                serde_json::from_value(Value::String(text))
                    .map_err(|error| uniffi::deps::anyhow::anyhow!("{error}"))
            },
        });
    };
}

string_identifier!(RunPolicy);
string_identifier!(RunState);
string_identifier!(TaskStatus);
string_identifier!(PresenceMethod);
string_identifier!(ParameterType);
string_identifier!(RecoveryResolution);

uniffi::custom_type!(Timestamp, String, {
    lower: |timestamp| timestamp.0,
    try_lift: |text| Ok(Timestamp(text)),
});

// Counts and indices are `usize` in the core and 64-bit unsigned across the boundary.
uniffi::custom_type!(usize, u64, {
    remote,
    lower: |count| count as u64,
    try_lift: |count| {
        usize::try_from(count).map_err(|error| uniffi::deps::anyhow::anyhow!("{error}"))
    },
});

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn the_clock_writes_the_protocols_time_form() {
        // The form drops a zero fraction, so its length varies; it reads back as an instant
        // within the moments around the call.
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let text = now();
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        assert!(text.ends_with('Z'), "{text}");
        let read = overcoil_protocol::time::parse_time(&text).unwrap();
        assert!((before..=after).contains(&read), "{text}");
    }

    #[test]
    fn a_snapshot_reads_back_only_from_a_snapshots_json() {
        let refused = state_from_json("{\"screen\":\"library\"}".to_owned());
        assert!(
            matches!(&refused, Err(ShellError::Action { message }) if message.starts_with("not a snapshot")),
            "{refused:?}"
        );
        assert!(state_from_json("not json".to_owned()).is_err());
    }

    #[test]
    fn an_instance_id_is_sixteen_random_bytes_as_hex() {
        let first = instance_id().unwrap();
        let second = instance_id().unwrap();
        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }
}

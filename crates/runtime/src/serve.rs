//! Starting and stopping the runtime.
//!
//! [`Config`] says where the support directory is, where the chain key and head live, and which
//! roots a debug build registers; [`start`] performs the singleton startup of
//! `spec/protocol/transport.md` and serves both endpoints until [`Running::stop`]. A store whose
//! policy chain fails verification still starts, in lockdown.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use overcoil_store::keys::KeyStore;

use crate::access::AccessProbe;
use crate::clock::{Clock, Waiter};
use crate::doctor::StartedBy;
use crate::gates::Limits;
use crate::notifications::Notifier;
use crate::platform::{PeerVerifier, PeerVerifierError};
use crate::runtime_log::{Event, RuntimeLog};

/// A root the runtime serves, by name and directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootConfig {
    pub name: String,
    pub path: PathBuf,
}

/// Whether a root registration may carry this name: 1 to 128 characters and no `/`, the
/// `root_name` pattern of `spec/protocol/operations.schema.json`. A reference's text before its
/// first `/` names a root, so a name holding one could never be referenced.
pub fn is_root_name(name: &str) -> bool {
    (1..=128).contains(&name.chars().count()) && !name.contains('/')
}

/// What `overcoil serve` supplies.
#[derive(Clone)]
pub struct Config {
    /// The application-support directory. The binary resolves it from the user database; a
    /// test supplies a disposable one.
    pub support: PathBuf,
    /// Roots to serve. In a debug build each becomes a root registration in the chain when it
    /// has none (`debug_only`), unless the chain is in lockdown; otherwise they are ignored, with
    /// a line on standard error.
    pub roots: Vec<RootConfig>,
    pub product_version: String,
    pub clock: Arc<dyn Clock>,
    /// The bundled Bash directory, first on every run's `PATH`, when one is available.
    pub bash_dir: Option<PathBuf>,
    /// Identifies and verifies every peer of the approval endpoint. The binary takes the
    /// platform's from [`crate::platform::peer_verifier`]; a test substitutes one behind this
    /// interface, which is the only way a test reaches the endpoint (`AGENTS.md` section 4).
    pub peer_verifier: Arc<dyn PeerVerifier>,
    /// Posts the notifications of `ARCHITECTURE.md` section 9.5. The binary takes the platform's from
    /// [`crate::platform::notifications`]; a test substitutes one that records, so no test
    /// posts a notification.
    pub notifier: Arc<dyn Notifier>,
    /// Where the chain key and head live. The binary takes the platform's from
    /// [`crate::platform::key_store`]; a test substitutes the store crate's in-memory one, so no
    /// test reaches a keychain.
    pub keys: Arc<dyn KeyStore>,
    /// Checks Full Disk Access (decision 0008). The binary takes the platform's from
    /// [`crate::platform::access_probe`]; a test substitutes one that answers what it is told,
    /// so no test reads the privacy database.
    pub access: Arc<dyn AccessProbe>,
    /// What the scheduler waits on between evaluations. The binary takes the platform's from
    /// [`crate::platform::waiter`]; a test substitutes one it fires by hand, with a clock it
    /// moves, so no test sleeps for a due instant.
    pub waiter: Arc<dyn Waiter>,
    /// How many runs run at once and how many wait (`ARCHITECTURE.md` section 5.6). The binaries take
    /// [`Limits::default`].
    pub limits: Limits,
    /// Watches the registered roots for file-system events (`ARCHITECTURE.md` section 8.1). The binary
    /// takes the platform's from [`crate::platform::root_watcher`]; a test substitutes
    /// [`crate::watching::Unwatched`] or one it drives by hand, so no test waits on the
    /// platform's delivery.
    pub watcher: Arc<dyn crate::watching::RootWatcher>,
    /// Takes the power assertion that keeps the Mac out of idle sleep while something runs and
    /// the person turned that on (`crate::awake`). The binaries take the platform's from
    /// [`crate::platform::power_assertions`]; a test substitutes one that records, so no test
    /// holds off the Mac's sleep.
    pub power: Arc<dyn crate::awake::PowerAssertions>,
    /// Whether the screen is locked, which `confirmations.drop_on_screen_lock` reads
    /// (`crate::presence_settings`). The binaries take [`crate::platform::screen_lock`]; a test
    /// substitutes one it locks itself.
    pub screen_lock: Arc<dyn crate::presence_settings::ScreenLock>,
    /// The settings file the runtime reads (`spec/storage/settings-file.md`); none reads none
    /// and holds every default. The binaries take [`crate::support::settings_file`]; a test
    /// supplies one in a disposable directory, so no test reads the person's.
    pub settings_file: Option<PathBuf>,
    /// Whether the runtime brings the settings file up to date as it starts, adding each key
    /// the file lacks with its comment block (`spec/storage/settings-file.md`, writes). The
    /// binaries take true; a test takes false unless it checks the update, so the file it wrote
    /// stays as written.
    pub update_settings_file: bool,
    /// Watches the settings file's folder. The binaries take the platform's from
    /// [`crate::platform::root_watcher`]; a test substitutes one it drives by hand.
    pub settings_watcher: Arc<dyn crate::watching::RootWatcher>,
    /// Starts runs without approval with their responsibility disclaimed (decision 0025). The
    /// binaries take the platform's from [`crate::platform::unapproved`], which is none where the
    /// disclaim can't be set; with none, every command needs approval. A test substitutes one
    /// that starts its processes through the standard library, or none.
    pub unapproved: Option<Arc<dyn crate::unapproved::Platform>>,
    /// The login user, whose home folder runs start with and whose protected locations the gates
    /// place paths in. The binaries take none, which reads the user database; a test supplies one
    /// whose home folder is disposable, so no test names the person's own folders.
    pub login_user: Option<overcoil_engine::environment::LoginUser>,
    /// The runtime log (`spec/storage/runtime-log.md`). The binaries open it in
    /// [`crate::runtime_log::log_dir`] before anything else, so a start that fails is logged; a
    /// test opens one in a disposable directory, or takes [`RuntimeLog::disabled`].
    pub log: RuntimeLog,
    /// Where the updater finds what it runs and keeps what it builds; none for a runtime outside
    /// an installed bundle, which never checks (`spec/scheduling/auto-update.md`).
    pub updater: Option<crate::updater::Setup>,
    /// How the runtime relaunches once macOS's notification service no longer knows it
    /// (`crate::relaunch`); none for a runtime launchd didn't start, which nothing would start
    /// again.
    pub relaunch: Option<crate::relaunch::Setup>,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("support", &self.support)
            .field("roots", &self.roots)
            .field("product_version", &self.product_version)
            .field("bash_dir", &self.bash_dir)
            .field("limits", &self.limits)
            .field("settings_file", &self.settings_file)
            .field("update_settings_file", &self.update_settings_file)
            .field("unapproved", &self.unapproved.is_some())
            .field("login_user", &self.login_user)
            .field("log", &self.log)
            .field("updater", &self.updater)
            .field("relaunch", &self.relaunch)
            .finish()
    }
}

/// The reasons `runtime_start_failed` carries (`spec/protocol/errors.json`), plus the refusal
/// of a second runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartReason {
    SocketDirectoryUntrusted,
    SocketPathTooLong,
    EndpointInUse,
    EndpointPathBlocked,
    StoreUntrusted,
    StoreForeign,
    StoreCorrupt,
    StoreVersionUnsupported,
    StoreMigrationFailed,
}

impl StartReason {
    /// The registry's `details.reason` value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SocketDirectoryUntrusted => "socket_directory_untrusted",
            Self::SocketPathTooLong => "socket_path_too_long",
            Self::EndpointInUse => "endpoint_in_use",
            Self::EndpointPathBlocked => "endpoint_path_blocked",
            Self::StoreUntrusted => "store_untrusted",
            Self::StoreForeign => "store_foreign",
            Self::StoreCorrupt => "store_corrupt",
            Self::StoreVersionUnsupported => "store_version_unsupported",
            Self::StoreMigrationFailed => "store_migration_failed",
        }
    }
}

/// Why the runtime did not start.
#[derive(Debug)]
pub enum StartError {
    /// Another process holds the lock: `runtime_already_running`.
    AlreadyRunning,
    /// `runtime_start_failed` with a registered reason.
    Failed { reason: StartReason, detail: String },
    /// The support directory, the lock or the store could not be reached.
    Io { path: PathBuf, source: io::Error },
    /// A root named on the command line disagrees with the chain's registration of that name.
    RootMismatch { name: String, registered: PathBuf },
    /// A root named on the command line has a name no registration may carry ([`is_root_name`]).
    InvalidRootName { name: String },
    /// The store could not be read or written outside a refusal.
    Store(String),
    /// The platform's peer verifier could not be built, so the approval endpoint could never
    /// tell the app from anything else. The runtime refuses to serve.
    PeerVerifier(PeerVerifierError),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning => {
                f.write_str("runtime_already_running: another runtime holds the lock")
            }
            Self::Failed { reason, detail } => {
                write!(f, "runtime_start_failed ({}): {detail}", reason.as_str())
            }
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::RootMismatch { name, registered } => write!(
                f,
                "root {name} is registered at {}, not at the path given",
                registered.display()
            ),
            Self::InvalidRootName { name } => write!(
                f,
                "root name {name:?} is not a root name: 1 to 128 characters and no '/'"
            ),
            Self::Store(detail) => write!(f, "store: {detail}"),
            Self::PeerVerifier(error) => write!(f, "runtime_start_failed: {error}"),
        }
    }
}

impl std::error::Error for StartError {}

/// The exit code of a runtime that did not start, from the registry in
/// `spec/protocol/errors.json`. A runtime launchd started that finds the lock held exits 0: the
/// runtime the person needs is serving, and launchd relaunches a helper that exits with anything
/// else about 10 seconds later, again and again (decision 0004). Started any other way, as by
/// `overcoil serve` in a terminal, it exits with `runtime_already_running`.
pub fn exit_code(error: &StartError, started_by: StartedBy) -> i32 {
    let code = match (error, started_by) {
        (StartError::AlreadyRunning, StartedBy::Launchd) => return 0,
        (StartError::AlreadyRunning, StartedBy::Foreground) => "runtime_already_running",
        (StartError::Failed { .. } | StartError::PeerVerifier(_), _) => "runtime_start_failed",
        _ => "internal_error",
    };
    crate::error::exit_code(code).unwrap_or(1)
}

/// What the readings of one flow's view made, as [`Running::flow_reads`] reports them. Only a
/// debug build has it.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FlowReads {
    /// How many times the flow's view was read.
    pub views: u64,
    /// Each number of store reads one reading made, once each.
    pub reads: std::collections::BTreeSet<u64>,
    /// How many times the flow's captured source was parsed into its plan.
    pub parses: u64,
}

/// A request to stop the runtime that comes from outside its signals: the platform's, when the
/// application is asked to quit, as loginwindow asks the helper at logout (`ARCHITECTURE.md` §5.6). Any
/// clone may ask, from any thread, and asking again is asking once. A request made before the
/// runtime waits for it is kept.
#[derive(Debug, Clone, Default)]
pub struct StopRequest {
    asked: Arc<tokio::sync::Notify>,
}

impl StopRequest {
    /// A request nobody has made yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the runtime to stop, as `SIGTERM` does.
    pub fn request(&self) {
        self.asked.notify_one();
    }

    async fn requested(&self) {
        self.asked.notified().await;
    }
}

/// Why a runtime no longer serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// It was asked to stop, and stays stopped until something starts it.
    Stopped,
    /// It stopped by itself for launchd to start it again (`crate::relaunch`).
    Relaunch,
}

impl Ended {
    /// The process's exit code: 0, which launchd doesn't relaunch, or the relaunch's own.
    pub fn exit_code(self) -> u8 {
        match self {
            Self::Stopped => 0,
            Self::Relaunch => crate::relaunch::EXIT_CODE,
        }
    }
}

/// A runtime that is serving.
pub struct Running {
    inner: crate::server::Server,
}

impl fmt::Debug for Running {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Running")
            .field("protocol_socket", &self.protocol_socket())
            .finish()
    }
}

impl Running {
    /// The protocol endpoint's path.
    pub fn protocol_socket(&self) -> PathBuf {
        self.inner.paths.protocol_socket.clone()
    }

    /// The approval endpoint's path.
    pub fn approval_socket(&self) -> PathBuf {
        self.inner.paths.approval_socket.clone()
    }

    /// What the runtime observed of its policy chain at start, or since: verified, or the
    /// lockdown with its cause.
    pub fn integrity(&self) -> overcoil_store::chain::Integrity {
        self.inner.integrity()
    }

    /// Subscribes to the run changes the runtime sends its watches, each as the hold on the store
    /// that committed it ends.
    pub fn run_changes(&self) -> tokio::sync::broadcast::Receiver<overcoil_store::runs::RunChange> {
        self.inner.run_changes()
    }

    /// Requests a run of a flow as an enrolled principal, in process (`crate::debug_only`):
    /// the run's ID and the state its request left it in, or the refusal before any run was
    /// recorded. Only a debug build has it.
    #[cfg(debug_assertions)]
    pub async fn request_flow(
        &self,
        principal_id: &str,
        flow_id: &str,
        inputs: &serde_json::Map<String, serde_json::Value>,
        request_id: &str,
    ) -> Result<(String, String), Box<overcoil_protocol::envelope::ProtocolError>> {
        crate::debug_only::request_flow(
            self.inner.shared(),
            principal_id,
            flow_id,
            inputs,
            request_id,
        )
        .await
    }

    /// How many checks of its readiness file the service's run `run_id` has had, so a test
    /// knows that a check came after what it wrote. Only a debug build has it.
    #[cfg(debug_assertions)]
    pub fn readiness_checks(&self, run_id: &str) -> u64 {
        self.inner
            .shared()
            .readiness_checks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(run_id)
            .copied()
            .unwrap_or(0)
    }

    /// How many values typed into the command line the runtime holds for requests that wait,
    /// so a test knows one was dropped. Only a debug build has it.
    #[cfg(debug_assertions)]
    pub fn typed_values_held(&self) -> usize {
        self.inner.shared().typed_secrets.count()
    }

    /// What the readings of the view of the flow's run `run_id` made so far, the coordinator's
    /// one at each move included, so a test knows they don't grow with the flow's step runs. Only
    /// a debug build has it.
    #[cfg(debug_assertions)]
    pub fn flow_reads(&self, run_id: &str) -> FlowReads {
        self.inner.shared().flow_plans.reads_of(run_id)
    }

    /// How many records every `history.list` read from the store, so a test knows how many a
    /// page read. Only a debug build has it.
    #[cfg(debug_assertions)]
    pub fn history_rows(&self) -> u64 {
        self.inner
            .shared()
            .history_rows
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether the runtime holds a flow's inputs for the run `run_id`, so a test knows they were
    /// dropped with a run that ended. Only a debug build has it.
    #[cfg(debug_assertions)]
    pub fn holds_flow_inputs(&self, run_id: &str) -> bool {
        crate::flows::is_requested_flow(self.inner.shared(), run_id)
    }

    /// Sends more step changes of the flow's run `flow_run_id` than the run-change broadcast
    /// keeps, at once and with the store held, so each watch of it falls behind the broadcast as
    /// a busy runtime's would and reads its run again. Only a debug build has it.
    #[cfg(debug_assertions)]
    pub async fn overflow_run_changes(&self, flow_run_id: &str) {
        let step = overcoil_store::runs::RunChange::Steps {
            flow_run_id: flow_run_id.to_owned(),
        };
        self.send_run_changes(vec![step; crate::server::RUN_CHANGE_BACKLOG + 2])
            .await;
    }

    /// Sends `changes` to every watch at once and with the store held, as a store operation that
    /// made them would, writing nothing. Only a debug build has it.
    #[cfg(debug_assertions)]
    pub async fn send_run_changes(&self, changes: Vec<overcoil_store::runs::RunChange>) {
        let sender = self.inner.shared().run_changes.clone();
        let _ = self
            .inner
            .shared()
            .with_store(move |_| {
                for change in changes {
                    let _ = sender.send(change);
                }
            })
            .await;
    }

    /// How many run changes made an `attention` watch count its items again, so a test knows
    /// which changes did. Only a debug build has it.
    #[cfg(debug_assertions)]
    pub fn attention_recounts(&self) -> u64 {
        self.inner
            .shared()
            .attention_recounts
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Stops accepting, tells every session, removes the endpoints and releases the lock last.
    pub async fn stop(self) {
        self.inner.stop().await;
    }

    /// Serves until the runtime is asked to stop, by `SIGTERM`, by `SIGINT` or by `request`, or
    /// stops by itself for a relaunch, and then stops it: whichever it is, the stop is the same,
    /// [`Running::stop`]. A signal that can't be watched leaves the others. Being asked to stop,
    /// or drained, while it stops for a relaunch makes the end a stop, so an update, an uninstall
    /// or a logout that comes just then finds no runtime launchd starts again.
    pub async fn serve_until_stopped(self, request: &StopRequest) -> Ended {
        let terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate());
        if let Err(error) = &terminate {
            eprintln!("overcoil-runtime: SIGTERM is not watched: {error}");
        }
        let terminated = async {
            match terminate {
                Ok(mut terminate) => {
                    terminate.recv().await;
                }
                Err(_) => std::future::pending::<()>().await,
            }
        };
        let interrupted = async {
            if tokio::signal::ctrl_c().await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        let asked = async {
            tokio::select! {
                () = terminated => {}
                () = interrupted => {}
                () = request.requested() => {}
            }
        };
        tokio::pin!(asked);
        let shared = Arc::clone(self.inner.shared());
        let mut stopped = tokio::select! {
            biased;
            () = &mut asked => true,
            () = shared.relaunch.begun() => false,
        };
        let stop = self.stop();
        tokio::pin!(stop);
        loop {
            tokio::select! {
                biased;
                () = &mut asked, if !stopped => stopped = true,
                () = &mut stop => break,
            }
        }
        if stopped || shared.is_draining() {
            Ended::Stopped
        } else {
            Ended::Relaunch
        }
    }

    /// Looks once whether the runtime may stop for a relaunch, and begins to when it may, so a
    /// test knows what holds it. Only a debug build has it.
    #[cfg(debug_assertions)]
    pub async fn relaunch(&self) -> Result<(), crate::relaunch::Held> {
        crate::relaunch::attempt(self.inner.shared()).await
    }
}

/// Starts the runtime. A start that fails writes its `runtime_start_failed` entry to the
/// runtime log.
pub async fn start(config: Config) -> Result<Running, StartError> {
    let log = config.log.clone();
    let inner = crate::server::Server::start(config, None)
        .await
        .inspect_err(|error| log.record(&start_failed(error)))?;
    Ok(Running { inner })
}

/// The runtime log's entry for a start that failed: the registered code or reason, and none for
/// a failure no code names, whose own text stays out of the log.
pub fn start_failed(error: &StartError) -> Event {
    Event::StartFailed {
        code: match error {
            StartError::AlreadyRunning => Some("runtime_already_running"),
            StartError::Failed { reason, .. } => Some(reason.as_str()),
            StartError::PeerVerifier(_) => Some("runtime_start_failed"),
            _ => None,
        },
    }
}

/// Starts the runtime with `pause` called at each crash point a run passes outside a store
/// transaction (`crate::restart::RunPoint`), which is how a test stops a run there and kills the
/// runtime. The binaries always call [`start`].
pub async fn start_pausing(
    config: Config,
    pause: crate::restart::Pause,
) -> Result<Running, StartError> {
    let log = config.log.clone();
    let inner = crate::server::Server::start(config, Some(pause))
        .await
        .inspect_err(|error| log.record(&start_failed(error)))?;
    Ok(Running { inner })
}

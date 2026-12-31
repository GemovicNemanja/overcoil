//! The foreground runtime for development: `ARCHITECTURE.md` §2.1. The CLI's `serve` subcommand runs
//! this same code; this binary exists so the runtime can be started before the CLI has one, and
//! it is the executable the app bundle carries as its helper.
//!
//! ```text
//! overcoil-runtime [--support <dir>] [--root <name>=<dir>]... [--bash-dir <dir>]
//!                  [--keychain <file>]
//! overcoil-runtime --version
//! overcoil-runtime --privacy-preflight <service>...
//! ```
//!
//! `--version` alone writes `overcoil-runtime <product version>` to standard output and exits 0
//! before anything else is read or touched; the install scripts compare it with the bundle's own
//! version (`scripts/bundle-checks.sh`). `--root` registers a root in a debug build and is ignored, with a line on standard error, in a
//! release build. `--keychain` names a keychain file to hold the chain key and head instead of the
//! login keychain; only a debug build takes it, which a `macos` test uses to keep its items out
//! of the login keychain. Without `--bash-dir` the bundled Bash directory is the app bundle's own,
//! found from where this executable sits (`platform::bash_dir`), which is how the helper launchd
//! starts with no arguments finds it. It reads the person's settings file,
//! `~/Overcoil/overcoil.yaml`, only while it serves the account's own support directory, so one
//! started with `--support` elsewhere holds every default (`support::settings_file`).
//!
//! It writes the runtime log, `~/Library/Logs/Overcoil/runtime.log` for the account's own support
//! directory and `<support>/logs/runtime.log` for any other (`spec/storage/runtime-log.md`), and
//! installs the panic hook that writes a panic's entry there before the default report.
//!
//! `--privacy-preflight` first makes this executable the probe program of `runtime.privacy_grants`
//! (`overcoil_runtime::privacy`): before anything else is read or touched, it writes what
//! `TCCAccessPreflight` answers this process for each service the probe names and exits, 0 when
//! it could ask and 1 when the call is missing. A program a run without approval starts from
//! replaces itself with it, so macOS answers for that program; it raises no dialog and writes no
//! privacy record.
//!
//! Inside the helper's bundle it posts notifications (decision 0009): the main thread then
//! serves the notification center's delegate, and the runtime serves from another thread. The
//! application there is asked to quit at logout, and that request stops the runtime as `SIGTERM`
//! does (`ARCHITECTURE.md` §5.6).

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use overcoil_runtime::clock::SystemClock;
use overcoil_runtime::doctor::StartedBy;
use overcoil_runtime::error;
use overcoil_runtime::notifications::SilentNotifier;
use overcoil_runtime::runtime_log::{self, Event, RuntimeLog};
use overcoil_runtime::serve::{self, Config, RootConfig, StartError, StopRequest};
use overcoil_runtime::{platform, support};

/// Why the binary did not reach `serve::start`.
enum Failure {
    Usage(String),
    Start(StartError),
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Self::Usage(message.to_owned())
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Usage(message)
    }
}

impl From<StartError> for Failure {
    fn from(error: StartError) -> Self {
        Self::Start(error)
    }
}

fn exit_for(error: &StartError) -> u8 {
    u8::try_from(serve::exit_code(error, StartedBy::of_this_process())).unwrap_or(1)
}

fn usage(message: &str) -> ExitCode {
    eprintln!("overcoil-runtime: {message}");
    eprintln!(
        "usage: overcoil-runtime [--support <dir>] [--root <name>=<dir>]... [--bash-dir <dir>] [--keychain <file>]\n       overcoil-runtime --version"
    );
    ExitCode::from(u8::try_from(error::exit_code("usage_error").unwrap_or(2)).unwrap_or(2))
}

fn parse(args: &[String]) -> Result<Config, Failure> {
    let mut support = None;
    let mut roots = Vec::new();
    let mut bash_dir = None;
    let mut keychain: Option<PathBuf> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--support" => {
                support = Some(PathBuf::from(
                    iter.next().ok_or("--support needs a directory")?,
                ))
            }
            "--root" => {
                let spec = iter.next().ok_or("--root needs <name>=<dir>")?;
                let (name, path) = spec.split_once('=').ok_or("--root takes <name>=<dir>")?;
                roots.push(RootConfig {
                    name: name.to_owned(),
                    path: PathBuf::from(path),
                });
            }
            "--bash-dir" => {
                bash_dir = Some(PathBuf::from(
                    iter.next().ok_or("--bash-dir needs a directory")?,
                ))
            }
            "--keychain" if cfg!(debug_assertions) => {
                keychain = Some(PathBuf::from(
                    iter.next().ok_or("--keychain needs a keychain file")?,
                ))
            }
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    let user = platform::login_user().map_err(|e| Failure::Usage(e.to_string()))?;
    let support = support.unwrap_or_else(|| support::support_dir(&user));
    let settings_file = support::settings_file(&support, &user);
    // The log is opened first, and a panic of any thread writes to it from here on, so even a
    // start that fails leaves its entry (`spec/storage/runtime-log.md`).
    let log = RuntimeLog::open(runtime_log::log_dir(&support, &user), Arc::new(SystemClock));
    runtime_log::install_panic_hook(&log);
    // The verifier is built before anything else so a runtime that cannot verify the app
    // never touches the support directory.
    let peer_verifier = platform::peer_verifier()
        .map_err(StartError::PeerVerifier)
        .inspect_err(|error| log.record(&serve::start_failed(error)))?;
    let keys = platform::key_store(keychain.as_deref());
    // Only the helper of an installed copy checks for updates (`spec/scheduling/auto-update.md`).
    let updater = std::env::current_exe()
        .ok()
        .and_then(|executable| overcoil_runtime::updater::installed_bundle(&executable, &user.home))
        .map(|app| {
            overcoil_runtime::updater::Setup::installed(
                app,
                &user.home,
                platform::groups(platform::Responsibility::Disclaimed),
                platform::release_verifier(),
            )
        });
    Ok(Config {
        support,
        roots,
        product_version: overcoil_runtime::PRODUCT_VERSION.to_owned(),
        clock: Arc::new(SystemClock),
        bash_dir: platform::bash_dir(bash_dir),
        peer_verifier,
        // The platform's notifier replaces this once the configuration is complete.
        notifier: std::sync::Arc::new(SilentNotifier),
        keys,
        access: platform::access_probe(),
        waiter: platform::waiter(),
        limits: overcoil_runtime::gates::Limits::default(),
        watcher: platform::root_watcher(),
        power: platform::power_assertions(),
        screen_lock: platform::screen_lock(),
        settings_file,
        update_settings_file: true,
        settings_watcher: platform::root_watcher(),
        unapproved: platform::unapproved(),
        login_user: None,
        log,
        updater,
        // Only launchd starts a runtime again.
        relaunch: (StartedBy::of_this_process() == StartedBy::Launchd)
            .then_some(overcoil_runtime::relaunch::Setup::HELPER),
    })
}

/// Serves until a signal or `request` stops the runtime, or it stops itself for launchd to start
/// it again, and gives the exit code.
fn serve(config: Config, request: &StopRequest) -> u8 {
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("overcoil-runtime: {e}");
            config.log.record(&Event::StartFailed { code: None });
            return 1;
        }
    };
    runtime.block_on(async move {
        let running = match serve::start(config).await {
            Ok(running) => running,
            Err(error) => {
                eprintln!("overcoil-runtime: {error}");
                return exit_for(&error);
            }
        };
        eprintln!(
            "overcoil-runtime: serving {} and {}",
            running.protocol_socket().display(),
            running.approval_socket().display()
        );
        running.serve_until_stopped(request).await.exit_code()
    })
}

/// The option that reports the product version instead of serving.
const VERSION_OPTION: &str = "--version";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() == 1 && args[0] == VERSION_OPTION {
        println!("overcoil-runtime {}", overcoil_runtime::PRODUCT_VERSION);
        return ExitCode::SUCCESS;
    }
    if let Some((first, services)) = args.split_first()
        && first == overcoil_runtime::privacy::PREFLIGHT_OPTION
    {
        return ExitCode::from(platform::preflight_main(services));
    }
    let mut config = match parse(&args) {
        Ok(config) => config,
        Err(Failure::Usage(message)) => return usage(&message),
        Err(Failure::Start(error)) => {
            eprintln!("overcoil-runtime: {error}");
            return ExitCode::from(exit_for(&error));
        }
    };
    let notifications = platform::notifications();
    config.notifier = notifications.notifier;
    let request = StopRequest::new();
    if !notifications.needs_main_thread {
        return ExitCode::from(serve(config, &request));
    }
    // The notification center delivers a click to the main thread's run loop, so the runtime
    // serves from another thread and the process exits when it stops. A quit the application is
    // asked for at logout, restart or shut down stops the runtime from there; any other quit is
    // refused and logged.
    let log = config.log.clone();
    let refusals = config.log.clone();
    let serving = request.clone();
    let spawned = std::thread::Builder::new()
        .name("runtime".to_owned())
        .spawn(move || std::process::exit(i32::from(serve(config, &serving))));
    if let Err(error) = spawned {
        eprintln!("overcoil-runtime: {error}");
        log.record(&Event::StartFailed { code: None });
        return ExitCode::FAILURE;
    }
    platform::serve_main_thread(
        Box::new(move || request.request()),
        Box::new(move || refusals.record(&Event::QuitRefused)),
    )
}

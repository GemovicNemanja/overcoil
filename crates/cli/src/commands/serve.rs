//! `overcoil serve`: the runtime in the foreground, with the same code launchd starts. It logs to
//! stderr, exits 0 after a clean shutdown on an interrupt or termination signal, and exits with
//! `runtime_already_running` or `runtime_start_failed` when it can't start, except that launchd's
//! child exits 0 when another runtime holds the lock ([`serve::exit_code`]).

use std::sync::Arc;

use overcoil_runtime::clock::SystemClock;
use overcoil_runtime::doctor::StartedBy;
use overcoil_runtime::runtime_log::{self, RuntimeLog};
use overcoil_runtime::serve::{self, Config, RootConfig};

use crate::args::ServeArgs;
use crate::{Host, Streams, registry};

pub fn run(args: &ServeArgs, host: &Host, streams: &mut Streams<'_>) -> i32 {
    let support = match (&args.support, &host.support) {
        (Some(support), _) => support.clone(),
        (None, Ok(support)) => support.clone(),
        (None, Err(reason)) => {
            let _ = writeln!(streams.stderr, "overcoil serve: {reason}");
            return exit("internal_error");
        }
    };
    let user = overcoil_runtime::platform::login_user().ok();
    // The person's settings file only while this serves the account's own support folder.
    let settings_file = user
        .as_ref()
        .and_then(|user| overcoil_runtime::support::settings_file(&support, user));
    // The runtime log of the folder this serves, written by a panic of any thread from here on
    // (`spec/storage/runtime-log.md`).
    let log = match &user {
        Some(user) => RuntimeLog::open(runtime_log::log_dir(&support, user), Arc::new(SystemClock)),
        None => RuntimeLog::open(support.join("logs"), Arc::new(SystemClock)),
    };
    runtime_log::install_panic_hook(&log);
    let peer_verifier = match overcoil_runtime::platform::peer_verifier() {
        Ok(verifier) => verifier,
        Err(error) => {
            let _ = writeln!(
                streams.stderr,
                "overcoil serve: runtime_start_failed: {error}"
            );
            log.record(&serve::start_failed(&serve::StartError::PeerVerifier(
                error,
            )));
            return exit("runtime_start_failed");
        }
    };
    let config = Config {
        support,
        roots: args
            .roots
            .iter()
            .map(|(name, path)| RootConfig {
                name: name.clone(),
                path: path.clone(),
            })
            .collect(),
        product_version: overcoil_runtime::PRODUCT_VERSION.to_owned(),
        clock: Arc::new(SystemClock),
        // Without `--bash-dir`, the tool inside the app bundle serves with that bundle's Bash.
        bash_dir: overcoil_runtime::platform::bash_dir(args.bash_dir.clone()),
        peer_verifier,
        // `overcoil serve` is not the helper's bundle, which alone may post (decision 0009).
        notifier: Arc::new(overcoil_runtime::notifications::SilentNotifier),
        keys: overcoil_runtime::platform::key_store(args.keychain.as_deref()),
        // `overcoil serve` is not the helper's bundle, whose grant alone the probe would report
        // (decision 0008), so the platform's probe is the unchecked one here too.
        access: overcoil_runtime::platform::access_probe(),
        waiter: overcoil_runtime::platform::waiter(),
        limits: overcoil_runtime::gates::Limits::default(),
        watcher: overcoil_runtime::platform::root_watcher(),
        power: overcoil_runtime::platform::power_assertions(),
        screen_lock: overcoil_runtime::platform::screen_lock(),
        settings_file,
        update_settings_file: true,
        settings_watcher: overcoil_runtime::platform::root_watcher(),
        unapproved: overcoil_runtime::platform::unapproved(),
        login_user: None,
        // A foreground runtime never updates Overcoil.
        updater: None,
        // Nothing would start a foreground runtime again.
        relaunch: None,
        log,
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = writeln!(streams.stderr, "overcoil serve: {error}");
            config
                .log
                .record(&runtime_log::Event::StartFailed { code: None });
            return exit("internal_error");
        }
    };
    runtime.block_on(async {
        let running = match serve::start(config).await {
            Ok(running) => running,
            Err(error) => {
                let _ = writeln!(streams.stderr, "overcoil serve: {error}");
                return serve::exit_code(&error, StartedBy::of_this_process());
            }
        };
        let _ = writeln!(
            streams.stderr,
            "overcoil serve: serving {}",
            running.protocol_socket().display()
        );
        // A runtime started from a terminal has no application to be asked to quit: only its
        // signals stop it.
        running
            .serve_until_stopped(&serve::StopRequest::new())
            .await;
        0
    })
}

fn exit(code: &str) -> i32 {
    registry::exit_code(code).unwrap_or(1)
}

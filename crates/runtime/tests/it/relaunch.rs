//! Relaunching the helper once macOS's notification service no longer knows it
//! (`spec/protocol/transport.md`, relaunching; decision 0072), with a fake notifier behind the
//! platform interface and a clock the test moves: what counts as a loss, everything that holds the
//! stop back, and that a runtime drained or asked to stop never ends as one to start again. No
//! notification service, launchd or prompt is reached; `restart.rs` checks the process's status.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use overcoil_runtime::clock::Clock;
use overcoil_runtime::notifications::NotificationState;
use overcoil_runtime::relaunch::{Held, Setup};
use overcoil_runtime::serve::{Config, Ended, Running, StopRequest, start};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::{BOUND, Client, FakeClock, FakeNotifier, FakeVerifier, NOW_MS, Temp, outlasting};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const MINUTE_MS: i64 = 60 * 1000;
    pub const HELD: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7731";
    pub const ASKS: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7732";

    pub struct World {
        pub temp: Temp,
        pub clock: Arc<FakeClock>,
        pub notifier: Arc<FakeNotifier>,
        pub running: Running,
        pub app: Client,
        pub local: Client,
    }

    fn command(id: &str, name: &str, script: &str) -> Vec<u8> {
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
        format!(
            "---\novercoil: 1\nid: \"{id}\"\nname: {name}\ntitle: {name}\nrisk: low\ncwd: /tmp\n\
             timeout_seconds: 60\n---\n\n# {name}\n\nRuns.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// `held` runs until the file `release` beside the root is there, and `asks` waits for a
    /// confirmation.
    pub fn commands() -> Temp {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let release = temp.root.with_file_name("release");
        let script = format!(
            "while [ ! -f '{}' ]; do /bin/sleep 0.05; done",
            release.display()
        );
        let held = outlasting(command(HELD, "held", &script));
        temp.write_command("held", &held);
        let any = Some(Scope::AnyValid);
        temp.admit(&mut store, "held.md", &held, Policy::AllowScoped, any);
        let asks = command(ASKS, "asks", "exit 0");
        temp.write_command("asks", &asks);
        temp.admit(&mut store, "asks.md", &asks, Policy::Confirm, None);
        temp
    }

    /// A runtime that relaunches after 10 minutes, whose loop looks at a loss once and then not
    /// again within any test, so the test's own looks say what holds it.
    pub async fn world(state: NotificationState, change: impl FnOnce(&Temp, &mut Config)) -> World {
        let temp = commands();
        let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
        let notifier = FakeNotifier::with(state);
        let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
        config.notifier = notifier.clone();
        config.relaunch = Some(Setup {
            every: Duration::from_secs(3600),
            ..Setup::HELPER
        });
        change(&temp, &mut config);
        let running = start(config).await.unwrap();
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let mut local = Client::connect(&running.protocol_socket()).await;
        assert!(local.authenticate(&temp.credential()).await.ok);
        World {
            temp,
            clock,
            notifier,
            running,
            app,
            local,
        }
    }

    impl World {
        pub fn advance(&self, ms: i64) {
            self.clock.0.fetch_add(ms, Ordering::SeqCst);
        }

        /// The settings read `state` from now on, which a status then reads.
        pub async fn reads(&mut self, state: NotificationState) -> Value {
            *self.notifier.state.lock().unwrap() = Some(state);
            let status = self.app.call("runtime.status", json!({}), None).await;
            Value::Object(status.result.unwrap())
        }

        pub async fn request(&mut self, name: &str) -> String {
            let params = json!({"command": name, "inputs": {}, "expected_schema_digest": null});
            let requested = self.local.call("run.request", params, Some(name)).await;
            assert!(requested.ok, "{:?}", requested.error);
            requested.result.unwrap()["run_id"]
                .as_str()
                .unwrap()
                .to_owned()
        }

        pub fn release(&self) {
            fs::write(self.temp.root.with_file_name("release"), b"").unwrap();
        }
    }

    /// How the runtime ends once nothing asks it to stop, within a bound no healthy one reaches.
    pub async fn ended(running: Running) -> Ended {
        tokio::time::timeout(BOUND, running.serve_until_stopped(&StopRequest::new()))
            .await
            .expect("the runtime stops by itself")
    }
}

use NotificationState::{Asking, Authorized, NotAsked, Off, Refused};
use helpers::*;

/// An authorization that reads as never asked, found by a status, stops an idle runtime for a
/// relaunch; the one that starts next reads the same after a real reset and goes on serving.
#[tokio::test]
async fn an_idle_runtime_that_lost_its_authorization_relaunches_once() {
    let mut world = world(Authorized, |_, _| {}).await;
    world.advance(10 * MINUTE_MS);
    world.reads(NotAsked).await;
    let World {
        temp,
        clock,
        running,
        ..
    } = world;
    assert_eq!(ended(running).await, Ended::Relaunch);

    let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
    config.notifier = FakeNotifier::with(NotAsked);
    config.relaunch = Some(Setup::HELPER);
    let next = start(config)
        .await
        .expect("the lock and the endpoints are free");
    clock.0.fetch_add(60 * MINUTE_MS, Ordering::SeqCst);
    assert_eq!(next.relaunch().await, Err(Held::NotLost));
    next.stop().await;
}

/// A post reads the settings first, and that read alone shows the loss, with no app asking.
#[tokio::test]
async fn a_posts_own_read_shows_the_loss() {
    let world = world(Authorized, |_, _| {}).await;
    world.advance(10 * MINUTE_MS);
    assert!(world.notifier.post_reads(NotAsked));
    assert_eq!(ended(world.running).await, Ended::Relaunch);
}

/// A process younger than 10 minutes waits until then, and settings that answer again end it.
#[tokio::test]
async fn a_young_process_waits_and_a_loss_that_ends_is_none() {
    let mut world = world(Authorized, |_, _| {}).await;
    world.advance(10 * MINUTE_MS - 1);
    world.reads(NotAsked).await;
    assert_eq!(world.running.relaunch().await, Err(Held::Unsettled));
    world.reads(Authorized).await;
    world.advance(1);
    for state in [Authorized, Asking, Off] {
        world.reads(state).await;
        assert_eq!(
            world.running.relaunch().await,
            Err(Held::NotLost),
            "{state:?}"
        );
    }
    world.running.stop().await;
}

/// A refused request in a process that has run for 10 minutes relaunches it. One in a younger
/// process, as the one a relaunch started, is kept as refused, however often it is asked again.
#[tokio::test]
async fn a_refused_request_relaunches_only_a_settled_process() {
    let mut settled = world(NotAsked, |_, _| {}).await;
    settled.advance(10 * MINUTE_MS);
    settled.reads(NotAsked).await;
    assert_eq!(settled.running.relaunch().await, Err(Held::NotLost));
    settled.reads(Refused).await;
    assert_eq!(ended(settled.running).await, Ended::Relaunch);

    let mut young = world(NotAsked, |_, _| {}).await;
    young.advance(MINUTE_MS);
    young.reads(Refused).await;
    young.advance(60 * MINUTE_MS);
    for state in [Refused, Asking, Refused] {
        let status = young.reads(state).await;
        assert_eq!(status["notifications"], state.as_str());
        assert_eq!(status["attention_items"], 1, "the menu's row stays");
        assert_eq!(young.running.relaunch().await, Err(Held::NotLost));
    }
    young.running.stop().await;
}

/// A run holds the relaunch until it ended, and the settings read as they do meanwhile.
#[tokio::test]
async fn a_run_holds_the_relaunch_until_it_ends() {
    let mut world = world(Authorized, |_, _| {}).await;
    world.advance(10 * MINUTE_MS);
    let run = world.request("held").await;
    world.local.wait_until_running(&run).await;
    let status = world.reads(NotAsked).await;
    assert_eq!(status["notifications"], "not_asked");
    assert_eq!(status["attention_items"], 1);
    assert_eq!(world.running.relaunch().await, Err(Held::Runs));
    world.release();
    assert_eq!(world.local.wait_for_run(&run).await["state"], "succeeded");
    tokio::time::timeout(BOUND, async {
        // The run's job forgets it just after its end is recorded.
        while world.running.relaunch().await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the ended run no longer holds it");
    assert_eq!(ended(world.running).await, Ended::Relaunch);
}

/// A run waiting for the person's confirmation holds it, since a restart would refuse the run.
#[tokio::test]
async fn a_waiting_confirmation_holds_the_relaunch() {
    let mut world = world(Authorized, |_, _| {}).await;
    world.advance(10 * MINUTE_MS);
    let run = world.request("asks").await;
    world.reads(NotAsked).await;
    assert_eq!(world.running.relaunch().await, Err(Held::Confirmation));
    let cancelled = world
        .local
        .call("run.cancel", json!({"run_id": run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    assert_eq!(world.running.relaunch().await, Ok(()));
    assert_eq!(ended(world.running).await, Ended::Relaunch);
}

/// An open Touch ID challenge holds it until it expires, and a value typed into the command
/// line, which only this process's memory holds, until its request ends.
#[tokio::test]
async fn a_challenge_and_a_typed_secret_hold_the_relaunch() {
    let mut world = world(Authorized, |_, _| {}).await;
    world.advance(10 * MINUTE_MS);
    let added = world
        .local
        .call(
            "secret.add",
            json!({"slot": "token", "value": "fake-relaunch-value"}),
            None,
        )
        .await;
    let request = added.result.expect("the request")["request_id"].clone();
    let decision = json!({"request_id": request, "decision": {"slot": "token"}});
    let issued = world
        .app
        .call("decision.challenge", json!({"secret_add": decision}), None)
        .await;
    assert!(issued.ok, "{:?}", issued.error);
    world.reads(NotAsked).await;
    assert_eq!(world.running.relaunch().await, Err(Held::Challenge));
    world.advance(10 * MINUTE_MS);
    assert_eq!(world.running.relaunch().await, Err(Held::TypedSecret));
    let decision = json!({"request_id": request, "note": null});
    let declined = world
        .app
        .call("decision.decline_request", decision, None)
        .await;
    assert!(declined.ok, "{:?}", declined.error);
    assert_eq!(world.running.relaunch().await, Ok(()));
    assert_eq!(ended(world.running).await, Ended::Relaunch);
}

/// An updater check under way holds it.
#[tokio::test]
async fn an_updater_check_holds_the_relaunch() {
    let mut world = world(Authorized, |temp, config| {
        let base = temp.root.parent().unwrap().to_path_buf();
        let app = base.join("Applications/Overcoil.app");
        let update = app.join("Contents/Resources/update");
        fs::create_dir_all(&update).unwrap();
        let script = format!(
            "touch '{0}/checking'\nwhile [ ! -f '{0}/release' ]; do /bin/sleep 0.05; done\nexit 1\n",
            base.display()
        );
        overcoil_fixtures::executable::write(&update.join("auto-update.sh"), &script, 0o755)
            .unwrap();
        fs::write(update.join("release-signers"), "").unwrap();
        let kept = json!({"cursor_ms": NOW_MS - 3 * 24 * 60 * MINUTE_MS, "last_check": null,
                          "failure": null, "staged": null, "skip_version": null});
        fs::write(temp.support.join("updater.json"), kept.to_string()).unwrap();
        let mut setup = overcoil_runtime::updater::Setup::installed(
            app,
            &base,
            overcoil_runtime::platform::groups(overcoil_runtime::platform::Responsibility::Runtime),
            Arc::new(overcoil_runtime::updater::Unverified),
        );
        setup.cache = base.join("cache");
        setup.every = Duration::from_millis(20);
        setup.timeout = BOUND;
        config.updater = Some(setup);
    })
    .await;
    world.advance(10 * MINUTE_MS);
    let checking = world.temp.root.with_file_name("checking");
    tokio::time::timeout(BOUND, async {
        while !checking.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the check starts");
    world.reads(NotAsked).await;
    assert_eq!(world.running.relaunch().await, Err(Held::UpdateCheck));
    world.release();
    world.running.stop().await;
}

/// A schedule due within a minute, or due and not settled yet, holds it.
#[tokio::test]
async fn a_schedule_due_within_a_minute_holds_the_relaunch() {
    let watcher = support::FakeWatcher::new();
    let mut world = world(Authorized, |_, config| config.watcher = watcher.clone()).await;
    let path = world.temp.root.join("held.md");
    let entries = json!([{"timing": {"kind": "interval", "every_seconds": 86400,
                                      "anchor": "2026-01-01T00:00:00Z"}}]);
    let bytes = support::file_schedules::with_schedule(&fs::read(path).unwrap(), &entries);
    support::file_schedules::serve(&world.temp, &watcher, &mut world.local, "held", &bytes).await;
    let approved = support::file_schedules::approve_present(&mut world.app, HELD).await;
    assert!(approved.ok, "{:?}", approved.error);
    let listed = world.local.call("schedule.list", json!({}), None).await;
    let listed = Value::Object(listed.result.unwrap());
    let due = listed["items"][0]["next_due_at"].as_str().unwrap();
    let due = overcoil_store::instant::parse_time(due).unwrap();

    world.clock.0.store(due - MINUTE_MS, Ordering::SeqCst);
    world.reads(NotAsked).await;
    assert_eq!(world.running.relaunch().await, Err(Held::Schedule));
    world.clock.0.store(due + 1, Ordering::SeqCst);
    assert_eq!(world.running.relaunch().await, Err(Held::Schedule));
    world.clock.0.store(due - MINUTE_MS - 1, Ordering::SeqCst);
    assert_eq!(world.running.relaunch().await, Ok(()));
    assert_eq!(ended(world.running).await, Ended::Relaunch);
}

/// A drain, for an update or an uninstall, holds it for good.
#[tokio::test]
async fn a_drained_runtime_never_relaunches() {
    let mut world = world(Authorized, |_, _| {}).await;
    world.advance(10 * MINUTE_MS);
    let drained = world.app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    world.reads(NotAsked).await;
    assert_eq!(world.running.relaunch().await, Err(Held::Phase));
    let request = StopRequest::new();
    request.request();
    let ended = world.running.serve_until_stopped(&request).await;
    assert_eq!(ended, Ended::Stopped);
}

/// Being asked to stop as the relaunch's stop begins, or while it is under way, makes it a stop.
#[tokio::test]
async fn a_stop_asked_for_during_the_relaunch_is_a_stop() {
    for under_way in [false, true] {
        let mut world = world(Authorized, |_, _| {}).await;
        world.advance(10 * MINUTE_MS);
        world.reads(NotAsked).await;
        let request = StopRequest::new();
        if !under_way {
            request.request();
        }
        let ending = world.running.serve_until_stopped(&request);
        tokio::pin!(ending);
        if under_way {
            // Served until the stop is in the log, and asked to stop then.
            let log = world.temp.support.join("logs/runtime.log");
            let stopping = async {
                while !fs::read_to_string(&log)
                    .unwrap_or_default()
                    .contains("runtime_stopping")
                {
                    tokio::task::yield_now().await;
                }
            };
            tokio::select! {
                biased;
                () = stopping => {}
                ended = &mut ending => panic!("it ended first: {ended:?}"),
            }
            request.request();
        }
        assert_eq!(ending.await, Ended::Stopped, "{under_way}");
    }
}

/// A drain that comes once the relaunch's stop began either finds the runtime stopping, and is
/// refused, or is answered and makes the end a stop: an update never has a runtime it drained
/// start again.
#[tokio::test]
async fn a_drain_answered_during_the_relaunch_makes_it_a_stop() {
    let mut world = world(Authorized, |_, _| {}).await;
    world.advance(10 * MINUTE_MS);
    world.reads(NotAsked).await;
    // The loop's own look may have begun it already.
    let began = world.running.relaunch().await;
    assert!(matches!(began, Ok(()) | Err(Held::Phase)), "{began:?}");
    let drained = world.app.call("decision.drain", json!({}), None).await;
    let expected = if drained.ok {
        Ended::Stopped
    } else {
        assert_eq!(drained.error.unwrap().code, "shutting_down");
        Ended::Relaunch
    };
    assert_eq!(ended(world.running).await, expected);
}

/// A runtime launchd didn't start never relaunches, whatever its settings read.
#[tokio::test]
async fn a_runtime_nothing_would_start_again_never_relaunches() {
    let mut world = world(Authorized, |_, config| config.relaunch = None).await;
    world.advance(60 * MINUTE_MS);
    world.reads(NotAsked).await;
    assert_eq!(world.running.relaunch().await, Err(Held::Never));
    assert!(world.clock.now_ms() > NOW_MS);
    world.running.stop().await;
}

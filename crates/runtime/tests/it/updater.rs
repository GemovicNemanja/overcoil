//! The updater (`spec/scheduling/auto-update.md`) over a real runtime with a fake check script:
//! a due check runs the bundle's script with exactly its arguments and environment, what it
//! staged reaches the app through `update.status` and nothing a client lists, a failure stands
//! until a check ends well, the setting off runs no check, a check waits for a place of the
//! running cap, a staged release is judged by the installed copy's own sealed checks and a
//! refusal is the failure, an install's outcome is read once at the start, a check is due at 03:00
//! in the clock's zone, the app's opening checks at most once within the minimum gap and leaves an
//! install's failure alone, the start checks again while a check's failure is kept, and
//! `decision.undrain` returns a drained runtime to service. Nothing here reaches the network, a
//! keychain or launchd: the script is a file the test writes, and it only writes files under the
//! test's folder.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::tz::TimeZone;
use overcoil_runtime::clock::Clock;
use overcoil_runtime::serve::Running;
use overcoil_runtime::updater::{ReleaseVerifier, SealedChecks, Setup, Unverified, sealed_checks};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::{BOUND, Client, RecordingNotifier, Temp};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A release verifier that accepts every bundle.
    pub struct Accepting;

    impl ReleaseVerifier for Accepting {
        fn verify(&self, _staged: &Path, _installed: &Path) -> Result<(), String> {
            Ok(())
        }
    }

    /// A clock the test moves by hand, in the zone it names whatever the machine's.
    pub struct TestClock(pub AtomicI64, pub TimeZone);

    impl Clock for TestClock {
        fn now_ms(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }

        fn time_zone(&self) -> TimeZone {
            self.1.clone()
        }
    }

    pub fn ms(text: &str) -> i64 {
        text.parse::<jiff::Timestamp>().unwrap().as_millisecond()
    }

    /// 2026-12-16T03:00Z, a check's due instant in UTC.
    pub fn due() -> i64 {
        ms("2026-12-16T03:00:00Z")
    }

    pub struct World {
        pub temp: Temp,
        pub app_bundle: PathBuf,
        pub cache: PathBuf,
        pub record: PathBuf,
        pub clock: Arc<TestClock>,
        pub running: Running,
        pub app: Client,
        pub local: Client,
    }

    /// The check script: it records its arguments and environment beside the cache, waits while
    /// `hold` exists, and writes what the file `answer` holds as its outcome; with `stage`, it
    /// also makes the staged bundle of the version the answer names.
    const SCRIPT: &str = r#"
record="$CACHE_RECORD"
printf '%s\n' "$@" > "$record/args"
env | sort > "$record/env"
while [ -f "$record/hold" ]; do /bin/sleep 0.05; done
outcome=""
while [ $# -gt 0 ]; do
  case "$1" in
    --outcome) outcome="$2"; shift 2 ;;
    --staged) staged="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if [ -f "$record/stage" ]; then mkdir -p "$staged/$(cat "$record/stage")/Overcoil.app"; fi
cat "$record/answer" > "$outcome"
"#;

    /// A disposable installed bundle and cache, the updater's state with a cursor one day before
    /// the due instant, and a runtime whose clock reads `now`, with `limits` and the settings file
    /// `settings`.
    pub async fn world(
        now: i64,
        answer: &str,
        state: Option<Value>,
        settings: Option<&str>,
        limits: overcoil_runtime::gates::Limits,
    ) -> World {
        world_in(TimeZone::UTC, now, answer, state, settings, limits).await
    }

    /// [`world`] with a clock in `zone`.
    pub async fn world_in(
        zone: TimeZone,
        now: i64,
        answer: &str,
        state: Option<Value>,
        settings: Option<&str>,
        limits: overcoil_runtime::gates::Limits,
    ) -> World {
        let temp = Temp::new();
        let base = temp.root.parent().unwrap().to_path_buf();
        let app_bundle = base.join("Applications/Overcoil.app");
        let cache = base.join("cache");
        let record = base.join("record");
        fs::create_dir_all(&record).unwrap();
        fs::write(record.join("answer"), answer).unwrap();
        fs::write(record.join("stage"), "1.2.5").unwrap();
        let update = app_bundle.join("Contents/Resources/update");
        fs::create_dir_all(&update).unwrap();
        // The script finds its record folder through a line the test writes into it, since the
        // check's environment holds nothing else.
        let script = format!("CACHE_RECORD='{}'\n{SCRIPT}", record.display());
        overcoil_fixtures::executable::write(&update.join("auto-update.sh"), &script, 0o755)
            .unwrap();
        fs::write(update.join("release-signers"), "").unwrap();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let bytes = quick();
        temp.write_command("quick", &bytes);
        temp.admit(
            &mut store,
            "quick.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        drop(store);
        let kept = state.unwrap_or_else(|| {
            json!({"cursor_ms": due() - 86_400_000, "last_check": null, "failure": null,
                   "staged": null, "skip_version": null})
        });
        fs::write(temp.support.join("updater.json"), kept.to_string()).unwrap();
        if let Some(text) = settings {
            temp.write_settings(text);
        }
        let clock = Arc::new(TestClock(AtomicI64::new(now), zone));
        let notifier = Arc::new(RecordingNotifier::default());
        let mut config = temp.config_with(
            support::FakeVerifier::accepting(),
            Arc::clone(&clock) as Arc<dyn Clock>,
        );
        config.product_version = "1.2.4".to_owned();
        config.notifier = notifier as Arc<dyn overcoil_runtime::notifications::Notifier>;
        config.login_user = Some(temp.person());
        config.limits = limits;
        let mut setup = Setup::installed(
            app_bundle.clone(),
            &base,
            overcoil_runtime::platform::groups(overcoil_runtime::platform::Responsibility::Runtime),
            Arc::new(Accepting),
        );
        setup.cache = cache.clone();
        setup.every = Duration::from_millis(40);
        setup.timeout = BOUND;
        config.updater = Some(setup);
        let running = overcoil_runtime::serve::start(config).await.unwrap();
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let mut local = Client::connect(&running.protocol_socket()).await;
        assert!(local.authenticate(&temp.credential()).await.ok);
        World {
            temp,
            app_bundle,
            cache,
            record,
            clock,
            running,
            app,
            local,
        }
    }

    pub async fn status(app: &mut Client) -> Value {
        let answer = app.call("update.status", json!({}), None).await;
        assert!(answer.ok, "{:?}", answer.error);
        Value::Object(answer.result.unwrap())
    }

    /// Waits within [`BOUND`] until `update.status` reports a check.
    pub async fn checked(app: &mut Client) -> Value {
        let deadline = std::time::Instant::now() + BOUND;
        loop {
            let now = status(app).await;
            if !now["last_check"].is_null() {
                return now;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no check ended: {now}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub fn lines(path: &Path) -> Vec<String> {
        fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// A command that ends at once.
    pub fn quick() -> Vec<u8> {
        b"---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7799\"\nname: quick\n\
          title: quick\nrisk: low\ncwd: /tmp\ntimeout_seconds: 60\n---\n\n# quick\n\n\
          Ends at once.\n\n## Run\n\n```argv\n[\"/usr/bin/true\"]\n```\n"
            .to_vec()
    }

    pub fn staged() -> &'static str {
        r#"{"outcome":"staged","version":"1.2.5"}"#
    }

    /// Runs a due check that stages 1.2.5 on a runtime whose updater judges with `verifier`, and
    /// answers `update.status` once the check ended, with the staged folder.
    pub async fn checked_with(verifier: Arc<dyn ReleaseVerifier>) -> (Value, PathBuf, PathBuf) {
        let world = world(
            due() + 60_000,
            staged(),
            None,
            None,
            overcoil_runtime::gates::Limits::default(),
        )
        .await;
        let cache = world.cache.clone();
        let clock = Arc::clone(&world.clock);
        world.running.stop().await;
        fs::write(
            world.temp.support.join("updater.json"),
            json!({"cursor_ms": due() - 86_400_000, "last_check": null, "failure": null,
                   "staged": null, "skip_version": null})
            .to_string(),
        )
        .unwrap();
        let _ = fs::remove_dir_all(cache.join("staged"));
        let mut config = world
            .temp
            .config_with(support::FakeVerifier::accepting(), clock as Arc<dyn Clock>);
        config.product_version = "1.2.4".to_owned();
        config.login_user = Some(world.temp.person());
        let mut setup = Setup::installed(
            world.app_bundle.clone(),
            world.temp.root.parent().unwrap(),
            overcoil_runtime::platform::groups(overcoil_runtime::platform::Responsibility::Runtime),
            verifier,
        );
        setup.cache = cache.clone();
        setup.every = Duration::from_millis(40);
        setup.timeout = BOUND;
        config.updater = Some(setup);
        let running = overcoil_runtime::serve::start(config).await.unwrap();
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let now = checked(&mut app).await;
        running.stop().await;
        (now, cache.join("staged/1.2.5"), world.app_bundle.clone())
    }

    pub fn assert_refused(now: &Value, folder: &Path) {
        assert_eq!(now["last_check"]["outcome"], "verification_failed");
        assert_eq!(now["failure"]["reason"], "verification_failed");
        assert_eq!(now["failure"]["version"], "1.2.5");
        assert_eq!(now["staged"], Value::Null);
        assert!(!folder.exists());
    }

    pub static JUDGED: Mutex<Vec<(PathBuf, PathBuf, PathBuf)>> = Mutex::new(Vec::new());

    /// A check that records what it was given and refuses as `verify_release_bundle` does.
    pub fn refusing_check(checks: &Path, staged: &Path, installed: &Path) -> Result<(), String> {
        JUDGED.lock().unwrap().push((
            checks.to_path_buf(),
            staged.to_path_buf(),
            installed.to_path_buf(),
        ));
        Err(format!("Gatekeeper rejects {}", staged.display()))
    }
}

use helpers::*;

#[tokio::test]
async fn a_due_check_runs_the_sealed_script_and_only_the_app_learns_what_it_staged() {
    let mut world = world(
        due() + 60_000,
        staged(),
        None,
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let now = checked(&mut world.app).await;
    assert_eq!(now["last_check"]["outcome"], "staged");
    assert_eq!(now["auto_update"], true);
    assert_eq!(now["failure"], Value::Null);
    assert_eq!(now["staged"]["version"], "1.2.5");
    assert_eq!(
        now["staged"]["app"],
        world
            .cache
            .join("staged/1.2.5/Overcoil.app")
            .to_string_lossy()
            .as_ref()
    );
    assert_eq!(now["next_check_at"], "2026-12-17T03:00:00Z");

    let args = lines(&world.record.join("args"));
    let path = |p: &Path| p.to_string_lossy().into_owned();
    assert_eq!(
        args,
        vec![
            "--app".to_owned(),
            path(&world.app_bundle),
            "--staged".to_owned(),
            path(&world.cache.join("staged")),
            "--tags".to_owned(),
            path(&world.cache.join("tags.git")),
            "--signers".to_owned(),
            path(
                &world
                    .app_bundle
                    .join("Contents/Resources/update/release-signers")
            ),
            "--outcome".to_owned(),
            path(&world.cache.join("tmp/outcome.json")),
        ]
    );
    let names: Vec<String> = lines(&world.record.join("env"))
        .iter()
        .filter_map(|line| line.split_once('=').map(|(name, _)| name.to_owned()))
        // The shell sets these itself.
        .filter(|name| !["PWD", "SHLVL", "_", "OLDPWD"].contains(&name.as_str()))
        .collect();
    assert_eq!(names, ["HOME", "LANG", "LOGNAME", "PATH", "TMPDIR", "USER"]);
    let env = lines(&world.record.join("env"));
    assert!(
        env.contains(&"PATH=/usr/bin:/bin:/usr/sbin:/sbin".to_owned()),
        "{env:?}"
    );
    assert!(
        env.contains(&format!("TMPDIR={}/", world.cache.join("tmp").display())),
        "{env:?}"
    );

    // No client reads it: the protocol endpoint refuses `update.status`, and no run, history
    // entry or problem records the check.
    let refused = world.local.call("update.status", json!({}), None).await;
    assert_eq!(refused.error.unwrap().code, "approval_channel_required");
    let history = world.local.call("history.list", json!({}), None).await;
    assert!(history.ok, "{:?}", history.error);
    assert_eq!(history.result.unwrap()["items"], json!([]));
    let problems = world.local.call("problem.list", json!({}), None).await;
    assert!(problems.ok, "{:?}", problems.error);
    assert_eq!(problems.result.unwrap()["items"], json!([]));
    let runtime = world.local.call("runtime.status", json!({}), None).await;
    assert_eq!(runtime.result.unwrap()["runs"]["running"], 0);

    // The runtime log and `doctor` say it, naming no path.
    let log = world.local.call("log.read", json!({}), None).await;
    assert!(log.ok, "{:?}", log.error);
    let log = Value::Object(log.result.unwrap());
    let entry = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["event"] == "update_checked")
        .expect("the check is logged")
        .clone();
    assert_eq!(entry["code"], "staged");
    assert!(!entry.to_string().contains(&*world.cache.to_string_lossy()));
    let doctor = world
        .local
        .call(
            "doctor.report",
            json!({"checks": ["runtime.auto_update"]}),
            None,
        )
        .await;
    let doctor = Value::Object(doctor.result.unwrap());
    assert_eq!(doctor["findings"][0]["severity"], "ok");
    assert_eq!(doctor["findings"][0]["details"]["auto_update"], true);
    // The state file holds the cursor at the due instant, so the same day checks no more.
    let kept: Value =
        serde_json::from_slice(&fs::read(world.temp.support.join("updater.json")).unwrap())
            .unwrap();
    assert_eq!(kept["cursor_ms"], due());
    world.running.stop().await;
}

/// The check is due at 03:00 in the Mac's zone: in Belgrade in winter, 02:00 UTC. A cursor an
/// earlier release settled at 03:00 UTC the day before makes no second check that day, and the
/// next 03:00 local time checks.
#[tokio::test]
async fn the_check_is_due_at_three_in_the_macs_zone() {
    let belgrade = TimeZone::get("Europe/Belgrade").unwrap();
    let local_three = ms("2026-12-17T02:00:00Z");
    let state = json!({"cursor_ms": due(), "last_check": null, "failure": null,
                       "staged": null, "skip_version": null});
    let mut world = world_in(
        belgrade,
        local_three - 60_000,
        staged(),
        Some(state),
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let before = status(&mut world.app).await;
    assert_eq!(before["next_check_at"], "2026-12-17T02:00:00Z");
    assert_eq!(before["last_check"], Value::Null);

    world.clock.0.store(local_three + 60_000, Ordering::SeqCst);
    let now = checked(&mut world.app).await;
    assert_eq!(now["last_check"]["at"], "2026-12-17T02:01:00Z");
    assert_eq!(now["next_check_at"], "2026-12-18T02:00:00Z");
    let kept: Value =
        serde_json::from_slice(&fs::read(world.temp.support.join("updater.json")).unwrap())
            .unwrap();
    assert_eq!(kept["cursor_ms"], local_three);
    world.running.stop().await;
}

#[tokio::test]
async fn a_failure_stands_until_a_check_ends_well() {
    let mut world = world(
        due() + 60_000,
        r#"{"outcome":"hash_mismatch","version":"1.2.5"}"#,
        None,
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let now = checked(&mut world.app).await;
    assert_eq!(now["failure"]["reason"], "hash_mismatch");
    assert_eq!(now["failure"]["version"], "1.2.5");
    let doctor = world
        .local
        .call(
            "doctor.report",
            json!({"checks": ["runtime.auto_update"]}),
            None,
        )
        .await;
    let doctor = Value::Object(doctor.result.unwrap());
    assert_eq!(doctor["findings"][0]["severity"], "warning");
    assert_eq!(doctor["findings"][0]["details"]["outcome"], "hash_mismatch");

    // The next day's check finds nothing newer, which clears the failure.
    fs::write(
        world.record.join("answer"),
        r#"{"outcome":"up_to_date","version":null}"#,
    )
    .unwrap();
    world
        .clock
        .0
        .store(due() + 86_400_000 + 60_000, Ordering::SeqCst);
    let deadline = std::time::Instant::now() + BOUND;
    loop {
        let now = status(&mut world.app).await;
        if now["last_check"]["outcome"] == "up_to_date" {
            assert_eq!(now["failure"], Value::Null);
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{now}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    world.running.stop().await;
}

#[tokio::test]
async fn a_malformed_outcome_is_a_script_failure() {
    let mut world = world(
        due() + 60_000,
        "not json",
        None,
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let now = checked(&mut world.app).await;
    assert_eq!(now["failure"]["reason"], "script_failed");
    world.running.stop().await;
}

#[tokio::test]
async fn with_the_setting_off_no_check_runs() {
    let mut world = world(
        due() - 3_600_000,
        staged(),
        None,
        Some("auto_update: false\n"),
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    // The read the runtime started with is judged once it serves: saving the same file again is
    // read and judged after it.
    let before = world.app.call("runtime.status", json!({}), None).await;
    let number = before.result.unwrap()["settings"]["read"]["number"]
        .as_u64()
        .unwrap_or(0);
    world
        .temp
        .saved_settings(&mut world.app, "auto_update: false\n", |status| {
            status["settings"]["read"]["number"].as_u64().unwrap_or(0) > number
        })
        .await;
    let now = status(&mut world.app).await;
    assert_eq!(now["auto_update"], false);
    assert_eq!(now["next_check_at"], Value::Null);
    // The check comes due; several evaluations pass, and none starts the script.
    world.clock.0.store(due() + 60_000, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!world.record.join("args").exists());
    assert_eq!(status(&mut world.app).await["last_check"], Value::Null);
    world.running.stop().await;
}

#[tokio::test]
async fn a_check_holds_a_place_of_the_running_cap_until_it_ends() {
    let mut world = world(
        due() + 60_000,
        staged(),
        None,
        None,
        overcoil_runtime::gates::Limits {
            running: 1,
            queued: 64,
        },
    )
    .await;
    fs::write(world.record.join("hold"), "").unwrap();
    let deadline = std::time::Instant::now() + BOUND;
    while !world.record.join("args").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the check never started"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // While the check holds the one place, a run waits in the queue; a check is no run, so the
    // run counts don't hold it.
    let requested = world
        .local
        .call(
            "run.request",
            json!({"command": "quick", "inputs": {}, "expected_schema_digest": null}),
            Some("quick-1"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let run_id = requested.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let state = |answer: overcoil_protocol::envelope::Response| {
        answer.result.unwrap()["run"]["state"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let run = world
        .local
        .call("run.status", json!({"run_id": run_id}), None)
        .await;
    assert_eq!(state(run), "queued");
    let runtime = world.local.call("runtime.status", json!({}), None).await;
    assert_eq!(runtime.result.unwrap()["runs"]["running"], 0);
    // Once the check ends, its place goes to the run.
    fs::remove_file(world.record.join("hold")).unwrap();
    assert_eq!(
        checked(&mut world.app).await["last_check"]["outcome"],
        "staged"
    );
    let deadline = std::time::Instant::now() + BOUND;
    loop {
        let run = world
            .local
            .call("run.status", json!({"run_id": run_id}), None)
            .await;
        if state(run) == "succeeded" {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the run never ran");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    world.running.stop().await;
}

#[tokio::test]
async fn an_install_is_read_once_at_the_start_and_posts_its_notice() {
    // The failing check ended a minute before the clock, within the minimum gap, so neither
    // runtime's start checks again.
    let state = json!({"cursor_ms": due(),
        "last_check": {"at_ms": due(), "outcome": "hash_mismatch"},
        "failure": {"reason": "hash_mismatch", "version": "1.2.4", "at_ms": due()},
        "staged": "1.2.4", "skip_version": null});
    // The world writes the outcome file through its cache, which exists only once it is built,
    // so the runtime is stopped, the file written, and a second runtime started over the same
    // folders.
    let world_one = world(
        due() + 60_000,
        staged(),
        Some(state),
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let cache = world_one.cache.clone();
    let support = world_one.temp.support.clone();
    world_one.running.stop().await;
    fs::create_dir_all(cache.join("updates")).unwrap();
    fs::create_dir_all(cache.join("staged/1.2.4/Overcoil.app")).unwrap();
    fs::write(
        cache.join("updates/install.json"),
        r#"{"outcome":"installed","from":"1.2.3","to":"1.2.4"}"#,
    )
    .unwrap();
    let notifier = Arc::new(RecordingNotifier::default());
    let mut config = world_one.temp.config_with(
        support::FakeVerifier::accepting(),
        Arc::clone(&world_one.clock) as Arc<dyn Clock>,
    );
    config.product_version = "1.2.4".to_owned();
    config.notifier = Arc::clone(&notifier) as Arc<dyn overcoil_runtime::notifications::Notifier>;
    config.login_user = Some(world_one.temp.person());
    let mut setup = Setup::installed(
        world_one.app_bundle.clone(),
        world_one.temp.root.parent().unwrap(),
        overcoil_runtime::platform::groups(overcoil_runtime::platform::Responsibility::Runtime),
        Arc::new(Accepting),
    );
    setup.cache = cache.clone();
    setup.every = Duration::from_secs(3600);
    config.updater = Some(setup);
    let running = overcoil_runtime::serve::start(config).await.unwrap();
    let posted = notifier.posted();
    let notice = posted
        .iter()
        .find(|notice| notice.item == "update-installed")
        .expect("the install is posted");
    assert_eq!(notice.title, "Overcoil 1.2.4 is installed");
    assert_eq!(notice.body, "It replaced 1.2.3.");
    assert!(!cache.join("updates/install.json").exists());
    assert!(!cache.join("staged/1.2.4").exists());
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let now = status(&mut app).await;
    assert_eq!(now["failure"], Value::Null);
    assert_eq!(now["staged"], Value::Null);
    let kept: Value =
        serde_json::from_slice(&fs::read(support.join("updater.json")).unwrap()).unwrap();
    assert_eq!(kept["staged"], Value::Null);
    running.stop().await;
}

#[tokio::test]
async fn a_rolled_back_install_is_the_updaters_failure_and_its_version_is_skipped() {
    let state = json!({"cursor_ms": due() - 86_400_000, "last_check": null, "failure": null,
        "staged": "1.2.5", "skip_version": null});
    let world_one = world(
        due() - 3_600_000,
        staged(),
        Some(state),
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let cache = world_one.cache.clone();
    world_one.running.stop().await;
    fs::create_dir_all(cache.join("updates")).unwrap();
    fs::write(
        cache.join("updates/install.json"),
        r#"{"outcome":"rolled_back","from":"1.2.4","to":"1.2.5"}"#,
    )
    .unwrap();
    let mut config = world_one.temp.config_with(
        support::FakeVerifier::accepting(),
        Arc::clone(&world_one.clock) as Arc<dyn Clock>,
    );
    config.product_version = "1.2.4".to_owned();
    config.login_user = Some(world_one.temp.person());
    let mut setup = Setup::installed(
        world_one.app_bundle.clone(),
        world_one.temp.root.parent().unwrap(),
        overcoil_runtime::platform::groups(overcoil_runtime::platform::Responsibility::Runtime),
        Arc::new(Accepting),
    );
    setup.cache = cache.clone();
    setup.every = Duration::from_millis(40);
    setup.timeout = BOUND;
    config.updater = Some(setup);
    let running = overcoil_runtime::serve::start(config).await.unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let now = status(&mut app).await;
    assert_eq!(now["failure"]["reason"], "install_rolled_back");
    assert_eq!(now["failure"]["version"], "1.2.5");
    assert_eq!(now["staged"], Value::Null);
    // The next check passes the version to skip.
    world_one.clock.0.store(due() + 60_000, Ordering::SeqCst);
    checked(&mut app).await;
    let args = lines(&world_one.record.join("args"));
    assert_eq!(
        args[args.len() - 2..],
        ["--skip".to_owned(), "1.2.5".to_owned()]
    );
    running.stop().await;
}

#[tokio::test]
async fn undraining_returns_a_drained_runtime_to_service() {
    let mut world = world(
        due() - 3_600_000,
        staged(),
        None,
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let not_drained = world.app.call("decision.undrain", json!({}), None).await;
    assert!(not_drained.ok, "{:?}", not_drained.error);
    assert_eq!(not_drained.result.unwrap()["draining"], false);
    let drained = world.app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    let runtime = world.app.call("runtime.status", json!({}), None).await;
    assert_eq!(runtime.result.unwrap()["state"], "shutting_down");
    let undrained = world.app.call("decision.undrain", json!({}), None).await;
    assert!(undrained.ok, "{:?}", undrained.error);
    assert_eq!(undrained.result.unwrap()["draining"], true);
    let runtime = world.app.call("runtime.status", json!({}), None).await;
    assert_eq!(runtime.result.unwrap()["state"], "ready");
    // The protocol endpoint never serves it.
    let refused = world.local.call("decision.undrain", json!({}), None).await;
    assert_eq!(refused.error.unwrap().code, "approval_channel_required");
    world.running.stop().await;
}

#[tokio::test]
async fn a_staged_release_the_verifier_refuses_is_removed_and_is_the_failure() {
    // The world's verifier accepts; a runtime whose build carries none refuses every bundle.
    let (now, folder, _) = checked_with(Arc::new(Unverified)).await;
    assert_refused(&now, &folder);
}

/// The verifier a shipping build carries runs its check with the installed bundle's own sealed
/// `bundle-checks.sh`, never anything the staged bundle brought, and its refusal is the
/// failure `verification_failed`.
#[tokio::test]
async fn the_installed_copys_own_checks_judge_a_staged_release_and_a_refusal_is_the_failure() {
    let (now, folder, installed) = checked_with(Arc::new(SealedChecks::new(refusing_check))).await;
    assert_refused(&now, &folder);
    let judged = JUDGED.lock().unwrap().clone();
    assert_eq!(
        judged,
        [(
            installed.join("Contents/Resources/update/bundle-checks.sh"),
            folder.join("Overcoil.app"),
            installed.clone(),
        )]
    );
    assert_eq!(sealed_checks(&installed), judged[0].0);
}

#[tokio::test]
async fn a_staged_release_no_newer_than_this_runtime_is_removed() {
    let mut world = world(
        due() + 60_000,
        r#"{"outcome":"staged","version":"1.2.4"}"#,
        None,
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let now = checked(&mut world.app).await;
    assert_eq!(now["last_check"]["outcome"], "up_to_date");
    assert_eq!(now["failure"], Value::Null);
    assert_eq!(now["staged"], Value::Null);
    world.running.stop().await;
}

#[tokio::test]
async fn a_check_the_person_asks_for_runs_now_and_moves_no_cursor() {
    // The cursor is at today's due instant, so nothing is due.
    let state = json!({"cursor_ms": due(), "last_check": null, "failure": null,
        "staged": null, "skip_version": null});
    let mut world = world(
        due() + 60_000,
        staged(),
        Some(state),
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    // Only the app's executable asks; the protocol endpoint refuses it.
    let refused = world
        .local
        .call("decision.check_for_update", json!({}), None)
        .await;
    assert_eq!(refused.error.unwrap().code, "approval_channel_required");
    let asked = world
        .app
        .call("decision.check_for_update", json!({}), None)
        .await;
    assert!(asked.ok, "{:?}", asked.error);
    assert_eq!(
        Value::Object(asked.result.unwrap()),
        json!({"started": true, "refused": null})
    );
    let now = checked(&mut world.app).await;
    assert_eq!(now["last_check"]["outcome"], "staged");
    let kept: Value =
        serde_json::from_slice(&fs::read(world.temp.support.join("updater.json")).unwrap())
            .unwrap();
    assert_eq!(kept["cursor_ms"], due());
    world.running.stop().await;
}

#[tokio::test]
async fn a_check_is_refused_while_the_setting_is_off_or_from_no_installed_copy() {
    let mut world = world(
        due() - 3_600_000,
        staged(),
        None,
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let number = world
        .app
        .call("runtime.status", json!({}), None)
        .await
        .result
        .unwrap()["settings"]["read"]["number"]
        .as_u64()
        .unwrap_or(0);
    world
        .temp
        .saved_settings(&mut world.app, "auto_update: false\n", |status| {
            status["settings"]["read"]["number"].as_u64().unwrap_or(0) > number
        })
        .await;
    let asked = world
        .app
        .call("decision.check_for_update", json!({}), None)
        .await;
    assert_eq!(
        Value::Object(asked.result.unwrap()),
        json!({"started": false, "refused": "auto_update_off"})
    );
    world.running.stop().await;

    let temp = Temp::new();
    let running = support::start_runtime(&temp).await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let asked = app.call("decision.check_for_update", json!({}), None).await;
    assert_eq!(
        Value::Object(asked.result.unwrap()),
        json!({"started": false, "refused": "not_installed"})
    );
    running.stop().await;
}

/// Waits within [`BOUND`] until `update.status` reports a check that ended later than `before`,
/// the `last_check` it reported earlier.
async fn checked_again(app: &mut Client, before: &Value) -> Value {
    let deadline = std::time::Instant::now() + BOUND;
    loop {
        let now = status(app).await;
        if now["last_check"]["at"] != before["last_check"]["at"] {
            return now;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no later check ended: {now}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The app's opening asks for a check with `opened`: it runs now and moves no cursor, as the
/// person's does, and another within the minimum gap of the last check's end is refused until
/// the clock passes it. The person's own check isn't held by the gap.
#[tokio::test]
async fn a_check_the_apps_opening_asks_for_runs_at_most_once_within_the_gap() {
    use overcoil_runtime::updater::MIN_GAP_MS;
    // The cursor is at today's due instant, so nothing is due.
    let state = json!({"cursor_ms": due(), "last_check": null, "failure": null,
        "staged": null, "skip_version": null});
    let opened_at = due() + 60_000;
    let mut world = world(
        opened_at,
        r#"{"outcome":"up_to_date","version":null}"#,
        Some(state),
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let opened = json!({"opened": true});
    let refused = world
        .local
        .call("decision.check_for_update", opened.clone(), None)
        .await;
    assert_eq!(refused.error.unwrap().code, "approval_channel_required");
    let asked = world
        .app
        .call("decision.check_for_update", opened.clone(), None)
        .await;
    assert_eq!(
        Value::Object(asked.result.unwrap()),
        json!({"started": true, "refused": null})
    );
    let first = checked(&mut world.app).await;
    assert_eq!(first["last_check"]["outcome"], "up_to_date");
    // Opened again just inside the gap: refused, and nothing starts.
    world
        .clock
        .0
        .store(opened_at + MIN_GAP_MS - 1, Ordering::SeqCst);
    let again = world
        .app
        .call("decision.check_for_update", opened.clone(), None)
        .await;
    assert_eq!(
        Value::Object(again.result.unwrap()),
        json!({"started": false, "refused": "checked_recently"})
    );
    // Once the gap passed, the opening checks again.
    world
        .clock
        .0
        .store(opened_at + MIN_GAP_MS, Ordering::SeqCst);
    let again = world
        .app
        .call("decision.check_for_update", opened.clone(), None)
        .await;
    assert_eq!(again.result.unwrap()["started"], true);
    let second = checked_again(&mut world.app, &first).await;
    // The person's check, a moment after it ended, isn't held.
    world
        .clock
        .0
        .store(opened_at + MIN_GAP_MS + 1, Ordering::SeqCst);
    let persons = world
        .app
        .call("decision.check_for_update", json!({}), None)
        .await;
    assert_eq!(persons.result.unwrap()["started"], true);
    checked_again(&mut world.app, &second).await;
    let kept: Value =
        serde_json::from_slice(&fs::read(world.temp.support.join("updater.json")).unwrap())
            .unwrap();
    assert_eq!(kept["cursor_ms"], due());
    world.running.stop().await;
}

/// While an install's failure is kept, the opening checks nothing, so the row stays for the
/// person to read; the person's own check still runs.
#[tokio::test]
async fn the_opening_leaves_an_install_failure_for_the_person() {
    let state = json!({"cursor_ms": due(), "last_check": null,
        "failure": {"reason": "install_rolled_back", "version": "1.2.5", "at_ms": due() - 86_400_000},
        "staged": null, "skip_version": "1.2.5"});
    let mut world = world(
        due() + 60_000,
        r#"{"outcome":"up_to_date","version":null}"#,
        Some(state),
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let opened = world
        .app
        .call("decision.check_for_update", json!({"opened": true}), None)
        .await;
    assert_eq!(
        Value::Object(opened.result.unwrap()),
        json!({"started": false, "refused": "install_failure"})
    );
    assert_eq!(
        status(&mut world.app).await["failure"]["reason"],
        "install_rolled_back"
    );
    world.running.stop().await;
}

/// While a check's failure is kept, the runtime checks again at its first evaluation, without
/// waiting for 03:00, and moves no cursor; a check that ends well clears the failure.
#[tokio::test]
async fn the_start_checks_again_while_a_checks_failure_is_kept() {
    let failed_at = due() - 6 * 3_600_000;
    let state = json!({"cursor_ms": due(),
        "last_check": {"at_ms": failed_at, "outcome": "network_unreachable"},
        "failure": {"reason": "network_unreachable", "version": null, "at_ms": failed_at},
        "staged": null, "skip_version": null});
    let mut world = world(
        due() + 60_000,
        r#"{"outcome":"up_to_date","version":null}"#,
        Some(state),
        None,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let deadline = std::time::Instant::now() + BOUND;
    let now = loop {
        let now = status(&mut world.app).await;
        if now["last_check"]["outcome"] == "up_to_date" {
            break now;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no check at the start: {now}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(now["failure"], Value::Null);
    assert!(world.record.join("args").exists());
    let kept: Value =
        serde_json::from_slice(&fs::read(world.temp.support.join("updater.json")).unwrap())
            .unwrap();
    assert_eq!(kept["cursor_ms"], due());
    world.running.stop().await;
}

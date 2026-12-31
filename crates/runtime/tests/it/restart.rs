//! Restart recovery with a real runtime process (`ARCHITECTURE.md` sections 5.5 and 10.2,
//! `spec/storage/transactions.md`, recover): a runtime this test starts as a child process is
//! killed with `SIGKILL`, a new runtime starts on the same store, and the test checks what
//! survives. A run that was running becomes `interrupted_unknown` and is never replayed, the
//! process group it left is stopped, its request ID still names it, and its run directory is
//! reconciled away. The `spawn` and `exit` points of `spec/storage/crash-points.json`, which lie
//! outside any store transaction, are each reached by a child runtime told to stop there, then
//! killed. A runtime asked to stop, by `SIGTERM` or by the platform's request at logout, stops
//! its runs' process groups itself and leaves the runs for the next start to settle.
//!
//! The child is this test binary run again for the `restart::runtime_child` test alone, with
//! its configuration in the environment; run any other way that test does nothing. The chain key
//! and head live in files under the test's own directory, through the store's key-store
//! interface, so the two runtimes share them and no keychain is reached. Nothing is signalled here
//! but the child runtimes this test started, and the runs they started are only asked whether
//! they still exist.

#![cfg(debug_assertions)]

use crate::support;

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use overcoil_runtime::clock::SystemClock;
use overcoil_runtime::notifications::NotificationState;
use overcoil_runtime::restart::RunPoint;
use overcoil_runtime::serve::{self, Config, RootConfig, StopRequest};
use serde_json::{Value, json};
use support::{Client, FakeNotifier, FakeVerifier, RecordingNotifier, Temp};

/// The environment variables that carry the child runtime's configuration.
const CHILD_SUPPORT: &str = "RESTART_TEST_SUPPORT";
const CHILD_ROOT: &str = "RESTART_TEST_ROOT";
const CHILD_KEYS: &str = "RESTART_TEST_KEYS";
const CHILD_PAUSE: &str = "RESTART_TEST_PAUSE";
/// Set for a child runtime that relaunches, as one launchd started does.
const CHILD_RELAUNCHES: &str = "RESTART_TEST_RELAUNCHES";
/// The process ID of the test that started the child, which ends once that test's process is gone.
const CHILD_PARENT: &str = "RESTART_TEST_PARENT";

#[cfg(test)]
mod helpers {
    use std::fs;
    use std::path::Path;

    use overcoil_format::parse;
    use overcoil_store::invocation::Scope;
    use overcoil_store::keys::{
        KeyItem, KeyStore, KeyStoreError, SecretFailure, SecretStoreError, SecretValue,
    };
    use overcoil_store::migrations::Migrations;
    use overcoil_store::open::{OpenOptions, Store};
    use overcoil_store::policy::Policy;

    use super::*;

    /// The chain key and head as files in a directory: a key store two processes share. Each
    /// write replaces its file whole.
    pub struct FileKeyStore(pub PathBuf);

    impl KeyStore for FileKeyStore {
        fn read(&self, item: KeyItem) -> Result<Option<Vec<u8>>, KeyStoreError> {
            match fs::read(self.0.join(item.as_str())) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(KeyStoreError {
                    item,
                    detail: error.to_string(),
                }),
            }
        }

        fn write(&self, item: KeyItem, bytes: &[u8]) -> Result<(), KeyStoreError> {
            let failed = |error: std::io::Error| KeyStoreError {
                item,
                detail: error.to_string(),
            };
            fs::create_dir_all(&self.0).map_err(failed)?;
            let temporary = self.0.join(format!(".{}", item.as_str()));
            fs::write(&temporary, bytes).map_err(failed)?;
            fs::rename(&temporary, self.0.join(item.as_str())).map_err(failed)
        }

        // The restart tests name no secret slot, so this store holds none and refuses one.
        fn read_secret(&self, _slot: &str) -> Result<Option<SecretValue>, SecretStoreError> {
            Ok(None)
        }

        fn write_secret(&self, _slot: &str, _value: &SecretValue) -> Result<(), SecretStoreError> {
            Err(no_secrets())
        }

        fn delete_secret(&self, _slot: &str) -> Result<(), SecretStoreError> {
            Err(no_secrets())
        }
    }

    fn no_secrets() -> SecretStoreError {
        SecretStoreError {
            failure: SecretFailure::Missing,
            detail: "the restart tests' key store holds no secret slot".to_owned(),
        }
    }

    /// The test's directory beside the support directory and the root.
    pub fn base(temp: &Temp) -> PathBuf {
        temp.root.parent().unwrap().to_path_buf()
    }

    pub fn keys(temp: &Temp) -> Arc<FileKeyStore> {
        Arc::new(FileKeyStore(base(temp).join("keys")))
    }

    /// Where the runs write their process IDs.
    pub fn pid_dir(temp: &Temp) -> PathBuf {
        base(temp).join("pids")
    }

    pub fn open_store(temp: &Temp) -> Store {
        Store::open(
            &temp.support,
            &Migrations::builtin(),
            &OpenOptions {
                product_version: "test",
                now_ms: support::NOW_MS,
            },
            keys(temp),
        )
        .unwrap()
    }

    /// A configuration over the test's support directory, root and key files.
    pub fn config(support_dir: PathBuf, root: PathBuf, keys: PathBuf) -> Config {
        let log = overcoil_runtime::runtime_log::RuntimeLog::open(
            support_dir.join("logs"),
            Arc::new(SystemClock),
        );
        Config {
            support: support_dir,
            roots: vec![RootConfig {
                name: "fixtures".to_owned(),
                path: root,
            }],
            product_version: "test".to_owned(),
            clock: Arc::new(SystemClock),
            bash_dir: None,
            peer_verifier: FakeVerifier::accepting(),
            notifier: Arc::new(RecordingNotifier::default()),
            keys: Arc::new(FileKeyStore(keys)),
            access: Arc::new(overcoil_runtime::access::Unchecked),
            waiter: overcoil_runtime::platform::waiter(),
            limits: overcoil_runtime::gates::Limits::default(),
            watcher: Arc::new(overcoil_runtime::watching::Unwatched),
            power: Arc::new(overcoil_runtime::awake::Unavailable),
            screen_lock: Arc::new(overcoil_runtime::presence_settings::NeverLocked),
            settings_file: None,
            update_settings_file: false,
            settings_watcher: Arc::new(overcoil_runtime::watching::Unwatched),
            unapproved: None,
            login_user: None,
            updater: None,
            relaunch: None,
            log,
        }
    }

    /// A world with one command admitted to run without a confirmation. The command runs `script`
    /// under `/bin/sh` with the process-ID directory as `$0`.
    pub fn world(script: &str) -> (Temp, Vec<u8>) {
        let temp = Temp::new();
        fs::create_dir_all(pid_dir(&temp)).unwrap();
        let argv =
            serde_json::to_string(&json!(["/bin/sh", "-c", script, pid_dir(&temp)])).unwrap();
        let bytes = format!(
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7800\"\nname: family\n\
             title: family\nrisk: low\ncwd: /tmp\ntimeout_seconds: 60\n---\n\n# family\n\n\
             Starts a family of processes.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes();
        let mut store = open_store(&temp);
        temp.register_root(&mut store);
        temp.write_command("family", &bytes);
        temp.admit(
            &mut store,
            "family.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        (temp, bytes)
    }

    /// The command's schema digest, which a request may send.
    pub fn schema_digest(bytes: &[u8]) -> String {
        overcoil_format::schema_digest(&parse(bytes).command.unwrap())
    }

    /// A child runtime this test started. Dropped, as it is when the test fails before `kill`,
    /// it is killed with `SIGKILL` and reaped, so no runtime outlives the test that started it.
    pub struct ChildRuntime(Option<Child>);

    impl ChildRuntime {
        pub fn id(&self) -> u32 {
            self.0.as_ref().map_or(0, Child::id)
        }
    }

    impl Drop for ChildRuntime {
        fn drop(&mut self) {
            if let Some(mut child) = self.0.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    /// Starts a child runtime on the world, pausing at `pause` when one is named, and waits until
    /// it serves and has written the built-in principal's credential.
    pub fn spawn_child(temp: &Temp, pause: Option<RunPoint>) -> ChildRuntime {
        spawn_child_with(temp, pause, false)
    }

    /// The file whose existence has a child runtime that relaunches lose the notification
    /// service.
    pub fn service_lost(support: &Path) -> PathBuf {
        support.with_file_name("service-lost")
    }

    /// Waits for a child runtime this test started to exit by itself.
    pub fn exited(mut child: ChildRuntime) -> std::process::ExitStatus {
        child.0.take().unwrap().wait().unwrap()
    }

    /// [`spawn_child`], relaunching as a runtime launchd started does when `relaunches`.
    pub fn spawn_child_with(
        temp: &Temp,
        pause: Option<RunPoint>,
        relaunches: bool,
    ) -> ChildRuntime {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                // The test's path in the crate's test executable, which `--exact` matches whole.
                "restart::runtime_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_SUPPORT, &temp.support)
            .env(CHILD_ROOT, &temp.root)
            .env(CHILD_KEYS, base(temp).join("keys"))
            .env(CHILD_PARENT, std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(point) = pause {
            command.env(CHILD_PAUSE, point.as_str());
        }
        if relaunches {
            command.env(CHILD_RELAUNCHES, "1");
        }
        // Held before the wait, so a child that never serves is stopped when the wait fails.
        let child = ChildRuntime(Some(command.spawn().unwrap()));
        let socket = temp.support.join("run").join("protocol.sock");
        let credential = temp.support.join("clients").join("local.json");
        wait_until("the child runtime serves", || {
            socket.exists() && credential.exists()
        });
        child
    }

    /// The file whose existence asks a child runtime to stop, as the platform asks at logout.
    pub fn stop_request(support: &Path) -> PathBuf {
        support.with_file_name("stop-request")
    }

    /// Asks a child runtime this test started to stop as the platform asks at logout, and waits
    /// for it to exit by itself.
    pub fn ask_to_stop(temp: &Temp, mut child: ChildRuntime) -> std::process::ExitStatus {
        let mut child = child.0.take().unwrap();
        std::fs::write(stop_request(&temp.support), b"").unwrap();
        child.wait().unwrap()
    }

    /// Sends `SIGTERM` to a child runtime this test started and waits for it to exit by itself.
    pub fn terminate(mut child: ChildRuntime) -> std::process::ExitStatus {
        let mut child = child.0.take().unwrap();
        let signalled = Command::new("/bin/kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(signalled.success());
        child.wait().unwrap()
    }

    /// The events the runtime log holds, in order.
    pub fn log_events(temp: &Temp) -> Vec<String> {
        std::fs::read_to_string(temp.support.join("logs").join("runtime.log"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .map(|entry| entry["event"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    /// Kills a child runtime this test started, with `SIGKILL`, and reaps it.
    pub fn kill(mut child: ChildRuntime) {
        use std::os::unix::process::ExitStatusExt;
        let mut child = child.0.take().unwrap();
        child.kill().unwrap();
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(9), "the runtime died of SIGKILL");
    }

    pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..800 {
            if done() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("{what} did not happen");
    }

    /// The process IDs the run wrote, once every named file is there.
    pub fn pids(dir: &Path, names: &[&str]) -> Vec<String> {
        let mut read = Vec::new();
        wait_until("the run writes its process IDs", || {
            read = names
                .iter()
                .filter_map(|name| fs::read_to_string(dir.join(name)).ok())
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
                .collect();
            read.len() == names.len()
        });
        read
    }

    /// The process ID the started transaction recorded for a run, read from the database file.
    pub fn recorded_pid(temp: &Temp, run_id: &str) -> Option<String> {
        let conn =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        conn.query_row(
            "SELECT process_id FROM runs WHERE run_id = ?1",
            [run_id],
            |row| row.get::<_, Option<i64>>(0),
        )
        .unwrap()
        .map(|pid| pid.to_string())
    }

    /// The kinds of the problems the store recorded for a run, read from the database file.
    pub fn problem_kinds(temp: &Temp, run_id: &str) -> Vec<String> {
        let conn =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        let mut statement = conn
            .prepare("SELECT kind FROM problems WHERE run_id = ?1")
            .unwrap();
        statement
            .query_map([run_id], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    /// What a stopped runtime left of a run: still `running`, with no process outcome and no
    /// problem, so nothing reads as the command's own failure until the next start settles it.
    pub fn left_running(temp: &Temp, run_id: &str) {
        let store = open_store(temp);
        let row = store.run(run_id).unwrap().unwrap();
        assert_eq!(row.state, "running", "nothing more is recorded of the run");
        assert_eq!(row.exit_code, None);
        assert_eq!(row.signal, None);
        assert_eq!(problem_kinds(temp, run_id), Vec::<String>::new());
    }

    /// The next start settles a run a stopped runtime left `interrupted_unknown` with no
    /// outcome, and finds nothing of it left running.
    pub async fn next_start_settles_it_interrupted(temp: &Temp, run_id: &str) {
        let running = serve::start(config(
            temp.support.clone(),
            temp.root.clone(),
            base(temp).join("keys"),
        ))
        .await
        .unwrap();
        let mut client = connect(temp).await;
        let run = status(&mut client, run_id).await;
        assert_eq!(run["state"], "interrupted_unknown");
        assert_eq!(
            run["process_outcome"],
            Value::Null,
            "no outcome is invented"
        );
        let events = log_events(temp);
        assert!(
            !events.iter().any(|event| event == "processes_left_running"),
            "the next start finds nothing left running: {events:?}"
        );
        drop(client);
        running.stop().await;
    }

    /// A command whose leader, once it wrote its process ID, holds the run's streams open from a
    /// process that left the group, and so keeps the run's end from being recorded until a grace
    /// period after its group empties: the window in which the runtime may begin to stop after
    /// the process ended but before its end is recorded. `then` runs in the leader afterwards.
    pub fn holding_the_streams(then: &str) -> String {
        format!(
            "/usr/bin/perl -e 'setpgrp(0, 0); open(my $f, \">\", \"$ARGV[0]/escaped\"); \
             print $f \"$$\\n\"; close($f); sleep 30' \"$0\" & \
             echo $$ > \"$0/leader\"; {then}"
        )
    }

    /// Sends `signal`, named without its `SIG`, to a process.
    pub fn signal(signal: &str, pid: &str) {
        let sent = Command::new("/bin/sh")
            .args(["-c", "kill -s \"$1\" -- \"$2\"", "sh", signal, pid])
            .status()
            .unwrap();
        assert!(sent.success(), "{signal} reached {pid}");
    }

    /// Sends `signal`, named without its `SIG`, to the process group `leader` leads.
    pub fn signal_group(signal: &str, leader: &str) {
        let sent = Command::new("/bin/sh")
            .args(["-c", "kill -s \"$1\" -- \"-$2\"", "sh", signal, leader])
            .status()
            .unwrap();
        assert!(sent.success(), "{signal} reached the group of {leader}");
    }

    /// Whether a process exists: signal 0 delivers nothing.
    pub fn alive(pid: &str) -> bool {
        Command::new("/bin/sh")
            .args(["-c", "kill -s 0 -- \"$1\" 2>/dev/null", "sh", pid])
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Whether a process still exists once it has had time to end and be reaped.
    pub fn survives(pid: &str) -> bool {
        for _ in 0..200 {
            if !alive(pid) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        true
    }

    /// An authenticated session, retried while the runtime answers `runtime_starting`, as a
    /// client does: a child runtime binds its endpoints before restart recovery finishes.
    pub async fn connect(temp: &Temp) -> Client {
        for _ in 0..400 {
            let mut client = Client::connect(&temp.support.join("run").join("protocol.sock")).await;
            let answer = client.authenticate(&temp.credential()).await;
            match answer.error {
                None => return client,
                Some(error) if error.code == "runtime_starting" => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Some(error) => panic!("authentication refused: {error:?}"),
            }
        }
        panic!("the runtime never finished starting");
    }

    pub async fn request(client: &mut Client, request_id: &str, digest: Value) -> Value {
        let response = client
            .call(
                "run.request",
                json!({"command": "family", "inputs": {}, "expected_schema_digest": digest}),
                Some(request_id),
            )
            .await;
        assert!(response.ok, "{:?}", response.error);
        let mut result = response.result.unwrap();
        result.insert(
            "deduplicated".to_owned(),
            json!(response.deduplicated.unwrap_or(false)),
        );
        Value::Object(result)
    }

    pub async fn status(client: &mut Client, run_id: &str) -> Value {
        client
            .call("run.status", json!({"run_id": run_id}), None)
            .await
            .result
            .unwrap()["run"]
            .clone()
    }
}

use helpers::*;

/// The child runtime. Run as this test binary's only test with its configuration in the
/// environment, it serves until it is killed, it is sent `SIGTERM`, the test asks it to stop as
/// the platform asks at logout, by writing [`stop_request`], or the test that started it is gone,
/// stopping at the configured crash point for good; run any other way, it does nothing.
#[test]
fn runtime_child() {
    let (Some(support_dir), Some(root), Some(keys), Some(parent)) = (
        std::env::var_os(CHILD_SUPPORT),
        std::env::var_os(CHILD_ROOT),
        std::env::var_os(CHILD_KEYS),
        std::env::var(CHILD_PARENT)
            .ok()
            .and_then(|pid| pid.parse::<u32>().ok()),
    ) else {
        return;
    };
    // A test killed outright drops nothing, so the child also ends once it has another parent.
    std::thread::spawn(move || {
        loop {
            if std::os::unix::process::parent_id() != parent {
                std::process::exit(0);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let mut config = config(support_dir.into(), root.into(), keys.into());
    if std::env::var_os(CHILD_RELAUNCHES).is_some() {
        let notifier = FakeNotifier::with(NotificationState::Authorized);
        config.notifier = notifier.clone();
        config.relaunch = Some(overcoil_runtime::relaunch::Setup {
            every: Duration::from_millis(50),
            settled_after: Duration::ZERO,
        });
        let marker = service_lost(&config.support);
        std::thread::spawn(move || {
            while !marker.exists() {
                std::thread::sleep(Duration::from_millis(50));
            }
            while !notifier.post_reads(NotificationState::NotAsked) {
                std::thread::sleep(Duration::from_millis(50));
            }
        });
    }
    // The platform's request at logout, faked: the test writes a file, and this asks.
    let request = StopRequest::new();
    let asking = request.clone();
    let marker = stop_request(&config.support);
    std::thread::spawn(move || {
        while !marker.exists() {
            std::thread::sleep(Duration::from_millis(50));
        }
        asking.request();
    });
    let pause = std::env::var(CHILD_PAUSE).ok();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let ended = runtime.block_on(async move {
        let _running = match pause {
            None => {
                // Stopped as the binaries are.
                let running = serve::start(config).await.unwrap();
                return running.serve_until_stopped(&request).await;
            }
            Some(point) => {
                let marker = config.support.with_file_name("paused");
                serve::start_pausing(
                    config,
                    Arc::new(move |at: RunPoint| {
                        if at.as_str() == point {
                            std::fs::write(&marker, at.as_str()).unwrap();
                            loop {
                                std::thread::sleep(Duration::from_secs(3600));
                            }
                        }
                    }),
                )
                .await
                .unwrap()
            }
        };
        std::future::pending().await
    });
    // The binaries end their tokio runtime, and with it what still writes, before they exit.
    drop(runtime);
    std::process::exit(i32::from(ended.exit_code()));
}

/// A test that fails between starting a child runtime and killing it still ends the child: the
/// failure unwinds through the child's guard, which kills and reaps it, so it is gone once the
/// failure has passed.
#[test]
fn a_child_runtime_ends_with_the_test_that_fails_while_it_runs() {
    let (temp, _) = world("exit 0");
    let mut pid = None;
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let child = spawn_child(&temp, None);
        pid = Some(child.id().to_string());
        panic!("the test fails while its child runtime serves");
    }));
    assert!(failed.is_err());
    let pid = pid.unwrap();
    assert!(!alive(&pid), "the child runtime {pid} outlived its test");
}

/// The milestone demonstration: a runtime killed while its run's family of processes runs.
/// After a new runtime starts on the same store, the run is `interrupted_unknown` with no
/// outcome, the family is stopped, nothing is replayed, the request ID replays the run and
/// refuses another payload, its run directory is gone, and the command can be run again. An
/// unscheduled run interrupted this way is not notified.
#[tokio::test]
async fn a_runtime_killed_mid_run_leaves_the_run_interrupted_and_its_processes_stopped() {
    let family = "echo $$ > \"$0/leader\"; \
        /bin/sh -c 'echo $$ > \"$0/child\"; \
        /bin/sh -c \"echo \\$\\$ > \\\"\\$0/grandchild\\\"; exec /bin/sleep 30\" \"$0\" & wait' \"$0\" & \
        wait";
    let (temp, bytes) = world(family);
    let child = spawn_child(&temp, None);
    let mut client = connect(&temp).await;
    let requested = request(&mut client, "restart-1", Value::Null).await;
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    let dir = pid_dir(&temp);
    client.wait_until_running(&run_id).await;
    let processes = pids(&dir, &["leader", "child", "grandchild"]);
    drop(client);

    kill(child);
    for pid in &processes {
        assert!(alive(pid), "{pid} outlives the runtime that started it");
    }
    for name in ["leader", "child", "grandchild"] {
        std::fs::remove_file(dir.join(name)).unwrap();
    }
    // What the store holds after the kill, before anything restarts.
    {
        let store = open_store(&temp);
        let row = store.run(&run_id).unwrap().unwrap();
        assert_eq!(row.state, "running");
        assert_eq!(
            recorded_pid(&temp, &run_id).as_deref(),
            Some(processes[0].as_str()),
            "the started transaction recorded the leader"
        );
        assert_eq!(row.exit_code, None);
    }
    assert!(temp.support.join("runs").join(&run_id).exists());

    // With no finish notification posting, the restart posts nothing for the run it found
    // interrupted; that it posts
    // under the default is `an_interrupted_run_posts_the_finish_notification_by_default`'s.
    temp.write_settings("notifications:\n  when_a_run_finishes: none\n");
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let mut config = temp.config();
    config.keys = keys(&temp);
    config.notifier = notifier.clone();
    let running = serve::start(config).await.unwrap();
    assert!(notifier.items().is_empty(), "{:?}", notifier.items());
    for pid in &processes {
        assert!(
            !survives(pid),
            "{pid}, left by the killed runtime, was stopped"
        );
    }
    // The log counts the group it stopped, naming no run.
    let log = std::fs::read_to_string(temp.support.join("logs").join("runtime.log")).unwrap();
    let left: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|entry| entry["event"] == "processes_left_running")
        .collect();
    assert_eq!(left.len(), 1, "{log}");
    assert_eq!(left[0]["level"], "warning");
    assert_eq!(
        left[0]["message"],
        "The start stopped 1 process group an earlier runtime left running."
    );
    assert!(!log.contains(&run_id), "{log}");
    let mut client = connect(&temp).await;
    let run = status(&mut client, &run_id).await;
    assert_eq!(run["state"], "interrupted_unknown");
    assert_eq!(
        run["process_outcome"],
        Value::Null,
        "no outcome is invented"
    );
    assert!(run["ended_at"].is_string());
    assert!(
        !temp.support.join("runs").join(&run_id).exists(),
        "the run directory, with no artifact, is reconciled away"
    );

    // The request ID still names the run: the same payload replays it, another conflicts.
    let replayed = request(&mut client, "restart-1", Value::Null).await;
    assert_eq!(replayed["run_id"], run_id.as_str());
    assert_eq!(replayed["state"], "interrupted_unknown");
    assert_eq!(replayed["deduplicated"], true);
    let conflict = client
        .call(
            "run.request",
            json!({"command": "family", "inputs": {}, "expected_schema_digest": schema_digest(&bytes)}),
            Some("restart-1"),
        )
        .await;
    assert_eq!(conflict.error.unwrap().code, "request_id_conflict");

    // Nothing was replayed: no process of the family started again.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!dir.join("leader").exists(), "the run was not replayed");

    // The command is free again: a new request ID runs it, and the test cancels that run.
    let again = request(&mut client, "restart-2", Value::Null).await;
    assert_eq!(again["deduplicated"], false);
    let again_id = again["run_id"].as_str().unwrap().to_owned();
    assert_ne!(again_id, run_id);
    client.wait_until_running(&again_id).await;
    let again_processes = pids(&dir, &["leader", "child", "grandchild"]);
    let cancelled = client
        .call("run.cancel", json!({"run_id": again_id}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    let ended = client.wait_for_run(&again_id).await;
    assert_eq!(ended["state"], "cancelled");
    for pid in &again_processes {
        assert!(!survives(pid), "{pid} survived its cancellation");
    }
    running.stop().await;
}

/// The logout, with the platform's request faked: a runtime asked to stop from outside its
/// signals stops its run's whole process group itself, leader, child and grandchild, asking it to
/// end before it forces it, logs its stop, exits by itself and records nothing more of the run.
/// The leader handles no signal and ends on the request at once, as `sleep` does, so its exit
/// races the stop that asked it; the child's handler shows the group was asked before it was
/// forced. Nothing reads as the command's own failure: no outcome and no problem. The next start
/// settles the run `interrupted_unknown` and finds no process group left to stop (`ARCHITECTURE.md`
/// §5.6, user logs out; `spec/environment/baseline.md`, Stopping a run). Without the stop, the
/// group would only be killed as the exiting process drops what supervises it, and the child
/// would never write that it was asked.
#[tokio::test]
async fn a_stop_request_stops_the_runs_and_leaves_them_for_the_next_start() {
    let family = "echo $$ > \"$0/leader\"; \
        /bin/sh -c 'trap \"echo asked > \\\"\\$0/asked\\\"; exit 3\" TERM; echo $$ > \"$0/child\"; \
        /bin/sh -c \"echo \\$\\$ > \\\"\\$0/grandchild\\\"; exec /bin/sleep 30\" \"$0\" & wait' \"$0\" & \
        exec /bin/sleep 30";
    let (temp, _) = world(family);
    let child = spawn_child(&temp, None);
    let mut client = connect(&temp).await;
    let requested = request(&mut client, "logout-1", Value::Null).await;
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    client.wait_until_running(&run_id).await;
    let processes = pids(&pid_dir(&temp), &["leader", "child", "grandchild"]);
    drop(client);

    let exit = ask_to_stop(&temp, child);
    assert!(exit.success(), "the runtime exits by itself: {exit:?}");
    for pid in &processes {
        assert!(!survives(pid), "{pid} outlived the runtime's stop");
    }
    assert!(
        pid_dir(&temp).join("asked").exists(),
        "the group was asked to end before it was forced"
    );
    let events = log_events(&temp);
    let stopping = events.iter().position(|event| event == "runtime_stopping");
    let stopped = events.iter().position(|event| event == "runtime_stopped");
    assert!(
        stopping.is_some() && stopping < stopped,
        "the stop is logged: {events:?}"
    );
    left_running(&temp, &run_id);
    next_start_settles_it_interrupted(&temp, &run_id).await;
}

/// `SIGTERM` stops a runtime the same way: its run's process group is asked to end, and stopped,
/// before the runtime exits, and the run, whose leader ends on the request at once, is left for
/// the next start.
#[tokio::test]
async fn sigterm_stops_the_runs_and_leaves_them_for_the_next_start() {
    let (temp, _) = world(
        "echo $$ > \"$0/leader\"; \
         /bin/sh -c 'trap \"echo asked > \\\"\\$0/asked\\\"; exit 3\" TERM; echo $$ > \"$0/child\"; \
         /bin/sleep 30 & wait' \"$0\" & \
         exec /bin/sleep 30",
    );
    let child = spawn_child(&temp, None);
    let mut client = connect(&temp).await;
    let requested = request(&mut client, "sigterm-1", Value::Null).await;
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    client.wait_until_running(&run_id).await;
    // The child writes its ID only once its handler is set, so the stop can't outrun the handler.
    let leader = pids(&pid_dir(&temp), &["leader", "child"]);
    drop(client);

    let exit = terminate(child);
    assert!(exit.success(), "the runtime exits by itself: {exit:?}");
    assert!(
        !survives(&leader[0]),
        "the run's process outlived the runtime"
    );
    assert!(
        pid_dir(&temp).join("asked").exists(),
        "the group was asked to end before it was forced"
    );
    let events = log_events(&temp);
    assert!(
        events.iter().any(|event| event == "runtime_stopped"),
        "the stop is logged: {events:?}"
    );
    left_running(&temp, &run_id);
    next_start_settles_it_interrupted(&temp, &run_id).await;
}

/// A runtime that lost the notification service ends with the relaunch's own status, which has
/// launchd start it again, and leaves the next start its lock and its endpoints. Asked to stop
/// instead, by `SIGTERM` or at logout, the same runtime ends with 0, which launchd leaves stopped.
#[tokio::test]
async fn only_a_lost_notification_service_ends_the_runtime_with_a_status_launchd_relaunches() {
    let (temp, _) = world("exit 0");
    let child = spawn_child_with(&temp, None, true);
    std::fs::write(service_lost(&temp.support), b"").unwrap();
    let exit = exited(child);
    assert_eq!(
        exit.code(),
        Some(i32::from(overcoil_runtime::relaunch::EXIT_CODE)),
        "{exit:?}"
    );
    let events = log_events(&temp);
    assert_eq!(
        events[events.len() - 3..],
        [
            "notification_service_lost",
            "runtime_stopping",
            "runtime_stopped"
        ]
    );
    std::fs::remove_file(service_lost(&temp.support)).unwrap();

    // The child watches for `SIGTERM` only once it serves, which a run that ended shows.
    let child = spawn_child_with(&temp, None, true);
    let mut client = connect(&temp).await;
    let requested = request(&mut client, "before-sigterm", Value::Null).await;
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    client.wait_for_run(&run_id).await;
    drop(client);
    let exit = terminate(child);
    assert_eq!(exit.code(), Some(0), "SIGTERM: {exit:?}");
    let child = spawn_child_with(&temp, None, true);
    let exit = ask_to_stop(&temp, child);
    assert_eq!(exit.code(), Some(0), "a logout: {exit:?}");
}

/// A restart, as macOS makes it: the system signals the run's process with `SIGTERM` as it asks
/// the runtime to stop, so the process ends on the system's signal before the runtime's stop
/// reaches it. Here the process is ended and reaped first; a process that left its group holds
/// the run's streams open, so the runtime has not recorded the run's end when its stop begins.
/// The run is left for the next start, as one the stop stopped: not `failed`, with no outcome
/// and no problem.
#[tokio::test]
async fn a_run_the_system_ends_as_the_runtime_stops_is_left_for_the_next_start() {
    let (temp, _) = world(&holding_the_streams("exec /bin/sleep 30"));
    let child = spawn_child(&temp, None);
    let mut client = connect(&temp).await;
    let requested = request(&mut client, "restart-signal-1", Value::Null).await;
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    client.wait_until_running(&run_id).await;
    let found = pids(&pid_dir(&temp), &["leader", "escaped"]);
    let (leader, escaped) = (&found[0], &found[1]);
    drop(client);

    // The system's signal to the run's group, then to the runtime.
    signal_group("TERM", leader);
    wait_until("the runtime reaps the leader", || !alive(leader));
    let exit = terminate(child);
    // The test started the process that left the group, so the test ends it.
    signal("KILL", escaped);
    assert!(exit.success(), "the runtime exits by itself: {exit:?}");
    left_running(&temp, &run_id);
    next_start_settles_it_interrupted(&temp, &run_id).await;
}

/// A run whose process failed by itself, with an exit code, keeps its failure though the runtime
/// begins to stop before it records the run's end: only a process ended on a stopping system's
/// signal is left for the next start.
#[tokio::test]
async fn a_run_that_failed_by_itself_as_the_runtime_stops_is_recorded_failed() {
    let (temp, _) = world(&holding_the_streams(
        "while [ ! -e \"$0/release\" ]; do /bin/sleep 0.05; done; exit 1",
    ));
    let child = spawn_child(&temp, None);
    let mut client = connect(&temp).await;
    let requested = request(&mut client, "fails-1", Value::Null).await;
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    client.wait_until_running(&run_id).await;
    let found = pids(&pid_dir(&temp), &["leader", "escaped"]);
    let (leader, escaped) = (&found[0], &found[1]);
    drop(client);

    std::fs::write(pid_dir(&temp).join("release"), b"").unwrap();
    wait_until("the runtime reaps the leader", || !alive(leader));
    let exit = terminate(child);
    signal("KILL", escaped);
    assert!(exit.success(), "the runtime exits by itself: {exit:?}");
    let store = open_store(&temp);
    let row = store.run(&run_id).unwrap().unwrap();
    assert_eq!(row.state, "failed");
    assert_eq!(row.exit_code, Some(1));
    assert_eq!(problem_kinds(&temp, &run_id), ["run_failed"]);
}

/// An unscheduled run a killed runtime left didn't end well, so the next start posts its finish
/// notification under the settings file's default, `failures`: it says the run was interrupted
/// and nothing of a task outcome, since the run has none (`spec/design/core-screens.md`,
/// Notifications).
#[tokio::test]
async fn an_interrupted_run_posts_the_finish_notification_by_default() {
    let (temp, _) = world("echo $$ > \"$0/leader\"; exec /bin/sleep 30");
    let child = spawn_child(&temp, None);
    let mut client = connect(&temp).await;
    let requested = request(&mut client, "finish-1", Value::Null).await;
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    client.wait_until_running(&run_id).await;
    let leader = pids(&pid_dir(&temp), &["leader"]);
    drop(client);
    kill(child);

    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let mut config = temp.config();
    config.keys = keys(&temp);
    config.notifier = notifier.clone();
    let running = serve::start(config).await.unwrap();
    let posted = notifier.posted.lock().unwrap().clone();
    assert_eq!(
        posted
            .iter()
            .map(|notice| (
                notice.item.as_str(),
                notice.title.as_str(),
                notice.body.as_str()
            ))
            .collect::<Vec<_>>(),
        [(
            "finished.4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7800",
            "family",
            "Interrupted"
        )]
    );
    let mut client = connect(&temp).await;
    assert_eq!(
        status(&mut client, &run_id).await["state"],
        "interrupted_unknown"
    );
    assert!(!survives(&leader[0]), "the left process was stopped");
    running.stop().await;
}

/// Restart recovery runs with the endpoints already bound (`spec/protocol/transport.md`, step
/// 7). A killed runtime left a run whose process ignores `SIGTERM`, so the new runtime spends the
/// stop's grace period on it. Meanwhile both endpoints answer: `session.hello` and
/// `runtime.status` report `starting`, and every other operation is `runtime_starting`. The
/// first operation answered after the start finds recovery finished: the run is
/// `interrupted_unknown` and its process is gone.
#[tokio::test]
async fn clients_see_the_runtime_starting_while_recovery_runs() {
    let (temp, _) = world("trap '' TERM; echo $$ > \"$0/leader\"; exec /bin/sleep 30");
    let child = spawn_child(&temp, None);
    let mut client = connect(&temp).await;
    let requested = request(&mut client, "starting-1", Value::Null).await;
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    client.wait_until_running(&run_id).await;
    let leader = pids(&pid_dir(&temp), &["leader"]).remove(0);
    drop(client);
    kill(child);
    assert!(alive(&leader));

    let mut config = temp.config();
    config.keys = keys(&temp);
    let starting = tokio::spawn(serve::start(config));
    // The killed runtime's socket files are stale until the new runtime binds its own.
    let run_dir = temp.support.join("run");
    let connect_when_bound = |socket: PathBuf| async move {
        for _ in 0..400 {
            if tokio::net::UnixStream::connect(&socket).await.is_ok() {
                return Client::connect(&socket).await;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("{} was never bound", socket.display());
    };
    let mut client = connect_when_bound(run_dir.join("protocol.sock")).await;
    let hello = client.hello().await;
    assert!(
        !starting.is_finished(),
        "the stop's grace period is still running"
    );
    assert_eq!(hello.result.as_ref().unwrap()["state"], "starting");
    let reported = client.call("runtime.status", json!({}), None).await;
    assert_eq!(reported.result.unwrap()["state"], "starting");
    let credential = temp.credential();
    for (op, params) in [
        (
            "session.authenticate",
            json!({"principal_id": credential.principal_id, "proof": "AAAA"}),
        ),
        ("command.list", json!({})),
    ] {
        let refused = client.call(op, params, None).await;
        let error = refused.error.unwrap();
        assert_eq!(error.code, "runtime_starting", "{op}");
        assert!(error.retryable);
    }
    let mut app = connect_when_bound(run_dir.join("approval.sock")).await;
    let hello = app.hello().await;
    assert_eq!(hello.result.as_ref().unwrap()["state"], "starting");
    let pending = app.call("run.pending", json!({}), None).await;
    assert_eq!(pending.error.unwrap().code, "runtime_starting");
    assert!(
        !starting.is_finished(),
        "every answer above came while starting"
    );

    let running = starting.await.unwrap().unwrap();
    assert!(
        !alive(&leader),
        "recovery stopped the process before the start returned"
    );
    let ready = app.call("runtime.status", json!({}), None).await;
    assert_eq!(ready.result.unwrap()["state"], "ready");
    let mut client = connect(&temp).await;
    let run = status(&mut client, &run_id).await;
    assert_eq!(run["state"], "interrupted_unknown");
    drop((client, app));
    running.stop().await;
}

/// The points of `spec/storage/crash-points.json` outside any store transaction. For each, a child
/// runtime stops there for good and is killed; the test checks what the store `finds`, and after
/// a new runtime starts on it, what recovery `settles` and that what the point `holds` is true.
/// The command writes its process ID and ends by itself a second later, so no process of it
/// needs stopping.
#[tokio::test]
async fn every_spawn_and_exit_crash_point_leaves_what_the_registry_says() {
    for point in RunPoint::ALL {
        let name = point.as_str();
        let (temp, _) = world("echo $$ > \"$0/leader\"; exec /bin/sleep 1");
        let child = spawn_child(&temp, Some(point));
        let mut client = connect(&temp).await;
        let run_id = request(&mut client, &format!("{name}-1"), Value::Null).await["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let marker = base(&temp).join("paused");
        wait_until(name, || {
            std::fs::read_to_string(&marker).is_ok_and(|text| text == name)
        });
        let leader = match point {
            RunPoint::SpawnBefore => None,
            RunPoint::SpawnAfter | RunPoint::ExitObserved => {
                Some(pids(&pid_dir(&temp), &["leader"]).remove(0))
            }
        };
        drop(client);
        kill(child);

        // What the store finds.
        {
            let store = open_store(&temp);
            let row = store.run(&run_id).unwrap().unwrap();
            let dispatched = store.prepared_invocation(&run_id).unwrap().is_some();
            assert!(dispatched, "{name}: the dispatch record");
            match point {
                RunPoint::SpawnBefore | RunPoint::SpawnAfter => {
                    assert_eq!(row.state, "starting", "{name}");
                    assert_eq!(recorded_pid(&temp, &run_id), None, "{name}: no process ID");
                }
                RunPoint::ExitObserved => {
                    assert_eq!(row.state, "running", "{name}");
                    assert_eq!(recorded_pid(&temp, &run_id), leader.clone(), "{name}");
                }
            }
            assert_eq!(row.exit_code, None, "{name}");
        }
        assert!(
            temp.support.join("runs").join(&run_id).exists(),
            "{name}: the run directory"
        );

        // What recovery settles, and what holds.
        let mut config = temp.config();
        config.keys = keys(&temp);
        let running = serve::start(config).await.unwrap();
        let mut client = connect(&temp).await;
        let run = status(&mut client, &run_id).await;
        assert_eq!(run["state"], "interrupted_unknown", "{name}");
        assert_eq!(
            run["process_outcome"],
            Value::Null,
            "{name}: never reported as succeeded"
        );
        assert!(
            !temp.support.join("runs").join(&run_id).exists(),
            "{name}: the run directory is deleted at reconciliation"
        );
        match leader {
            None => {
                tokio::time::sleep(Duration::from_millis(300)).await;
                assert!(
                    !pid_dir(&temp).join("leader").exists(),
                    "{name}: nothing spawned, before or after the restart"
                );
            }
            Some(pid) => assert!(!survives(&pid), "{name}: the process ended by itself"),
        }
        let replayed = request(&mut client, &format!("{name}-1"), Value::Null).await;
        assert_eq!(replayed["run_id"], run_id.as_str(), "{name}");
        assert_eq!(replayed["deduplicated"], true, "{name}");
        running.stop().await;
    }
}

/// Reconciliation at startup (`spec/storage/layout.md`): with the runtime stopped, the store
/// admits one of a finished run's files as an artifact and names another that is gone. On the
/// next start the admitted file stays, a file and a symbolic link nothing admitted are deleted
/// without following the link, the gone one is marked removed as missing, the directory is
/// trimmed to its artifacts, and a run that kept no artifact and a directory no run owns are
/// deleted. An entry of the runs directory that is not a directory is left alone.
#[tokio::test]
async fn reconciliation_brings_the_run_directories_in_line_with_the_store() {
    let (temp, _) = world(
        "echo kept > \"$OC_ARTIFACT_DIR/kept.txt\"; echo extra > \"$OC_ARTIFACT_DIR/extra.txt\"; \
         mkdir \"$OC_ARTIFACT_DIR/nested\"; echo deep > \"$OC_ARTIFACT_DIR/nested/deep.txt\"; \
         ln -s \"$0\" \"$OC_ARTIFACT_DIR/link\"; echo result > \"$OC_RESULT\"",
    );
    let marker = pid_dir(&temp).join("outside");
    std::fs::write(&marker, b"outside").unwrap();
    let start = || {
        let mut config = temp.config();
        config.keys = keys(&temp);
        serve::start(config)
    };
    let running = start().await.unwrap();
    let mut client = connect(&temp).await;
    let mut run_ids = Vec::new();
    for request_id in ["reconcile-1", "reconcile-2"] {
        let run_id = request(&mut client, request_id, Value::Null).await["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(client.wait_for_run(&run_id).await["state"], "succeeded");
        run_ids.push(run_id);
    }
    drop(client);
    running.stop().await;

    let runs = temp.support.join("runs");
    let kept = runs.join(&run_ids[0]);
    let artifacts = kept.join("artifacts");
    // The finish already admitted the regular files and removed the link as a link.
    assert!(artifacts.join("kept.txt").exists());
    assert!(artifacts.join("extra.txt").exists());
    assert!(std::fs::symlink_metadata(artifacts.join("link")).is_err());
    assert_eq!(std::fs::read(&marker).unwrap(), b"outside");
    // What a crash or a later process could leave: a file no row names, a file whose row says
    // it was removed, a row whose file is gone, and a run whose artifact directory became a
    // link to a folder outside.
    std::fs::write(artifacts.join("late.txt"), b"late").unwrap();
    std::fs::remove_file(artifacts.join("nested").join("deep.txt")).unwrap();
    let linked = runs.join(&run_ids[1]).join("artifacts");
    std::fs::remove_dir_all(&linked).unwrap();
    std::os::unix::fs::symlink(pid_dir(&temp), &linked).unwrap();
    std::fs::create_dir_all(runs.join("run_nobody").join("artifacts")).unwrap();
    std::fs::write(runs.join("run_nobody").join("artifacts").join("a"), b"a").unwrap();
    std::fs::write(runs.join("stray"), b"not a directory").unwrap();
    let db = temp.support.join("store").join("overcoil.db");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE artifacts SET removed_at = ?2, removal_reason = 'person'
             WHERE run_id = ?1 AND path = 'extra.txt'",
            rusqlite::params![run_ids[0], support::NOW_MS],
        )
        .unwrap();

    let running = start().await.unwrap();
    assert!(
        artifacts.join("kept.txt").exists(),
        "an admitted artifact stays"
    );
    assert!(
        !artifacts.join("late.txt").exists(),
        "a file no row names goes"
    );
    assert!(
        !artifacts.join("extra.txt").exists(),
        "a file whose row says removed goes"
    );
    assert_eq!(
        std::fs::read(&marker).unwrap(),
        b"outside",
        "no link's target is touched"
    );
    let beside: Vec<String> = std::fs::read_dir(&kept)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        beside,
        vec!["artifacts".to_owned()],
        "trimmed to its artifacts"
    );
    assert!(
        !runs.join(&run_ids[1]).exists(),
        "a run whose artifacts are all gone"
    );
    assert!(!runs.join("run_nobody").exists(), "a directory no run owns");
    assert!(
        runs.join("stray").exists(),
        "not a directory, so not walked"
    );
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        let removed: Vec<(String, String, Option<String>)> = conn
            .prepare(
                "SELECT run_id, path, removal_reason FROM artifacts ORDER BY run_id = ?1 DESC, path",
            )
            .unwrap()
            .query_map([&run_ids[0]], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let reason = |r: &str| Some(r.to_owned());
        assert_eq!(
            removed,
            vec![
                (run_ids[0].clone(), "extra.txt".to_owned(), reason("person")),
                (run_ids[0].clone(), "kept.txt".to_owned(), None),
                (
                    run_ids[0].clone(),
                    "nested/deep.txt".to_owned(),
                    reason("missing")
                ),
                (
                    run_ids[1].clone(),
                    "extra.txt".to_owned(),
                    reason("missing")
                ),
                (run_ids[1].clone(), "kept.txt".to_owned(), reason("missing")),
                (
                    run_ids[1].clone(),
                    "nested/deep.txt".to_owned(),
                    reason("missing")
                ),
            ]
        );
    }
    running.stop().await;
}

/// A scheduled run interrupted by a killed runtime (`spec/scheduling/occurrences.md`, restart):
/// the schedule, enabled with its occurrence due just before the runtime starts, is claimed and
/// dispatched at start; the runtime is killed while the run's process runs. A new runtime finds
/// the occurrence dispatched and the run running, settles the run `interrupted_unknown`, stops
/// its process, pauses the schedule with cause `interrupted_run` under a recorded count of one,
/// and dispatches nothing again.
/// The new runtime notifies the interrupted run as a failure of its routine, once. A person's
/// resumption of a schedule the runtime paused, on the approval endpoint, needs no presence and
/// appends no record, since the enablement still holds.
#[tokio::test]
async fn a_killed_runtime_pauses_the_schedule_of_its_interrupted_run() {
    use overcoil_protocol::ops::ClientKind;
    use overcoil_protocol::scheduling::{Missed, Proposal, SavedInputs, Timing};
    use overcoil_runtime::clock::Clock;
    use overcoil_runtime::schedules::Decision;
    use overcoil_store::policy::{Payload, ScheduleEnablement};
    use overcoil_store::runs::{PrincipalRow, Request};
    use overcoil_store::schedules::{NewSchedule, ScheduleChange, ScheduleWrite, row_state};

    const SCHEDULE: &str = "sch_01j8x3n1b3c5d7e9f1g3h5j7k9";
    const PROPOSER: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7m9";
    let (temp, _) = world("echo $$ > \"$0/leader\"; exec /bin/sleep 30");
    // Enabled a minute ago, due thirty seconds ago: within the grace period at start.
    let now = SystemClock.now_ms() / 1000 * 1000;
    let anchor = overcoil_protocol::time::to_time(now - 30_000);
    {
        let mut store = open_store(&temp);
        // The chain records a pause after one interrupted run, as a stricter line of the
        // settings file would; three in a row pause it by default.
        store
            .append(
                Payload::SettingChange(overcoil_store::policy::SettingChange {
                    generation: None,
                    key: "scheduling.pause_after_interrupted".to_owned(),
                    page_id: None,
                    previous: serde_json::json!(3),
                    read: 1,
                    scope: overcoil_store::policy::SettingScope::Global,
                    value: serde_json::json!(1),
                }),
                now,
            )
            .unwrap();
        store
            .ensure_principal(&PrincipalRow {
                principal_id: PROPOSER.to_owned(),
                name: "proposer".to_owned(),
                kind: ClientKind::Mcp,
                display_name: "Proposer".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: [3; 32],
                created_at: now,
            })
            .unwrap();
        store
            .propose_schedule(
                &Request {
                    principal_id: PROPOSER.to_owned(),
                    request_id: "propose".to_owned(),
                    op: "schedule.propose".to_owned(),
                    params_digest: "0".repeat(64),
                    submitted_at: now - 60_000,
                },
                &NewSchedule {
                    schedule_id: SCHEDULE.to_owned(),
                    command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7800".to_owned(),
                    definition: Proposal {
                        overcoil_schedule: 1,
                        timing: Timing::Interval {
                            anchor,
                            every_seconds: 3600,
                        },
                        inputs: SavedInputs::new(),
                        missed: Some(Missed::Skip),
                        overlap: None,
                    },
                    proposed_by: PROPOSER.to_owned(),
                    created_at: now - 60_000,
                },
                "{}",
            )
            .unwrap();
        store
            .append_schedule_decision(
                vec![Payload::ScheduleEnablement(ScheduleEnablement {
                    command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7800".to_owned(),
                    enabled: true,
                    generation: Some(1),
                    running_flows: None,
                    schedule_id: SCHEDULE.to_owned(),
                })],
                &ScheduleWrite {
                    schedule_id: SCHEDULE.to_owned(),
                    expect_state: row_state::PROPOSED.to_owned(),
                    expect_revision: 1,
                    change: ScheduleChange::Enable { group: None },
                    at: now - 60_000,
                },
                None,
                now - 60_000,
            )
            .unwrap();
    }
    let db = || rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
    let occurrence = |conn: &rusqlite::Connection| -> Option<(String, Option<String>, String)> {
        conn.query_row(
            "SELECT o.outcome, o.reason, r.state FROM occurrences o
             JOIN runs r ON r.run_id = o.run_id",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .ok()
    };

    let child = spawn_child(&temp, None);
    wait_until("the scheduled run is running", || {
        occurrence(&db()).is_some_and(|(_, _, state)| state == "running")
    });
    let leader = pids(&pid_dir(&temp), &["leader"]).remove(0);
    kill(child);
    assert_eq!(
        occurrence(&db()),
        Some(("dispatched".to_owned(), None, "running".to_owned())),
        "the store finds the occurrence dispatched"
    );

    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let mut config = temp.config();
    config.keys = keys(&temp);
    config.notifier = notifier.clone();
    let running = serve::start(config).await.unwrap();
    assert_eq!(
        notifier.items(),
        ["failures.4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7800"],
        "the interrupted scheduled run is notified at start"
    );
    assert!(
        notifier.posted.lock().unwrap()[0]
            .body
            .contains("stopped without a known outcome")
    );
    assert_eq!(
        occurrence(&db()),
        Some((
            "dispatched".to_owned(),
            None,
            "interrupted_unknown".to_owned()
        ))
    );
    assert!(
        !survives(&leader),
        "the interrupted run's process is stopped"
    );
    let mut client = connect(&temp).await;
    let shown = client
        .call("schedule.show", json!({"schedule_id": SCHEDULE}), None)
        .await
        .result
        .unwrap();
    assert_eq!(shown["state"], "paused");
    assert_eq!(shown["schedule"]["cause"], "interrupted_run");
    let runs: i64 = db()
        .query_row("SELECT count(*) FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(runs, 1, "nothing is replayed");

    let records = || open_store(&temp).records().unwrap().len();
    let before = records();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let resumed = app
        .call(
            "decision.schedule",
            json!({"schedule_id": SCHEDULE, "decision": Decision::Resume { generation: Some(1) },
                   "presence": null}),
            None,
        )
        .await;
    assert!(resumed.ok, "{:?}", resumed.error);
    let resumed = resumed.result.unwrap();
    assert_eq!(resumed["seq"], Value::Null);
    assert_eq!(resumed["schedule"]["state"], "enabled");
    assert_eq!(
        records(),
        before,
        "resuming a runtime pause appends nothing"
    );
    let shown = client
        .call("schedule.show", json!({"schedule_id": SCHEDULE}), None)
        .await
        .result
        .unwrap();
    assert_eq!(shown["state"], "enabled");
    assert_eq!(shown["recent_occurrences"].as_array().unwrap().len(), 1);
    drop(client);
    running.stop().await;
}

//! The settings file's limits on runs (`spec/storage/settings-file.md`): `runs.queue_limit`
//! refuses new work and never what was accepted (`spec/policy/decisions.md`, the running cap),
//! `runs.stop_grace_seconds` is how long a stopped or timed-out run has to end, captured at its
//! dispatch and cut short by the runtime's own stop (`spec/environment/baseline.md`, Stopping a
//! run), and `runs.disable_cancels_running` has a disable or an archive cancel the command's
//! active runs (`spec/policy/decisions.md`, `decision.disable_command`).
//!
//! The grace tests pause tokio's clock, on which the engine counts a timeout and a stop's grace,
//! and move it themselves, so no bound passes on the machine's own time: a paused clock moves by
//! itself only when nothing runs on a blocking thread, where the engine waits for each process.
//! The engine also counts on that clock while it waits for what a forced end leaves of a group,
//! which a killed process stays in until it is reaped, so a test of a forced end lets the clock
//! run again as soon as the run's process is gone, and only then waits for the run's end.

#![cfg(debug_assertions)]

use crate::flows::helpers::{
    answer, approve_flow, ask_first, child, child_id, child_under, flow, grant, held, held_on,
    local, rejection, release, request, request_command, run_state, settled, shell, step,
    step_run_in, step_runs, waiting,
};
use crate::support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use overcoil_runtime::gates::Limits;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::{BOUND, Client, OUTLASTING_SECONDS, Temp, outlasting, start_runtime};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2b3";
const OTHER_FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2b4";
/// The app's own principal, which the person's decisions are recorded under.
const APP: &str = "prn_00000000000000000000000000";

#[cfg(test)]
mod helpers {
    use super::*;

    pub async fn app(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    /// Saves `text` as the settings file and waits until the runtime holds it, with no problem.
    pub async fn save(temp: &Temp, client: &mut Client, text: &str) {
        let status = client.call("runtime.status", json!({}), None).await;
        let before = status.result.unwrap()["settings"]["read"]["number"].as_u64();
        temp.saved_settings(client, text, |status| {
            status["settings"]["read"]["number"].as_u64() > before
                && status["settings"]["problems"] == json!([])
        })
        .await;
    }

    pub async fn allow_parallel_runs(app: &mut Client, suffix: &str) {
        let allowed = app
            .call(
                "decision.command_settings",
                json!({"command_id": child_id(suffix), "allow_parallel_runs": true}),
                None,
            )
            .await;
        assert!(allowed.ok, "{:?}", allowed.error);
    }

    /// Disables the command, or enables it with the person's Touch ID.
    pub async fn disable(app: &mut Client, command_id: &str, disabled: bool) {
        let decision = json!({"command_id": command_id, "disabled": disabled});
        let presence = if disabled {
            Value::Null
        } else {
            let issued = app
                .call(
                    "decision.challenge",
                    json!({"disable_command": decision}),
                    None,
                )
                .await;
            support::answering(&issued.result.unwrap()["challenge"])
        };
        let decided = app
            .call(
                "decision.disable_command",
                json!({"command_id": command_id, "disabled": disabled, "presence": presence}),
                None,
            )
            .await;
        assert!(decided.ok, "{:?}", decided.error);
    }

    pub async fn run(client: &mut Client, run_id: &str) -> Value {
        client
            .call("run.status", json!({"run_id": run_id}), None)
            .await
            .result
            .unwrap()["run"]
            .clone()
    }

    pub const GRACED: &str = "0901";

    /// A run whose process asks to be stopped on its own terms: asked to end, it writes `asked`
    /// and exits 0 only once `finish` exists.
    pub struct Graced {
        pub temp: Temp,
        pub running: Running,
        pub client: Client,
        pub run_id: String,
        dir: PathBuf,
    }

    impl Graced {
        /// Starts the run under `settings` with `timeout` as its command's, then saves `after`,
        /// and pauses the clock once its process waits.
        pub async fn started(timeout: u32, settings: &str, after: Option<&str>) -> Self {
            let temp = Temp::new();
            let dir = temp.support.parent().unwrap().to_path_buf();
            let mut store = temp.open_store();
            temp.register_root(&mut store);
            let script = format!(
                "cd '{}'; trap 'echo > asked; while [ ! -e finish ]; do /bin/sleep 0.01; done; \
                 exit 0' TERM; echo $$ > up; while :; do /bin/sleep 0.01; done",
                dir.display()
            );
            let bytes = String::from_utf8(outlasting(shell(GRACED, "graced", &script)))
                .unwrap()
                .replace(
                    &format!("timeout_seconds: {OUTLASTING_SECONDS}"),
                    &format!("timeout_seconds: {timeout}"),
                )
                .into_bytes();
            child(&temp, &mut store, "graced", &bytes);
            drop(store);
            let running = start_runtime(&temp).await;
            let mut client = local(&temp, &running).await;
            save(&temp, &mut client, settings).await;
            let run_id = request_command(&mut client, "graced", "g-1").await;
            client.wait_until_running(&run_id).await;
            if let Some(after) = after {
                save(&temp, &mut client, after).await;
            }
            tokio::time::pause();
            let graced = Self {
                temp,
                running,
                client,
                run_id,
                dir,
            };
            graced.until_written("up").await;
            graced
        }

        /// Waits in real time, with the clock standing still, until the process wrote `file`.
        pub async fn until_written(&self, file: &str) {
            let path = self.dir.join(file);
            until(file, || path.exists()).await;
        }

        pub async fn cancel(&mut self) {
            let answer = self
                .client
                .call("run.cancel", json!({"run_id": self.run_id}), None)
                .await;
            assert_eq!(answer.result.unwrap()["cancel"], "requested");
            self.until_written("asked").await;
        }

        pub fn finish(&self) {
            std::fs::write(self.dir.join("finish"), b"").unwrap();
        }

        /// The process ID the run's process wrote as it came up.
        pub fn pid(&self) -> String {
            let written = std::fs::read_to_string(self.dir.join("up")).unwrap();
            let pid = written.trim().to_owned();
            assert!(pid.parse::<u32>().is_ok_and(|pid| pid > 1), "{written:?}");
            pid
        }

        /// The run's state once it ended, with its process's exit code and signal. The clock
        /// runs again only once the process is gone, so no grace passes on real time.
        pub async fn ended(self) -> (Value, Value, Value) {
            until_gone(&self.pid()).await;
            tokio::time::resume();
            let Self {
                running,
                mut client,
                run_id,
                ..
            } = self;
            let ended = client.wait_for_run(&run_id).await;
            running.stop().await;
            (
                ended["state"].clone(),
                ended["process_outcome"]["exit_code"].clone(),
                ended["process_outcome"]["signal"].clone(),
            )
        }
    }

    /// Lets the runtime, which shares this test's thread, do what it can now, without moving the
    /// clock.
    pub async fn turns() {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
    }

    /// Waits in real time until `holds`, however the clock stands.
    pub async fn until(what: &str, holds: impl Fn() -> bool) {
        let waited = Instant::now();
        while !holds() {
            assert!(waited.elapsed() < BOUND, "never: {what}");
            turns().await;
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits in real time, however the clock stands, until the run's process `pid` is gone and
    /// reaped. With the clock standing still, whatever ended it was due by the time it shows.
    pub async fn until_gone(pid: &str) {
        until("the process's end", || {
            !std::process::Command::new("/bin/kill")
                .args(["-0", pid])
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        })
        .await;
    }

    /// Moves the paused clock on by `by` and lets what fell due happen.
    pub async fn pass(by: Duration) {
        turns().await;
        tokio::time::advance(by).await;
        turns().await;
    }

    /// The file a held child waits for beside the support directory.
    pub fn open(temp: &Temp, file: &str) {
        std::fs::write(temp.support.parent().unwrap().join(file), b"").unwrap();
    }

    pub fn revision(path: &Path) -> String {
        overcoil_format::full_file_revision(&std::fs::read(path).unwrap())
    }
}

use helpers::*;

/// A lower `runs.queue_limit` refuses the next request, naming the limit, and evicts nothing:
/// every run already in the queue passes its boundary with more others waiting than the limit
/// allows. A retry of an accepted request returns its run and takes no second place.
#[tokio::test]
async fn a_lower_queue_limit_refuses_new_work_and_keeps_what_was_accepted() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    child(&temp, &mut store, "held", &held(&temp, "0902", "held"));
    drop(store);
    let running = start_runtime(&temp).await;
    let mut client = local(&temp, &running).await;
    allow_parallel_runs(&mut app(&running).await, "0902").await;
    save(
        &temp,
        &mut client,
        "runs:\n  at_the_same_time: 1\n  queue_limit: 18\n",
    )
    .await;
    let mut runs = vec![request_command(&mut client, "held", "q-0").await];
    client.wait_until_running(&runs[0]).await;
    for index in 1..=18 {
        runs.push(request_command(&mut client, "held", &format!("q-{index}")).await);
    }

    save(
        &temp,
        &mut client,
        "runs:\n  at_the_same_time: 1\n  queue_limit: 16\n",
    )
    .await;
    let status = client.call("runtime.status", json!({}), None).await;
    let counts = status.result.unwrap()["runs"].clone();
    assert_eq!(counts["queue_limit"], 16);
    assert_eq!(counts["queued"], 18, "nothing was evicted");
    let refused = client
        .call(
            "run.request",
            json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
            Some("q-over"),
        )
        .await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "queue_full");
    assert_eq!(error.details["limit"], 16);
    assert_eq!(
        request_command(&mut client, "held", "q-18").await,
        runs[18],
        "a retry is the same run"
    );

    std::fs::write(release(&temp), b"").unwrap();
    for run_id in &runs {
        assert_eq!(client.wait_for_run(run_id).await["state"], "succeeded");
    }
    running.stop().await;
}

/// A run and a flow's run the person confirms join a queue that filled meanwhile and pass their
/// boundaries, as does a step run that was in it first. The confirmed flow's own step is new
/// work, so it finds the queue full.
#[tokio::test]
async fn a_confirmed_run_joins_a_full_queue_and_nothing_accepted_is_refused() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    child(&temp, &mut store, "held", &held(&temp, "0903", "held"));
    let say = shell("0904", "say", "exit 0");
    let say_pin = child(&temp, &mut store, "say", &say);
    child_under(
        &temp,
        &mut store,
        "asks",
        &shell("0905", "asks", "exit 0"),
        Policy::Confirm,
        None,
    );
    for (id, name) in [(FLOW, "waits"), (OTHER_FLOW, "asked")] {
        approve_flow(
            &temp,
            &mut store,
            name,
            &flow(
                id,
                name,
                OUTLASTING_SECONDS,
                &format!("steps:\n{}", step("only", "0904", "hi", "stop")),
            ),
            vec![say_pin.clone()],
            vec![grant("only", "0904")],
        );
    }
    ask_first(&mut store, OTHER_FLOW);
    drop(store);
    let mut config = temp.config();
    config.limits = Limits {
        running: 1,
        queued: 1,
    };
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;

    let holding = request_command(&mut client, "held", "c-1").await;
    client.wait_until_running(&holding).await;
    let asks = request_command(&mut client, "asks", "c-2").await;
    assert_eq!(run_state(&temp, &asks), "awaiting_confirmation");
    let asked = waiting(&running, &temp.credential().principal_id, OTHER_FLOW, "c-3").await;
    let waits = request(&temp, &running, FLOW, "c-4").await;
    let step_run = step_run_in(&temp, &waits, "only", "queued").await;

    // The queue's one place is taken; both confirmations go over it.
    answer(&mut app, &asks, "confirm").await;
    assert_eq!(run_state(&temp, &asks), "queued");
    answer(&mut app, &asked, "confirm").await;
    let refused = step_run_in(&temp, &asked, "only", "rejected").await;
    assert_eq!(rejection(&temp, &refused)["code"], "queue_full");
    assert_eq!(client.wait_for_run(&asked).await["state"], "failed");
    assert_eq!(run_state(&temp, &step_run), "queued");

    std::fs::write(release(&temp), b"").unwrap();
    for run_id in [&holding, &asks, &waits] {
        assert_eq!(client.wait_for_run(run_id).await["state"], "succeeded");
    }
    running.stop().await;
}

/// A cancelled run has its command's `runs.stop_grace_seconds` to end, over the top level's, and
/// the value its dispatch found holds although the file changed since.
#[tokio::test]
async fn a_cancelled_run_has_the_grace_its_dispatch_found() {
    let command = format!(
        "runs:\n  stop_grace_seconds: 3\ncommands:\n  \"{}\":\n    runs:\n      stop_grace_seconds: 20\n",
        child_id(GRACED)
    );
    let mut graced = Graced::started(
        OUTLASTING_SECONDS,
        &command,
        Some("runs:\n  stop_grace_seconds: 2\n"),
    )
    .await;
    graced.cancel().await;
    pass(Duration::from_secs(19)).await;
    graced.finish();
    assert_eq!(
        graced.ended().await,
        (json!("cancelled"), json!(0), Value::Null)
    );
}

/// A run past its grace is forced to end, whichever stop asked it to.
#[tokio::test]
async fn a_run_past_its_grace_is_forced() {
    let mut graced =
        Graced::started(OUTLASTING_SECONDS, "runs:\n  stop_grace_seconds: 5\n", None).await;
    graced.cancel().await;
    pass(Duration::from_secs(6)).await;
    assert_eq!(
        graced.ended().await,
        (json!("cancelled"), Value::Null, json!("SIGKILL"))
    );
}

/// A run stopped at its timeout has the same grace, on top of its timeout.
#[tokio::test]
async fn a_timed_out_run_has_its_grace() {
    let graced = Graced::started(600, "runs:\n  stop_grace_seconds: 20\n", None).await;
    pass(Duration::from_secs(601)).await;
    graced.until_written("asked").await;
    pass(Duration::from_secs(19)).await;
    graced.finish();
    assert_eq!(
        graced.ended().await,
        (json!("timed_out"), json!(0), Value::Null)
    );
}

/// The runtime's stop forces a run 2 seconds after it, with 20 seconds of grace under way, so a
/// logout's bound holds whatever the file says.
#[tokio::test]
async fn a_long_grace_never_outlasts_the_runtimes_stop() {
    let mut graced = Graced::started(
        OUTLASTING_SECONDS,
        "runs:\n  stop_grace_seconds: 20\n",
        None,
    )
    .await;
    graced.cancel().await;
    let gone = graced.pid();
    let Graced {
        temp,
        running,
        mut client,
        run_id,
        ..
    } = graced;
    let stopping = tokio::spawn(running.stop());
    // The runtime closes its sessions only after it asked every run to end.
    while client.next_object_within(BOUND).await.is_some() {}
    // Two of the 5 seconds loginwindow gives the helper.
    pass(Duration::from_millis(2_100)).await;
    until_gone(&gone).await;
    tokio::time::resume();
    until("the run's end", || run_state(&temp, &run_id) == "cancelled").await;
    stopping.await.unwrap();
    let signal: Option<String> = temp
        .db()
        .query_row(
            "SELECT signal FROM runs WHERE run_id = ?1",
            [&run_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(signal.as_deref(), Some("SIGKILL"));
}

/// With `runs.disable_cancels_running` off a disable leaves the command's runs going. Turning the
/// setting on stops nothing by itself, and neither does enabling; the next disable cancels the
/// command's running and queued runs, as the app's principal, and no other command's.
#[tokio::test]
async fn a_disable_cancels_the_commands_runs_only_while_the_setting_is_on() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    child(&temp, &mut store, "held", &held(&temp, "0906", "held"));
    child(&temp, &mut store, "other", &held(&temp, "0907", "other"));
    drop(store);
    let running = start_runtime(&temp).await;
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;
    allow_parallel_runs(&mut app, "0906").await;
    save(&temp, &mut client, "runs:\n  at_the_same_time: 2\n").await;
    let held = request_command(&mut client, "held", "d-1").await;
    let other = request_command(&mut client, "other", "d-2").await;
    client.wait_until_running(&held).await;
    client.wait_until_running(&other).await;

    disable(&mut app, &child_id("0906"), true).await;
    save(
        &temp,
        &mut client,
        "runs:\n  at_the_same_time: 2\n  disable_cancels_running: true\n",
    )
    .await;
    disable(&mut app, &child_id("0906"), false).await;
    let going = run(&mut client, &held).await;
    assert_eq!(going["state"], "running");
    assert_eq!(going["cancellation"], Value::Null);
    let queued = request_command(&mut client, "held", "d-3").await;
    assert_eq!(run_state(&temp, &queued), "queued");

    disable(&mut app, &child_id("0906"), true).await;
    for (run_id, before) in [(&held, false), (&queued, true)] {
        let ended = client.wait_for_run(run_id).await;
        assert_eq!(ended["state"], "cancelled", "{ended:?}");
        assert_eq!(ended["cancellation"]["principal_id"], APP);
        assert_eq!(ended["cancellation"]["before_dispatch"], before);
    }
    let untouched = run(&mut client, &other).await;
    assert_eq!(untouched["state"], "running");
    assert_eq!(untouched["cancellation"], Value::Null);
    std::fs::write(release(&temp), b"").unwrap();
    assert_eq!(client.wait_for_run(&other).await["state"], "succeeded");
    running.stop().await;
}

/// Archiving a command cancels its running run the same way, and only while the setting is on.
/// An archive the runtime refuses cancels nothing.
#[tokio::test]
async fn an_archive_cancels_the_commands_run_only_while_the_setting_is_on() {
    for on in [false, true] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        child(&temp, &mut store, "held", &held(&temp, "0908", "held"));
        drop(store);
        let running = start_runtime(&temp).await;
        let mut client = local(&temp, &running).await;
        let mut app = app(&running).await;
        save(
            &temp,
            &mut client,
            &format!("runs:\n  disable_cancels_running: {on}\n"),
        )
        .await;
        let held = request_command(&mut client, "held", "a-1").await;
        client.wait_until_running(&held).await;
        let named = revision(&temp.root.join("held.md"));
        let stale = overcoil_format::full_file_revision(b"older");
        for (revision, archived) in [(stale, false), (named, true)] {
            let answer = app
                .call(
                    "decision.archive_command",
                    json!({"command_id": child_id("0908"), "full_file_revision": revision}),
                    None,
                )
                .await;
            assert_eq!(answer.ok, archived, "{:?}", answer.error);
            let cancelled = run(&mut client, &held).await["cancellation"] != Value::Null;
            assert_eq!(cancelled, on && archived);
        }
        std::fs::write(release(&temp), b"").unwrap();
        let ended = client.wait_for_run(&held).await;
        assert_eq!(ended["state"], if on { "cancelled" } else { "succeeded" });
        running.stop().await;
    }
}

/// Disabling a running flow cancels its step in flight. Its clean-up step doesn't run, as after
/// any disable of a flow, whatever the setting.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disabling_a_flow_cancels_its_step_and_starts_no_clean_up() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pins = vec![
        child(&temp, &mut store, "held", &held(&temp, "0909", "held")),
        child(&temp, &mut store, "tidy", &shell("0910", "tidy", "exit 0")),
    ];
    let block = format!(
        "steps:\n{}{}    always: true\n",
        step("work", "0909", "hi", "stop"),
        step("tidy", "0910", "hi", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "stopped", OUTLASTING_SECONDS, &block),
        pins,
        vec![grant("work", "0909"), grant("tidy", "0910")],
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    save(
        &temp,
        &mut client,
        "runs:\n  disable_cancels_running: true\n",
    )
    .await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    step_run_in(&temp, &flow_run, "work", "running").await;
    disable(&mut app(&running).await, FLOW, true).await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "cancelled");
    assert_eq!(ended["cancellation"]["principal_id"], APP);
    assert_eq!(
        step_runs(&temp, &flow_run),
        [(
            "work".to_owned(),
            "cancelled".to_owned(),
            Some("cancellation".to_owned())
        )]
    );
    assert!(settled(&temp, &flow_run).contains(&(
        "tidy".to_owned(),
        "skipped".to_owned(),
        Some("flow_stopped".to_owned())
    )));
    running.stop().await;
}

/// Disabling one step's command cancels that step's run and leaves the step beside it running.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disabling_a_steps_command_cancels_that_step_alone() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pins = vec![
        child(&temp, &mut store, "one", &held(&temp, "0911", "one")),
        child(&temp, &mut store, "two", &held(&temp, "0912", "two")),
    ];
    let block = format!(
        "steps:\n{}{}    needs: []\n",
        step("one", "0911", "hi", "continue"),
        step("two", "0912", "hi", "continue"),
    );
    let beside = String::from_utf8(flow(FLOW, "beside", OUTLASTING_SECONDS, &block))
        .unwrap()
        .replace("\nparams:\n", "\nmax_parallel: 2\nparams:\n")
        .into_bytes();
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &beside,
        pins,
        vec![grant("one", "0911"), grant("two", "0912")],
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    save(
        &temp,
        &mut client,
        "runs:\n  disable_cancels_running: true\n",
    )
    .await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let one = step_run_in(&temp, &flow_run, "one", "running").await;
    let two = step_run_in(&temp, &flow_run, "two", "running").await;
    disable(&mut app(&running).await, &child_id("0911"), true).await;
    assert_eq!(client.wait_for_run(&one).await["state"], "cancelled");
    let beside = run(&mut client, &two).await;
    assert_eq!(beside["state"], "running");
    assert_eq!(beside["cancellation"], Value::Null);
    assert_eq!(
        run(&mut client, &flow_run).await["cancellation"],
        Value::Null
    );
    std::fs::write(release(&temp), b"").unwrap();
    assert_eq!(client.wait_for_run(&two).await["state"], "succeeded");
    // The disable of a child its approval pins stops the flow, as it does with the setting off.
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "cancelled");
    running.stop().await;
}

/// A clean-up step already running for a cancelled flow goes on when the flow is disabled: the
/// setting skips no clean-up a cancellation leaves running.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disabling_a_cancelled_flow_leaves_its_running_clean_up_step() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pins = vec![
        child(&temp, &mut store, "held", &held(&temp, "0913", "held")),
        child(
            &temp,
            &mut store,
            "tidy",
            &held_on(&temp, "0914", "tidy", "tidied"),
        ),
    ];
    let block = format!(
        "steps:\n{}{}    always: true\n",
        step("work", "0913", "hi", "stop"),
        step("tidy", "0914", "hi", "stop"),
    );
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "tidies", OUTLASTING_SECONDS, &block),
        pins,
        vec![grant("work", "0913"), grant("tidy", "0914")],
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    save(
        &temp,
        &mut client,
        "runs:\n  disable_cancels_running: true\n",
    )
    .await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    step_run_in(&temp, &flow_run, "work", "running").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": flow_run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    let tidy = step_run_in(&temp, &flow_run, "tidy", "running").await;
    disable(&mut app(&running).await, FLOW, true).await;
    assert_eq!(
        run(&mut client, &tidy).await["cancellation"],
        Value::Null,
        "the disable cancelled no clean-up"
    );
    open(&temp, "tidied");
    assert_eq!(client.wait_for_run(&tidy).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "cancelled");
    running.stop().await;
}

//! Stopping a started run over the real sockets (`ARCHITECTURE.md` sections 5.5 and 5.6,
//! `spec/environment/baseline.md`): `run.cancel` of a running run records the cancellation and
//! stops the run's process group, a group that ignores the request is forced after the grace
//! period, and `timeout_seconds` stops a run the same way and ends it `timed_out`.
//!
//! Each command is a short shell script that starts a child, which starts a grandchild, each
//! writing its process ID into the test's own directory. The `ARCHITECTURE.md` section 10.2 invariant
//! that cancellation and timeouts of children and grandchildren stay within bounds is the check
//! that none of those processes survives. Nothing is signalled here but the processes these runs
//! started, and only to ask whether they still exist.

#![cfg(debug_assertions)]

use crate::support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use overcoil_runtime::restart::{Pause, RunPoint};
use overcoil_runtime::serve::{Running, start_pausing};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Map, Value, json};
use support::{Client, Temp};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A leader that starts a child, which starts a grandchild; each writes its process ID into
    /// the directory the script receives as `$0`, and all three wait.
    pub const FAMILY: &str = "echo $$ > \"$0/leader\"; \
        /bin/sh -c 'echo $$ > \"$0/child\"; \
        /bin/sh -c \"echo \\$\\$ > \\\"\\$0/grandchild\\\"; exec /bin/sleep 30\" \"$0\" & wait' \"$0\" & \
        wait";

    /// The same family, with the request to end ignored by every member.
    pub const STUBBORN: &str = "trap '' TERM; echo $$ > \"$0/leader\"; \
        /bin/sh -c 'echo $$ > \"$0/child\"; while :; do /bin/sleep 0.05; done' \"$0\" & \
        while :; do /bin/sleep 0.05; done";

    /// A command that runs `script` with `dir` as its `$0`, under `timeout_seconds`.
    pub fn command(suffix: &str, name: &str, timeout: u32, script: &str, dir: &Path) -> Vec<u8> {
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script, dir])).unwrap();
        format!(
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}\"\nname: {name}\n\
             title: {name}\nrisk: low\ncwd: /tmp\ntimeout_seconds: {timeout}\n---\n\n# {name}\n\n\
             Starts a family of processes.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// A world with one command admitted to run without a confirmation, the runtime started, and
    /// the built-in `local` principal connected. The directory the command writes into is empty.
    pub async fn started(timeout: u32, script: &str) -> (Temp, PathBuf, Running, Client) {
        started_with(timeout, script, |_| None).await
    }

    /// The same world, with the runtime started with the pause `pause` gives for the directory
    /// the command writes into, when it gives one.
    pub async fn started_with(
        timeout: u32,
        script: &str,
        pause: impl FnOnce(&Path) -> Option<Pause>,
    ) -> (Temp, PathBuf, Running, Client) {
        let temp = Temp::new();
        let dir = temp.root.parent().unwrap().join("pids");
        std::fs::create_dir_all(&dir).unwrap();
        let bytes = command("7700", "family", timeout, script, &dir);
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.write_command("family", &bytes);
        temp.admit(
            &mut store,
            "family.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        drop(store);
        let running = match pause(&dir) {
            None => support::start_runtime(&temp).await,
            Some(pause) => start_pausing(temp.config(), pause).await.unwrap(),
        };
        let mut local = Client::connect(&running.protocol_socket()).await;
        assert!(local.authenticate(&temp.credential()).await.ok);
        (temp, dir, running, local)
    }

    pub async fn request(client: &mut Client) -> String {
        let response = client
            .call(
                "run.request",
                json!({"command": "family", "inputs": {}, "expected_schema_digest": null}),
                Some("family-1"),
            )
            .await;
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The process ID a run's process wrote to `file` with `echo`, once the whole line is there.
    pub fn written_pid(file: &Path) -> Option<String> {
        let text = std::fs::read_to_string(file).ok()?;
        text.ends_with('\n').then(|| text.trim().to_owned())
    }

    /// Waits until the run's processes have written every named file, and returns the IDs.
    pub async fn pids(dir: &Path, names: &[&str]) -> Vec<String> {
        for _ in 0..400 {
            let read: Vec<String> = names
                .iter()
                .filter_map(|name| written_pid(&dir.join(name)))
                .collect();
            if read.len() == names.len() {
                return read;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the run never wrote {names:?}");
    }

    /// A pause for a runtime whose run a timeout stops: the clock the engine counts the timeout
    /// on stops before the spawn and runs again once every file in `names` holds a process ID,
    /// so the timeout always stops a family that holds the processes the test checks, however
    /// slowly they start. The wait blocks the runtime's thread, and a paused clock moves only
    /// when the runtime idles, so no timer passes during it; the wait ends in a panic only after
    /// a minute, a bound no test reaches. The test's runtime is tokio's current-thread one, the
    /// only one whose clock can be paused.
    pub fn holding_the_clock_until_written(dir: PathBuf, names: &'static [&str]) -> Pause {
        Arc::new(move |point| match point {
            RunPoint::SpawnBefore => tokio::time::pause(),
            RunPoint::SpawnAfter => {
                let waited = Instant::now();
                while !names
                    .iter()
                    .all(|name| written_pid(&dir.join(name)).is_some())
                {
                    assert!(
                        waited.elapsed() < Duration::from_secs(60),
                        "the run never wrote {names:?}"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                tokio::time::resume();
            }
            RunPoint::ExitObserved => {}
        })
    }

    /// The process group of a process, as `ps` reports it.
    pub fn group_of(pid: &str) -> String {
        let out = std::process::Command::new("/bin/ps")
            .args(["-o", "pgid=", "-p", pid])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// Whether a process still exists: signal 0 checks and delivers nothing. A process that has
    /// ended but not yet been reaped by its new parent is given a moment to go.
    pub fn survives(pid: &str) -> bool {
        let exists = || {
            std::process::Command::new("/bin/sh")
                .args(["-c", "kill -s 0 -- \"$1\" 2>/dev/null", "sh", pid])
                .status()
                .is_ok_and(|status| status.success())
                && !group_of(pid).is_empty()
        };
        for _ in 0..200 {
            if !exists() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        true
    }

    pub async fn cancel(client: &mut Client, run_id: &str) -> Map<String, Value> {
        let response = client
            .call("run.cancel", json!({"run_id": run_id}), None)
            .await;
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }
}

use helpers::*;

#[tokio::test]
async fn cancelling_a_started_run_stops_its_children_and_grandchildren() {
    let (_temp, dir, running, mut local) = started(60, FAMILY).await;
    let run_id = request(&mut local).await;
    let family = pids(&dir, &["leader", "child", "grandchild"]).await;
    for pid in &family {
        assert_eq!(group_of(pid), family[0], "{pid} runs in the run's group");
    }

    let answer = cancel(&mut local, &run_id).await;
    assert_eq!(
        Value::Object(answer),
        json!({"run_id": run_id, "state": "running", "cancel": "requested", "before_dispatch": false})
    );
    let run = local.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "cancelled");
    assert_eq!(run["cancellation"]["before_dispatch"], false);
    assert!(run["cancellation"]["principal_id"].is_string());
    assert_eq!(run["process_outcome"]["signal"], "SIGTERM");
    assert_eq!(run["process_outcome"]["exit_code"], Value::Null);
    assert_eq!(run["rejection"], Value::Null);
    for pid in &family {
        assert!(!survives(pid), "{pid} survived the cancellation");
    }

    // Asking again changes nothing, and says which side of the boundary the first was on.
    let again = cancel(&mut local, &run_id).await;
    assert_eq!(
        Value::Object(again),
        json!({"run_id": run_id, "state": "cancelled", "cancel": "already_requested", "before_dispatch": false})
    );
    running.stop().await;
}

#[tokio::test]
async fn a_group_that_ignores_the_request_is_forced_after_two_seconds() {
    let (_temp, dir, running, mut local) = started(60, STUBBORN).await;
    let run_id = request(&mut local).await;
    let family = pids(&dir, &["leader", "child"]).await;
    let asked = Instant::now();
    cancel(&mut local, &run_id).await;
    let run = local.wait_for_run(&run_id).await;
    assert!(
        asked.elapsed() >= Duration::from_secs(2),
        "the group had its grace period"
    );
    assert_eq!(run["state"], "cancelled");
    assert_eq!(run["process_outcome"]["signal"], "SIGKILL");
    for pid in &family {
        assert!(!survives(pid), "{pid} survived the forced end");
    }
    running.stop().await;
}

/// The timeout is held until the whole family has written its IDs, so the stop always finds the
/// child and the grandchild in the group.
#[tokio::test]
async fn a_run_past_its_timeout_is_stopped_and_ends_timed_out() {
    const NAMES: [&str; 3] = ["leader", "child", "grandchild"];
    let (_temp, dir, running, mut local) = started_with(5, FAMILY, |dir| {
        Some(holding_the_clock_until_written(dir.to_path_buf(), &NAMES))
    })
    .await;
    let run_id = request(&mut local).await;
    let run = local.wait_for_run(&run_id).await;
    let family = pids(&dir, &NAMES).await;
    assert_eq!(run["state"], "timed_out");
    assert_eq!(run["cancellation"], Value::Null);
    assert_eq!(run["process_outcome"]["signal"], "SIGTERM");
    // The engine measures the duration from before the spawn, so it covers the whole timeout.
    assert!(
        run["process_outcome"]["duration_ms"].as_u64().unwrap() >= 5000,
        "stopped only once the timeout passed"
    );
    for pid in &family {
        assert!(!survives(pid), "{pid} survived the timeout");
    }
    // A run that ended needs no cancellation.
    let answer = cancel(&mut local, &run_id).await;
    assert_eq!(answer["cancel"], "not_needed");
    running.stop().await;
}

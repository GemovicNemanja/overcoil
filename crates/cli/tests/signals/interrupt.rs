//! The interrupt path of `run --wait` (`spec/protocol/cli.md`, Waiting and interruption), against
//! a runtime in this process: an interrupt sends `run.cancel` for the run, waits while the
//! runtime stops its process group, and exits 130 with `interrupted` and the state the run ended
//! in; a second interrupt stops the wait at once, and the runtime still carries the cancellation
//! out.
//!
//! The interrupt is this test process's own: the test sends it to itself. It is the only test in
//! this file and holds the executable's one lock (`crate::serial`), because every waiting command
//! in a process hears the same interrupt, and it listens for interrupts before the CLI does, so one
//! that arrives early never ends the process.
//! Nothing here waits a fixed time: each step waits for a fact the runtime records, within a
//! generous bound that fails the test by name.

#![cfg(debug_assertions)]

use crate::{serial, support};

use std::path::Path;
use std::time::{Duration, Instant};

use overcoil_cli::{Environment, Host};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::runtime::Fixture;
use support::{Captured, cli, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    /// How long any one step may take before the test fails, far beyond what each needs.
    pub const BOUND: Duration = Duration::from_secs(30);

    /// A leader and a child that each write their process ID into the directory the script
    /// receives as `$0`, the leader first writing its run ID; with `ignore` both ignore the
    /// request to end, so stopping them takes the grace period.
    pub fn family(dir: &Path, ignore: bool) -> String {
        let trap = if ignore { "trap '' TERM; " } else { "" };
        let script = format!(
            "{trap}echo \"$OC_RUN_ID\" > \"$0/run\"; echo $$ > \"$0/leader\"; \
             /bin/sh -c 'echo $$ > \"$0/child\"; while :; do /bin/sleep 0.05; done' \"$0\" & \
             while :; do /bin/sleep 0.05; done"
        );
        serde_json::to_string(&json!(["/bin/sh", "-c", script, dir])).unwrap()
    }

    /// Waits until the run has written its run ID and both process IDs, and returns them in
    /// that order.
    pub fn ids(dir: &Path) -> Vec<String> {
        let started = Instant::now();
        loop {
            let read: Vec<String> = ["run", "leader", "child"]
                .iter()
                .filter_map(|name| std::fs::read_to_string(dir.join(name)).ok())
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
                .collect();
            if read.len() == 3 {
                return read;
            }
            assert!(started.elapsed() < BOUND, "the run never started");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Whether a process still exists once it has had time to be reaped; signal 0 delivers
    /// nothing.
    pub fn survives(pid: &str) -> bool {
        for _ in 0..200 {
            let exists = std::process::Command::new("/bin/sh")
                .args(["-c", "kill -s 0 -- \"$1\" 2>/dev/null", "sh", pid])
                .status()
                .is_ok_and(|status| status.success());
            if !exists {
                return false;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        true
    }

    /// Sends this test process an interrupt, as Ctrl-C in its terminal would.
    pub fn interrupt_self() {
        let sent = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "kill -s INT -- \"$1\"",
                "sh",
                &std::process::id().to_string(),
            ])
            .status()
            .unwrap();
        assert!(sent.success());
    }

    pub fn local() -> Environment {
        Environment {
            client: Some("local".to_owned()),
            run_context: None,
        }
    }

    /// The run record `run status` reports.
    pub fn status(host: &Host, run_id: &str) -> Value {
        let document = cli(&["--json", "run", "status", run_id], b"", &local(), host).document();
        document.result.expect("run status answers")["run"].clone()
    }

    /// Starts `run --wait` for `command` on another thread, waits until its processes exist,
    /// and returns the thread with the run ID and the processes' IDs.
    pub fn waiting(
        support: &Path,
        command: &str,
        dir: &Path,
    ) -> (std::thread::JoinHandle<Captured>, String, Vec<String>) {
        let host = Host {
            support: Ok(support.to_path_buf()),
            stdin_terminal: false,
        };
        let command = command.to_owned();
        let waiter = std::thread::spawn(move || {
            cli(&["--json", "run", &command, "--wait"], b"", &local(), &host)
        });
        let mut read = ids(dir);
        let run_id = read.remove(0);
        (waiter, run_id, read)
    }

    /// Interrupts this process until the runtime has recorded the run's cancellation. The CLI
    /// listens for interrupts only once `run.request` is answered, which the run's processes
    /// may precede, so an interrupt sent too early goes unheard. A repeat is sent only after a
    /// wait far longer than a heard interrupt takes to be recorded, so a repeat never becomes a
    /// second interrupt.
    pub fn interrupt_until_recorded(host: &Host, run_id: &str) {
        let started = Instant::now();
        loop {
            interrupt_self();
            let sent = Instant::now();
            while sent.elapsed() < Duration::from_secs(5) {
                if !status(host, run_id)["cancellation"].is_null() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            assert!(started.elapsed() < BOUND, "no interrupt was ever heard");
        }
    }
}

use helpers::*;

#[test]
fn an_interrupt_cancels_the_waited_run_and_a_second_stops_waiting() {
    let _serial = serial();
    let listening = tokio::runtime::Runtime::new().unwrap();
    let _interrupts = listening
        .block_on(async {
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        })
        .unwrap();

    let mut fixture = Fixture::new();
    let quick_dir = fixture.temp.path("quick");
    let stubborn_dir = fixture.temp.path("stubborn");
    for dir in [&quick_dir, &stubborn_dir] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let admitted = Some((Policy::AllowScoped, Some(Scope::AnyValid)));
    fixture.command(
        "quick",
        &variant("0301", "quick-stop", &family(&quick_dir, false)),
        admitted.clone(),
    );
    fixture.command(
        "stubborn",
        &variant("0302", "stubborn-stop", &family(&stubborn_dir, true)),
        admitted,
    );
    fixture.start();
    let host = fixture.host();

    // One interrupt: the CLI waits while the runtime stops the group, then reports the end.
    let (waiter, run_id, family) = waiting(&fixture.support, "quick-stop", &quick_dir);
    interrupt_until_recorded(&host, &run_id);
    let captured = waiter.join().unwrap();
    let document = captured.document();
    assert_eq!(captured.code, 130, "{document:?}");
    assert_eq!(document.run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(document.state.as_deref(), Some("cancelled"));
    let error = document.error.unwrap();
    assert_eq!(error.code, "interrupted");
    assert_eq!(error.details["cancel_requested"], true);
    assert_eq!(error.details["run_id"], json!(run_id));
    for pid in &family {
        assert!(!survives(pid), "{pid} survived the interrupt");
    }

    // A second interrupt, once the first one's cancellation is recorded, stops the wait at once:
    // the CLI reports the run still running although its group ignores the request to end for
    // the whole grace period, and the run ends cancelled all the same.
    let (waiter, run_id, family) = waiting(&fixture.support, "stubborn-stop", &stubborn_dir);
    interrupt_until_recorded(&host, &run_id);
    interrupt_self();
    let captured = waiter.join().unwrap();
    let document = captured.document();
    assert_eq!(captured.code, 130, "{document:?}");
    assert_eq!(document.run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(document.state.as_deref(), Some("running"));
    let error = document.error.unwrap();
    assert_eq!(error.details["cancel_requested"], true);
    let started = Instant::now();
    while status(&host, &run_id)["state"] != "cancelled" {
        assert!(started.elapsed() < BOUND, "the run never ended cancelled");
        std::thread::sleep(Duration::from_millis(50));
    }
    for pid in &family {
        assert!(!survives(pid), "{pid} survived the cancellation");
    }
}

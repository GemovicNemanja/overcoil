//! `run --follow` and `run output --follow` against a runtime in this process, as the built-in
//! `local` principal: in JSON mode stdout is JSON Lines, every line but the last an event
//! document with a `run.state` or `run.output` event's data and the last the result document;
//! in human mode the output reaches its streams as it arrives. An interrupt ends either with
//! `interrupted`; only `run --follow` asks for the run it requested to be cancelled.
//!
//! The interrupt is a real SIGINT sent to this test process, so every test here holds the
//! executable's one lock (`crate::serial`): the signal reaches whichever follow is listening, and
//! only one is.

#![cfg(debug_assertions)]

use crate::{serial, support};

use std::ffi::OsString;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use overcoil_cli::{Environment, Host, Streams, run_cli};
use overcoil_protocol::cli_output::{CliDocument, CliEvent, EventDocument, ResultDocument};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use support::runtime::Fixture;
use support::{Captured, base_command, cli, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn local() -> Environment {
        Environment {
            client: Some("local".to_owned()),
            run_context: None,
        }
    }

    pub fn run(args: &[&str], host: &Host) -> Captured {
        cli(args, b"", &local(), host)
    }

    /// Splits a JSON Lines stdout into its event documents and its last line, the result
    /// document, checking that every line is one complete document.
    pub fn lines(captured: &Captured) -> (Vec<EventDocument>, ResultDocument) {
        let text = captured.stdout_text();
        assert!(text.ends_with('\n'), "stdout ends with a newline: {text:?}");
        let mut documents: Vec<CliDocument> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("each line is one document"))
            .collect();
        let Some(CliDocument::Result(last)) = documents.pop() else {
            panic!("the last line is the result document: {text}");
        };
        assert_eq!(last.exit_code, captured.code);
        let events = documents
            .into_iter()
            .map(|document| match document {
                CliDocument::Event(event) => {
                    assert_eq!(event.overcoil_cli, 1);
                    event
                }
                CliDocument::Result(_) => panic!("only the last line is a result: {text}"),
            })
            .collect();
        (events, *last)
    }

    /// The bytes of every `run.output` event's chunk from one stream, in order.
    pub fn output_of(events: &[EventDocument], stream: &str) -> String {
        events
            .iter()
            .filter(|event| {
                event.event == CliEvent::RunOutput && event.data["chunk"]["stream"] == stream
            })
            .map(|event| event.data["chunk"]["data"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The state of every `run.state` event, in order.
    pub fn states_of(events: &[EventDocument]) -> Vec<String> {
        events
            .iter()
            .filter(|event| event.event == CliEvent::RunState)
            .map(|event| event.data["state"].as_str().unwrap().to_owned())
            .collect()
    }

    /// A writer another thread can read while the CLI writes.
    #[derive(Clone, Default)]
    pub struct Shared(pub Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Shared {
        pub fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
        }
    }

    /// A CLI command running on another thread, and what it has written so far.
    pub struct Following {
        args: Vec<String>,
        thread: std::thread::JoinHandle<i32>,
        stdout: Shared,
        stderr: Shared,
    }

    impl Following {
        pub fn start(args: &[&str], host: &Host) -> Self {
            let argv: Vec<OsString> = args.iter().map(OsString::from).collect();
            let stdout = Shared::default();
            let stderr = Shared::default();
            let support = host.support.clone();
            let (out, err) = (stdout.clone(), stderr.clone());
            let thread = std::thread::spawn(move || {
                let (mut out, mut err) = (out, err);
                run_cli(
                    &argv,
                    &local(),
                    &Host {
                        support,
                        stdin_terminal: false,
                    },
                    &mut Streams {
                        stdin: &mut Cursor::new(Vec::new()),
                        stdout: &mut out,
                        stderr: &mut err,
                    },
                )
            });
            Self {
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                thread,
                stdout,
                stderr,
            }
        }

        /// Waits until the command has written `ready` on either stream, within a bound no
        /// healthy follow reaches.
        pub fn wait_for(&self, ready: &str, host: &Host) {
            let started = Instant::now();
            while !self.stdout.text().contains(ready) && !self.stderr.text().contains(ready) {
                if started.elapsed() >= Duration::from_secs(20) {
                    // What the runtime recorded says where the follow stopped: a run that never
                    // left `queued` or `starting`, or one that ran with no event reaching the
                    // follow.
                    let history = run(&["--json", "history", "--kind", "run"], host).stdout_text();
                    panic!(
                        "the follow of {:?} never showed {ready:?}: {}{}\nruns: {history}",
                        self.args,
                        self.stdout.text(),
                        self.stderr.text()
                    );
                }
                assert!(!self.thread.is_finished(), "the follow ended early");
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        pub fn finish(self) -> Captured {
            let code = self.thread.join().unwrap();
            Captured {
                code,
                stdout: self.stdout.0.lock().unwrap().clone(),
                stderr: self.stderr.0.lock().unwrap().clone(),
            }
        }
    }

    /// Runs the CLI on another thread, waits until it has written `ready`, interrupts this
    /// process, and returns what the CLI wrote.
    pub fn interrupted(args: &[&str], host: &Host, ready: &str) -> Captured {
        let following = Following::start(args, host);
        following.wait_for(ready, host);
        let sent = Command::new("kill")
            .arg("-INT")
            .arg(std::process::id().to_string())
            .status()
            .unwrap();
        assert!(sent.success());
        following.finish()
    }

    /// Follows a run of a [`gated`] command to its end: waits until the follow has written what
    /// the command writes on stderr before it waits, which reaches the follow only once it
    /// watches the run, then releases the run. The run can't end before the follow watches it,
    /// so the follow sees every state change after the one `run.watch` reported.
    pub fn released(args: &[&str], host: &Host, release: &Path) -> Captured {
        let following = Following::start(args, host);
        following.wait_for(GATED_STDERR, host);
        std::fs::write(release, b"").unwrap();
        let captured = following.finish();
        std::fs::remove_file(release).unwrap();
        captured
    }

    /// What a [`gated`] command writes on stderr before it waits.
    pub const GATED_STDERR: &str = "two";

    /// A command that writes [`GATED_STDERR`] on stderr and closes it, which sends it, waits until
    /// the file `release` exists, then writes `onethree` on stdout and exits with `code`.
    pub fn gated(suffix: &str, name: &str, release: &Path, code: u8) -> Vec<u8> {
        let script = format!(
            "printf {GATED_STDERR} >&2; exec 2>&-; \
             while [ ! -e '{}' ]; do /bin/sleep 0.01; done; printf one; printf three; exit {code}",
            release.display()
        );
        variant(
            suffix,
            name,
            &serde_json::to_string(&["/bin/sh", "-c", &script]).unwrap(),
        )
    }

    /// The file that releases a [`gated`] command's run.
    pub fn release(fixture: &Fixture) -> PathBuf {
        fixture.temp.path("release")
    }

    /// Whether `states` follow the lifecycle, each once: what a watch sends after the state its
    /// response reported.
    pub fn in_lifecycle_order(states: &[String]) -> bool {
        const ORDER: [&str; 5] = [
            "requested",
            "awaiting_confirmation",
            "queued",
            "starting",
            "running",
        ];
        let rank = |state: &String| {
            ORDER
                .iter()
                .position(|step| step == state)
                .unwrap_or(ORDER.len())
        };
        states
            .windows(2)
            .all(|pair| rank(&pair[0]) < rank(&pair[1]))
    }

    /// The states human mode noted on the stderr of a followed [`gated`] run, in order: every
    /// line before the record, once the command's own [`GATED_STDERR`] is taken out.
    pub fn noted_states(stderr: &str) -> Vec<String> {
        let (notes, _record) = stderr
            .split_once("run: ")
            .unwrap_or_else(|| panic!("the record follows the notes: {stderr}"));
        notes
            .replacen(GATED_STDERR, "", 1)
            .lines()
            .map(|line| match line.strip_prefix("state: ") {
                Some(state) => state.to_owned(),
                None => panic!("only state notes precede the record: {stderr}"),
            })
            .collect()
    }

    /// Polls `run status` until the run is terminal, and returns its state.
    pub fn wait_terminal(host: &Host, run_id: &str) -> String {
        let started = Instant::now();
        loop {
            let document = run(&["--json", "run", "status", run_id], host).document();
            let state = document.state.clone().unwrap();
            if overcoil_cli::document::TERMINAL_STATES.contains(&state.as_str()) {
                return state;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the run {run_id} never ended"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

use helpers::*;

/// A command that writes to both streams with a pause between, so its output arrives live.
fn slow() -> Vec<u8> {
    variant(
        "0002",
        "slow-command",
        r#"["/bin/sh", "-c", "printf one; sleep 0.3; printf two >&2; sleep 0.3; printf three"]"#,
    )
}

/// A command that says it started, then runs for a while. The engine sends a stream's bytes
/// once a chunk fills or the stream ends, so it closes its standard output to send them now.
fn lingering() -> Vec<u8> {
    variant(
        "0003",
        "lingering-command",
        r#"["/bin/sh", "-c", "printf ready; exec 1>&-; exec sleep 2"]"#,
    )
}

fn fixture() -> Fixture {
    let mut fixture = Fixture::new();
    let allowed = || Some((Policy::AllowScoped, Some(Scope::AnyValid)));
    fixture.command("base", &base_command(), allowed());
    fixture.command("slow", &slow(), allowed());
    fixture.command("lingering", &lingering(), allowed());
    let release = release(&fixture);
    fixture.command(
        "gated",
        &gated("0005", "gated-command", &release, 0),
        allowed(),
    );
    fixture.command(
        "fail",
        &gated("0004", "fail-command", &release, 1),
        allowed(),
    );
    fixture.start();
    fixture
}

#[test]
fn run_follow_streams_states_and_output_then_the_final_status() {
    let _serial = serial();
    let fixture = fixture();
    let host = fixture.host();
    let release = release(&fixture);

    // The state `run.request` answered with, then every state change after the one `run.watch`
    // reported, once and in order, the end last. The run may have started before the watch began,
    // so `running` is the response's alone.
    let followed = released(
        &["--json", "run", "gated-command", "--follow"],
        &host,
        &release,
    );
    let (events, last) = lines(&followed);
    assert_eq!(followed.code, 0, "{}", followed.stdout_text());
    assert_eq!(output_of(&events, "stdout"), "onethree");
    assert_eq!(output_of(&events, "stderr"), "two");
    let states = states_of(&events);
    // The first is the state `run.request` answered with, which the watch never reports.
    assert_eq!(
        states.first().map(String::as_str),
        Some("queued"),
        "{states:?}"
    );
    assert_eq!(states.last().map(String::as_str), Some("succeeded"));
    assert!(in_lifecycle_order(&states), "{states:?}");
    // Every event names the run the document reports.
    let run_id = last.run_id.clone().unwrap();
    assert!(
        events
            .iter()
            .all(|event| event.data["run_id"] == run_id.as_str())
    );
    // The result document is the one `run --wait` writes: the final `run.status`.
    assert!(last.ok);
    assert_eq!(last.command, "run");
    assert_eq!(last.state.as_deref(), Some("succeeded"));
    assert!(last.request_id.is_some() && last.deduplicated == Some(false));
    assert_eq!(last.result.unwrap()["run"]["state"], "succeeded");

    // A failed run exits as a waited one does.
    let failed = released(
        &["--json", "run", "fail-command", "--follow"],
        &host,
        &release,
    );
    let (events, last) = lines(&failed);
    assert_eq!(failed.code, 10);
    assert_eq!(last.state.as_deref(), Some("failed"));
    assert_eq!(
        states_of(&events).last().map(String::as_str),
        Some("failed")
    );

    // Human mode: the output on the streams it was written to, and on stderr the state the
    // watch began at, every state after it, each once and in lifecycle order, and the record.
    // The run waits until the follow watches it, so it is `running` at the latest then. That
    // the note of the state the watch began at comes first is `commands::follow`'s own test,
    // which can begin the watch once the run is running.
    let human = released(&["run", "gated-command", "--follow"], &host, &release);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    assert_eq!(human.stdout_text(), "onethree");
    let stderr = human.stderr_text();
    assert!(stderr.contains("two"), "{stderr}");
    let noted = noted_states(&stderr);
    assert!(noted.iter().any(|state| state == "running"), "{stderr}");
    assert_eq!(
        noted.last().map(String::as_str),
        Some("succeeded"),
        "{stderr}"
    );
    assert!(in_lifecycle_order(&noted), "{stderr}");
    assert!(
        stderr.contains("command: fixtures/gated-command\n"),
        "{stderr}"
    );

    // `--wait` and `--follow` together are a usage error, and nothing is requested.
    let both = run(
        &["--json", "run", "base-command", "--wait", "--follow"],
        &host,
    );
    let document = both.document();
    assert_eq!(document.error.unwrap().code, "usage_error");
    let history = run(&["--json", "history", "--kind", "run"], &host).document();
    assert_eq!(
        history.result.unwrap()["items"].as_array().unwrap().len(),
        3,
        "the three followed runs, and no fourth"
    );
}

#[test]
fn run_output_follow_replays_stored_chunks_and_ends_with_the_run() {
    let _serial = serial();
    let fixture = fixture();
    let host = fixture.host();

    // While the run goes on, the watch carries the stored chunks, then the live ones.
    let requested = run(&["--json", "run", "slow-command"], &host).document();
    let run_id = requested.run_id.unwrap();
    let live = run(&["--json", "run", "output", &run_id, "--follow"], &host);
    let (events, last) = lines(&live);
    assert_eq!(live.code, 0, "{}", live.stdout_text());
    assert_eq!(output_of(&events, "stdout"), "onethree");
    assert_eq!(output_of(&events, "stderr"), "two");
    assert_eq!(last.command, "run output");
    assert_eq!(last.run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(last.state.as_deref(), Some("succeeded"));
    // The result is `run.watch`'s, unchanged.
    let result = last.result.unwrap();
    assert!(result["subscription_id"].is_string());
    assert!(result["state"].is_string());
    assert_eq!(wait_terminal(&host, &run_id), "succeeded");

    // A run that ended: the stored chunks, then the end, at once.
    let replay = run(&["--json", "run", "output", &run_id, "--follow"], &host);
    let (events, last) = lines(&replay);
    let chunks = |events: &[EventDocument]| {
        events
            .iter()
            .filter(|event| event.event == CliEvent::RunOutput)
            .count()
    };
    let stored = chunks(&events);
    assert_eq!(output_of(&events, "stdout"), "onethree");
    assert_eq!(output_of(&events, "stderr"), "two");
    assert!(
        states_of(&events).is_empty(),
        "an ended run has no state change left"
    );
    assert_eq!(last.state.as_deref(), Some("succeeded"));
    assert_eq!(last.result.unwrap()["state"], "succeeded");

    // `--after-seq` skips the chunks already seen.
    let after = run(
        &[
            "--json",
            "run",
            "output",
            &run_id,
            "--follow",
            "--after-seq",
            "1",
        ],
        &host,
    );
    let (events, _) = lines(&after);
    assert!(
        events
            .iter()
            .all(|event| event.data["chunk"]["seq"].as_u64().unwrap() > 1)
    );
    assert_eq!(chunks(&events), stored - 1);

    // Human mode renders each chunk on its stream.
    let human = run(&["run", "output", &run_id, "--follow"], &host);
    assert_eq!(human.code, 0);
    assert_eq!(human.stdout_text(), "onethree");
    assert_eq!(human.stderr_text(), "two");

    // An unknown run is the runtime's `run_not_found`: one result document and nothing else.
    let unknown = "run_01j8x3n1b3c5d7e9f1g3h5j7k9";
    let missing = run(&["--json", "run", "output", unknown, "--follow"], &host);
    let document = missing.document();
    assert_eq!(document.error.unwrap().code, "run_not_found");
    assert_eq!(document.run_id.as_deref(), Some(unknown));
    assert_eq!(
        Some(missing.code),
        overcoil_cli::registry::exit_code("run_not_found")
    );

    // `--follow` is an option of `run` and `run output` only.
    let status = run(&["--json", "run", "status", unknown, "--follow"], &host);
    assert_eq!(status.document().error.unwrap().code, "usage_error");
}

#[test]
fn an_interrupt_stops_following_and_only_run_asks_to_cancel() {
    let _serial = serial();
    let fixture = fixture();
    let host = fixture.host();

    // `run output --follow`: stops watching, cancels nothing, exits 130.
    let run_id = run(&["--json", "run", "lingering-command"], &host)
        .document()
        .run_id
        .unwrap();
    let watched = interrupted(
        &["--json", "run", "output", &run_id, "--follow"],
        &host,
        "ready",
    );
    let (events, last) = lines(&watched);
    assert_eq!(
        watched.code,
        130,
        "{}{}",
        watched.stdout_text(),
        watched.stderr_text()
    );
    assert_eq!(output_of(&events, "stdout"), "ready");
    let error = last.error.unwrap();
    assert_eq!(error.code, "interrupted");
    assert_eq!(error.details["cancel_requested"], false);
    assert_eq!(error.details["run_id"], run_id.as_str());
    let history = run(&["--json", "history", "--kind", "run"], &host).document();
    let items = history.result.unwrap()["items"].clone();
    assert!(
        items
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["state"] != "cancelled"),
        "nothing was cancelled: {items}"
    );
    assert_eq!(wait_terminal(&host, &run_id), "succeeded");

    // `run --follow`: sends `run.cancel` for the run it requested, and reports whether the
    // runtime accepted it. Whether a started run can be stopped is the runtime's to say. A run
    // ends in the state its own exit gave when it exits before the stop lands, so this one waits
    // for its release and can end on its own only once the test releases it.
    let followed = interrupted(
        &["--json", "run", "gated-command", "--follow"],
        &host,
        GATED_STDERR,
    );
    let (_, last) = lines(&followed);
    assert_eq!(followed.code, 130, "{}", followed.stdout_text());
    let run_id = last.run_id.clone().unwrap();
    let error = last.error.unwrap();
    assert_eq!(error.code, "interrupted");
    assert_eq!(error.details["run_id"], run_id.as_str());
    if error.details["cancel_requested"].as_bool().unwrap() {
        assert_eq!(wait_terminal(&host, &run_id), "cancelled");
    } else {
        let release = release(&fixture);
        std::fs::write(&release, b"").unwrap();
        assert_eq!(wait_terminal(&host, &run_id), "succeeded");
        std::fs::remove_file(release).unwrap();
    }
}

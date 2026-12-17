//! The client commands against a runtime in this process: `preview`, `run`, `run --wait`,
//! `run status` and `run output` on a disposable support directory, with the built-in `local`
//! principal's credential, plus every way the client reports that it can't reach or use the
//! runtime.

#![cfg(debug_assertions)]

use crate::support;

use std::time::{Duration, Instant};

use overcoil_cli::{Environment, Host};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::runtime::Fixture;
use support::{Captured, base_command, cli, variant};

/// The CLI as the built-in principal, and polling a run to its end.
#[cfg(test)]
mod helpers {
    use super::*;

    pub fn local() -> Environment {
        Environment {
            client: Some("local".to_owned()),
            run_context: None,
        }
    }

    pub fn run(args: &[&str], stdin: &[u8], host: &Host) -> Captured {
        cli(args, stdin, &local(), host)
    }

    /// Polls `run status` until the run is terminal.
    pub fn wait_terminal(host: &Host, run_id: &str) -> Captured {
        let started = Instant::now();
        loop {
            let captured = run(&["--json", "run", "status", run_id], b"", host);
            let document = captured.document();
            assert_eq!(captured.code, 0, "{document:?}");
            let state = document.state.clone().unwrap();
            if overcoil_cli::document::TERMINAL_STATES.contains(&state.as_str()) {
                return captured;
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

#[test]
fn a_run_is_requested_observed_and_read_back() {
    let mut fixture = Fixture::new();
    fixture.command(
        "base",
        &base_command(),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.command(
        "fail",
        &variant("0002", "fail-command", "[\"/usr/bin/false\"]"),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.start();
    let host = fixture.host();

    // `run` without waiting: the run is queued, and the document names it.
    let requested = run(
        &[
            "--json",
            "run",
            "base-command",
            "--param",
            "word=hi",
            "--request-id",
            "r-1",
        ],
        b"",
        &host,
    );
    let document = requested.document();
    assert_eq!(requested.code, 0, "{document:?}");
    assert!(document.ok);
    assert_eq!(document.command, "run");
    assert_eq!(document.request_id.as_deref(), Some("r-1"));
    assert_eq!(document.deduplicated, Some(false));
    assert_eq!(document.state.as_deref(), Some("queued"));
    let run_id = document.run_id.clone().unwrap();
    assert!(run_id.starts_with("run_"));
    let result = document.result.unwrap();
    assert_eq!(result["run_id"], run_id);
    assert_eq!(result["command"]["name"], "base-command");
    assert!(document.next_step.is_none());
    assert!(requested.stderr.is_empty());

    // `run status` reports the record, and exits 0 whatever the state.
    let status = wait_terminal(&host, &run_id);
    let document = status.document();
    assert_eq!(document.command, "run status");
    assert_eq!(document.state.as_deref(), Some("succeeded"));
    assert_eq!(document.run_id.as_deref(), Some(run_id.as_str()));
    assert!(document.request_id.is_none());
    let record = &document.result.unwrap()["run"];
    assert_eq!(record["inputs"], json!({"word": "hi"}));
    assert_eq!(record["process_outcome"]["exit_code"], 0);
    assert_eq!(record["request_id"], "r-1");

    // A replay with the same request ID reports the same run, deduplicated.
    let replay = run(
        &[
            "--json",
            "run",
            "base-command",
            "--param",
            "word=hi",
            "--request-id",
            "r-1",
        ],
        b"",
        &host,
    );
    let document = replay.document();
    assert_eq!(document.deduplicated, Some(true));
    assert_eq!(document.run_id.as_deref(), Some(run_id.as_str()));

    // `run output` returns the captured bytes, and renders them in human mode.
    let output = run(&["--json", "run", "output", &run_id], b"", &host);
    let document = output.document();
    assert_eq!(output.code, 0);
    assert_eq!(document.command, "run output");
    let result = document.result.unwrap();
    assert_eq!(result["chunks"][0]["data"], "hi");
    assert_eq!(result["complete"], true);
    let human = run(&["run", "output", &run_id], b"", &host);
    assert_eq!(human.code, 0);
    assert_eq!(human.stdout_text(), "hi");
    let after = run(
        &["--json", "run", "output", &run_id, "--after-seq", "1"],
        b"",
        &host,
    );
    assert_eq!(after.document().result.unwrap()["chunks"], json!([]));

    // `run --wait` ends with the final `run.status` result, and a typed integer input.
    let waited = run(
        &[
            "--json",
            "run",
            "base-command",
            "--param",
            "word=bye",
            "--wait",
        ],
        b"",
        &host,
    );
    let document = waited.document();
    assert_eq!(waited.code, 0, "{document:?}");
    assert_eq!(document.state.as_deref(), Some("succeeded"));
    let record = &document.result.unwrap()["run"];
    assert_eq!(record["inputs"], json!({"word": "bye"}));
    assert_eq!(record["state"], "succeeded");
    assert!(
        document.request_id.unwrap().len() == 36,
        "a generated request ID is a UUID"
    );

    // Human mode: the run and its state on stdout, nothing on stderr.
    let human = run(&["run", "base-command", "--wait"], b"", &host);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    let text = human.stdout_text();
    assert!(
        text.contains("state: succeeded") && text.contains("command: fixtures/base-command"),
        "{text}"
    );

    // `--inputs-json -` passes values through unchanged.
    let from_stdin = run(
        &[
            "--json",
            "run",
            "base-command",
            "--inputs-json",
            "-",
            "--wait",
        ],
        br#"{"word": "json"}"#,
        &host,
    );
    assert_eq!(from_stdin.code, 0, "{}", from_stdin.stdout_text());
    assert_eq!(
        from_stdin.document().result.unwrap()["run"]["inputs"],
        json!({"word": "json"})
    );

    // A failing process exits 10 when waited for.
    let failed = run(&["--json", "run", "fail-command", "--wait"], b"", &host);
    let document = failed.document();
    assert_eq!(failed.code, 10, "{document:?}");
    assert!(document.ok, "a completed operation, whatever the run did");
    assert_eq!(document.state.as_deref(), Some("failed"));
    fixture.stop();
}

#[test]
fn a_preview_describes_the_invocation_without_requesting_anything() {
    let mut fixture = Fixture::new();
    fixture.command(
        "base",
        &base_command(),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    let required = String::from_utf8(base_command())
        .unwrap()
        .replace("    default: hello\n", "    sensitive: true\n")
        .replace("name: base-command", "name: needs-word")
        .replace(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0006",
        );
    fixture.command("needs", required.as_bytes(), None);
    fixture.start();
    let host = fixture.host();

    // The document carries the runtime's preview unchanged, with no run and no request ID.
    let previewed = run(
        &["--json", "preview", "base-command", "--param", "word=hi"],
        b"",
        &host,
    );
    let document = previewed.document();
    assert_eq!(previewed.code, 0, "{document:?}");
    assert!(document.ok);
    assert_eq!(document.command, "preview");
    assert!(document.request_id.is_none());
    assert!(document.run_id.is_none());
    assert!(document.state.is_none());
    let result = document.result.unwrap();
    assert_eq!(result["simulated"], false);
    assert_eq!(result["inputs"], json!({"word": "hi"}));
    assert_eq!(result["resolved"]["executable"], "/usr/bin/printf");
    assert_eq!(
        result["resolved"]["argv"],
        json!(["/usr/bin/printf", "%s", "hi"])
    );
    assert_eq!(result["gates"][0]["gate"], "valid_definition");
    assert!(previewed.stderr.is_empty());

    // Human mode renders the invocation and says nothing ran.
    let rendered = run(
        &["preview", "base-command", "--param", "word=hi"],
        b"",
        &host,
    );
    assert_eq!(rendered.code, 0, "{}", rendered.stderr_text());
    let text = rendered.stdout_text();
    assert!(text.contains("executable: /usr/bin/printf"), "{text}");
    assert!(text.contains("argv: /usr/bin/printf %s hi"), "{text}");
    assert!(text.contains("  OC_WORD (param)\n"), "{text}");
    assert!(text.contains("nothing was run"), "{text}");

    // The inputs are converted and refused exactly as for `run`: an undeclared name locally, a
    // sensitive value in the argument list locally, a missing input by the runtime.
    let unknown = run(
        &["--json", "preview", "base-command", "--param", "nope=1"],
        b"",
        &host,
    );
    assert_eq!(unknown.code, 3);
    assert_eq!(unknown.document().error.unwrap().code, "unknown_input");
    let sensitive = run(
        &[
            "--json",
            "preview",
            "needs-word",
            "--param",
            "word=fake-value",
        ],
        b"",
        &host,
    );
    assert_eq!(
        sensitive.document().error.unwrap().code,
        "sensitive_input_in_argv"
    );
    let missing = run(&["--json", "preview", "needs-word"], b"", &host);
    assert_eq!(missing.code, 3);
    let error = missing.document().error.unwrap();
    assert_eq!(error.code, "missing_input");
    assert_eq!(error.field.as_deref(), Some("/params/inputs/word"));

    // A sensitive value given the right way is masked everywhere in the preview, and an
    // unapproved command's admission gate says so without refusing the preview.
    let masked = run(
        &["--json", "preview", "needs-word", "--inputs-json", "-"],
        br#"{"word": "fake-value"}"#,
        &host,
    );
    assert_eq!(masked.code, 0, "{}", masked.stdout_text());
    assert!(!masked.stdout_text().contains("fake-value"));
    let result = masked.document().result.unwrap();
    assert_eq!(
        result["inputs"]["word"],
        json!({"masked": true, "param": "word"})
    );
    assert_eq!(result["gates"][2]["status"], "fail");
    assert_eq!(result["gates"][2]["code"], "not_approved");
    let rendered = run(
        &["preview", "needs-word", "--inputs-json", "-"],
        br#"{"word": "fake-value"}"#,
        &host,
    );
    let text = rendered.stdout_text();
    assert!(!text.contains("fake-value"), "{text}");
    assert!(text.contains("argv: /usr/bin/printf %s <word>"), "{text}");
    assert!(text.contains("  admission: fail (not_approved)"), "{text}");
    fixture.stop();
}

#[test]
fn refusals_are_documents_with_the_registry_exit_and_nothing_is_sent_for_local_ones() {
    let mut fixture = Fixture::new();
    fixture.command(
        "base",
        &base_command(),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.command(
        "waits",
        &variant("0003", "confirm-command", "[\"/usr/bin/true\"]"),
        Some((Policy::Confirm, None)),
    );
    fixture.command(
        "waits-too",
        &variant("0005", "confirm-again", "[\"/usr/bin/true\"]"),
        Some((Policy::Confirm, None)),
    );
    fixture.command(
        "unapproved",
        &variant("0004", "unapproved-command", "[\"/usr/bin/true\"]"),
        None,
    );
    fixture.start();
    let host = fixture.host();

    let missing = run(&["--json", "run", "no-such-command"], b"", &host);
    assert_eq!(missing.code, 4);
    let document = missing.document();
    assert_eq!(document.error.unwrap().code, "command_not_found");
    assert!(document.request_id.is_none());

    let unknown = run(
        &["--json", "run", "base-command", "--param", "nope=1"],
        b"",
        &host,
    );
    assert_eq!(unknown.code, 3);
    let error = unknown.document().error.unwrap();
    assert_eq!(error.code, "unknown_input");
    assert_eq!(error.field.as_deref(), Some("/params/inputs/nope"));

    let stale = run(
        &[
            "--json",
            "run",
            "base-command",
            "--expect-schema-digest",
            "sha256:0000",
        ],
        b"",
        &host,
    );
    assert_eq!(stale.code, 5);
    assert_eq!(stale.document().error.unwrap().code, "stale_schema");

    let twice = run(
        &[
            "--json",
            "run",
            "base-command",
            "--param",
            "word=a",
            "--param",
            "word=b",
        ],
        b"",
        &host,
    );
    assert_eq!(twice.code, 2);
    assert_eq!(twice.document().error.unwrap().code, "usage_error");

    let not_object = run(
        &["--json", "run", "base-command", "--inputs-json", "-"],
        b"[1]",
        &host,
    );
    assert_eq!(not_object.code, 2);

    // A run that needs a confirmation waits for the person: exit 7, and the next step says so.
    let awaiting = run(
        &["--json", "run", "confirm-command", "--request-id", "c-1"],
        b"",
        &host,
    );
    let document = awaiting.document();
    assert_eq!(awaiting.code, 7, "{document:?}");
    assert!(document.ok);
    assert_eq!(document.state.as_deref(), Some("awaiting_confirmation"));
    assert_eq!(document.next_step.unwrap().action, "wait_for_person");
    assert!(document.run_id.is_some());
    let human = run(&["run", "confirm-again"], b"", &host);
    assert_eq!(human.code, 7, "{}", human.stderr_text());
    assert!(human.stdout_text().contains("awaiting_confirmation"));
    assert!(human.stderr_text().contains("next step"));

    // A refusal at a gate is recorded as a rejected run and names it.
    let unapproved = run(
        &["--json", "run", "unapproved-command", "--request-id", "u-1"],
        b"",
        &host,
    );
    let document = unapproved.document();
    assert_eq!(unapproved.code, 6, "{document:?}");
    let error = document.error.unwrap();
    assert_eq!(error.code, "not_approved");
    assert_eq!(
        document.run_id,
        error.details["run_id"].as_str().map(str::to_owned)
    );
    assert_eq!(document.request_id.as_deref(), Some("u-1"));
    let rejected = run(
        &["--json", "run", "status", document.run_id.as_ref().unwrap()],
        b"",
        &host,
    );
    assert_eq!(rejected.code, 0);
    assert_eq!(rejected.document().state.as_deref(), Some("rejected"));

    let no_run = run(
        &["--json", "run", "status", "run_00000000000000000000000000"],
        b"",
        &host,
    );
    assert_eq!(no_run.code, 4);
    assert_eq!(no_run.document().error.unwrap().code, "run_not_found");

    // A principal without a credential file, and a caller inside a run.
    let nobody = cli(
        &["--json", "run", "base-command", "--client", "nobody"],
        b"",
        &Environment::default(),
        &host,
    );
    assert_eq!(nobody.code, 6);
    let error = nobody.document().error.unwrap();
    assert_eq!(error.code, "client_not_enrolled");
    assert_eq!(error.details["reason"], "no_credential");
    let nested = cli(
        &["--json", "run", "base-command"],
        b"",
        &Environment {
            client: Some("local".to_owned()),
            run_context: Some("run_01j8x4a0b2c4d6e8f0g2h4j6k8".to_owned()),
        },
        &host,
    );
    assert_eq!(nested.code, 6);
    let error = nested.document().error.unwrap();
    assert_eq!(error.code, "nested_runs_unsupported");
    assert_eq!(error.details["signal"], "run_context");

    // `--client` wins over the environment, and the environment over the default.
    let env_client = cli(
        &["--json", "run", "status", "run_00000000000000000000000000"],
        b"",
        &Environment {
            client: Some("local".to_owned()),
            run_context: None,
        },
        &host,
    );
    assert_eq!(env_client.document().error.unwrap().code, "run_not_found");
    let default_client = cli(
        &["--json", "run", "status", "run_00000000000000000000000000"],
        b"",
        &Environment::default(),
        &host,
    );
    assert_eq!(
        default_client.document().error.unwrap().code,
        "client_not_enrolled"
    );

    // After the runtime stops, the socket is gone.
    fixture.stop();
    let gone = run(&["--json", "run", "base-command"], b"", &host);
    assert_eq!(gone.code, 8);
    let error = gone.document().error.unwrap();
    assert_eq!(error.code, "runtime_unavailable");
    assert_eq!(error.details["reason"], "socket_missing");
    assert_eq!(error.next_step.unwrap().action, "open_app");
}

#[test]
fn an_unreachable_runtime_is_reported_with_its_reason() {
    let fixture = Fixture::new();
    let host = fixture.host();
    let missing = run(&["--json", "run", "status", "run_x"], b"", &host);
    assert_eq!(missing.code, 8);
    let document = missing.document();
    assert_eq!(document.command, "run status");
    assert_eq!(document.error.unwrap().details["reason"], "socket_missing");

    let socket = overcoil_cli::client::protocol_socket(&fixture.support);
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    std::fs::write(&socket, b"").unwrap();
    let untrusted = run(&["--json", "run", "status", "run_x"], b"", &host);
    assert_eq!(untrusted.code, 8);
    assert_eq!(
        untrusted.document().error.unwrap().details["reason"],
        "socket_untrusted"
    );

    let human = run(&["run", "status", "run_x"], b"", &host);
    assert_eq!(human.code, 8);
    assert!(human.stdout.is_empty());
    assert!(human.stderr_text().contains("runtime_unavailable"));

    let unresolved = cli(
        &["--json", "run", "status", "run_x"],
        b"",
        &local(),
        &support::no_host(),
    );
    assert_eq!(unresolved.code, 1);
    assert_eq!(unresolved.document().error.unwrap().code, "internal_error");
    let _ = Value::Null;
}

/// `overcoil serve` as a subprocess on the fixture's support directory: it serves the socket,
/// refuses a second runtime with `runtime_already_running`, and exits 0 on an interrupt. Off
/// macOS there is no keychain, so the chain the fixture signed cannot be verified: the runtime
/// serves in lockdown with `key_unreadable`, says so, and registers nothing.
#[test]
fn serve_runs_the_runtime_in_the_foreground_and_stops_on_an_interrupt() {
    use std::process::{Command, Stdio};

    let fixture = Fixture::new();
    fixture.command(
        "base",
        &base_command(),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    let serve = |stderr: Stdio| {
        Command::new(env!("CARGO_BIN_EXE_overcoil"))
            .arg("serve")
            .arg("--support")
            .arg(&fixture.support)
            .arg("--root")
            .arg(format!("fixtures={}", fixture.root.display()))
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .spawn()
            .unwrap()
    };
    let socket = overcoil_cli::client::protocol_socket(&fixture.support);

    // A cargo-built binary is ad-hoc signed, and an ad-hoc runtime carries no team, so on
    // macOS it refuses to serve before binding anything. The foreground path runs on the
    // other platforms, where every peer is refused instead.
    #[cfg(target_os = "macos")]
    {
        let refused = serve(Stdio::piped()).wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(
            refused.status.code(),
            overcoil_cli::registry::exit_code("runtime_start_failed"),
            "{stderr}"
        );
        assert!(stderr.contains("runtime_start_failed"), "{stderr}");
        assert!(stderr.contains("team identifier"), "{stderr}");
        assert!(refused.stdout.is_empty(), "serve writes nothing to stdout");
        assert!(!socket.exists(), "nothing was bound");
    }
    #[cfg(not(target_os = "macos"))]
    {
        let first = serve(Stdio::piped());
        let started = Instant::now();
        // It binds the socket before restart recovery finishes, and says `starting` until then.
        while !(socket.exists() && support::runtime::says_ready(&socket)) {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the runtime binds its socket and is ready"
            );
            std::thread::sleep(Duration::from_millis(50));
        }

        // In lockdown the built-in principal is not enrolled, so no credential is written and the
        // CLI has nothing to authenticate with.
        assert!(
            !fixture.support.join("clients").join("local.json").exists(),
            "nothing is enrolled in lockdown"
        );

        let second = serve(Stdio::piped()).wait_with_output().unwrap();
        assert_eq!(second.status.code(), Some(5), "runtime_already_running");
        assert!(String::from_utf8_lossy(&second.stderr).contains("runtime_already_running"));
        assert!(second.stdout.is_empty(), "serve writes nothing to stdout");

        let interrupt = Command::new("kill")
            .arg("-INT")
            .arg(first.id().to_string())
            .status()
            .unwrap();
        assert!(interrupt.success());
        let output = first.wait_with_output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("serving"), "{stderr}");
        assert!(
            stderr.contains("integrity lockdown (key_unreadable)"),
            "{stderr}"
        );
        assert!(!socket.exists(), "the socket is removed at shutdown");
    }
}

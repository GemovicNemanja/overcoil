//! `export raycast` and `export status` against a runtime in this process, as the built-in
//! `local` principal: the export writes the shims into the fixture's own support directory,
//! replays on a repeated request ID, reports each shim, and exits with the registry's code when
//! the runtime refuses. Nothing touches Raycast: a shim runs only against a stand-in for the
//! tool that records its arguments, and the CLI then runs with those arguments in this process,
//! as an enrolled Raycast client.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::{Arc, Mutex};

use overcoil_cli::{Environment, Host};
use overcoil_fixtures::Manifest;
use overcoil_protocol::decisions::{DecisionChallengeParams, EnrollmentDecision};
use overcoil_protocol::ops::Capability;
use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceAssertion, PresenceMethod};
use overcoil_runtime::notifications::{Notice, Notifier};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::mcp::{app, pending};
use support::runtime::{AcceptingVerifier, Fixture};
use support::{Captured, Temp, cli, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn run(args: &[&str], host: &Host) -> Captured {
        let local = Environment {
            client: Some("local".to_owned()),
            run_context: None,
        };
        cli(args, b"", &local, host)
    }

    /// The file with `buttons: [raycast]`, so the export holds it and a Raycast client reaches it.
    pub fn on_raycast(bytes: &[u8]) -> Vec<u8> {
        overcoil_format::set_member(bytes, "buttons", &json!(["raycast"])).unwrap()
    }

    pub fn command_file(name: &str) -> Vec<u8> {
        Manifest::load("export", "shims")
            .unwrap()
            .file(&format!("files/{name}.md"))
            .unwrap()
    }

    /// The arguments the command's shim passes the tool: the shim runs against a stand-in that
    /// writes them to a file, one per line.
    pub fn shim_arguments(bytes: &[u8], raycast: &[&str], temp: &Temp) -> Vec<String> {
        let document = overcoil_format::parse_document(bytes).document.unwrap();
        let tool = temp.path("overcoil");
        let seen = temp.path("argv.txt");
        overcoil_fixtures::executable::write(
            &tool,
            &format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n", seen.display()),
            0o755,
        )
        .unwrap();
        let generated =
            overcoil_integrations::export::shim(&document, &tool.to_string_lossy()).unwrap();
        let script = temp.write(&generated.file_name, &generated.bytes);
        let ran = std::process::Command::new("/bin/sh")
            .arg(&script)
            .args(raycast)
            .env_clear()
            .output()
            .unwrap();
        assert!(ran.status.success());
        std::fs::read_to_string(&seen)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// What the command's shim says when the tool writes `stdout` and exits with `code`: the
    /// shim runs against a stand-in that replays them.
    pub fn shim_says(bytes: &[u8], stdout: &[u8], code: i32, temp: &Temp) -> String {
        let document = overcoil_format::parse_document(bytes).document.unwrap();
        let replayed = temp.write("replayed.json", stdout);
        let tool = temp.path("overcoil-replays");
        overcoil_fixtures::executable::write(
            &tool,
            &format!("#!/bin/sh\ncat '{}'\nexit {code}\n", replayed.display()),
            0o755,
        )
        .unwrap();
        let generated =
            overcoil_integrations::export::shim(&document, &tool.to_string_lossy()).unwrap();
        let script = temp.write(
            &format!("replaying-{}", generated.file_name),
            &generated.bytes,
        );
        let ran = std::process::Command::new("/bin/sh")
            .arg(&script)
            .env_clear()
            .output()
            .unwrap();
        assert_eq!(ran.status.code(), Some(code));
        String::from_utf8(ran.stdout).unwrap()
    }

    /// Enrolls a client named `raycast` of kind `raycast`, as a Raycast shim's credential is
    /// enrolled: the CLI asks, and the person approves the kind's capabilities in the app.
    pub fn enroll_raycast(fixture: &Fixture, host: &Host) {
        let asked = run(
            &[
                "--json", "client", "enroll", "--name", "raycast", "--kind", "raycast",
            ],
            host,
        );
        assert_eq!(asked.code, 7, "{}", asked.stdout_text());
        let (enrollment_id, _) = pending(fixture, "raycast");
        let mut app = app(fixture);
        let decision = EnrollmentDecision {
            enrollment_id,
            name: "raycast".to_owned(),
            capabilities: vec![
                Capability::CatalogueRead,
                Capability::RunsRequest,
                Capability::RunsObserveOwn,
                Capability::RunsCancelOwn,
                Capability::AppOpen,
            ],
            writable_roots: Vec::new(),
            grants: Vec::new(),
        };
        let issued = app
            .challenge_for(&DecisionChallengeParams::enroll_client(decision.clone()))
            .unwrap();
        let assertion = PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: issued.challenge.challenge,
            decision_fingerprint: issued.challenge.decision_fingerprint,
            method: PresenceMethod::Biometry,
            authenticated_at: issued.challenge.issued_at,
        };
        app.enroll_client(&decision, Some(assertion)).unwrap();
    }

    /// The notifier substituted behind the platform interface: it posts nothing and records
    /// each item the runtime asks it to open the app at, opening nothing.
    #[derive(Default)]
    pub struct Opening {
        pub opened: Mutex<Vec<String>>,
    }

    impl Notifier for Opening {
        fn post(&self, _notice: &Notice) {}

        fn open(&self, item: &str) -> bool {
            self.opened.lock().unwrap().push(item.to_owned());
            true
        }
    }
}

use helpers::*;

/// The Stream Deck plugin's own requests: it asks to connect with `client enroll --kind
/// stream_deck`, the person approves its kind's set, and then `key record` records a command its
/// key names, as given, and its `list` reaches only the commands on its button. Another client
/// can't record, and an argument that isn't a command ID is a usage error.
#[test]
fn the_stream_deck_plugin_connects_and_records_its_keys() {
    let hello_id = "3f9c2a71-5b6e-4d08-9a1c-7e2f4b8d6c05";
    let mut fixture = Fixture::new();
    fixture.command("hello", &command_file("hello"), None);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();
    let host = fixture.host();
    let deck = |words: &[&str]| {
        let mut args = vec!["--json", "--schema", "1", "--client", "stream-deck"];
        args.extend_from_slice(words);
        run(&args, &host)
    };

    let asked = deck(&[
        "client",
        "enroll",
        "--kind",
        "stream_deck",
        "--name",
        "stream-deck",
    ]);
    assert_eq!(asked.code, 7, "{}", asked.stdout_text());
    let (enrollment_id, _) = pending(&fixture, "stream-deck");
    let mut app = app(&fixture);
    let decision = EnrollmentDecision {
        enrollment_id,
        name: "stream-deck".to_owned(),
        capabilities: overcoil_protocol::capabilities::proposed(
            overcoil_protocol::ops::ClientKind::StreamDeck,
        )
        .unwrap(),
        writable_roots: Vec::new(),
        grants: Vec::new(),
    };
    let issued = app
        .challenge_for(&DecisionChallengeParams::enroll_client(decision.clone()))
        .unwrap();
    let assertion = PresenceAssertion {
        presence_assertion: PRESENCE_ASSERTION_VERSION,
        challenge: issued.challenge.challenge,
        decision_fingerprint: issued.challenge.decision_fingerprint,
        method: PresenceMethod::Biometry,
        authenticated_at: issued.challenge.issued_at,
    };
    app.enroll_client(&decision, Some(assertion)).unwrap();

    let recorded = deck(&["key", "record", hello_id]);
    assert_eq!(recorded.code, 0, "{}", recorded.stdout_text());
    let document = recorded.document();
    assert_eq!(document.command, "key record");
    assert_eq!(document.result, Some(serde_json::Map::new()));
    // hello's file lists no button, so the plugin's list leaves it out.
    let listed = deck(&["list"]).document();
    assert_eq!(Value::Object(listed.result.unwrap())["items"], json!([]));

    let denied = run(&["--json", "key", "record", hello_id], &host).document();
    assert_eq!(denied.error.unwrap().code, "capability_denied");
    for words in [&["key", "record", "hello"][..], &["key", "record"][..]] {
        assert_eq!(deck(words).code, 2, "{words:?}");
    }
}

/// The runtime exports a command whose file lists `raycast` on its own; `export raycast` names
/// no command and brings the folder in step with the files at once.
#[test]
fn export_raycast_follows_the_files_and_export_status_reports_them() {
    let mut fixture = Fixture::new();
    fixture.command("hello", &on_raycast(&command_file("hello")), None);
    fixture.command("archive-logs", &command_file("archive-logs"), None);
    fixture.start();
    let host = fixture.host();
    let folder = fixture.support.join("exports").join("raycast");

    let exported = run(
        &["--json", "export", "raycast", "--request-id", "e-1"],
        &host,
    );
    assert_eq!(exported.code, 0, "{}", exported.stdout_text());
    let document = exported.document();
    assert_eq!(document.command, "export raycast");
    let result = Value::Object(document.result.unwrap());
    assert_eq!(result["folder"], json!(folder.to_string_lossy()));
    // The start already wrote the one command on Raycast, so nothing is written now.
    assert_eq!(result["written"], json!([]));
    let path = result["unchanged"][0]["path"].as_str().unwrap().to_owned();
    assert_eq!(result["unchanged"].as_array().unwrap().len(), 1);
    assert!(path.starts_with("overcoil-hello-"), "{path}");
    assert!(folder.join(&path).is_file());

    let again = run(
        &["--json", "export", "raycast", "--request-id", "e-1"],
        &host,
    )
    .document();
    assert_eq!(again.deduplicated, Some(true));

    let status = run(&["--json", "export", "status"], &host).document();
    let status = Value::Object(status.result.unwrap());
    assert_eq!(status["items"][0]["path"], json!(path));
    assert_eq!(status["items"][0]["state"], "current");

    // Human mode names the folder and the shim.
    let human = run(&["export", "status"], &host).stdout_text();
    assert!(human.contains(&format!("current\t{path}")), "{human}");

    // A command named is a usage error, and so is the earlier `--none`; nothing changes.
    for words in [
        &["--json", "export", "raycast", "hello"][..],
        &["--json", "export", "raycast", "--none"][..],
    ] {
        assert_eq!(run(words, &host).code, 2, "{words:?}");
    }
    assert!(folder.join(&path).is_file());
}

/// The arguments an exported shim passes are a command line the tool accepts: as an enrolled
/// Raycast client, a run that needs the person's confirmation is requested and waits for them,
/// exit 7, which the shim reads as waiting for confirmation, and `--open` asks the runtime to
/// bring the app forward at the run.
#[test]
fn the_arguments_an_exported_shim_passes_request_the_run_and_open_the_app_at_it() {
    // A Raycast client reaches only a command whose file lists `raycast`.
    let bytes = on_raycast(&command_file("hello"));
    let opening = Arc::new(Opening::default());
    let mut fixture = Fixture::new();
    fixture.command("hello", &bytes, Some((Policy::Confirm, None)));
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.notifier = opening.clone();
    fixture.start();
    let host = fixture.host();
    enroll_raycast(&fixture, &host);

    let arguments = shim_arguments(&bytes, &[], &fixture.temp);
    assert!(arguments.iter().any(|argument| argument == "--open"));
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let requested = cli(&arguments, b"", &Environment::default(), &host);
    let document = requested.document();
    assert_eq!(
        requested.code,
        7,
        "{document:?} {}",
        requested.stderr_text()
    );
    assert_eq!(document.command, "run");
    assert_eq!(document.state.as_deref(), Some("awaiting_confirmation"));
    let run_id = document.run_id.unwrap();
    assert_eq!(*opening.opened.lock().unwrap(), [run_id]);
    assert!(requested.stderr.is_empty(), "{}", requested.stderr_text());
    fixture.stop();
}

/// A Raycast run of a command that isn't approved is refused with exit 6, and the shim, reading
/// the tool's own document, says in one short line that it needs the person's approval.
#[test]
fn a_shim_names_why_the_tool_refused_the_run() {
    let bytes = on_raycast(&command_file("hello"));
    let mut fixture = Fixture::new();
    fixture.command("hello", &bytes, None);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();
    let host = fixture.host();
    enroll_raycast(&fixture, &host);

    let arguments = shim_arguments(&bytes, &[], &fixture.temp);
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let refused = cli(&arguments, b"", &Environment::default(), &host);
    let document = refused.document();
    assert_eq!(refused.code, 6, "{document:?} {}", refused.stderr_text());
    assert_eq!(
        document.error.as_ref().map(|error| error.code.as_str()),
        Some("not_approved")
    );
    assert_eq!(
        shim_says(&bytes, &refused.stdout, refused.code, &fixture.temp),
        "Needs your approval in Overcoil.\n"
    );
    fixture.stop();
}

/// `--open` opens the app only at a run that waits for the person, and a runtime that can't open
/// the app, such as `overcoil serve`, leaves the run's document and exit code as they are and
/// says so on stderr.
#[test]
fn open_asks_only_for_a_waiting_run_and_never_changes_the_runs_outcome() {
    let opening = Arc::new(Opening::default());
    let mut fixture = Fixture::new();
    fixture.command(
        "done",
        &variant("0002", "done-command", "[\"/usr/bin/true\"]"),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.notifier = opening.clone();
    fixture.start();
    let host = fixture.host();
    let started = run(&["--json", "run", "done-command", "--open"], &host);
    assert_eq!(started.code, 0, "{}", started.stdout_text());
    assert_ne!(
        started.document().state.as_deref(),
        Some("awaiting_confirmation")
    );
    assert!(opening.opened.lock().unwrap().is_empty());
    fixture.stop();

    let bytes = command_file("hello");
    let mut fixture = Fixture::new();
    fixture.command("hello", &bytes, Some((Policy::Confirm, None)));
    fixture.start();
    let host = fixture.host();
    let waiting = run(&["--json", "run", "hello", "--open"], &host);
    let document = waiting.document();
    assert_eq!(waiting.code, 7, "{document:?}");
    assert!(document.ok);
    assert_eq!(document.state.as_deref(), Some("awaiting_confirmation"));
    let stderr = waiting.stderr_text();
    assert!(stderr.contains("app_unavailable"), "{stderr}");
    assert!(stderr.contains("Open Overcoil"), "{stderr}");
    fixture.stop();
}

/// A flow whose step waits for the person, and which takes a `json` input, on the Raycast
/// button. Its one step runs `say`, a fixture command the flow pins.
fn waiting_flow(say_id: &str) -> String {
    format!(
        "---\novercoil: 2\nid: \"{WAITING_FLOW}\"\nname: answer-feedback\ntitle: Answer feedback\n\
         risk: low\ntimeout_seconds: 60\nbuttons: [raycast]\nparams:\n  - name: channels\n    type: json\n\
         \x20   schema: {{type: array, maxItems: 8, items: {{type: string, maxLength: 80}}}}\n---\n\n# Answer feedback\n\n\
         Waits for the person, then answers.\n\n## Run\n\n```flow\nsteps:\n\
         \x20 - id: reply\n    command: {{id: \"{say_id}\"}}\n    inputs: {{word: hi}}\n\
         \x20   person: wait\n    wait_seconds: 600\n```\n"
    )
}

const WAITING_FLOW: &str = "7d8e9f0a-1b2c-4d3e-8f4a-5b6c7d8e9f0a";

/// A flow's shim passes the `json` text the person typed and `--show`: as an enrolled Raycast
/// client the flow's run is requested with that value, exit 0, which the shim reads as started,
/// and the runtime is asked to bring the app forward at the flow's run although it waits for
/// no confirmation. A runtime that can't open the app leaves the run's document and exit code as
/// they are and says so on stderr.
#[test]
fn a_flow_shims_arguments_request_the_flow_and_show_the_app_at_its_run() {
    let say = variant(
        "0001",
        "say",
        "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
    );
    let say_id = overcoil_format::parse(&say).command.unwrap().frontmatter.id;
    let flow = waiting_flow(&say_id);
    let opening = Arc::new(Opening::default());
    let mut fixture = Fixture::new();
    fixture.command(
        "say",
        &say,
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.flow("answer-feedback", flow.as_bytes(), &[("reply", &say[..])]);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.notifier = opening.clone();
    fixture.start();
    let host = fixture.host();
    enroll_raycast(&fixture, &host);

    let arguments = shim_arguments(
        flow.as_bytes(),
        &["[\"general\", \"it's ok\"]"],
        &fixture.temp,
    );
    assert!(arguments.iter().any(|argument| argument == "--show"));
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let requested = cli(&arguments, b"", &Environment::default(), &host);
    let document = requested.document();
    assert_eq!(
        requested.code,
        0,
        "{document:?} {}",
        requested.stderr_text()
    );
    assert_eq!(document.command, "run");
    let run_id = document.run_id.unwrap();
    assert_eq!(
        *opening.opened.lock().unwrap(),
        std::slice::from_ref(&run_id)
    );
    assert!(requested.stderr.is_empty(), "{}", requested.stderr_text());
    let status = run(&["--json", "run", "status", &run_id], &host).document();
    let record = &status.result.unwrap()["run"];
    assert_eq!(record["command"]["id"], WAITING_FLOW);
    assert_eq!(
        record["inputs"],
        json!({"channels": ["general", "it's ok"]})
    );
    fixture.stop();

    let mut fixture = Fixture::new();
    fixture.command(
        "say",
        &say,
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.flow("answer-feedback", flow.as_bytes(), &[("reply", &say[..])]);
    fixture.start();
    let host = fixture.host();
    let shown = run(
        &[
            "--json",
            "run",
            "answer-feedback",
            "--param",
            "channels=[]",
            "--show",
        ],
        &host,
    );
    let document = shown.document();
    assert_eq!(shown.code, 0, "{document:?}");
    assert!(document.ok);
    let stderr = shown.stderr_text();
    assert!(stderr.contains("app_unavailable"), "{stderr}");
    assert!(stderr.contains("Open Overcoil to see it."), "{stderr}");
    fixture.stop();
}

/// A flow run refused at a gate is still recorded, in state `rejected`, and `--show` opens the
/// app at it so the person sees why; the document and exit code stay the refusal's.
#[test]
fn show_opens_the_app_at_a_flow_run_refused_at_a_gate() {
    let say = variant(
        "0001",
        "say",
        "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
    );
    let say_id = overcoil_format::parse(&say).command.unwrap().frontmatter.id;
    let flow = waiting_flow(&say_id);
    let opening = Arc::new(Opening::default());
    let mut fixture = Fixture::new();
    fixture.command(
        "say",
        &say,
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.command("answer-feedback", flow.as_bytes(), None);
    fixture.notifier = opening.clone();
    fixture.start();
    let host = fixture.host();
    let refused = run(
        &[
            "--json",
            "run",
            "answer-feedback",
            "--param",
            "channels=[]",
            "--show",
        ],
        &host,
    );
    let document = refused.document();
    assert_eq!(refused.code, 6, "{document:?} {}", refused.stderr_text());
    assert!(!document.ok);
    let run_id = document.run_id.unwrap();
    assert_eq!(
        *opening.opened.lock().unwrap(),
        std::slice::from_ref(&run_id)
    );
    assert!(refused.stderr.is_empty(), "{}", refused.stderr_text());
    let status = run(&["--json", "run", "status", &run_id], &host).document();
    assert_eq!(status.state.as_deref(), Some("rejected"));
    fixture.stop();
}

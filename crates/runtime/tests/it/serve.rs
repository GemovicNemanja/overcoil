//! The runtime on a real socket: singleton startup, sessions, the catalogue, a run through the
//! gates and the dispatch boundary, the built environment, and read-back of status and output.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use overcoil_protocol::frame;
use overcoil_runtime::doctor::StartedBy;
use overcoil_runtime::serve::{self, RootConfig, StartError, StartReason, is_root_name, start};
use overcoil_runtime::support::Paths;
use overcoil_runtime::{error, platform, support as runtime_support};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::{Payload, Policy};
use serde_json::{Value, json};
use support::{Client, Temp, base_command, exact_word, start_runtime, variant};

#[tokio::test]
async fn a_scoped_argv_run_captures_its_output_byte_for_byte() {
    let temp = Temp::new();
    let bytes = temp.write_command("base", &base_command());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            &bytes,
            Policy::AllowScoped,
            Some(exact_word("hello")),
        );
    }
    let running = start_runtime(&temp).await;
    let paths = Paths::under(&temp.support);
    assert_eq!(
        fs::metadata(&paths.protocol_socket)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(&paths.run_dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&paths.approval_socket)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let credential = temp.credential();
    assert_eq!(credential.name, "local");

    let mut client = Client::connect(&running.protocol_socket()).await;
    let hello = client.hello().await;
    assert!(hello.ok);
    let hello = hello.result.unwrap();
    assert_eq!(hello["selected_version"], 1);
    assert_eq!(hello["state"], "ready");
    assert_eq!(
        hello["operations"],
        json!([
            "session.authenticate",
            "client.enroll.begin",
            "client.enroll.status"
        ])
    );
    assert_eq!(hello["principal"], Value::Null);
    assert_eq!(hello["limits"]["max_frame_bytes"], frame::MAX_FRAME_BYTES);

    // Before authenticating, nothing but authentication and enrollment is served.
    let early = client.call("command.list", json!({}), None).await;
    assert_eq!(early.error.unwrap().code, "session_not_ready");

    let mut client = Client::connect(&running.protocol_socket()).await;
    let authenticated = client.authenticate(&credential).await;
    assert!(authenticated.ok, "{:?}", authenticated.error);
    let principal = &authenticated.result.unwrap()["principal"];
    assert_eq!(principal["name"], "local");
    assert!(
        principal["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "runs.request")
    );

    let status = client.call("runtime.status", json!({}), None).await;
    let status = status.result.unwrap();
    assert_eq!(status["integrity"], "verified");
    assert_eq!(status["lockdown"], Value::Null);
    assert_eq!(status.get("store_mode"), None);
    assert_eq!(status["runs"]["running_limit"], 4);
    assert_eq!(status["runtime_version"], "test");

    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    let items = listing["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["name"], "base-command");
    assert_eq!(items[0]["catalogue_state"], "valid");
    assert_eq!(items[0]["review_state"], "approved");
    assert_eq!(items[0]["effective_policy"], "allow_scoped");
    assert_eq!(
        items[0]["source"],
        json!({"root": "fixtures", "path": "base.md"})
    );
    assert_eq!(listing["next_cursor"], Value::Null);

    let shown = client
        .call(
            "command.show",
            json!({"command": "fixtures/base-command"}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(shown["authored"]["runner"], "argv");
    assert_eq!(shown["authored"]["params"][0]["name"], "word");
    assert_eq!(
        shown["changed_since_review"],
        json!({"behavior": false, "prose": false})
    );

    let requested = client
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {}, "expected_schema_digest": null}),
            Some("r-1"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    assert_eq!(requested.request_id.as_deref(), Some("r-1"));
    assert_eq!(requested.deduplicated, Some(false));
    let result = requested.result.unwrap();
    assert_eq!(result["state"], "queued");
    assert_eq!(result["confirmation_expires_at"], Value::Null);
    let run_id = result["run_id"].as_str().unwrap().to_owned();

    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert_eq!(run["process_outcome"]["exit_code"], 0);
    assert_eq!(
        run["process_outcome"]["stdout"],
        json!({"captured_bytes": 5, "total_bytes": 5, "truncated": false})
    );
    assert_eq!(
        run["task_outcome"],
        json!({"status": null, "result_file": "missing"})
    );
    assert_eq!(run["inputs"], json!({"word": "hello"}));
    assert_eq!(run["request_id"], "r-1");
    assert_eq!(run["last_output_seq"], 1);
    assert!(run["started_at"].is_string());

    let output = client
        .call("run.output", json!({"run_id": run_id}), None)
        .await
        .result
        .unwrap();
    assert_eq!(
        output["chunks"],
        json!([{"kind": "data", "stream": "stdout", "seq": 1, "offset": 0, "length": 5, "encoding": "utf8", "data": "hello", "redacted": false}])
    );
    assert_eq!(output["next_seq"], 1);
    assert_eq!(output["complete"], true);

    // A replay reports the same run.
    let replay = client
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {}, "expected_schema_digest": null}),
            Some("r-1"),
        )
        .await;
    assert_eq!(replay.deduplicated, Some(true));
    assert_eq!(replay.result.unwrap()["run_id"], run_id);
    let conflict = client
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {"word": "other"}, "expected_schema_digest": null}),
            Some("r-1"),
        )
        .await;
    assert_eq!(conflict.error.unwrap().code, "request_id_conflict");

    // Outside the scope, and with no confirmation possible, the run waits for the person.
    let outside = client
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {"word": "other"}, "expected_schema_digest": null}),
            Some("r-2"),
        )
        .await;
    assert!(outside.ok, "{:?}", outside.error);
    let outside = outside.result.unwrap();
    assert_eq!(outside["state"], "awaiting_confirmation");
    assert!(outside["confirmation_expires_at"].is_string());
    let waiting = client
        .call("run.status", json!({"run_id": outside["run_id"]}), None)
        .await
        .result
        .unwrap();
    assert_eq!(waiting["run"]["state"], "awaiting_confirmation");

    // The list now shows the last run.
    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listing["items"][0]["last_run"]["run_id"], outside["run_id"]);

    running.stop().await;
    assert!(!paths.protocol_socket.exists());

    // A restart settles what was left: the waiting run is rejected, never replayed.
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let settled = client
        .call("run.status", json!({"run_id": outside["run_id"]}), None)
        .await
        .result
        .unwrap();
    assert_eq!(settled["run"]["state"], "rejected");
    assert_eq!(settled["run"]["rejection"]["code"], "confirmation_expired");
    running.stop().await;
}

#[tokio::test]
async fn the_run_environment_is_built_and_nothing_is_inherited() {
    let temp = Temp::new();
    let bytes = temp.write_command("env", &variant("0001", "show-env", "[\"/usr/bin/env\"]"));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "env.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    assert!(
        std::env::var_os("PATH").is_some(),
        "the test process has an environment to leak"
    );
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let requested = client
        .call(
            "run.request",
            json!({"command": "show-env", "inputs": {"word": "x"}, "expected_schema_digest": null}),
            Some("env-1"),
        )
        .await;
    let run_id = requested.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    let output = client
        .call("run.output", json!({"run_id": run_id}), None)
        .await
        .result
        .unwrap();
    let text: String = output["chunks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|chunk| chunk["data"].as_str().unwrap())
        .collect();
    let mut names: Vec<&str> = text
        .lines()
        .map(|line| line.split('=').next().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "HOME",
            "LANG",
            "LOGNAME",
            "OC_ARTIFACT_DIR",
            "OC_RESULT",
            "OC_RUN_ID",
            "OC_STATE_DIR",
            "OC_WORD",
            "PATH",
            "TMPDIR",
            "USER"
        ]
    );
    let user = platform::login_user().unwrap();
    let support = runtime_support::Paths::under(&temp.support);
    let expect = |name: &str, value: String| {
        assert!(
            text.lines().any(|line| line == format!("{name}={value}")),
            "{name} in {text}"
        );
    };
    expect("HOME", user.home.to_string_lossy().into_owned());
    expect("USER", user.name.clone());
    expect("PATH", "/usr/bin:/bin:/usr/sbin:/sbin".to_owned());
    expect("OC_RUN_ID", run_id.clone());
    expect("OC_WORD", "x".to_owned());
    expect(
        "TMPDIR",
        format!("{}/", support.run_dir_of(&run_id).join("tmp").display()),
    );
    expect(
        "OC_ARTIFACT_DIR",
        support
            .run_dir_of(&run_id)
            .join("artifacts")
            .display()
            .to_string(),
    );
    assert!(
        !support.run_dir_of(&run_id).exists(),
        "a run that kept no artifact keeps no directory, and its private temp directory goes"
    );
    running.stop().await;
}

#[tokio::test]
async fn refusals_are_recorded_and_the_bypass_exists_only_by_configuration() {
    let temp = Temp::new();
    let admitted = temp.write_command("base", &base_command());
    let unapproved = temp.write_command(
        "other",
        &variant("0002", "unapproved", "[\"/usr/bin/true\"]"),
    );
    let confirm = temp.write_command(
        "confirm",
        &variant(
            "0003",
            "needs-confirm",
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
        ),
    );
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            &admitted,
            Policy::AllowScoped,
            Some(exact_word("hello")),
        );
        temp.admit(&mut store, "confirm.md", &confirm, Policy::Confirm, None);
    }
    let _ = unapproved;
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;

    let refused = client
        .call(
            "run.request",
            json!({"command": "unapproved", "inputs": {}, "expected_schema_digest": null}),
            Some("u-1"),
        )
        .await;
    assert_eq!(refused.deduplicated, Some(false));
    let error = refused.error.unwrap();
    assert_eq!(error.code, "not_approved");
    assert_eq!(error.details["reason"], "never_approved");
    let run_id = error.details["run_id"].as_str().unwrap().to_owned();
    let recorded = client
        .call("run.status", json!({"run_id": run_id}), None)
        .await
        .result
        .unwrap();
    assert_eq!(recorded["run"]["state"], "rejected");
    assert_eq!(recorded["run"]["rejection"]["code"], "not_approved");
    let replay = client
        .call(
            "run.request",
            json!({"command": "unapproved", "inputs": {}, "expected_schema_digest": null}),
            Some("u-1"),
        )
        .await;
    assert_eq!(replay.deduplicated, Some(true));
    assert_eq!(replay.error.unwrap().details["run_id"], run_id);

    // Input failures record nothing and leave the request ID unused.
    let bad = client
        .call("run.request", json!({"command": "base-command", "inputs": {"word": 5}, "expected_schema_digest": null}), Some("u-2"))
        .await;
    let bad = bad.error.unwrap();
    assert_eq!(bad.code, "invalid_input");
    assert_eq!(bad.field.as_deref(), Some("/params/inputs/word"));
    assert_eq!(bad.details["constraint"], "type");
    assert!(bad.details.get("run_id").is_none());
    let unknown = client
        .call("run.request", json!({"command": "base-command", "inputs": {"nope": "x"}, "expected_schema_digest": null}), Some("u-2"))
        .await;
    assert_eq!(unknown.error.unwrap().code, "unknown_input");
    let stale = client
        .call("run.request", json!({"command": "base-command", "inputs": {}, "expected_schema_digest": "0".repeat(64)}), Some("u-3"))
        .await;
    assert_eq!(stale.error.unwrap().code, "stale_schema");
    let missing = client
        .call(
            "run.request",
            json!({"command": "no-such", "inputs": {}, "expected_schema_digest": null}),
            Some("u-4"),
        )
        .await;
    assert_eq!(missing.error.unwrap().code, "command_not_found");

    // An edit to prose after admission changes the file's revision and nothing the approval
    // covers, so the request still goes through.
    let text = String::from_utf8(admitted.clone()).unwrap();
    fs::write(
        temp.root.join("base.md"),
        text.replace("Prints one word.", "Prints one word, edited."),
    )
    .unwrap();
    let prose = client
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {}, "expected_schema_digest": null}),
            Some("u-5"),
        )
        .await;
    let prose = prose.result.unwrap();
    assert_eq!(prose["state"], "queued");
    let run = client.wait_for_run(prose["run_id"].as_str().unwrap()).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");

    // An edit to a behavior field is not approved any more.
    fs::write(
        temp.root.join("base.md"),
        text.replace("timeout_seconds: 10", "timeout_seconds: 11"),
    )
    .unwrap();
    let edited = client
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {}, "expected_schema_digest": null}),
            Some("u-6"),
        )
        .await;
    assert_eq!(
        edited.error.unwrap().details["reason"],
        "changed_since_approval"
    );
    fs::write(temp.root.join("base.md"), &admitted).unwrap();

    // A confirming policy waits for the person, and runs once the app confirms it.
    let waiting = client
        .call(
            "run.request",
            json!({"command": "needs-confirm", "inputs": {"word": "yes"}, "expected_schema_digest": null}),
            Some("c-1"),
        )
        .await;
    let waiting = waiting.result.unwrap();
    assert_eq!(waiting["state"], "awaiting_confirmation");
    let run_id = waiting["run_id"].as_str().unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let confirmed = app.confirm_pending(run_id).await;
    assert_eq!(confirmed.result.unwrap()["state"], "queued");
    let run = client.wait_for_run(run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    let output = client
        .call("run.output", json!({"run_id": run["run_id"]}), None)
        .await
        .result
        .unwrap();
    assert_eq!(output["chunks"][0]["data"], "yes");
    running.stop().await;
}

#[tokio::test]
async fn sessions_enforce_hello_first_proofs_and_the_envelope_rules() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let socket = running.protocol_socket();

    let mut client = Client::connect(&socket).await;
    let response = client.call("runtime.status", json!({}), None).await;
    assert_eq!(response.error.unwrap().code, "session_not_ready");
    assert!(
        client.next_object().await.is_none(),
        "the connection is closed"
    );

    let mut client = Client::connect(&socket).await;
    client.send_payload(b"[1, 2]").await;
    let response = client.next_response().await;
    assert_eq!(response.id, None);
    assert_eq!(response.error.unwrap().code, "invalid_frame");
    assert!(client.next_object().await.is_none());

    let mut client = Client::connect(&socket).await;
    client.hello().await;
    client
        .send_payload(br#"{"protocol":1,"type":"request","id":"9","op":"runtime.status","params":{},"priority":"high"}"#)
        .await;
    let response = client.next_response().await;
    assert_eq!(response.id.as_deref(), Some("9"));
    let error = response.error.unwrap();
    assert_eq!(error.code, "invalid_envelope");
    assert_eq!(error.field.as_deref(), Some("/priority"));
    let nested = client.call("session.hello", json!({"versions": [1], "client": {"kind": "cli", "name": null, "version": "0"}, "caller": {"run_context": null}}), None).await;
    assert_eq!(nested.error.unwrap().code, "session_not_ready");

    // Three bad proofs close the session.
    let credential = temp.credential();
    for attempt in 0..3 {
        let response = client
            .call("session.authenticate", json!({"principal_id": credential.principal_id, "proof": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}), None)
            .await;
        assert_eq!(
            response.error.unwrap().code,
            "authentication_failed",
            "attempt {attempt}"
        );
    }
    assert!(client.next_object().await.is_none());

    let mut client = Client::connect(&socket).await;
    client.hello().await;
    let response = client
        .call("session.authenticate", json!({"principal_id": "prn_00000000000000000000000000", "proof": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}), None)
        .await;
    let error = response.error.unwrap();
    assert_eq!(error.code, "client_not_enrolled");
    assert_eq!(error.details["reason"], "unknown_principal");

    let mut client = Client::connect(&socket).await;
    let response = client.call("session.hello", json!({"versions": [2, 1], "client": {"kind": "cli", "name": null, "version": "0"}, "caller": {"run_context": null}}), None).await;
    let error = response.error.unwrap();
    assert_eq!(error.code, "invalid_params");
    assert_eq!(error.field.as_deref(), Some("/params/versions"));

    let mut client = Client::connect(&socket).await;
    let response = client.call("session.hello", json!({"versions": [1], "client": {"kind": "cli", "name": null, "version": "0"}, "caller": {"run_context": "run_01j8x4a0b2c4d6e8f0g2h4j6k8"}}), None).await;
    let error = response.error.unwrap();
    assert_eq!(error.code, "nested_runs_unsupported");
    assert_eq!(error.details["signal"], "run_context");
    assert!(client.next_object().await.is_none());

    let mut client = Client::connect(&socket).await;
    client.authenticate(&credential).await;
    let again = client
        .call(
            "session.authenticate",
            json!({"principal_id": credential.principal_id, "proof": "x"}),
            None,
        )
        .await;
    assert_eq!(again.error.unwrap().code, "session_not_ready");
    let unknown = client.call("nothing.here", json!({}), None).await;
    assert_eq!(unknown.error.unwrap().code, "unknown_operation");
    let not_found = client
        .call(
            "run.status",
            json!({"run_id": "run_01j8x4a0b2c4d6e8f0g2h4j6k8"}),
            None,
        )
        .await;
    assert_eq!(not_found.error.unwrap().code, "run_not_found");
    let bad_params = client
        .call("command.show", json!({"command": "x", "extra": 1}), None)
        .await;
    let error = bad_params.error.unwrap();
    assert_eq!(error.code, "invalid_params");
    assert_eq!(error.field.as_deref(), Some("/params/extra"));
    let no_request_id = client
        .call(
            "run.request",
            json!({"command": "x", "inputs": {}, "expected_schema_digest": null}),
            None,
        )
        .await;
    assert_eq!(
        no_request_id.error.unwrap().field.as_deref(),
        Some("/request_id")
    );

    // Pipelined requests are answered once each, matched by ID.
    let a = client.request("runtime.status", json!({}), None).await;
    let b = client.request("command.list", json!({}), None).await;
    let first = client.next_response().await;
    let second = client.next_response().await;
    let mut ids = vec![first.id.unwrap(), second.id.unwrap()];
    ids.sort();
    let mut sent = vec![a, b];
    sent.sort();
    assert_eq!(ids, sent);
    running.stop().await;
}

#[tokio::test]
async fn a_second_runtime_is_refused_and_stale_sockets_are_recovered() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let second = start(temp.config()).await;
    assert!(
        matches!(second, Err(StartError::AlreadyRunning)),
        "{second:?}"
    );
    // launchd's child exits 0 so launchd leaves it stopped; any other start keeps the refusal's
    // exit code. The parentage is the seam `StartedBy::with_parent` reads.
    let refused = second.err().unwrap();
    assert_eq!(StartedBy::with_parent(1), StartedBy::Launchd);
    assert_eq!(serve::exit_code(&refused, StartedBy::with_parent(1)), 0);
    let foreground = StartedBy::with_parent(std::process::id());
    assert_eq!(foreground, StartedBy::Foreground);
    assert_eq!(
        Some(serve::exit_code(&refused, foreground)),
        error::exit_code("runtime_already_running")
    );
    assert_ne!(error::exit_code("runtime_already_running"), Some(0));
    // Only the lock held turns into 0: a runtime launchd started that can't start still fails.
    let failed = StartError::Failed {
        reason: StartReason::StoreCorrupt,
        detail: String::new(),
    };
    for started_by in [StartedBy::Launchd, StartedBy::Foreground] {
        assert_eq!(
            Some(serve::exit_code(&failed, started_by)),
            error::exit_code("runtime_start_failed")
        );
    }
    let paths = Paths::under(&temp.support);
    // Reading the lock file from the runtime's own process releases its record lock in the
    // kernel; the process-local registration still refuses a second start, and the runtime is
    // stopped right after.
    let lock: Value = serde_json::from_slice(&fs::read(&paths.lock).unwrap()).unwrap();
    assert_eq!(lock["pid"], std::process::id());
    assert_eq!(lock["protocol_versions"], json!([1]));
    running.stop().await;

    // A socket file nobody serves is stale: removed and replaced.
    {
        let listener = std::os::unix::net::UnixListener::bind(&paths.protocol_socket).unwrap();
        drop(listener);
    }
    assert!(paths.protocol_socket.exists());
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&paths.protocol_socket).await;
    assert!(client.hello().await.ok);
    running.stop().await;

    // A socket another process serves blocks the start.
    let listener = std::os::unix::net::UnixListener::bind(&paths.protocol_socket).unwrap();
    let blocked = start(temp.config()).await;
    assert!(
        matches!(
            blocked,
            Err(StartError::Failed {
                reason: StartReason::EndpointInUse,
                ..
            })
        ),
        "{blocked:?}"
    );
    drop(listener);
    fs::remove_file(&paths.protocol_socket).unwrap();

    // Anything that is not a socket is never removed.
    fs::write(&paths.protocol_socket, "not a socket").unwrap();
    let blocked = start(temp.config()).await;
    assert!(
        matches!(
            blocked,
            Err(StartError::Failed {
                reason: StartReason::EndpointPathBlocked,
                ..
            })
        ),
        "{blocked:?}"
    );
    assert_eq!(fs::read(&paths.protocol_socket).unwrap(), b"not a socket");
    fs::remove_file(&paths.protocol_socket).unwrap();

    // A root registered elsewhere is not silently re-pointed.
    let mut config = temp.config();
    config.roots[0].path = temp.support.clone();
    let mismatch = start(config).await;
    assert!(
        matches!(mismatch, Err(StartError::RootMismatch { .. })),
        "{mismatch:?}"
    );
}

#[test]
fn root_names_follow_the_schema_pattern() {
    let schema = overcoil_fixtures::spec_json("protocol/operations.schema.json").unwrap();
    let root_name = overcoil_fixtures::pointer(&schema, "/$defs/root_name").unwrap();
    assert_eq!(
        root_name,
        &json!({"type": "string", "minLength": 1, "maxLength": 128, "pattern": "^[^/]+$"})
    );
    for good in [
        "fixtures",
        "Team Notes",
        "a",
        "ops.d",
        &"\u{e9}".repeat(128),
    ] {
        assert!(is_root_name(good), "{good}");
    }
    for bad in ["", "/", "team/ops", "ops/", "/ops", &"a".repeat(129)] {
        assert!(!is_root_name(bad), "{bad}");
    }
}

#[tokio::test]
async fn a_root_name_holding_a_slash_is_never_registered() {
    let temp = Temp::new();
    let mut config = temp.config();
    config.roots.push(RootConfig {
        name: "team/ops".to_owned(),
        path: temp.root.clone(),
    });
    let refused = start(config).await;
    assert!(
        matches!(&refused, Err(StartError::InvalidRootName { name }) if name == "team/ops"),
        "{refused:?}"
    );

    // A refusal registers none of the roots named with it, and the runtime starts once the
    // name is gone.
    let registered = |temp: &Temp| -> Vec<String> {
        temp.open_store()
            .records()
            .unwrap()
            .into_iter()
            .filter_map(|record| match record.payload {
                Payload::RootRegistration(root) => Some(root.name),
                _ => None,
            })
            .collect()
    };
    assert!(registered(&temp).is_empty());
    let running = start_runtime(&temp).await;
    running.stop().await;
    assert_eq!(registered(&temp), vec!["fixtures".to_owned()]);
}

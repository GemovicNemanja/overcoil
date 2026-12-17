//! `repair.build` and `repair.get` over the real socket (`spec/protocol/operations.md`,
//! `spec/results/corrections.md`): a package quotes the run's command revision, its masked
//! inputs, its redacted output and the names of its environment, never a sensitive value; a
//! retry replays it and another use of the request ID conflicts; a principal reads only what its
//! capability allows, a `repair.read_shared` reader only once the person shared the package
//! through `decision.share_repair_package` on the approval endpoint, and a package retention
//! removed is `payload_expired`.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_protocol::credential::Credential;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::{Capability, ClientKind};
use overcoil_runtime::base64;
use overcoil_runtime::repair::RepairPackage;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::{ClientEnrollment, Payload, Policy};
use overcoil_store::runs::PrincipalRow;
use serde_json::{Map, Value, json};
use support::{Client, NOW_MS, Temp};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const FAKE: &str = "fake-sensitive-5e20b1";
    pub const AGENT: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7mb";
    pub const AGENT_KEY: [u8; 32] = [11; 32];
    pub const SCRIPT: &str = "printf 'out %s\\n' \"$0\"; printf 'err %s\\n' \"$0\" >&2; exit 3";

    /// A command declaring a sensitive input `token`, which it prints to both streams before
    /// failing.
    pub fn command() -> Vec<u8> {
        let argv =
            serde_json::to_string(&json!(["/bin/sh", "-c", SCRIPT, {"param": "token"}])).unwrap();
        format!(
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7900\"\nname: leaky\n\
             title: leaky\nrisk: low\ncwd: /tmp\ntimeout_seconds: 30\nparams:\n  - name: token\n    \
             type: text\n    sensitive: true\n---\n\n# leaky\n\nFails loudly.\n\n## Run\n\n\
             ```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// The command admitted to run without a confirmation, and an `mcp` agent that may read
    /// only packages shared with it.
    pub fn world() -> (Temp, Vec<u8>) {
        let temp = Temp::new();
        let bytes = command();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.write_command("leaky", &bytes);
        temp.admit(
            &mut store,
            "leaky.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        store
            .ensure_principal(&PrincipalRow {
                principal_id: AGENT.to_owned(),
                name: "agent".to_owned(),
                kind: ClientKind::Mcp,
                display_name: "Agent".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: AGENT_KEY,
                created_at: NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: vec![
                        Capability::CatalogueRead,
                        Capability::RunsObserveOwn,
                        Capability::RepairReadShared,
                    ],
                    client_kind: ClientKind::Mcp,
                    enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7mb".to_owned(),
                    name: "agent".to_owned(),
                    principal_id: AGENT.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
        (temp, bytes)
    }

    pub fn agent_credential() -> Credential {
        Credential {
            overcoil_credential: 1,
            principal_id: AGENT.to_owned(),
            name: "agent".to_owned(),
            key: base64::encode_url(&AGENT_KEY),
            enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7mb".to_owned(),
            created_at: "2026-03-02T09:04:00Z".to_owned(),
        }
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn error_of(response: &Response) -> (String, Option<String>, Value) {
        let error = response.error.as_ref().expect("an error");
        (
            error.code.clone(),
            error.field.clone(),
            serde_json::to_value(&error.details).unwrap(),
        )
    }

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap()
    }
}

use helpers::*;

#[tokio::test]
async fn a_package_quotes_the_run_and_never_a_sensitive_value() {
    let (temp, bytes) = world();
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    let local_id = ok(local.authenticate(&temp.credential()).await)["principal"]["principal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let requested = ok(local
        .call(
            "run.request",
            json!({"command": "leaky", "inputs": {"token": FAKE}, "expected_schema_digest": null}),
            Some("run-1"),
        )
        .await);
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    assert_eq!(local.wait_for_run(&run_id).await["state"], "failed");

    // Refusals before anything is recorded: an empty or long note, and an unknown run.
    let empty = local
        .call(
            "repair.build",
            json!({"run_id": run_id, "note": ""}),
            Some("r-0"),
        )
        .await;
    assert_eq!(error_of(&empty).0, "invalid_params");
    assert_eq!(error_of(&empty).1.as_deref(), Some("/params/note"));
    let long = local
        .call(
            "repair.build",
            json!({"run_id": run_id, "note": "x".repeat(16_385)}),
            Some("r-0"),
        )
        .await;
    let (code, field, details) = error_of(&long);
    assert_eq!(code, "too_large");
    assert_eq!(field.as_deref(), Some("/params/note"));
    assert_eq!(details, json!({"limit": 16384, "unit": "bytes"}));
    let unknown = local
        .call(
            "repair.build",
            json!({"run_id": "run_00000000000000000000000000", "note": null}),
            Some("r-0"),
        )
        .await;
    assert_eq!(error_of(&unknown).0, "run_not_found");

    let note = "Skip the production source when the API answers 403.";
    let response = local
        .call(
            "repair.build",
            json!({"run_id": run_id, "note": note}),
            Some("r-1"),
        )
        .await;
    assert_eq!(response.deduplicated, Some(false));
    let built = ok(response);
    let package_id = built["repair_package_id"].as_str().unwrap().to_owned();
    assert!(package_id.starts_with("rpk_"));
    assert_eq!(built["run_id"], json!(run_id));
    let revision = overcoil_format::full_file_revision(&bytes);
    assert_eq!(built["full_file_revision"], json!(revision));

    // The package is the results area's shape, and quotes the run's own records.
    let package: RepairPackage = serde_json::from_value(built["package"].clone()).unwrap();
    assert_eq!(package.overcoil_repair_package, 1);
    assert_eq!(package.command.name, "leaky");
    assert_eq!(package.command.full_file_revision, revision);
    assert_eq!(package.command.source.as_bytes(), bytes.as_slice());
    assert_eq!(package.note.as_deref(), Some(note));
    let run = package.run.as_ref().unwrap();
    assert_eq!(run.run_id, run_id);
    assert_eq!(run.process_outcome.as_ref().unwrap().exit_code, Some(3));
    assert!(run.output.stdout.starts_with("out "), "{:?}", run.output);
    assert!(run.output.stderr.starts_with("err "), "{:?}", run.output);
    assert!(!run.output.truncated);
    assert_eq!(run.result, None);
    let environment = &package.environment;
    assert_eq!(environment.overcoil_version, "test");
    assert!(!environment.macos_version.is_empty());
    assert_eq!(environment.cwd.as_deref(), Some("/tmp"));
    assert_eq!(environment.executable.as_deref(), Some("/bin/sh"));
    assert!(!environment.env_names.is_empty());
    let mut sorted = environment.env_names.clone();
    sorted.sort();
    assert_eq!(environment.env_names, sorted);
    assert!(environment.secret_slots.is_empty());

    // The sensitive input is masked, and its value is nowhere in the package.
    assert_eq!(built["package"]["run"]["inputs"]["token"]["masked"], true);
    assert!(!Value::Object(built.clone()).to_string().contains(FAKE));

    // A retry replays the package; the request ID with other parameters conflicts.
    let replay = local
        .call(
            "repair.build",
            json!({"run_id": run_id, "note": note}),
            Some("r-1"),
        )
        .await;
    assert_eq!(replay.deduplicated, Some(true));
    assert_eq!(ok(replay), built);
    let conflict = local
        .call(
            "repair.build",
            json!({"run_id": run_id, "note": null}),
            Some("r-1"),
        )
        .await;
    assert_eq!(error_of(&conflict).0, "request_id_conflict");

    // With repair.read_own, the package of a run it reads, without who built it or who it is
    // shared with; with repair.read_all, the app's, those too.
    let read = ok(local
        .call("repair.get", json!({"repair_package_id": package_id}), None)
        .await);
    assert_eq!(read["package"], built["package"]);
    assert_eq!(read["created_by"], Value::Null);
    assert_eq!(read["shared_with"], Value::Null);
    let mut app = Client::connect(&running.approval_socket()).await;
    ok(app.hello().await);
    let read = ok(app
        .call("repair.get", json!({"repair_package_id": package_id}), None)
        .await);
    assert_eq!(read["created_by"], json!(local_id));
    assert_eq!(read["shared_with"], json!([]));

    // With repair.read_shared, only a package shared with the principal, and without those
    // members; building one needs repair.build.
    let mut agent = Client::connect(&running.protocol_socket()).await;
    ok(agent.authenticate(&agent_credential()).await);
    let unshared = agent
        .call("repair.get", json!({"repair_package_id": package_id}), None)
        .await;
    let (code, _, details) = error_of(&unshared);
    assert_eq!(code, "not_found");
    assert_eq!(details["resource"], "repair_package");
    let denied = agent
        .call(
            "repair.build",
            json!({"run_id": run_id, "note": null}),
            Some("a-1"),
        )
        .await;
    assert_eq!(error_of(&denied).0, "capability_denied");

    // Only the person shares a package, on the approval endpoint: no principal reaches the
    // decision on the protocol endpoint, whatever its capabilities.
    let share = json!({"repair_package_id": package_id, "principal_id": AGENT});
    for client in [&mut local, &mut agent] {
        let refused = client
            .call("decision.share_repair_package", share.clone(), None)
            .await;
        assert_eq!(error_of(&refused).0, "approval_channel_required");
    }
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    // Refusals share nothing: an unknown package, the app or an unknown client, and a client
    // that can't read shared packages.
    let unknown_package = app
        .call(
            "decision.share_repair_package",
            json!({"repair_package_id": "rpk_00000000000000000000000000", "principal_id": AGENT}),
            None,
        )
        .await;
    let (code, field, details) = error_of(&unknown_package);
    assert_eq!(
        (code.as_str(), field.as_deref(), &details["resource"]),
        (
            "not_found",
            Some("/params/repair_package_id"),
            &json!("repair_package")
        )
    );
    for principal in [
        "prn_00000000000000000000000000",
        "prn_01j8x3n1b3c5d7e9f1g3h5j7zz",
    ] {
        let unknown_client = app
            .call(
                "decision.share_repair_package",
                json!({"repair_package_id": package_id, "principal_id": principal}),
                None,
            )
            .await;
        let (code, field, details) = error_of(&unknown_client);
        assert_eq!(
            (code.as_str(), field.as_deref(), &details["resource"]),
            ("not_found", Some("/params/principal_id"), &json!("client")),
            "{principal}"
        );
    }
    // A Stream Deck plugin reads no repair package.
    let deck = "prn_01j8x3n1b3c5d7e9f1g3h5j7dk";
    temp.open_store()
        .append(
            Payload::ClientEnrollment(ClientEnrollment {
                capabilities: vec![Capability::CatalogueRead],
                client_kind: ClientKind::StreamDeck,
                enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7dk".to_owned(),
                name: "stream-deck".to_owned(),
                principal_id: deck.to_owned(),
                writable_roots: Vec::new(),
            }),
            NOW_MS,
        )
        .unwrap();
    let unable = app
        .call(
            "decision.share_repair_package",
            json!({"repair_package_id": package_id, "principal_id": deck}),
            None,
        )
        .await;
    assert_eq!(error_of(&unable).0, "invalid_params");
    assert_eq!(error_of(&unable).1.as_deref(), Some("/params/principal_id"));
    assert_eq!(
        agent
            .call("repair.get", json!({"repair_package_id": package_id}), None)
            .await
            .error
            .unwrap()
            .code,
        "not_found"
    );
    let decided = ok(app
        .call("decision.share_repair_package", share.clone(), None)
        .await);
    assert_eq!(decided["repair_package_id"], json!(package_id));
    assert_eq!(decided["shared_with"], json!([AGENT]));
    assert!(decided.contains_key("recorded_at"));
    // Sharing again changes nothing.
    let again = ok(app
        .call("decision.share_repair_package", share.clone(), None)
        .await);
    assert_eq!(again["shared_with"], json!([AGENT]));
    let read = ok(app
        .call("repair.get", json!({"repair_package_id": package_id}), None)
        .await);
    assert_eq!(read["shared_with"], json!([AGENT]));
    let shared = ok(agent
        .call("repair.get", json!({"repair_package_id": package_id}), None)
        .await);
    assert_eq!(shared["package"], built["package"]);
    assert_eq!(shared["created_by"], Value::Null);
    assert_eq!(shared["shared_with"], Value::Null);

    // A package retention removed keeps its row and is reported expired.
    db(&temp)
        .execute(
            "UPDATE repair_packages SET package_json = NULL, package_expired_at = ?1
             WHERE repair_package_id = ?2",
            rusqlite::params![NOW_MS, package_id],
        )
        .unwrap();
    let expired = local
        .call("repair.get", json!({"repair_package_id": package_id}), None)
        .await;
    let (code, _, details) = error_of(&expired);
    assert_eq!(code, "payload_expired");
    assert_eq!(details["payload"], "repair_package");
    let expired = app.call("decision.share_repair_package", share, None).await;
    let (code, _, details) = error_of(&expired);
    assert_eq!(code, "payload_expired");
    assert_eq!(details["payload"], "repair_package");
    running.stop().await;
}

/// A package quotes the run's stored result and its diagnostics, redacted as `result.get` serves
/// them, so the agent sees what the routine reported without a sensitive value.
#[tokio::test]
async fn a_package_quotes_the_runs_result_and_its_diagnostics() {
    let temp = Temp::new();
    let script = r#"printf '{"overcoil_result":1,"status":"incomplete","summary":"token %s refused","checks":[{"name":"source fetched","ok":false}],"retries":2}' "$0" > "$OC_RESULT""#;
    let argv =
        serde_json::to_string(&json!(["/bin/sh", "-c", script, {"param": "token"}])).unwrap();
    let bytes = format!(
        "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7901\"\nname: reporter\n\
         title: reporter\nrisk: low\ncwd: /tmp\ntimeout_seconds: 30\nparams:\n  - name: token\n    \
         type: text\n    sensitive: true\n---\n\n# reporter\n\nReports a partial task.\n\n## Run\n\n\
         ```argv\n{argv}\n```\n"
    )
    .into_bytes();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    temp.write_command("reporter", &bytes);
    temp.admit(
        &mut store,
        "reporter.md",
        &bytes,
        Policy::AllowScoped,
        Some(Scope::AnyValid),
    );
    drop(store);
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    ok(local.authenticate(&temp.credential()).await);
    let requested = ok(local
        .call(
            "run.request",
            json!({"command": "reporter", "inputs": {"token": FAKE}, "expected_schema_digest": null}),
            Some("run-result"),
        )
        .await);
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    assert_eq!(local.wait_for_run(&run_id).await["state"], "succeeded");

    let built = ok(local
        .call(
            "repair.build",
            json!({"run_id": run_id, "note": null}),
            Some("repair-result"),
        )
        .await);
    let package: RepairPackage = serde_json::from_value(built["package"].clone()).unwrap();
    let run = package.run.as_ref().unwrap();
    let result = run.result.as_ref().expect("the stored result");
    assert_eq!(result.summary, "token [redacted] refused");
    assert_eq!(result.checks.len(), 1);
    assert!(!result.checks[0].ok);
    assert_eq!(
        serde_json::to_value(&run.result_diagnostics).unwrap(),
        json!([{
            "code": "result_field_unknown",
            "severity": "warning",
            "field": "/retries",
            "message": "The result file has a member its version does not define; it was dropped.",
        }])
    );
    assert_eq!(
        run.task_outcome.as_ref().map(|t| t.result_file.as_str()),
        Some("valid")
    );

    // The same result `result.get` serves, and no sensitive value anywhere in the package.
    let served = ok(local
        .call("result.get", json!({"run_id": run_id}), None)
        .await);
    assert_eq!(serde_json::to_value(result).unwrap(), served["result"]);
    let text = built["package"].to_string();
    assert!(!text.contains(FAKE), "{text}");
    running.stop().await;
}

/// Fix with's file (`spec/policy/decisions.md`, `decision.write_repair_file`): only the approval
/// endpoint writes it; it holds exactly the package `repair.build` built, its sensitive input
/// masked, as one owner-only file under `<support>/fixes`, replaced whole by a later package for
/// the run; a link at the folder or the file is refused and nothing is written through it; and
/// an unknown, expired or run-less package writes nothing.
#[tokio::test]
async fn fix_with_writes_exactly_the_package_owner_only_under_the_support_folder() {
    use std::os::unix::fs::PermissionsExt;

    let (temp, _) = world();
    let running = support::start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    ok(local.authenticate(&temp.credential()).await);
    let requested = ok(local
        .call(
            "run.request",
            json!({"command": "leaky", "inputs": {"token": FAKE}, "expected_schema_digest": null}),
            Some("run-1"),
        )
        .await);
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    assert_eq!(local.wait_for_run(&run_id).await["state"], "failed");
    let built = ok(local
        .call(
            "repair.build",
            json!({"run_id": run_id, "note": null}),
            Some("r-1"),
        )
        .await);
    let package_id = built["repair_package_id"].as_str().unwrap().to_owned();
    let write = json!({"repair_package_id": package_id});

    // No principal writes it on the protocol endpoint.
    let refused = local
        .call("decision.write_repair_file", write.clone(), None)
        .await;
    assert_eq!(error_of(&refused).0, "approval_channel_required");
    let fixes = temp.support.join("fixes");
    assert!(!fixes.exists());

    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let unknown = app
        .call(
            "decision.write_repair_file",
            json!({"repair_package_id": "rpk_00000000000000000000000000"}),
            None,
        )
        .await;
    let (code, field, details) = error_of(&unknown);
    assert_eq!(
        (code.as_str(), field.as_deref(), &details["resource"]),
        (
            "not_found",
            Some("/params/repair_package_id"),
            &json!("repair_package")
        )
    );
    let extra = app
        .call(
            "decision.write_repair_file",
            json!({"repair_package_id": package_id, "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&extra).0, "invalid_params");
    assert!(!fixes.exists());

    let written = ok(app
        .call("decision.write_repair_file", write.clone(), None)
        .await);
    let file = fixes.join(format!("{run_id}.json"));
    assert_eq!(written["path"], json!(file.to_string_lossy()));
    assert_eq!(written["run_id"], json!(run_id));
    assert_eq!(written["repair_package_id"], json!(package_id));
    assert!(written.contains_key("written_at"));
    let folder_meta = std::fs::symlink_metadata(&fixes).unwrap();
    assert!(folder_meta.is_dir());
    assert_eq!(folder_meta.permissions().mode() & 0o777, 0o700);
    let file_meta = std::fs::symlink_metadata(&file).unwrap();
    assert!(file_meta.file_type().is_file());
    assert_eq!(file_meta.permissions().mode() & 0o777, 0o600);
    let text = std::fs::read_to_string(&file).unwrap();
    let held: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(held, built["package"], "the file holds exactly the package");
    let read = ok(app
        .call("repair.get", json!({"repair_package_id": package_id}), None)
        .await);
    assert_eq!(held, read["package"]);
    assert_eq!(held["run"]["inputs"]["token"]["masked"], true);
    assert!(!text.contains(FAKE), "no sensitive value reaches the file");
    // Writing it shared it with no client.
    assert_eq!(read["shared_with"], json!([]));
    assert_eq!(
        std::fs::read_dir(&fixes).unwrap().count(),
        1,
        "no partial file is left"
    );

    // A later package for the run replaces the file whole.
    let note = "Retry once when the API answers 503.";
    let later = ok(local
        .call(
            "repair.build",
            json!({"run_id": run_id, "note": note}),
            Some("r-2"),
        )
        .await);
    let later_id = later["repair_package_id"].as_str().unwrap().to_owned();
    ok(app
        .call(
            "decision.write_repair_file",
            json!({"repair_package_id": later_id}),
            None,
        )
        .await);
    let held: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(held, later["package"]);
    assert_eq!(held["note"], json!(note));
    assert_eq!(std::fs::read_dir(&fixes).unwrap().count(), 1);

    // A link where the file goes is refused, and what it points at stays as it was.
    let elsewhere = temp.support.join("elsewhere.json");
    std::fs::write(&elsewhere, b"theirs").unwrap();
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
    let through_file = app
        .call("decision.write_repair_file", write.clone(), None)
        .await;
    assert_eq!(error_of(&through_file).0, "internal_error");
    assert_eq!(std::fs::read(&elsewhere).unwrap(), b"theirs");
    assert!(
        std::fs::symlink_metadata(&file)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    // So is a fixes folder that is a link, and nothing is written in the folder it names.
    std::fs::remove_file(&file).unwrap();
    std::fs::remove_dir(&fixes).unwrap();
    let other = temp.support.join("other-folder");
    std::fs::create_dir(&other).unwrap();
    std::os::unix::fs::symlink(&other, &fixes).unwrap();
    let through_folder = app
        .call("decision.write_repair_file", write.clone(), None)
        .await;
    assert_eq!(error_of(&through_folder).0, "internal_error");
    assert_eq!(std::fs::read_dir(&other).unwrap().count(), 0);
    std::fs::remove_file(&fixes).unwrap();

    // A package for a command that never ran names no run to write its file for.
    db(&temp)
        .execute(
            "UPDATE repair_packages SET run_id = NULL WHERE repair_package_id = ?1",
            [&later_id],
        )
        .unwrap();
    let runless = app
        .call(
            "decision.write_repair_file",
            json!({"repair_package_id": later_id}),
            None,
        )
        .await;
    assert_eq!(error_of(&runless).0, "invalid_params");
    assert_eq!(
        error_of(&runless).1.as_deref(),
        Some("/params/repair_package_id")
    );

    // A package retention cleared has nothing left to write.
    db(&temp)
        .execute(
            "UPDATE repair_packages SET package_json = NULL, package_expired_at = ?1
             WHERE repair_package_id = ?2",
            rusqlite::params![NOW_MS, package_id],
        )
        .unwrap();
    let expired = app.call("decision.write_repair_file", write, None).await;
    let (code, _, details) = error_of(&expired);
    assert_eq!(code, "payload_expired");
    assert_eq!(details["payload"], "repair_package");
    assert!(!fixes.exists());
    running.stop().await;
}

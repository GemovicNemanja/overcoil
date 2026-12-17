//! What a command-line client reads (`spec/protocol/principals.md`, no kind reads what it didn't
//! start; decision 0031), over the real sockets:
//!
//! - an enrollment recorded while the `cli` set held `runs.observe_all` and `repair.read_all`
//!   holds neither now: its sessions read the runs it started and their packages, and another
//!   client's run is `run_not_found` and its package `not_found`;
//! - it asks for access to every run for itself, a request that decides nothing, and the
//!   person's grant with presence lets it read every run, its output and every run's packages,
//!   in a session opened before the grant; a withdrawal ends that at once.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_protocol::credential::Credential;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::{Capability, ClientKind};
use overcoil_runtime::base64;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::{ClientEnrollment, Payload, Policy};
use overcoil_store::runs::PrincipalRow;
use serde_json::{Map, Value, json};
use support::{Client, NOW_MS, Temp, answering, base_command};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const TERMINAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7tm";
    const TERMINAL_KEY: [u8; 32] = [4; 32];
    const TERMINAL_ENROLLMENT: &str = "enr_01j8x3n1b3c5d7e9f1g3h5j7tm";

    /// A runtime's store with the base command approved and a command-line client enrolled with
    /// the set its kind was proposed before it narrowed.
    pub fn world() -> (Temp, Credential) {
        let temp = Temp::new();
        temp.write_command("base", &base_command());
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            &base_command(),
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        store
            .ensure_principal(&PrincipalRow {
                principal_id: TERMINAL.to_owned(),
                name: "terminal".to_owned(),
                kind: ClientKind::Cli,
                display_name: "terminal".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: TERMINAL_KEY,
                created_at: NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: vec![
                        Capability::CatalogueRead,
                        Capability::ProposalsWrite,
                        Capability::RunsRequest,
                        Capability::RunsObserveAll,
                        Capability::RunsCancelAll,
                        Capability::RepairBuild,
                        Capability::RepairReadAll,
                        Capability::AppOpen,
                        Capability::DiagnosticsRead,
                        Capability::DiagnosticsProbe,
                        Capability::ExportsWrite,
                    ],
                    client_kind: ClientKind::Cli,
                    enrollment_id: TERMINAL_ENROLLMENT.to_owned(),
                    name: "terminal".to_owned(),
                    principal_id: TERMINAL.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
        let credential = Credential {
            overcoil_credential: 1,
            principal_id: TERMINAL.to_owned(),
            name: "terminal".to_owned(),
            key: base64::encode_url(&TERMINAL_KEY),
            enrollment_id: TERMINAL_ENROLLMENT.to_owned(),
            created_at: "2026-03-02T09:04:00Z".to_owned(),
        };
        (temp, credential)
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn code(response: &Response) -> String {
        response
            .error
            .as_ref()
            .unwrap_or_else(|| panic!("an error: {:?}", response.result))
            .code
            .clone()
    }

    /// A finished run of the base command, requested by `client`, with its repair package.
    pub async fn run_with_package(client: &mut Client, id: &str) -> (String, String) {
        let run_id = ok(client
            .call(
                "run.request",
                json!({"command": "base-command", "inputs": {"word": "hi"},
                       "expected_schema_digest": null}),
                Some(&format!("{id}-run")),
            )
            .await)["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        client.wait_for_run(&run_id).await;
        let package = ok(client
            .call(
                "repair.build",
                json!({"run_id": run_id, "note": null}),
                Some(&format!("{id}-repair")),
            )
            .await)["repair_package_id"]
            .as_str()
            .unwrap()
            .to_owned();
        (run_id, package)
    }

    pub fn grant() -> Value {
        json!({"principal_id": TERMINAL, "capability": "runs.observe_all"})
    }
}

use helpers::*;

#[tokio::test]
async fn a_terminal_reads_what_it_started_until_the_person_grants_it_every_run() {
    let (temp, credential) = world();
    let running = support::start_runtime(&temp).await;
    let mut terminal = Client::connect(&running.protocol_socket()).await;
    let authenticated = ok(terminal.authenticate(&credential).await);
    let held = authenticated["principal"]["capabilities"]
        .as_array()
        .unwrap();
    assert!(!held.contains(&json!("runs.observe_all")), "{held:?}");
    assert!(!held.contains(&json!("repair.read_all")), "{held:?}");
    assert!(held.contains(&json!("runs.cancel_all")), "{held:?}");
    let mut local = Client::connect(&running.protocol_socket()).await;
    ok(local.authenticate(&temp.credential()).await);
    let mut app = Client::connect(&running.approval_socket()).await;
    ok(app.hello().await);

    let (own_run, own_package) = run_with_package(&mut terminal, "own").await;
    let (other_run, other_package) = run_with_package(&mut local, "other").await;

    // Its own run and its package, and nothing of another client's.
    ok(terminal
        .call("run.status", json!({"run_id": own_run}), None)
        .await);
    ok(terminal
        .call(
            "repair.get",
            json!({"repair_package_id": own_package}),
            None,
        )
        .await);
    for (op, params, expected) in [
        ("run.status", json!({"run_id": other_run}), "run_not_found"),
        ("run.output", json!({"run_id": other_run}), "run_not_found"),
        (
            "repair.get",
            json!({"repair_package_id": other_package}),
            "not_found",
        ),
    ] {
        let refused = terminal.call(op, params, None).await;
        assert_eq!(code(&refused), expected, "{op}");
    }
    let listed = ok(terminal.call("history.list", json!({}), None).await);
    let runs: Vec<&Value> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "run")
        .map(|item| &item["run_id"])
        .collect();
    assert_eq!(runs, [&json!(own_run)]);

    // It asks for itself; asking grants nothing.
    let asked = ok(terminal
        .call(
            "request.create",
            json!({"kind": "grant_capability", "decision": grant()}),
            Some("ask-every-run"),
        )
        .await);
    assert_eq!(asked["state"], "pending");
    let refused = terminal
        .call("run.status", json!({"run_id": other_run}), None)
        .await;
    assert_eq!(code(&refused), "run_not_found");

    // The person allows it with presence, answering the request.
    let issued = ok(app
        .call(
            "decision.challenge",
            json!({"grant_capability": grant()}),
            None,
        )
        .await);
    ok(app
        .call(
            "decision.grant_capability",
            json!({"request_id": asked["request_id"], "decision": grant(),
                   "presence": answering(&issued["challenge"])}),
            None,
        )
        .await);
    ok(terminal
        .call("run.status", json!({"run_id": other_run}), None)
        .await);
    ok(terminal
        .call("run.output", json!({"run_id": other_run}), None)
        .await);
    let package = ok(terminal
        .call(
            "repair.get",
            json!({"repair_package_id": other_package}),
            None,
        )
        .await);
    assert_eq!(
        package["created_by"],
        Value::Null,
        "who built a package stays the app's to read"
    );

    // Withdrawn, it reads what it started again, at once.
    ok(app
        .call("decision.withdraw_capability", grant(), None)
        .await);
    let refused = terminal
        .call(
            "repair.get",
            json!({"repair_package_id": other_package}),
            None,
        )
        .await;
    assert_eq!(code(&refused), "not_found");
    running.stop().await;
}

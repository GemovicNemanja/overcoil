//! `client enroll` and `client list` against a runtime in this process: the request, the
//! credential file written with its permissions and the key nowhere else, the pending refusal,
//! the person's approval and rejection through the app's approval-channel client, `--wait` in
//! both directions, and a credential whose enrollment was rejected deleted when it next tries to
//! authenticate. The person's side runs on the approval endpoint behind a verifier that accepts
//! this process as the app; the CLI never reaches it.

#![cfg(debug_assertions)]

use crate::support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use overcoil_app::approval::ApprovalClient;
use overcoil_cli::{Environment, Host};
use overcoil_protocol::credential::Credential;
use overcoil_protocol::decisions::{DecisionChallengeParams, EnrollmentDecision};
use overcoil_protocol::ops::Capability;
use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceAssertion, PresenceMethod};
use support::runtime::{AcceptingVerifier, Fixture};
use support::{Captured, base_command, cli};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn as_client(name: Option<&str>) -> Environment {
        Environment {
            client: name.map(str::to_owned),
            run_context: None,
        }
    }

    pub fn run(args: &[&str], host: &Host) -> Captured {
        cli(args, b"", &as_client(None), host)
    }

    pub fn credential(support: &Path, name: &str) -> Option<Credential> {
        let bytes = std::fs::read(support.join("clients").join(format!("{name}.json"))).ok()?;
        Some(serde_json::from_slice(&bytes).unwrap())
    }

    pub fn app(fixture: &Fixture) -> ApprovalClient {
        let socket = fixture.running.as_ref().unwrap().approval_socket();
        ApprovalClient::connect(&socket, overcoil_runtime::platform::current_uid(), "test").unwrap()
    }

    /// Waits until the app sees a request under the name, and returns its enrollment ID and
    /// pairing code.
    pub fn pending(fixture: &Fixture, name: &str) -> (String, String) {
        let started = Instant::now();
        loop {
            let found = app(fixture)
                .pending_enrollments()
                .unwrap()
                .enrollments
                .into_iter()
                .find(|request| request.name == name);
            if let Some(request) = found {
                return (request.enrollment_id, request.pairing_code);
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "no request under {name}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Approves a request as the app does: a challenge, the person's assertion, the decision.
    pub fn approve(fixture: &Fixture, enrollment_id: &str, name: &str) {
        let mut app = app(fixture);
        let decision = EnrollmentDecision {
            enrollment_id: enrollment_id.to_owned(),
            name: name.to_owned(),
            capabilities: vec![Capability::CatalogueRead],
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
        let enrolled = app.enroll_client(&decision, Some(assertion)).unwrap();
        assert_eq!(enrolled.principal.name, name);
    }
}

use helpers::*;

#[test]
fn a_client_asks_the_person_approves_and_it_authenticates() {
    let mut fixture = Fixture::new();
    fixture.command("base", &base_command(), None);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();
    let host = fixture.host();

    // The request: exit 7, the pairing code in the result, the key only in the file.
    let asked = run(
        &[
            "--json", "client", "enroll", "--name", "agent", "--kind", "mcp",
        ],
        &host,
    );
    let document = asked.document();
    assert_eq!(asked.code, 7, "{document:?}");
    assert_eq!(document.state.as_deref(), Some("awaiting_person"));
    assert_eq!(
        document.next_step.as_ref().map(|step| step.action.as_str()),
        Some("wait_for_person")
    );
    let result = document.result.unwrap();
    let code = result["pairing_code"].as_str().unwrap().to_owned();
    let stored = credential(&fixture.support, "agent").expect("the credential file");
    assert_eq!(stored.name, "agent");
    assert_eq!(
        stored.principal_id,
        result["principal_id"].as_str().unwrap()
    );
    assert_eq!(
        stored.enrollment_id,
        result["enrollment_id"].as_str().unwrap()
    );
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let clients = fixture.support.join("clients");
    assert_eq!(mode(&clients), 0o700);
    assert_eq!(mode(&clients.join("agent.json")), 0o600);
    assert!(!asked.stdout_text().contains(&stored.key));
    assert!(!asked.stderr_text().contains(&stored.key));

    // Until the person decides, the credential authenticates nothing.
    let early = cli(
        &["--json", "client", "list"],
        b"",
        &as_client(Some("agent")),
        &host,
    );
    assert_eq!(early.code, 7);
    assert_eq!(early.document().error.unwrap().code, "enrollment_pending");

    // The app shows the same code; the person approves with presence.
    let (enrollment_id, shown) = pending(&fixture, "agent");
    assert_eq!(shown, code);
    approve(&fixture, &enrollment_id, "agent");
    let listed = cli(
        &["--json", "client", "list"],
        b"",
        &as_client(Some("agent")),
        &host,
    );
    assert_eq!(listed.code, 0, "{}", listed.stderr_text());
    let items = listed.document().result.unwrap()["items"].clone();
    let agent = items
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "agent")
        .unwrap()
        .clone();
    assert_eq!(agent["state"], "enrolled");
    assert_eq!(agent["kind"], "mcp");
    assert_eq!(agent["capabilities"], serde_json::json!(["catalogue.read"]));
    let human = cli(&["client", "list"], b"", &as_client(Some("agent")), &host);
    assert_eq!(human.code, 0);
    assert!(human.stdout_text().contains("agent\tmcp\tenrolled\t"));

    // --wait holds until the person approves, then exits 0 with the principal.
    let waiting = {
        let host = fixture.host();
        std::thread::spawn(move || {
            run(
                &["--json", "client", "enroll", "--name", "waiter", "--wait"],
                &host,
            )
        })
    };
    // The person renames it as they approve; the credential it wrote keeps working.
    let (enrollment_id, code) = pending(&fixture, "waiter");
    approve(&fixture, &enrollment_id, "helper");
    let waited = waiting.join().unwrap();
    assert_eq!(waited.code, 0, "{}", waited.stderr_text());
    let document = waited.document();
    assert_eq!(document.state.as_deref(), Some("approved"));
    assert_eq!(document.result.unwrap()["principal"]["name"], "helper");
    assert!(waited.stderr_text().contains(&code));
    assert!(credential(&fixture.support, "waiter").is_some());
    let renamed = cli(
        &["--json", "client", "list"],
        b"",
        &as_client(Some("waiter")),
        &host,
    );
    assert_eq!(renamed.code, 0, "{}", renamed.stderr_text());
    assert!(
        renamed.document().result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "helper" && item["state"] == "enrolled")
    );
    fixture.stop();
}

#[test]
fn a_rejected_or_refused_request_leaves_no_credential() {
    let mut fixture = Fixture::new();
    fixture.command("base", &base_command(), None);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();
    let host = fixture.host();

    // The name app is reserved; a kind the CLI doesn't know is a usage error. Neither writes a
    // file.
    let reserved = run(&["--json", "client", "enroll", "--name", "app"], &host);
    assert_eq!(reserved.code, 3);
    assert_eq!(reserved.document().error.unwrap().code, "invalid_params");
    assert!(credential(&fixture.support, "app").is_none());
    let kind = run(&["--json", "client", "enroll", "--kind", "app"], &host);
    assert_eq!(kind.document().error.unwrap().code, "usage_error");
    // Without --name, the selected client's name asks.
    let selected = cli(
        &["--json", "client", "enroll"],
        b"",
        &as_client(Some("raycast-shim")),
        &host,
    );
    assert_eq!(selected.code, 7);
    assert!(credential(&fixture.support, "raycast-shim").is_some());

    // --wait ends with the rejection, and the file is gone.
    let waiting = {
        let host = fixture.host();
        std::thread::spawn(move || {
            run(
                &["--json", "client", "enroll", "--name", "other", "--wait"],
                &host,
            )
        })
    };
    let (enrollment_id, _) = pending(&fixture, "other");
    app(&fixture)
        .reject_client(&enrollment_id, Some("Use the terminal client."))
        .unwrap();
    let waited = waiting.join().unwrap();
    assert_eq!(waited.code, 6, "{}", waited.stderr_text());
    let error = waited.document().error.unwrap();
    assert_eq!(error.code, "enrollment_rejected");
    assert!(error.message.contains("Use the terminal client."));
    assert!(credential(&fixture.support, "other").is_none());

    // Without --wait, the next authentication learns of the rejection and deletes the file.
    let asked = run(&["--json", "client", "enroll", "--name", "gone"], &host);
    assert_eq!(asked.code, 7);
    let (enrollment_id, _) = pending(&fixture, "gone");
    app(&fixture).reject_client(&enrollment_id, None).unwrap();
    assert!(credential(&fixture.support, "gone").is_some());
    let refused = cli(
        &["--json", "client", "list"],
        b"",
        &as_client(Some("gone")),
        &host,
    );
    assert_eq!(refused.code, 6);
    assert_eq!(
        refused.document().error.unwrap().code,
        "enrollment_rejected"
    );
    assert!(credential(&fixture.support, "gone").is_none());
    // The name is free again.
    let again = run(&["--json", "client", "enroll", "--name", "gone"], &host);
    assert_eq!(again.code, 7, "{}", again.stdout_text());
    fixture.stop();
}

/// The app core's enrollment decisions in their wire form, over the shared connection the app
/// holds, against the runtime: a request read, approved with presence, the client revoked with
/// the person's choice to let the flows it started finish, and another request rejected.
#[test]
fn the_apps_enrollment_decisions_reach_the_runtime_in_the_form_it_reads() {
    use overcoil_app::approval::SharedConnection;
    use overcoil_app::client::Paths;
    use overcoil_app::core::{ApprovalChannel, Decision, EnrollClient, RejectClient, RevokeClient};
    use overcoil_protocol::decisions::RunningFlows;

    let mut fixture = Fixture::new();
    fixture.command("base", &base_command(), None);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();
    let host = fixture.host();
    let uid = overcoil_runtime::platform::current_uid();
    let mut connection = SharedConnection::new(Paths::new(&fixture.support), uid);

    assert_eq!(
        run(&["--json", "client", "enroll", "--name", "agent"], &host).code,
        7
    );
    let requests = connection.pending_enrollments().unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    let decision = Decision::EnrollClient(EnrollClient {
        enrollment_id: request.enrollment_id.clone(),
        name: request.name.clone(),
        capabilities: vec![Capability::CatalogueRead],
        writable_roots: vec![support::runtime::ROOT_ID.to_owned()],
        grants: Vec::new(),
    });
    let challenge = connection.challenge(&decision).unwrap().challenge;
    let assertion = PresenceAssertion {
        presence_assertion: PRESENCE_ASSERTION_VERSION,
        challenge: challenge.challenge,
        decision_fingerprint: challenge.decision_fingerprint,
        method: PresenceMethod::Password,
        authenticated_at: challenge.issued_at,
    };
    assert!(
        connection
            .send(&decision, Some(&assertion))
            .unwrap()
            .seq
            .is_some()
    );
    let agent = as_client(Some("agent"));
    let listed = cli(&["--json", "client", "list"], b"", &agent, &host);
    assert_eq!(listed.code, 0, "{}", listed.stderr_text());
    let items = listed.document().result.unwrap()["items"].clone();
    let principal_id = items
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "agent")
        .unwrap()["principal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        credential(&fixture.support, "agent").unwrap().principal_id,
        principal_id
    );

    let revoked = connection
        .send(
            &Decision::RevokeClient(RevokeClient {
                principal_id,
                running_flows: Some(RunningFlows::Finish),
            }),
            None,
        )
        .unwrap();
    assert!(revoked.seq.is_some());
    let refused = cli(&["--json", "client", "list"], b"", &agent, &host);
    assert_eq!(refused.code, 6);
    assert_eq!(refused.document().error.unwrap().code, "client_revoked");

    assert_eq!(
        run(&["--json", "client", "enroll", "--name", "other"], &host).code,
        7
    );
    let request = connection.pending_enrollments().unwrap().remove(0);
    let rejected = connection
        .send(
            &Decision::RejectClient(RejectClient {
                enrollment_id: request.enrollment_id,
                note: Some("Not this one.".to_owned()),
            }),
            None,
        )
        .unwrap();
    assert_eq!(rejected.seq, None);
    assert!(connection.pending_enrollments().unwrap().is_empty());
    fixture.stop();
}

/// `client request-access` (`spec/protocol/cli.md`; decision 0031): a command-line client reads
/// the runs it started, asks for access to every run for itself, which decides nothing and exits
/// 7 while it waits, and once the person allows it with presence its `history` and `run status`
/// read the runs another client started.
#[test]
fn a_terminal_asks_for_every_run_and_reads_them_once_the_person_allows_it() {
    use overcoil_store::invocation::Scope;
    use overcoil_store::policy::Policy;
    let mut fixture = Fixture::new();
    fixture.command(
        "base",
        &base_command(),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();
    let host = fixture.host();
    let terminal = as_client(Some("terminal"));
    let local = as_client(Some("local"));

    assert_eq!(
        run(&["--json", "client", "enroll", "--name", "terminal"], &host).code,
        7
    );
    let (enrollment_id, _) = pending(&fixture, "terminal");
    let mut app = app(&fixture);
    let decision = EnrollmentDecision {
        enrollment_id,
        name: "terminal".to_owned(),
        capabilities: vec![
            Capability::CatalogueRead,
            Capability::RunsRequest,
            Capability::RunsObserveOwn,
            Capability::ProposalsWrite,
            Capability::RepairReadOwn,
        ],
        writable_roots: Vec::new(),
        grants: Vec::new(),
    };
    let issued = app
        .challenge_for(&DecisionChallengeParams::enroll_client(decision.clone()))
        .unwrap();
    let principal_id = app
        .enroll_client(
            &decision,
            Some(PresenceAssertion {
                presence_assertion: PRESENCE_ASSERTION_VERSION,
                challenge: issued.challenge.challenge,
                decision_fingerprint: issued.challenge.decision_fingerprint,
                method: PresenceMethod::Biometry,
                authenticated_at: issued.challenge.issued_at,
            }),
        )
        .unwrap()
        .principal
        .principal_id;

    let other = cli(
        &[
            "--json",
            "run",
            "base-command",
            "--param",
            "word=hi",
            "--wait",
        ],
        b"",
        &local,
        &host,
    )
    .document();
    let other_run = other.run_id.clone().unwrap();
    let unread = cli(
        &["--json", "run", "status", &other_run],
        b"",
        &terminal,
        &host,
    );
    assert_eq!(
        unread.document().error.unwrap().code,
        "run_not_found",
        "another client's run"
    );

    let asked = cli(
        &[
            "--json",
            "client",
            "request-access",
            "--request-id",
            "every-run",
        ],
        b"",
        &terminal,
        &host,
    );
    let document = asked.document();
    assert_eq!(asked.code, 7, "{document:?}");
    assert_eq!(document.command, "client request-access");
    assert_eq!(document.state.as_deref(), Some("pending"));
    let request_id = document.result.unwrap()["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let waiting = app.pending_requests().unwrap().requests;
    let request = waiting
        .iter()
        .find(|request| request.request_id == request_id)
        .unwrap();
    assert_eq!(request.decision["capability"], "runs.observe_all");
    assert_eq!(request.decision["principal_id"], principal_id.as_str());

    let grant = overcoil_protocol::decisions::CapabilityDecision {
        principal_id,
        capability: Capability::RunsObserveAll,
    };
    let issued = app
        .challenge_for(&DecisionChallengeParams::grant_capability(grant.clone()))
        .unwrap();
    app.grant_capability(
        &grant,
        Some(PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: issued.challenge.challenge,
            decision_fingerprint: issued.challenge.decision_fingerprint,
            method: PresenceMethod::Biometry,
            authenticated_at: issued.challenge.issued_at,
        }),
    )
    .unwrap();
    let read = cli(
        &["--json", "run", "status", &other_run],
        b"",
        &terminal,
        &host,
    );
    assert_eq!(read.code, 0, "{:?}", read.document());
    let history = cli(&["--json", "history"], b"", &terminal, &host).document();
    assert!(
        history.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["run_id"] == other_run.as_str()),
        "history lists the other client's run"
    );
}

/// The app core's grant decisions in their wire form, over the shared connection, against the
/// runtime: an agent's enrollment with the Connect page's switch on grants `runs.without_approval`
/// under the enrollment's one assertion, Withdraw takes it away with none, and Allow grants it
/// again with presence and no request.
#[test]
fn the_apps_agent_grants_reach_the_runtime_in_the_form_it_reads() {
    use overcoil_app::approval::SharedConnection;
    use overcoil_app::client::Paths;
    use overcoil_app::core::{ApprovalChannel, CapabilityChoice, Decision, EnrollClient};

    let mut fixture = Fixture::new();
    fixture.command("base", &base_command(), None);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();
    let host = fixture.host();
    let uid = overcoil_runtime::platform::current_uid();
    let mut connection = SharedConnection::new(Paths::new(&fixture.support), uid);
    let presence = |connection: &mut SharedConnection, decision: &Decision| {
        let challenge = connection.challenge(decision).unwrap().challenge;
        PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: challenge.challenge,
            decision_fingerprint: challenge.decision_fingerprint,
            method: PresenceMethod::Biometry,
            authenticated_at: challenge.issued_at,
        }
    };

    assert_eq!(
        run(
            &[
                "--json", "client", "enroll", "--name", "agent", "--kind", "mcp"
            ],
            &host
        )
        .code,
        7
    );
    let request = connection.pending_enrollments().unwrap()[0].clone();
    let enroll = Decision::EnrollClient(EnrollClient {
        enrollment_id: request.enrollment_id.clone(),
        name: request.name.clone(),
        capabilities: vec![Capability::CatalogueRead, Capability::RunsRequest],
        writable_roots: Vec::new(),
        grants: vec![Capability::RunsWithoutApproval],
    });
    let assertion = presence(&mut connection, &enroll);
    connection.send(&enroll, Some(&assertion)).unwrap();
    let agent = as_client(Some("agent"));
    let grants_of = || -> Vec<String> {
        let listed = cli(&["--json", "client", "list"], b"", &agent, &host);
        assert_eq!(listed.code, 0, "{}", listed.stderr_text());
        listed.document().result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == "agent")
            .unwrap()["capability_grants"]
            .as_array()
            .unwrap()
            .iter()
            .map(|grant| grant["capability"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(grants_of(), ["runs.without_approval"]);
    let principal_id = credential(&fixture.support, "agent").unwrap().principal_id;
    let choice = CapabilityChoice {
        principal_id,
        capability: Capability::RunsWithoutApproval,
    };

    connection
        .send(&Decision::WithdrawCapability(choice.clone()), None)
        .unwrap();
    assert!(grants_of().is_empty());

    let allow = Decision::GrantCapability(choice);
    let assertion = presence(&mut connection, &allow);
    assert!(
        connection
            .send(&allow, Some(&assertion))
            .unwrap()
            .seq
            .is_some()
    );
    assert_eq!(grants_of(), ["runs.without_approval"]);
    fixture.stop();
}

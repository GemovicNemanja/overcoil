//! `overcoil mcp` against both hosts of `spec/mcp/clients.md`, each played by a scripted client
//! that sends what the document records the host sending: the supported client offering
//! `2025-11-25` and following cursors, and the compatibility client offering `2025-06-18`,
//! reading only the first page of `tools/list` and never listing again after `list_changed`.
//! For each host: negotiation, the tool list, paging a listing, the faults of the MCP layer,
//! and the first-connection enrollment through to the full tool set. The live check against the
//! hosts themselves is the owner's (`spec/testing/mcp-clients.md`).

#![cfg(debug_assertions)]

use crate::support;

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Value, json};

use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use support::mcp::{HOSTS, Mcp, McpHost, app, approve_named, body, pending};
use support::runtime::{AcceptingVerifier, Fixture};
use support::{base_command, variant};

/// What a greeted session offers, before the person decides.
#[cfg(test)]
const GREETED: [&str; 3] = ["client_enroll_status", "command_validate", "guidance_get"];

#[cfg(test)]
mod helpers {
    use super::*;

    /// A runtime serving two approved commands, with this process as the app.
    pub fn serving() -> Fixture {
        let mut fixture = Fixture::new();
        let admitted = Some((Policy::AllowScoped, Some(Scope::AnyValid)));
        fixture.command("base", &base_command(), admitted.clone());
        fixture.command(
            "second",
            &variant("0002", "second-command", "[\"/usr/bin/true\"]"),
            admitted,
        );
        fixture.peer_verifier = Arc::new(AcceptingVerifier);
        fixture.start();
        fixture
    }

    /// Connects `host` for the first time, has the person approve it in the app, and returns a
    /// client holding the full tool set the way the host gets it: in the same session when it
    /// lists again after `list_changed`, otherwise from a restarted server, which authenticates
    /// with the credential the first one wrote. Returns the principal the person approved.
    pub fn enrolled(fixture: &Fixture, host: McpHost) -> (Mcp, String) {
        let mut mcp = Mcp::start_as(fixture.host(), host);
        mcp.initialize();
        assert_eq!(mcp.tool_names(), GREETED, "{}", host.credential);

        // The app shows the host's own claims as metadata, under the credential's name.
        let (enrollment_id, _) = pending(fixture, host.credential);
        let request = app(fixture)
            .pending_enrollments()
            .unwrap()
            .enrollments
            .into_iter()
            .find(|request| request.enrollment_id == enrollment_id)
            .unwrap();
        check_claims(&request, host);
        let principal = approve_named(fixture, &enrollment_id, host.credential, &[]);
        (finish_enrolling(fixture, host, mcp), principal)
    }

    fn check_claims(request: &overcoil_protocol::decisions::PendingEnrollment, host: McpHost) {
        let claimed = host.client_info();
        assert_eq!(request.kind.as_str(), "mcp");
        assert_eq!(request.display_name, host.display_name());
        assert_eq!(request.client_version, claimed["version"]);
        assert_eq!(request.claimed_info["name"], claimed["name"]);
    }

    fn finish_enrolling(fixture: &Fixture, host: McpHost, mut mcp: Mcp) -> Mcp {
        let approved = mcp.call("client_enroll_status", json!({"wait_ms": 0}));
        assert_eq!(body(&approved)["result"]["state"], "approved", "{approved}");
        assert_eq!(mcp.list_changes(), 1, "{}", host.credential);
        if host.relists_on_change {
            return mcp;
        }
        // A host that never lists again holds the greeted set until the server restarts.
        assert_eq!(mcp.finish(), 0);
        let mut restarted = Mcp::start_as(fixture.host(), host);
        restarted.initialize();
        assert!(
            !app(fixture)
                .pending_enrollments()
                .unwrap()
                .enrollments
                .iter()
                .any(|request| request.name == host.credential),
            "the restarted server enrolls nothing again"
        );
        restarted
    }
}

use helpers::*;

#[test]
fn each_host_gets_its_own_revision_whatever_capabilities_it_declares() {
    let fixture = Fixture::new();
    let mut answers = Vec::new();
    for host in HOSTS {
        let mut mcp = Mcp::start_as(fixture.host(), host);
        // A ping needs no session.
        assert_eq!(mcp.request("ping", json!({}))["result"], json!({}));
        let answer = mcp.initialize();
        let result = &answer["result"];
        assert_eq!(result["protocolVersion"], host.revision);
        assert_eq!(
            result["capabilities"],
            json!({"tools": {"listChanged": true}})
        );
        assert_eq!(result["serverInfo"]["name"], "overcoil");
        assert!(
            result["instructions"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        );
        assert_eq!(mcp.finish(), 0);
        answers.push(answer["result"].clone());

        // Every client capability either revision defines is declared and changes nothing: the
        // server asks the client for nothing.
        let mut mcp = Mcp::start_as(fixture.host(), host);
        let declared = mcp.initialize_with(json!({
            "roots": {"listChanged": true},
            "sampling": {},
            "elicitation": {},
            "experimental": {"anything": {}}
        }));
        assert_eq!(declared["result"], answers.last().unwrap().clone());
        assert_eq!(mcp.finish(), 0);
    }
    // Apart from the revision, both hosts get the same answer.
    answers[1]["protocolVersion"] = answers[0]["protocolVersion"].clone();
    assert_eq!(answers[0], answers[1]);

    // A revision the server doesn't speak, or none, gets the latest it speaks.
    for offered in [json!("2024-11-05"), json!("2099-01-01"), Value::Null] {
        let mut mcp = Mcp::start_as(fixture.host(), HOSTS[1]);
        let mut params = json!({"capabilities": {}, "clientInfo": HOSTS[1].client_info()});
        if !offered.is_null() {
            params["protocolVersion"] = offered.clone();
        }
        let answer = mcp.request("initialize", params);
        assert_eq!(
            answer["result"]["protocolVersion"], "2025-11-25",
            "{offered}"
        );
        assert_eq!(mcp.finish(), 0);
    }
}

#[test]
fn each_host_enrolls_as_itself_and_reads_the_whole_surface_on_one_page() {
    let mut fixture = serving();
    let mut surfaces = Vec::new();
    let mut principals = BTreeSet::new();
    for host in HOSTS {
        let (mut mcp, principal) = enrolled(&fixture, host);
        principals.insert(principal);
        // One page holds every tool: the host that stops at the first one misses nothing.
        let answer = mcp.request("tools/list", json!({}));
        assert!(answer["result"].get("nextCursor").is_none(), "{answer}");
        let names = mcp.tool_names();
        assert!(names.len() > GREETED.len(), "{names:?}");
        for name in &names {
            assert!(
                (1..=48).contains(&name.len())
                    && name.bytes().all(|byte| byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || byte == b'_'),
                "{name}"
            );
        }
        // Every tool answers in both of the result's forms.
        let listed = mcp.call("command_list", json!({}));
        assert_eq!(listed["result"]["isError"], false, "{listed}");
        surfaces.push(mcp.listed());
        assert_eq!(mcp.finish(), 0);
    }
    assert_eq!(surfaces[0], surfaces[1], "both hosts see the same surface");
    assert_eq!(principals.len(), 2, "each host is its own principal");
    fixture.stop();
}

#[test]
fn each_host_pages_a_listing_by_the_runtimes_cursors() {
    let mut fixture = serving();
    for host in HOSTS {
        let (mut mcp, _) = enrolled(&fixture, host);
        let mut names = Vec::new();
        let mut cursor = Value::Null;
        let mut pages = 0;
        loop {
            let listed = mcp.call(
                "command_list",
                json!({"page": {"limit": 1, "cursor": cursor}}),
            );
            assert_eq!(listed["result"]["isError"], false, "{listed}");
            let result = &body(&listed)["result"];
            let items = result["items"].as_array().unwrap();
            assert!(items.len() <= 1, "{listed}");
            names.extend(
                items
                    .iter()
                    .map(|item| item["name"].as_str().unwrap().to_owned()),
            );
            pages += 1;
            cursor = result["next_cursor"].clone();
            if cursor.is_null() {
                break;
            }
            assert!(pages < 10, "the listing ends");
        }
        names.sort();
        assert_eq!(
            names,
            ["base-command", "second-command"],
            "{}",
            host.credential
        );
        assert!(pages >= 2);

        // A cursor the runtime didn't issue is the runtime's error, as a tool result.
        let stale = mcp.call(
            "command_list",
            json!({"page": {"limit": 1, "cursor": "not-a-cursor"}}),
        );
        assert_eq!(stale["result"]["isError"], true, "{stale}");
        assert_eq!(body(&stale)["error"]["code"], "invalid_cursor");
        assert_eq!(mcp.finish(), 0);
    }
    fixture.stop();
}

#[test]
fn each_host_meets_the_same_faults_as_json_rpc_errors() {
    let fixture = Fixture::new();
    for host in HOSTS {
        let mut mcp = Mcp::start_as(fixture.host(), host);
        let code = |answer: &Value| answer["error"]["code"].as_i64();

        // Before initialize, only initialize and ping are served.
        assert_eq!(code(&mcp.request("tools/list", json!({}))), Some(-32600));
        // A line that isn't JSON is answered with a null ID.
        mcp.send_line("{not json");
        assert_eq!(
            code(&mcp.answer_to(&Value::Null, "the bad line")),
            Some(-32700)
        );

        mcp.initialize();
        assert_eq!(
            code(&mcp.initialize()),
            Some(-32600),
            "initialize happens once"
        );
        // Tools only: no resources, no prompts, nothing else.
        for method in ["resources/list", "prompts/list", "completion/complete"] {
            assert_eq!(
                code(&mcp.request(method, json!({}))),
                Some(-32601),
                "{method}"
            );
        }
        // A tool the server doesn't offer, and arguments its schema refuses.
        let unknown = mcp.call("decision_approve", json!({}));
        assert_eq!(code(&unknown), Some(-32602));
        let refused = mcp.call("command_validate", json!({"content": 5}));
        assert_eq!(code(&refused), Some(-32602));
        assert_eq!(refused["error"]["data"]["pointer"], "/content");

        // What either revision lets a client send around a call is accepted: no arguments at
        // all, and `_meta` beside them.
        let bare = mcp.call_with(json!({"name": "guidance_get"}));
        assert_eq!(bare["result"]["isError"], false, "{bare}");
        let with_meta = mcp.call_with(json!({
            "name": "guidance_get",
            "arguments": {},
            "_meta": {"progressToken": "progress-1"}
        }));
        assert_eq!(with_meta["result"]["isError"], false, "{with_meta}");

        // A string ID comes back as it was sent, and a notification is never answered.
        let before = mcp.messages().len();
        mcp.send(
            &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                         "params": {"requestId": 99, "reason": "gone"}}),
        );
        mcp.send(&json!({"jsonrpc": "2.0", "id": "host-7", "method": "ping"}));
        let pong = mcp.answer_to(&json!("host-7"), "ping");
        assert_eq!(pong["result"], json!({}));
        assert_eq!(
            mcp.messages().len(),
            before + 1,
            "only the ping is answered"
        );

        // An Overcoil error is a tool result, never a fault.
        let unreachable = mcp.call("command_list", json!({}));
        assert_eq!(unreachable["result"]["isError"], true, "{unreachable}");
        assert_eq!(body(&unreachable)["error"]["code"], "runtime_unavailable");
        assert_eq!(mcp.finish(), 0);
    }
}

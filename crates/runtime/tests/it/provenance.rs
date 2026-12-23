//! What the catalogue reports of a person's decisions and of where a revision came from
//! (`spec/protocol/operations.md`, approval and provenance): each entry's approval in force with
//! the scope and target in force with it, when its disable was recorded, how its current revision
//! came to be, and when each revision was last approved. None of it grants anything, and none of
//! it carries what a person must keep to themselves: an exact scope's sensitive input is a mask,
//! never its commitment, and a label target is its kind, never its text.

use crate::support;

use overcoil_format::parse;
use overcoil_protocol::Time;
use overcoil_store::instant::to_time;
use overcoil_store::invocation::{BoundInputs, BoundValue, Commitment, Scope};
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, CommandDisable, ExamplesBasis, ExamplesStatus, Payload, Policy, ProfileUse,
    Revocation, RevocationSubject, RunPolicyRecord, SecretGrant, Target,
};
use serde_json::{Map, Value, json};
use support::{Client, NOW_MS, Temp, base_command, start_runtime, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A commitment as the chain holds one for a sensitive input; no response may carry it.
    pub const COMMITMENT: &str = "c0mm1tm3nt-0f-a-s3ns1t1v3-1nput-f0r-th3-t3st";
    /// A label target's text, which the person re-enters and no response may carry.
    pub const LABEL: &str = "production-db-label";

    pub const SCOPED: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b5001";
    pub const TARGETED: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b5002";
    pub const REVOKED: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b5003";
    pub const EDITED: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b5004";

    /// A command with a plain and a sensitive input.
    pub fn scoped() -> Vec<u8> {
        format!(
            "---\novercoil: 1\nid: \"{SCOPED}\"\nname: scoped\ntitle: Scoped\nrisk: low\n\
             cwd: /tmp\ntimeout_seconds: 10\nparams:\n  - name: word\n    type: text\n    \
             default: hello\n  - name: token\n    type: text\n    sensitive: true\n---\n\n\
             # Scoped\n\nPrints a word and a token.\n\n## Run\n\n```argv\n\
             [\"/usr/bin/printf\", \"%s\", {{\"param\": \"word\"}}, {{\"param\": \"token\"}}]\n```\n"
        )
        .into_bytes()
    }

    /// The base command without its ID, as a new proposal carries it, under another name.
    pub fn made_content() -> String {
        String::from_utf8(base_command())
            .unwrap()
            .replace("id: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\n", "")
            .replace("name: base-command", "name: made")
    }

    pub fn at(offset: i64) -> Time {
        to_time(NOW_MS + offset)
    }

    /// Appends an admission of a file's bytes at `offset` past the fixed instant.
    #[expect(
        clippy::too_many_arguments,
        reason = "an admission has this many members a test chooses"
    )]
    pub fn admit(
        temp: &Temp,
        store: &mut Store,
        path: &str,
        bytes: &[u8],
        generation: u64,
        policy: Policy,
        scope: Option<Scope>,
        target: Option<Target>,
        offset: i64,
    ) {
        let command = parse(bytes).command.expect("the test command is valid");
        let examples = (generation == 2).then(|| {
            Box::new(ExamplesBasis {
                examples_revision: format!("sha256:{}", "e".repeat(64)),
                status: ExamplesStatus::Passed,
                verification_id: None,
                overridden: false,
            })
        });
        store
            .append(
                Payload::Admission(Admission {
                    buttons: None,
                    command_id: command.frontmatter.id.clone(),
                    executable_digest: overcoil_format::executable_digest(&command),
                    full_file_revision: overcoil_format::full_file_revision(bytes),
                    generation,
                    policy,
                    profiles: vec![ProfileUse {
                        name: "network".to_owned(),
                        revision: 1,
                    }],
                    root: temp.root_id.clone(),
                    schema_digest: overcoil_format::schema_digest(&command),
                    scope,
                    secret_grants: vec![SecretGrant {
                        slot: "fake_slot".to_owned(),
                        variable: "FAKE_TOKEN".to_owned(),
                    }],
                    source: overcoil_protocol::ops::Source {
                        root: "fixtures".to_owned(),
                        path: path.to_owned(),
                    },
                    target,
                    examples,
                    flow: None,
                }),
                NOW_MS + offset,
            )
            .unwrap();
    }

    pub fn disable(store: &mut Store, command_id: &str, disabled: bool, offset: i64) {
        store
            .append(
                Payload::CommandDisable(CommandDisable {
                    command_id: command_id.to_owned(),
                    disabled,
                }),
                NOW_MS + offset,
            )
            .unwrap();
    }

    pub async fn ok(client: &mut Client, op: &str, params: Value) -> Map<String, Value> {
        let response = client.call(op, params, None).await;
        assert!(response.ok, "{op}: {:?}", response.error);
        response.result.unwrap()
    }

    /// The listing's entry for a command.
    pub fn entry<'a>(listing: &'a Map<String, Value>, id: &str) -> &'a Value {
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap_or_else(|| panic!("{id} is listed"))
    }

    /// Whether any text a response carries holds `needle`.
    pub fn carries(result: &Map<String, Value>, needle: &str) -> bool {
        Value::Object(result.clone()).to_string().contains(needle)
    }
}

use helpers::*;

/// Every entry reports its approval in force, as the chain holds it and without what a person
/// keeps to themselves, when its disable was recorded, and how its current revision came to be;
/// `command.revisions` says when each revision was last approved.
#[tokio::test]
async fn an_entry_reports_the_approval_in_force_and_where_its_revision_came_from() {
    let temp = Temp::new();
    let scoped = temp.write_command("scoped", &scoped());
    let targeted = temp.write_command(
        "targeted",
        &variant("5002", "targeted", "[\"/usr/bin/true\"]"),
    );
    let revoked = temp.write_command(
        "revoked",
        &variant("5003", "revoked", "[\"/usr/bin/true\"]"),
    );
    let approved_edit = variant("5004", "edited", "[\"/usr/bin/true\"]");
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        // The scoped command, approved twice: the second generation is in force, with an exact
        // scope whose sensitive input the chain holds as a commitment.
        admit(
            &temp,
            &mut store,
            "scoped.md",
            &scoped,
            1,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
            None,
            1_000,
        );
        let mut inputs = BoundInputs::new();
        inputs.insert("word".to_owned(), BoundValue::Text("hello".to_owned()));
        inputs.insert(
            "token".to_owned(),
            BoundValue::Commitment(Commitment {
                commitment: COMMITMENT.to_owned(),
            }),
        );
        admit(
            &temp,
            &mut store,
            "scoped.md",
            &scoped,
            2,
            Policy::AllowScoped,
            Some(Scope::Exact { inputs }),
            None,
            8_000,
        );
        // The targeted command, approved under confirm and then made stricter with a label
        // target, and disabled.
        admit(
            &temp,
            &mut store,
            "targeted.md",
            &targeted,
            1,
            Policy::Confirm,
            None,
            None,
            2_000,
        );
        store
            .append(
                Payload::RunPolicy(RunPolicyRecord {
                    command_id: TARGETED.to_owned(),
                    generation: 1,
                    policy: Policy::ConfirmTarget,
                    scope: None,
                    target: Some(Target::Label {
                        text: LABEL.to_owned(),
                    }),
                }),
                NOW_MS + 3_000,
            )
            .unwrap();
        disable(&mut store, TARGETED, true, 4_000);
        // The revoked command: its approval was withdrawn, and a disable taken back.
        admit(
            &temp,
            &mut store,
            "revoked.md",
            &revoked,
            1,
            Policy::Confirm,
            None,
            None,
            5_000,
        );
        store
            .append(
                Payload::Revocation(Revocation {
                    capability: None,
                    command_id: Some(REVOKED.to_owned()),
                    generation: Some(1),
                    output_folder_id: None,
                    principal_id: None,
                    root_id: None,
                    running_flows: None,
                    schedule_id: None,
                    subject: RevocationSubject::Admission,
                }),
                NOW_MS + 6_000,
            )
            .unwrap();
        disable(&mut store, REVOKED, true, 6_500);
        disable(&mut store, REVOKED, false, 6_600);
        // The edited command: approved, then its file changed outside Overcoil.
        admit(
            &temp,
            &mut store,
            "edited.md",
            &approved_edit,
            1,
            Policy::Confirm,
            None,
            None,
            7_000,
        );
    }
    temp.write_command("edited", &variant("5004", "edited", "[\"/usr/bin/false\"]"));
    let running = start_runtime(&temp).await;
    let mut local = Client::connect(&running.protocol_socket()).await;
    assert!(local.authenticate(&temp.credential()).await.ok);
    let principal = temp.credential().principal_id;
    let created = local
        .call(
            "proposal.create",
            json!({"root": "fixtures", "path": "made.md", "content": made_content()}),
            Some("create-1"),
        )
        .await;
    assert!(created.ok, "{:?}", created.error);
    let made = created.result.unwrap()["command"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let listing = ok(&mut local, "command.list", json!({})).await;

    // The approval in force: generation 2, recorded when the chain recorded it, its scope with
    // the sensitive input masked, its grants, profiles and examples as the admission recorded
    // them.
    let shown = ok(&mut local, "command.show", json!({"command": SCOPED})).await;
    let approval = &shown["approval"];
    assert_eq!(approval["generation"], 2);
    assert_eq!(approval["recorded_at"], at(8_000));
    assert_eq!(
        approval["full_file_revision"],
        overcoil_format::full_file_revision(&scoped)
    );
    assert_eq!(approval["executable_digest"], shown["executable_digest"]);
    assert_eq!(
        approval["scope"],
        json!({"kind": "exact", "inputs": {"word": "hello", "token": {"masked": true, "param": "token"}}})
    );
    assert_eq!(approval["target"], Value::Null);
    assert_eq!(
        approval["secret_grants"],
        json!([{"slot": "fake_slot", "variable": "FAKE_TOKEN"}])
    );
    assert_eq!(
        approval["profiles"],
        json!([{"name": "network", "revision": 1}])
    );
    assert_eq!(approval["examples"]["status"], "passed");
    assert_eq!(approval["examples"]["override"], false);
    assert_eq!(shown["disabled_at"], Value::Null);
    assert_eq!(&entry(&listing, SCOPED)["approval"], approval);

    // A label target is its kind alone, and the run policy's scope and target are the ones in
    // force; the disable's time is the record's.
    let targeted = entry(&listing, TARGETED);
    assert_eq!(targeted["effective_policy"], "confirm_target");
    assert_eq!(targeted["approval"]["recorded_at"], at(2_000));
    assert_eq!(targeted["approval"]["scope"], Value::Null);
    assert_eq!(targeted["approval"]["target"], json!({"kind": "label"}));
    assert_eq!(targeted["disabled"], true);
    assert_eq!(targeted["disabled_at"], at(4_000));

    // A revoked approval is none, and a disable taken back leaves no time.
    let revoked = entry(&listing, REVOKED);
    assert_eq!(revoked["review_state"], "needs_review");
    assert_eq!(revoked["approval"], Value::Null);
    assert_eq!(revoked["disabled"], false);
    assert_eq!(revoked["disabled_at"], Value::Null);

    // An approval of an earlier revision is still the one in force; the review state says it
    // no longer names the file. The file found changed has no writer.
    let edited = entry(&listing, EDITED);
    assert_eq!(edited["review_state"], "needs_review");
    assert_eq!(
        edited["approval"]["full_file_revision"],
        overcoil_format::full_file_revision(&approved_edit)
    );
    assert_ne!(
        edited["approval"]["full_file_revision"],
        edited["full_file_revision"]
    );
    assert_eq!(edited["current_revision"]["origin"], "external_edit");
    assert_eq!(edited["current_revision"]["principal_id"], Value::Null);

    // A proposal the principal wrote: no approval, and its writer named.
    let written = entry(&listing, &made);
    assert_eq!(written["approval"], Value::Null);
    assert_eq!(written["current_revision"]["origin"], "managed_write");
    assert_eq!(written["current_revision"]["principal_id"], principal);

    // The current revision's provenance is the revision listing's, and the latest admission
    // naming a revision dates its approval.
    for (id, approved_at) in [
        (SCOPED, Some(at(8_000))),
        (EDITED, None),
        (made.as_str(), None),
    ] {
        let revisions = ok(&mut local, "command.revisions", json!({"command": id})).await;
        let item = &revisions["items"][0];
        let listed = entry(&listing, id);
        assert_eq!(item["full_file_revision"], listed["full_file_revision"]);
        assert_eq!(item["origin"], listed["current_revision"]["origin"]);
        assert_eq!(
            item["principal_id"],
            listed["current_revision"]["principal_id"]
        );
        assert_eq!(
            item["observed_at"],
            listed["current_revision"]["observed_at"]
        );
        assert_eq!(item["approved"], approved_at.is_some(), "{id}");
        assert_eq!(item["approved_at"], json!(approved_at), "{id}");
    }

    // Nothing a person keeps to themselves leaves the runtime in any of these results.
    for result in [&listing, &shown] {
        assert!(
            !carries(result, COMMITMENT),
            "a commitment left: {result:?}"
        );
        assert!(!carries(result, LABEL), "a label's text left: {result:?}");
        assert!(!carries(result, "\"commitment\""), "{result:?}");
    }
    running.stop().await;
}

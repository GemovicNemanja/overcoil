//! The settings file's safety values (`spec/storage/settings-file.md`, safety values;
//! `spec/policy/decisions.md`, safety values the settings file asks for): a stricter line is
//! recorded on the chain at the read with no presence; a looser line, and a stricter one of a key
//! marked `tighten_needs_presence`, wait on a page of the decision window until the person
//! approves it with presence or declines it; editing or emptying the file, or breaking it, never
//! changes a value in force by itself, and a page whose line changed since is gone; a declined
//! line isn't asked about again, across a restart too; and a chain that can't be verified decides
//! nothing. Every file is in the test's own directory, never the person's.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_protocol::envelope::Response;
use overcoil_runtime::serve::Running;
use serde_json::{Value, json};
use support::{Client, Temp, answering, start_runtime};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    pub const LIFETIME: &str = "confirmations.lifetime_seconds";
    pub const KEPT_DAYS: &str = "retention.run_payload_age_days";
    pub const DECLINE_BLOCKS: &str = "approval.decline_blocks_runs_without_approval";

    /// The app on the approval endpoint, after hello.
    pub async fn connect_app(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    fn database(temp: &Temp) -> rusqlite::Connection {
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap()
    }

    /// The payload of every `setting_change` the chain holds, in sequence order.
    pub fn setting_changes(temp: &Temp) -> Vec<Value> {
        let conn = database(temp);
        let mut statement = conn
            .prepare(
                "SELECT record_json FROM policy_records WHERE kind = 'setting_change' ORDER BY seq",
            )
            .unwrap();
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|json| serde_json::from_str::<Value>(&json.unwrap()).unwrap()["payload"].clone())
            .collect()
    }

    /// Every `setting_lines` row: its key, scope kind, line and proposal state.
    pub fn line_rows(temp: &Temp) -> Vec<(String, String, Option<String>, Option<String>)> {
        let conn = database(temp);
        let mut statement = conn
            .prepare(
                "SELECT key, scope_kind, line_json, state FROM setting_lines
                 ORDER BY key, scope_kind, scope_name",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The number of the read the runtime holds.
    async fn read_number(app: &mut Client) -> u64 {
        let status = app.call("runtime.status", json!({}), None).await;
        status.result.expect("runtime.status answers")["settings"]["read"]["number"]
            .as_u64()
            .unwrap_or(0)
    }

    /// Saves `text` as the settings file and waits until the runtime has read it and judged its
    /// safety lines: `settings.pending` holds the store as the read did, so it answers after
    /// the read's judgement.
    pub async fn save(temp: &Temp, app: &mut Client, text: &str) -> Vec<Value> {
        let before = read_number(app).await;
        temp.saved_settings(app, text, |status| {
            status["settings"]["read"]["number"].as_u64().unwrap_or(0) > before
        })
        .await;
        pages(app).await
    }

    /// The pages `settings.pending` lists.
    pub async fn pages(app: &mut Client) -> Vec<Value> {
        let pending = app.call("settings.pending", json!({}), None).await;
        assert!(pending.ok, "{:?}", pending.error);
        pending.result.unwrap()["pages"].as_array().unwrap().clone()
    }

    /// Approves `page_id` as the app does after the person's Touch ID: the challenge that names
    /// the page, then the decision with the assertion it binds.
    pub async fn approve(app: &mut Client, page_id: &Value) -> Response {
        let issued = app
            .call(
                "decision.challenge",
                json!({"settings": {"page_id": page_id}}),
                None,
            )
            .await;
        let Some(result) = issued.result.as_ref() else {
            return issued;
        };
        let presence = answering(&result["challenge"]);
        app.call(
            "decision.settings",
            json!({"page_id": page_id, "answer": "approve", "presence": presence}),
            None,
        )
        .await
    }

    pub fn code(response: &Response) -> String {
        response
            .error
            .as_ref()
            .map(|e| e.code.clone())
            .unwrap_or_default()
    }

    /// Waits until the runtime has judged the read it made as it started, which it does once it
    /// serves: the same file saved again is read and judged after it.
    pub async fn started(temp: &Temp, app: &mut Client) -> Vec<Value> {
        let text = std::fs::read_to_string(&temp.settings).unwrap_or_default();
        save(temp, app, &text).await
    }
}

use helpers::*;

/// A line that makes Overcoil stricter applies at the read: its `setting_change` is appended
/// with no presence, naming no page, and nothing waits for the person. Reading the same line
/// again appends nothing.
#[tokio::test]
async fn a_stricter_line_applies_on_save_with_no_presence() {
    let temp = Temp::new();
    temp.write_settings("confirmations:\n  lifetime_seconds: 200\n");
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    assert!(started(&temp, &mut app).await.is_empty(), "nothing waits");
    let changes = setting_changes(&temp);
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0]["key"], LIFETIME);
    assert_eq!(changes[0]["scope"], json!({"kind": "global"}));
    assert_eq!(
        (changes[0]["previous"].clone(), changes[0]["value"].clone()),
        (json!(300), json!(200))
    );
    assert_eq!(changes[0]["page_id"], Value::Null);
    assert!(
        save(&temp, &mut app, "confirmations:\n  lifetime_seconds: 200\n")
            .await
            .is_empty()
    );
    assert_eq!(
        setting_changes(&temp).len(),
        1,
        "an unchanged line appends nothing"
    );
    running.stop().await;
}

/// A line that makes Overcoil looser changes nothing until the person approves its page with
/// presence: without an assertion the decision is refused and nothing is appended; with one,
/// the record names the page and the read, and the page is gone.
#[tokio::test]
async fn a_looser_line_waits_for_touch_id() {
    let temp = Temp::new();
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    let pages = save(
        &temp,
        &mut app,
        "confirmations:\n  lifetime_seconds: 600\napproval:\n  decline_blocks_runs_without_approval: false\n",
    )
    .await;
    assert_eq!(pages.len(), 1, "one page per read: {pages:?}");
    let page = &pages[0];
    let changes = page["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["key"], DECLINE_BLOCKS);
    assert_eq!(changes[0]["direction"], "looser");
    assert_eq!(
        changes[0]["reaches_new_commands"], true,
        "it reaches commands not yet written"
    );
    assert_eq!(changes[1]["key"], LIFETIME);
    assert_eq!(
        (changes[1]["in_force"].clone(), changes[1]["asked"].clone()),
        (json!(300), json!(600))
    );
    assert_eq!(changes[1]["reaches_new_commands"], false);
    assert!(
        setting_changes(&temp).is_empty(),
        "the value in force holds"
    );

    let refused = app
        .call(
            "decision.settings",
            json!({"page_id": page["page_id"], "answer": "approve", "presence": null}),
            None,
        )
        .await;
    assert_eq!(code(&refused), "presence_required");
    assert!(setting_changes(&temp).is_empty());

    let approved = approve(&mut app, &page["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    assert_eq!(
        approved.result.unwrap()["seqs"].as_array().unwrap().len(),
        2
    );
    let changes = setting_changes(&temp);
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[1]["key"], LIFETIME);
    assert_eq!(changes[1]["value"], json!(600));
    assert_eq!(changes[1]["page_id"], page["page_id"]);
    assert_eq!(changes[1]["read"], page["read"]);
    assert!(pages_now(&mut app).await.is_empty());
    let again = approve(&mut app, &page["page_id"]).await;
    assert_eq!(code(&again), "not_found", "a page is approved once");
    running.stop().await;
}

async fn pages_now(app: &mut Client) -> Vec<Value> {
    pages(app).await
}

/// A stricter value that deletes kept data waits for Touch ID like a loosening. Declined, it
/// appends nothing and isn't asked about again until its line changes, across a restart too.
#[tokio::test]
async fn a_tightening_that_removes_waits_and_a_decline_holds() {
    let temp = Temp::new();
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    let pages = save(&temp, &mut app, "retention:\n  run_payload_age_days: 7\n").await;
    assert_eq!(pages.len(), 1);
    let change = &pages[0]["changes"][0];
    assert_eq!(change["key"], KEPT_DAYS);
    assert_eq!(change["direction"], "stricter");
    assert!(
        setting_changes(&temp).is_empty(),
        "nothing is removed before the person allows it"
    );

    let declined = app
        .call(
            "decision.settings",
            json!({"page_id": pages[0]["page_id"], "answer": "decline", "note": "keep a month", "presence": null}),
            None,
        )
        .await;
    assert!(declined.ok, "{:?}", declined.error);
    assert_eq!(declined.result.unwrap()["state"], "declined");
    assert!(
        save(&temp, &mut app, "retention:\n  run_payload_age_days: 7\n")
            .await
            .is_empty()
    );
    running.stop().await;

    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    assert!(
        started(&temp, &mut app).await.is_empty(),
        "a restart asks nothing again"
    );
    let pages = save(&temp, &mut app, "retention:\n  run_payload_age_days: 5\n").await;
    assert_eq!(pages.len(), 1, "a changed line asks again");
    assert!(setting_changes(&temp).is_empty());
    running.stop().await;
}

/// No edit of the file changes a value in force by itself: a line back at the value in force
/// withdraws its page, an empty or broken file proposes nothing, and a line changed to a third
/// value supersedes the page it made, which can no longer be approved.
#[tokio::test]
async fn editing_the_file_never_changes_the_value_in_force() {
    let temp = Temp::new();
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    let first = save(&temp, &mut app, "confirmations:\n  lifetime_seconds: 600\n").await;
    assert_eq!(first.len(), 1);
    assert!(
        save(&temp, &mut app, "confirmations:\n  lifetime_seconds: 300\n")
            .await
            .is_empty(),
        "back at the value in force, the page is withdrawn"
    );
    assert_eq!(
        line_rows(&temp),
        vec![(
            LIFETIME.to_owned(),
            "global".to_owned(),
            Some("300".to_owned()),
            Some("superseded".to_owned())
        )]
    );
    assert!(
        save(&temp, &mut app, "").await.is_empty(),
        "an empty file proposes nothing"
    );
    let asked = save(&temp, &mut app, "confirmations:\n  lifetime_seconds: 600\n").await;
    assert_eq!(asked.len(), 1);
    let broken = save(&temp, &mut app, "confirmations: [\n").await;
    assert_eq!(
        broken, asked,
        "a broken file proposes and withdraws nothing"
    );
    let third = save(&temp, &mut app, "confirmations:\n  lifetime_seconds: 900\n").await;
    assert_eq!(third.len(), 1);
    assert_ne!(
        third[0]["page_id"], asked[0]["page_id"],
        "a new value takes a new page"
    );
    assert_eq!(third[0]["changes"][0]["asked"], json!(900));
    let stale = approve(&mut app, &asked[0]["page_id"]).await;
    assert_eq!(
        code(&stale),
        "not_found",
        "a page whose line changed can't be approved"
    );
    assert!(
        setting_changes(&temp).is_empty(),
        "no edit changed the value in force"
    );
    running.stop().await;
}

/// In lockdown nothing is judged: a stricter line appends nothing, a looser one makes no page,
/// no line is remembered, and no settings decision or challenge is served.
#[tokio::test]
async fn a_chain_that_cant_be_verified_decides_nothing() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let db = temp.support.join("store").join("overcoil.db");
    let changed = rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "UPDATE policy_records SET record_json = json_set(record_json, '$.payload.name', 'edited')
             WHERE seq = 1",
            [],
        )
        .unwrap();
    assert_eq!(changed, 1);
    temp.write_settings(
        "confirmations:\n  lifetime_seconds: 200\nretention:\n  run_payload_age_days: 7\n",
    );
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let status = app.call("runtime.status", json!({}), None).await;
    assert_eq!(status.result.unwrap()["integrity"], "lockdown");
    let pages = save(
        &temp,
        &mut app,
        "confirmations:\n  lifetime_seconds: 600\nretention:\n  run_payload_age_days: 7\n",
    )
    .await;
    assert!(pages.is_empty(), "no page is made in lockdown");
    assert!(setting_changes(&temp).is_empty());
    assert!(
        line_rows(&temp).is_empty(),
        "no line is remembered in lockdown"
    );
    let decided = app
        .call(
            "decision.settings",
            json!({"page_id": "set_01j8x3n1b3c5d7e9f1g3h5j7k9", "answer": "decline", "presence": null}),
            None,
        )
        .await;
    assert_eq!(code(&decided), "integrity_lockdown");
    let challenged = app
        .call(
            "decision.challenge",
            json!({"settings": {"page_id": "set_01j8x3n1b3c5d7e9f1g3h5j7k9"}}),
            None,
        )
        .await;
    assert_eq!(code(&challenged), "integrity_lockdown");
    running.stop().await;
}

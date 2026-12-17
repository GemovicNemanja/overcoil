//! The `setting lines` transactions through a real store (`spec/storage/transactions.md`): a
//! judgement that writes its rows with the stricter values it records in one transaction, the
//! rows read back as written, a page approved once with its records and never twice, a decline
//! with its note, a `setting_change` whose value the record schema refuses refused at the
//! append, and a reset that forgets every row.

use crate::support;

use overcoil_protocol::decisions::SettingScope;
use overcoil_store::chain::StoreError;
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::{Payload, PolicyRecord, SettingChange};
use overcoil_store::setting_lines::{Proposal, ProposalState, SettingLine};
use serde_json::{Value, json};
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const PAGE: &str = "set_01j8x3n1b3c5d7e9f1g3h5j7k9";

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    pub fn change(key: &str, value: Value, previous: Value, page: Option<&str>) -> Payload {
        Payload::SettingChange(SettingChange {
            generation: None,
            key: key.to_owned(),
            page_id: page.map(str::to_owned),
            previous,
            read: 1,
            scope: SettingScope::Global,
            value,
        })
    }

    pub fn pending(key: &str, asked: Value, in_force: Value) -> SettingLine {
        SettingLine {
            key: key.to_owned(),
            scope: SettingScope::Global,
            line: Some(asked.clone()),
            proposal: Some(Proposal {
                state: ProposalState::Pending,
                page_id: PAGE.to_owned(),
                asked,
                in_force,
                read_number: 1,
                read_at: NOW_MS,
                decided_at: None,
                note: None,
            }),
        }
    }

    pub fn setting_changes(store: &Store) -> Vec<SettingChange> {
        store
            .records()
            .unwrap()
            .into_iter()
            .filter_map(|record| match record.payload {
                Payload::SettingChange(change) => Some(change),
                _ => None,
            })
            .collect()
    }
}

use helpers::*;

/// A stricter value recorded on read commits with the row of its line; a row with no proposal
/// reads back as written, a command's scope included.
#[test]
fn a_judgement_writes_its_rows_with_the_records_it_appends() {
    let temp = TempSupport::new("setting-lines-judge");
    let mut store = open(&temp);
    let stricter = SettingLine {
        key: "confirmations.lifetime_seconds".to_owned(),
        scope: SettingScope::Global,
        line: Some(json!(200)),
        proposal: None,
    };
    let scoped = SettingLine {
        key: "confirmations.lifetime_seconds".to_owned(),
        scope: SettingScope::Command {
            name: "3f1d8c2e-6b0a-4c5e-9d21-7a4b8e0f1c35".to_owned(),
        },
        line: None,
        proposal: None,
    };
    let appended = store
        .judge_setting_lines(
            &[stricter.clone(), scoped.clone()],
            vec![change(
                "confirmations.lifetime_seconds",
                json!(200),
                json!(300),
                None,
            )],
            NOW_MS,
        )
        .unwrap();
    assert_eq!(appended.len(), 1);
    // Rows read back by key, then scope kind, then scope name.
    assert_eq!(store.setting_lines().unwrap(), vec![scoped, stricter]);
    let changes = setting_changes(&store);
    assert_eq!(changes.len(), 1);
    assert_eq!(
        (changes[0].value.clone(), changes[0].previous.clone()),
        (json!(200), json!(300))
    );
    // Rows alone commit without a record.
    let mut moved = pending("approval.needed_when.secret", json!(false), json!(true));
    moved.proposal = None;
    assert!(
        store
            .judge_setting_lines(std::slice::from_ref(&moved), Vec::new(), NOW_MS)
            .unwrap()
            .is_empty()
    );
    assert!(store.setting_lines().unwrap().contains(&moved));
}

/// Approving a page appends its records, moves its rows to approved and consumes nothing a
/// second time: a page with no pending row is refused and writes nothing.
#[test]
fn a_page_is_approved_once() {
    let temp = TempSupport::new("setting-lines-approve");
    let mut store = open(&temp);
    let row = pending("confirmations.lifetime_seconds", json!(600), json!(300));
    store
        .judge_setting_lines(std::slice::from_ref(&row), Vec::new(), NOW_MS)
        .unwrap();
    let record = change(
        "confirmations.lifetime_seconds",
        json!(600),
        json!(300),
        Some(PAGE),
    );
    let appended = store
        .approve_settings(PAGE, vec![record.clone()], None, NOW_MS + 1)
        .unwrap();
    assert_eq!(appended.len(), 1);
    let rows = store.setting_lines().unwrap();
    let proposal = rows[0].proposal.as_ref().unwrap();
    assert_eq!(proposal.state, ProposalState::Approved);
    assert_eq!(proposal.decided_at, Some(NOW_MS + 1));
    let again = store.approve_settings(PAGE, vec![record], None, NOW_MS + 2);
    assert!(
        matches!(again, Err(StoreError::SettingsPageNotPending { .. })),
        "{again:?}"
    );
    assert_eq!(setting_changes(&store).len(), 1, "nothing appended twice");
}

/// A decline keeps the person's note and appends nothing; a page with nothing pending declines
/// nothing.
#[test]
fn a_decline_keeps_its_note() {
    let temp = TempSupport::new("setting-lines-decline");
    let mut store = open(&temp);
    let row = pending("retention.run_payload_age_days", json!(7), json!(30));
    store
        .judge_setting_lines(std::slice::from_ref(&row), Vec::new(), NOW_MS)
        .unwrap();
    assert!(
        store
            .decline_settings(PAGE, Some("keep a month"), NOW_MS + 1)
            .unwrap()
    );
    let proposal = store.setting_lines().unwrap()[0].proposal.clone().unwrap();
    assert_eq!(proposal.state, ProposalState::Declined);
    assert_eq!(proposal.note.as_deref(), Some("keep a month"));
    assert!(!store.decline_settings(PAGE, None, NOW_MS + 2).unwrap());
    assert!(setting_changes(&store).is_empty());
}

/// A value the record schema's `setting_value` refuses, an object or null, never reaches the
/// chain, since verification's schema check is the record's parse; a list of words does.
#[test]
fn a_setting_change_holds_only_a_setting_value() {
    for refused in [json!({"a": 1}), Value::Null, json!([1, 2]), json!(1.5)] {
        let record = json!({
            "mac": "", "policy_record": 1, "previous_hash": "0".repeat(64),
            "recorded_at": "2026-09-15T08:00:00.000Z", "seq": 1,
            "payload": {"kind": "setting_change", "key": "presence.also_ask_for",
                "page_id": null, "previous": [], "read": 1, "scope": {"kind": "global"},
                "value": refused},
        });
        assert!(
            serde_json::from_value::<PolicyRecord>(record).is_err(),
            "{refused} is no setting value"
        );
    }
    let temp = TempSupport::new("setting-lines-values");
    let mut store = open(&temp);
    store
        .append(
            change("presence.also_ask_for", json!(["run_any"]), json!([]), None),
            NOW_MS,
        )
        .unwrap();
    assert_eq!(setting_changes(&store)[0].value, json!(["run_any"]));
}

/// A store in lockdown judges nothing, and writes no row.
#[test]
fn a_store_in_lockdown_judges_nothing() {
    let temp = TempSupport::new("setting-lines-lockdown");
    {
        let mut store = open(&temp);
        store
            .append(
                change(
                    "confirmations.lifetime_seconds",
                    json!(200),
                    json!(300),
                    None,
                ),
                NOW_MS,
            )
            .unwrap();
    }
    temp.raw()
        .execute(
            "UPDATE policy_records SET record_json = json_set(record_json, '$.payload.value', 100)",
            [],
        )
        .unwrap();
    let mut store = open(&temp);
    assert!(store.integrity().lockdown().is_some());
    let row = pending("confirmations.lifetime_seconds", json!(600), json!(300));
    let refused = store.judge_setting_lines(std::slice::from_ref(&row), Vec::new(), NOW_MS);
    assert!(
        matches!(refused, Err(StoreError::Lockdown(_))),
        "{refused:?}"
    );
    assert!(store.setting_lines().unwrap().is_empty());
}

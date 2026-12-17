//! The commands Stream Deck keys have named (`spec/export/stream-deck.md`, key records): a record
//! is kept with the principal and time of its first insert, a second one changes nothing, and
//! every recorded ID is read back, whether or not a file claims it.

use crate::support;

use overcoil_store::key_records::KeyRecord;
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use support::{OPTIONS, TempSupport};

#[test]
fn a_record_is_kept_once_with_its_first_principal_and_time() {
    let temp = TempSupport::new("key-records");
    let mut store = Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
    {
        let conn = temp.raw();
        for id in ["prn_deck", "prn_other"] {
            conn.execute(
                "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                    claimed_info_json, key, created_at)
                 VALUES (?1, ?1, 'stream_deck', 'Stream Deck', 'test', '{}', zeroblob(32), 1)",
                [id],
            )
            .unwrap();
        }
    }
    let id = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    let unclaimed = "0f1e2d3c-4b5a-4968-8776-655443322110";
    assert!(store.keyed_commands().unwrap().is_empty());
    assert_eq!(store.key_record(id).unwrap(), None);
    assert!(store.record_key(id, "prn_deck", 10).unwrap());
    assert!(!store.record_key(id, "prn_other", 20).unwrap());
    assert!(store.record_key(unclaimed, "prn_other", 30).unwrap());
    assert_eq!(
        store.key_record(id).unwrap(),
        Some(KeyRecord {
            command_id: id.to_owned(),
            principal_id: "prn_deck".to_owned(),
            recorded_at: 10,
        })
    );
    assert_eq!(
        store
            .keyed_commands()
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [unclaimed, id]
    );
}

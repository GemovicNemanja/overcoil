//! The applied schema against `spec/storage/tables.json` and the shipped migration steps.

use crate::support;

use std::collections::BTreeSet;

use overcoil_fixtures::{spec_json, spec_text};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::schema::STORE_SCHEMA_VERSION;
use support::{OPTIONS, TempSupport};

#[test]
fn the_shipped_steps_are_the_spec_files_and_produce_the_schema_version() {
    let builtin = Migrations::builtin();
    assert_eq!(builtin.version(), STORE_SCHEMA_VERSION);
    for step in builtin.steps() {
        let file = spec_text(&format!("storage/migrations/{:04}.sql", step.version)).unwrap();
        assert_eq!(step.sql, file);
    }
}

#[test]
fn a_fresh_store_holds_every_table_and_column_the_registry_names() {
    let temp = TempSupport::new("registry");
    drop(Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap());
    let raw = temp.raw();
    let tables: BTreeSet<String> = raw
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let registry = spec_json("storage/tables.json").unwrap();
    assert_eq!(registry["store_schema"], STORE_SCHEMA_VERSION);
    let mut named = BTreeSet::new();
    for entry in registry["tables"].as_array().unwrap() {
        let table = entry["table"].as_str().unwrap();
        assert!(
            tables.contains(table),
            "table {table} is in the registry but not the store"
        );
        named.insert(table.to_owned());
        let columns: BTreeSet<String> = raw
            .prepare("SELECT name FROM pragma_table_xinfo(?1)")
            .unwrap()
            .query_map([table], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let payload = entry["payload_columns"].as_array().unwrap().iter();
        let json = entry["json_columns"].as_object().unwrap().keys();
        for column in payload
            .map(|c| c.as_str().unwrap())
            .chain(json.map(String::as_str))
        {
            assert!(
                columns.contains(column),
                "column {table}.{column} is in the registry but not the store"
            );
        }
    }
    assert_eq!(
        tables, named,
        "the store and the registry name different tables"
    );
}

//! The store's identity and version: `spec/storage/migrations.md`.

/// The schema version this crate creates, held in `PRAGMA user_version`. Version N is the result of
/// applying `spec/storage/migrations/0001.sql` through `NNNN.sql`, N written as four digits, to an
/// empty database.
pub const STORE_SCHEMA_VERSION: u32 = 29;

/// The `PRAGMA application_id` every Overcoil store carries. It says the file is Overcoil's and
/// nothing about its version.
pub const APPLICATION_ID: u32 = 1_331_053_906;

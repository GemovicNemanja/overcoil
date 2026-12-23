//! The Overcoil store: the SQLite state, the signed policy record chain, migrations and the
//! keychain items the chain relies on.
//!
//! This crate holds the shapes the store persists as JSON documents and the `policy` area defines:
//! the policy record with every payload kind, the prepared invocation with its scope, the
//! confirmation and the dispatch record. It opens a store by the procedure of
//! `spec/storage/migrations.md`, refusing one it cannot trust, and writes through the one
//! connection `spec/storage/transactions.md` describes.
//!
//! The policy chain is signed and verified as `spec/policy/chain.md` states ([`chain`]), with
//! the key and head read and written through the [`keys::KeyStore`] interface the platform
//! implements, beside each secret slot's value ([`secrets`]). A chain that fails verification
//! puts the store into lockdown, in which it appends nothing and hands no record to a decision.

pub mod artifacts;
pub mod base64;
pub mod catalogue;
pub mod chain;
pub mod crypto;
pub mod enrollments;
pub mod exports;
pub mod flows;
pub mod history;
pub mod ids;
pub mod instant;
pub mod invocation;
pub mod keep_awake;
pub mod key_records;
pub mod keys;
pub mod limits;
pub mod migrations;
pub mod open;
pub mod output_folders;
mod platform;
pub mod policy;
pub mod problems;
pub mod profiles;
pub mod recovery;
pub mod repairs;
pub mod requests;
pub mod retention;
pub mod reviews;
pub mod runs;
pub mod schedule_moves;
pub mod schedules;
pub mod schema;
pub mod secrets;
pub mod setting_lines;
pub mod tombstones;
pub mod verifications;
pub mod writes;

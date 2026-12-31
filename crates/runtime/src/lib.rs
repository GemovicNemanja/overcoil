//! The Overcoil runtime: the background helper that owns execution and durable state.
//!
//! This crate is responsible for the protocol endpoints, client sessions, the approval channel,
//! the scheduler, job supervision, events and notifications. It composes the `catalogue`,
//! `engine`, `store`, `protocol` and `integrations` crates, and it is the only process that
//! spawns commands or writes the store.
//!
//! [`serve`] starts the runtime: the singleton startup of `spec/protocol/transport.md`, the
//! protocol endpoint, the approval endpoint behind the peer check of `platform`, sessions, the
//! human decisions of `spec/policy/`, the catalogue scan and its reconciliation from file-system
//! events, the gates and the dispatch boundary, and the `argv` runs the engine performs. The
//! store is opened with the key store the platform supplies, and its signed policy chain is
//! verified at start and inside every transaction that decides; a chain that fails puts the
//! runtime into lockdown, in which nothing dispatches and no human decision is made.
//!
//! macOS process, permission, notification and keychain code belongs in platform modules behind
//! interfaces; `platform` holds the calls the runtime makes today.
#![deny(unsafe_code)]

pub mod access;
pub mod auth;
pub mod awake;
pub use overcoil_store::base64;
pub mod clock;
pub mod digests;
pub mod envelope;
pub mod error;
pub mod ids;
pub mod negotiation;
pub mod nested;
pub mod notifications;
pub mod platform;
pub mod presence;
pub mod presence_settings;
pub mod privacy;
pub mod repair;
pub mod restart;
pub mod retention;
pub mod roots;
pub mod runtime_log;
pub mod serve;
pub mod settings_file;
pub mod spans;
pub mod state;
pub mod strict_json;
pub mod support;
pub mod verification;
pub mod watching;

pub mod artifacts;
mod buttons;
mod catalogue;
pub mod chain;
pub mod composite;
pub mod confirmations;
#[cfg(debug_assertions)]
pub mod debug_only;
mod decisions;
pub mod doctor;
pub mod enrollment;
mod examples;
mod executor;
mod exports;
mod flows;
pub mod gates;
pub mod grants;
mod history;
mod imports;
mod keeping;
mod keys;
pub mod lifecycle;
mod needs_you;
pub mod observation;
pub mod occurrences;
mod opening;
mod ops;
pub mod problems;
pub use ops::{CONFIRMATION_LIFETIME_MS, parse_params};
pub mod profiles;
mod proposals;
pub mod readmission;
pub mod relaunch;
mod requests;
mod results;
mod review_bound;
mod run_facts;
pub mod schedule_moves;
mod schedule_timing;
pub mod scheduler;
pub mod schedules;
mod secrets;
mod server;
mod session;
mod setup;
mod subscriptions;
mod typed;
pub mod unapproved;
mod unapproved_schedules;
pub mod unattended;
pub mod updater;
pub mod writes;

/// The product version the runtime reports.
pub const PRODUCT_VERSION: &str = env!("CARGO_PKG_VERSION");

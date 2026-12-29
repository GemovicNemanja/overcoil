//! The Overcoil local protocol: the shapes every client and the runtime exchange.
//!
//! `spec/protocol/` defines the framing, the envelopes, every operation's parameters and result,
//! the error registry, the CLI's JSON output and the client credential file. This crate holds
//! those shapes as one definition, so the runtime, the command-line tool and the app's trusted
//! backend agree on every byte, plus the pure frame codec that turns bytes into payloads.
//!
//! It also holds the shapes the operations schema reaches into other areas for by reference: the
//! schedule object, proposal and occurrence from `spec/scheduling/`, and the human-presence
//! challenge and assertion from `spec/policy/`, which the app sends over the approval channel,
//! plus the human-decision operations of [`decisions`], which only the approval endpoint serves.
//!
//! Nothing here performs I/O, keeps a clock or validates meaning. A value that deserializes has
//! the schema's shape; the runtime decides what it means.
#![forbid(unsafe_code)]

pub mod capabilities;
pub mod cli_output;
pub mod credential;
pub mod decisions;
pub mod envelope;
pub mod errors;
pub mod escapes;
pub mod frame;
pub mod ops;
pub mod presence;
pub mod scheduling;
pub(crate) mod serde_util;
pub mod settings;
pub mod starting;
pub mod time;

/// The `format` crate's [`string_enum!`](overcoil_format::string_enum) macro, re-exported so crates
/// downstream of the protocol declare their code enums the same way without depending on `format`.
pub use overcoil_format::string_enum;

/// The one protocol version this crate speaks, carried in every frame's `protocol` member.
pub const PROTOCOL_VERSION: u32 = 1;

/// A time in RFC 3339 UTC form with a `Z` suffix and at most millisecond precision.
pub type Time = String;
/// A revision, digest or hash as the protocol writes it.
pub type Revision = String;
/// A command's UUID.
pub type CommandId = String;
/// `ses_` followed by 26 Crockford base32 characters.
pub type SessionId = String;
/// `sub_` followed by 26 Crockford base32 characters.
pub type SubscriptionId = String;
/// `prn_` followed by 26 Crockford base32 characters.
pub type PrincipalId = String;
/// `enr_` followed by 26 Crockford base32 characters.
pub type EnrollmentId = String;
/// `run_` followed by 26 Crockford base32 characters.
pub type RunId = String;
/// `ver_` followed by 26 Crockford base32 characters.
pub type VerificationId = String;
/// `rpk_` followed by 26 Crockford base32 characters.
pub type RepairPackageId = String;
/// `root_` followed by 26 Crockford base32 characters.
pub type RootId = String;
/// `sch_` followed by 26 Crockford base32 characters.
pub type ScheduleId = String;
/// A client's request ID, scoped to its principal.
pub type RequestId = String;
/// 32 bytes as base64url without padding: a key, a challenge or a proof.
pub type Key = String;

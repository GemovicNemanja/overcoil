//! The Overcoil catalogue: what the registered roots hold.
//!
//! This crate is responsible for registered roots, reconciliation, identity and name conflicts,
//! and the valid, invalid, missing and unavailable entries the runtime serves. It reads command
//! files through the `format` crate and never spawns a command or writes the store: the runtime
//! maps what this crate finds onto the store's rows and the protocol's shapes.
//!
//! [`scan`](scan::scan) walks every registered root and classifies each command file it finds;
//! [`rescan`](scan::rescan) reads again only below the directories that changed, keeping every
//! other entry of an earlier catalogue and every file whose [`Stamp`] is unchanged.
//! [`drifted`](scan::drifted) compares the roots with a catalogue without opening a file and
//! names the directories a rescan should read again.
//! [`reconcile`](reconcile::reconcile) compares a scan with what the store knew and produces the
//! [`Catalogue`](entry::Catalogue) the runtime serves, the change each entry went through, the
//! rows to retire and the revisions the store has not recorded. [`Catalogue::resolve`] turns a
//! command ID, `root/name` or bare name into an entry, or into the conflict or ambiguity the
//! reference has.
//!
//! [`Composition`] reads every valid file of format version 1 or 2 to check a version 2 flow
//! against the commands it names and to list the flows that use each command.
//!
//! No contract area defines a catalogue shape of its own: the entry states are the `protocol`
//! area's `catalogue_state`, the tables are the `storage` area's, and the digests, the examples
//! folder and the diagnostics are the `format` area's.
#![forbid(unsafe_code)]

pub mod compose;
pub mod entry;
pub mod reconcile;
pub mod root;
pub mod scan;

pub use compose::{Composition, Dependent, MAX_FLOW_DEPTH, Member, named_children};
pub use entry::{Catalogue, Entry, FileIdentity, Resolution, ResolveError, Stamp, is_command_id};
pub use reconcile::{Change, EntryChange, Known, NewRevision, Reconciled, Retired, reconcile};
pub use root::{Availability, Root, RootStatus, UnavailableReason, availability};
pub use scan::{
    DEFAULT_SKIPPED_DIRECTORIES, DRIFTED_DIRECTORIES, MAX_DEPTH, MAX_FILES, SETTLE_MS, Scan,
    ScanOptions, TRASH_DIRECTORIES, directories, drifted, is_scanned, is_walked, rescan, scan,
};

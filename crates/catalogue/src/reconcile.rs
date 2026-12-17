//! Reconciling a scan with what the store knew (`ARCHITECTURE.md` §8.1, §8.2 and the `observe`
//! transaction of `spec/storage/transactions.md`).
//!
//! The store's rows say which paths the catalogue held and what each held. A scan says what the
//! roots hold now. Reconciliation names what happened to each path: a new file, a file whose
//! revision changed, one that moved to another path, one that is gone, one that came back, one
//! whose state changed, and the entries under a root that cannot be read now. Nothing is dropped
//! silently: a file that is gone becomes `missing`, a root that is offline makes its entries
//! `unavailable`, and both stay in the catalogue until a person deals with them.
//!
//! Reconciliation changes no approval. The chain is the only source of a grant, and the store
//! decides which revisions it has already recorded.

use std::collections::{BTreeMap, BTreeSet};

use overcoil_format::{Diagnostic, Risk};
use overcoil_protocol::ops::CatalogueState;

use crate::entry::{Catalogue, Entry, FileIdentity};
use crate::root::{Availability, RootStatus};
use crate::scan::Scan;

/// What the store recorded about one path under a root.
#[derive(Debug, Clone, PartialEq)]
pub struct Known {
    pub root_id: String,
    pub path: String,
    pub command_id: Option<String>,
    pub name: Option<String>,
    pub state: CatalogueState,
    pub full_file_revision: Option<String>,
    pub executable_digest: Option<String>,
    pub schema_digest: Option<String>,
    pub title: Option<String>,
    pub risk: Option<Risk>,
    pub tags: Vec<String>,
    pub diagnostics: Vec<Diagnostic>,
    pub identity: Option<FileIdentity>,
}

impl Known {
    fn is_present(&self) -> bool {
        !matches!(
            self.state,
            CatalogueState::Missing | CatalogueState::Unavailable
        )
    }
}

/// What happened to a path since the store last saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// A path the store did not know.
    Added,
    /// The file's bytes changed.
    Changed {
        previous_revision: Option<String>,
    },
    /// The command's ID left another path that is gone now. That path's row is retired.
    Moved {
        from_root_id: String,
        from_path: String,
    },
    /// The file is gone; the entry is `missing`.
    Removed,
    /// A missing or unavailable file is readable again.
    Restored,
    /// The same bytes in another state: a conflict that appeared or cleared, a file that became
    /// unreadable, or a root that went offline or came back.
    StateChanged {
        previous: CatalogueState,
    },
    Unchanged,
}

/// One entry's change, keyed like the store's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryChange {
    pub root_id: String,
    pub path: String,
    pub change: Change,
}

/// A row the store drops: the path a command moved away from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retired {
    pub root_id: String,
    pub path: String,
}

/// A revision the store may not have recorded: a file with an ID whose revision differs from
/// the one the store knew at its path. The store keeps it as an external revision when it has
/// no row for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRevision {
    pub root_id: String,
    pub command_id: String,
    pub full_file_revision: String,
    pub bytes: Vec<u8>,
}

/// The outcome of reconciliation: the catalogue to serve and what the store should record.
#[derive(Debug, Clone, PartialEq)]
pub struct Reconciled {
    pub catalogue: Catalogue,
    pub changes: Vec<EntryChange>,
    pub retired: Vec<Retired>,
    pub revisions: Vec<NewRevision>,
}

/// An entry built from what the store knew, for a file the scan could not read.
fn carry(status: &RootStatus, known: &Known, state: CatalogueState) -> Entry {
    Entry {
        root: status.root.clone(),
        path: known.path.clone(),
        absolute: status.root.path.join(&known.path),
        state,
        id: known.command_id.clone(),
        name: known.name.clone(),
        title: known.title.clone(),
        risk: known.risk,
        tags: known.tags.clone(),
        full_file_revision: known.full_file_revision.clone(),
        executable_digest: known.executable_digest.clone(),
        schema_digest: known.schema_digest.clone(),
        identity: known.identity,
        stamp: None,
        command: None,
        version_2: None,
        diagnostics: known.diagnostics.clone(),
        end: None,
        bytes: Vec::new(),
    }
}

fn state_change(known: &Known, state: CatalogueState) -> Change {
    if known.state == state {
        Change::Unchanged
    } else {
        Change::StateChanged {
            previous: known.state,
        }
    }
}

/// Compares a scan with the store's rows for the scanned roots. Rows for roots the scan did not
/// cover are ignored.
pub fn reconcile(scan: Scan, known: &[Known]) -> Reconciled {
    let roots: BTreeMap<&str, &RootStatus> = scan
        .roots
        .iter()
        .map(|status| (status.root.root_id.as_str(), status))
        .collect();
    let known: Vec<&Known> = known
        .iter()
        .filter(|row| roots.contains_key(row.root_id.as_str()))
        .collect();
    let known_by_key: BTreeMap<(&str, &str), &Known> = known
        .iter()
        .map(|row| ((row.root_id.as_str(), row.path.as_str()), *row))
        .collect();
    let scanned_keys: BTreeSet<(String, String)> = scan
        .entries
        .iter()
        .map(|entry| (entry.root.root_id.clone(), entry.path.clone()))
        .collect();
    // Where a command's ID may have moved from: a known path under an available root that the
    // scan did not find.
    let mut vacated: BTreeMap<&str, Vec<&Known>> = BTreeMap::new();
    for row in &known {
        let available = roots
            .get(row.root_id.as_str())
            .is_some_and(|status| status.availability == Availability::Available);
        if available
            && !scanned_keys.contains(&(row.root_id.clone(), row.path.clone()))
            && let Some(id) = row.command_id.as_deref()
        {
            vacated.entry(id).or_default().push(row);
        }
    }

    let present_ids: BTreeSet<String> = scan
        .entries
        .iter()
        .filter(|entry| entry.is_present())
        .filter_map(|entry| entry.id.clone())
        .collect();

    let mut entries = Vec::with_capacity(scan.entries.len() + known.len());
    let mut changes = Vec::new();
    let mut retired = Vec::new();
    let mut revisions = Vec::new();
    let mut retired_keys: BTreeSet<(String, String)> = BTreeSet::new();

    for mut entry in scan.entries {
        let key = (entry.root.root_id.as_str(), entry.path.as_str());
        let previous = known_by_key.get(&key).copied();
        // The revision the store knew for this command at this path, or at the path it moved
        // from, so a move alone records nothing.
        let mut known_revision = previous.and_then(|known| known.full_file_revision.clone());
        let change = match previous {
            Some(known) if entry.state == CatalogueState::Unavailable => {
                let Some(status) = roots.get(known.root_id.as_str()) else {
                    continue;
                };
                entry = carry(status, known, CatalogueState::Unavailable);
                state_change(known, CatalogueState::Unavailable)
            }
            Some(known) if !known.is_present() => Change::Restored,
            Some(known) if known.full_file_revision != entry.full_file_revision => {
                Change::Changed {
                    previous_revision: known.full_file_revision.clone(),
                }
            }
            Some(known) => state_change(known, entry.state),
            None => match entry
                .id
                .as_deref()
                .and_then(|id| vacated.get_mut(id))
                .and_then(Vec::pop)
            {
                Some(from) => {
                    known_revision = from.full_file_revision.clone();
                    retired_keys.insert((from.root_id.clone(), from.path.clone()));
                    retired.push(Retired {
                        root_id: from.root_id.clone(),
                        path: from.path.clone(),
                    });
                    Change::Moved {
                        from_root_id: from.root_id.clone(),
                        from_path: from.path.clone(),
                    }
                }
                None => Change::Added,
            },
        };
        if let (Some(id), Some(revision)) = (&entry.id, &entry.full_file_revision)
            && entry.is_present()
            && known_revision.as_ref() != Some(revision)
        {
            revisions.push(NewRevision {
                root_id: entry.root.root_id.clone(),
                command_id: id.clone(),
                full_file_revision: revision.clone(),
                bytes: entry.bytes.clone(),
            });
        }
        changes.push(EntryChange {
            root_id: entry.root.root_id.clone(),
            path: entry.path.clone(),
            change,
        });
        entries.push(entry);
    }

    for row in &known {
        let key = (row.root_id.clone(), row.path.clone());
        if scanned_keys.contains(&key) || retired_keys.contains(&key) {
            continue;
        }
        let Some(status) = roots.get(row.root_id.as_str()) else {
            continue;
        };
        let (state, change) = match status.availability {
            Availability::Available => {
                // The identity lives on at another path the scan found, so this row is the
                // copy or the old name that went away, not a missing command.
                if row
                    .command_id
                    .as_ref()
                    .is_some_and(|id| present_ids.contains(id))
                {
                    retired.push(Retired {
                        root_id: row.root_id.clone(),
                        path: row.path.clone(),
                    });
                    continue;
                }
                (
                    CatalogueState::Missing,
                    if row.state == CatalogueState::Missing {
                        Change::Unchanged
                    } else {
                        Change::Removed
                    },
                )
            }
            Availability::Unavailable(_) => (
                CatalogueState::Unavailable,
                state_change(row, CatalogueState::Unavailable),
            ),
        };
        entries.push(carry(status, row, state));
        changes.push(EntryChange {
            root_id: row.root_id.clone(),
            path: row.path.clone(),
            change,
        });
    }

    let mut catalogue = Catalogue {
        roots: scan.roots,
        entries,
    };
    catalogue.sort();
    Reconciled {
        catalogue,
        changes,
        retired,
        revisions,
    }
}

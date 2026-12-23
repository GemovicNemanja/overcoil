//! The registered output folders, replayed from the signed chain, and the checks an append makes
//! before it signs a registration or a removal (`spec/storage/output-folders.md`, registration
//! and identity).
//!
//! The set is a fact of the verified current chain and of nothing else: a history that is
//! ambiguous or malformed is an error, never an empty or a partial set. Nothing here touches a
//! folder. What the disk holds now, an alias or a link in a path, and the command folders are
//! checked where the folder is opened; the paths compared here are the canonical ones the
//! records name.

use std::path::Path;

use rusqlite::TransactionBehavior;

use overcoil_protocol::Time;

use crate::chain::{ChainRecord, Integrity, StoreError, read_chain};
use crate::open::Store;
use crate::policy::{OutputFolderRegistration, Payload, Revocation, RevocationSubject};

/// Why a registration or a removal can't stand: in the chain, no set is established from it; in
/// a decision, nothing is appended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputFolderError {
    /// An ID a registration of this chain already took, in force or removed.
    IdReused { output_folder_id: String },
    /// A removal of an ID that is not in force.
    NotInForce { output_folder_id: String },
    /// A record whose members contradict each other or the schema.
    Malformed {
        output_folder_id: String,
        what: &'static str,
    },
    /// The name of a folder in force.
    NameTaken { name: String },
    /// A folder that is one in force, inside it or around it.
    Overlaps { path: String, other: String },
    /// A registration with no presence challenge to consume.
    PresenceMissing { output_folder_id: String },
    /// A registration reviewed for another request than the one the decision answers, or a
    /// removal that answers one.
    RequestMismatch { output_folder_id: String },
    /// Two missing folders reviewed, and the decision registers no command folder at the first.
    ParentNotRegistered { output_folder_id: String },
}

impl std::fmt::Display for OutputFolderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IdReused { output_folder_id } => {
                write!(f, "output folder {output_folder_id} was registered before")
            }
            Self::NotInForce { output_folder_id } => {
                write!(f, "output folder {output_folder_id} is not registered")
            }
            Self::Malformed {
                output_folder_id,
                what,
            } => write!(f, "output folder {output_folder_id} has {what}"),
            Self::NameTaken { name } => {
                write!(f, "an output folder is already registered as {name}")
            }
            Self::Overlaps { path, other } => {
                write!(f, "the output folder {path} overlaps {other}")
            }
            Self::PresenceMissing { output_folder_id } => write!(
                f,
                "output folder {output_folder_id} has no presence challenge to consume"
            ),
            Self::RequestMismatch { output_folder_id } => write!(
                f,
                "output folder {output_folder_id} was not reviewed for the request the decision \
                 answers"
            ),
            Self::ParentNotRegistered { output_folder_id } => write!(
                f,
                "output folder {output_folder_id} has two missing folders, and the decision \
                 registers no command folder at the first"
            ),
        }
    }
}

impl std::error::Error for OutputFolderError {}

/// The record that removed a registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub seq: u64,
    pub recorded_at: Time,
}

/// One registration of the chain, with its removal when it is no longer in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputFolder {
    pub seq: u64,
    pub recorded_at: Time,
    pub registration: OutputFolderRegistration,
    pub removed: Option<Removal>,
}

/// Every output folder registration of a chain, in the order of its records.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutputFolders {
    history: Vec<OutputFolder>,
}

impl OutputFolders {
    /// Replays a verified chain's records. The first registration or removal that can't stand
    /// refuses the whole set.
    pub fn replay(records: &[ChainRecord]) -> Result<Self, OutputFolderError> {
        let mut folders = Self::default();
        for record in records {
            folders.apply(record.seq, &record.recorded_at, &record.payload)?;
        }
        Ok(folders)
    }

    /// Every registration, the removed ones included: what an accepted result's link is traced
    /// through.
    pub fn history(&self) -> &[OutputFolder] {
        &self.history
    }

    /// The registrations in force.
    pub fn in_force(&self) -> impl Iterator<Item = &OutputFolder> {
        self.history
            .iter()
            .filter(|folder| folder.removed.is_none())
    }

    /// The registration in force under an ID.
    pub fn get(&self, output_folder_id: &str) -> Option<&OutputFolder> {
        self.in_force()
            .find(|folder| folder.registration.review.output_folder_id == output_folder_id)
    }

    fn apply(
        &mut self,
        seq: u64,
        recorded_at: &Time,
        payload: &Payload,
    ) -> Result<(), OutputFolderError> {
        match payload {
            Payload::OutputFolderRegistration(registration) => {
                self.check_new(registration)?;
                self.history.push(OutputFolder {
                    seq,
                    recorded_at: recorded_at.clone(),
                    registration: registration.clone(),
                    removed: None,
                });
                Ok(())
            }
            Payload::Revocation(revocation) if removes(revocation) => {
                let id = removed_id(revocation);
                let folder = self
                    .history
                    .iter_mut()
                    .find(|folder| {
                        folder.removed.is_none()
                            && folder.registration.review.output_folder_id == id
                    })
                    .ok_or(OutputFolderError::NotInForce {
                        output_folder_id: id,
                    })?;
                folder.removed = Some(Removal {
                    seq,
                    recorded_at: recorded_at.clone(),
                });
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn check_new(&self, new: &OutputFolderRegistration) -> Result<(), OutputFolderError> {
        let review = &new.review;
        let malformed = |what| OutputFolderError::Malformed {
            output_folder_id: review.output_folder_id.clone(),
            what,
        };
        new.schema_fault()
            .map_or(Ok(()), |what| Err(malformed(what)))?;
        if !is_plain(&review.decision.path) {
            return Err(malformed("a path that is not plain"));
        }
        // An existing folder is its own anchor; a created one can't be the folder it is in.
        if (review.missing == 0) != (new.identity == review.anchor) {
            return Err(malformed("an identity its review does not allow"));
        }
        if self
            .history
            .iter()
            .any(|folder| folder.registration.review.output_folder_id == review.output_folder_id)
        {
            return Err(OutputFolderError::IdReused {
                output_folder_id: review.output_folder_id.clone(),
            });
        }
        let path = Path::new(&review.decision.path);
        for folder in self.in_force() {
            let other = &folder.registration;
            if other.review.decision.name == review.decision.name {
                return Err(OutputFolderError::NameTaken {
                    name: review.decision.name.clone(),
                });
            }
            let other_path = Path::new(&other.review.decision.path);
            if other.identity == new.identity
                || path.starts_with(other_path)
                || other_path.starts_with(path)
            {
                return Err(OutputFolderError::Overlaps {
                    path: review.decision.path.clone(),
                    other: other.review.decision.path.clone(),
                });
            }
        }
        Ok(())
    }
}

fn removes(revocation: &Revocation) -> bool {
    revocation.subject == RevocationSubject::OutputFolderRegistration
}

/// The ID a removal names, empty for one built without it, which is never in force.
fn removed_id(revocation: &Revocation) -> String {
    revocation.output_folder_id.clone().unwrap_or_default()
}

/// Whether a path is absolute, below the root, and has no empty, `.` or `..` component and no
/// NUL.
fn is_plain(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|rest| {
        !rest.contains('\0')
            && rest
                .split('/')
                .all(|component| !matches!(component, "" | "." | ".."))
    })
}

/// Checks the registrations and removals of one decision against the verified records, before
/// anything is written: each stands on the chain as the decision's earlier records leave it, an
/// addition consumes a presence challenge, a review names the request the decision answers and
/// no other, and two missing folders are reviewed only beside the registration of the command
/// folder that is the first of them. A decision with neither payload is not examined, so a
/// history that establishes no set refuses only decisions about output folders.
pub(crate) fn check_decision(
    records: &[ChainRecord],
    payloads: &[Payload],
    challenge: Option<&str>,
    answered: Option<&str>,
) -> Result<(), OutputFolderError> {
    let concerned = payloads.iter().any(|payload| match payload {
        Payload::OutputFolderRegistration(_) => true,
        Payload::Revocation(revocation) => removes(revocation),
        _ => false,
    });
    if !concerned {
        return Ok(());
    }
    let mut folders = OutputFolders::replay(records)?;
    let (mut seq, recorded_at) = records.last().map_or((0, Time::default()), |last| {
        (last.seq, last.recorded_at.clone())
    });
    for (index, payload) in payloads.iter().enumerate() {
        match payload {
            Payload::OutputFolderRegistration(new) => {
                let review = &new.review;
                let output_folder_id = review.output_folder_id.clone();
                if challenge.is_none() {
                    return Err(OutputFolderError::PresenceMissing { output_folder_id });
                }
                if review.request_id.as_deref() != answered {
                    return Err(OutputFolderError::RequestMismatch { output_folder_id });
                }
                let parent = Path::new(&review.decision.path).parent();
                let parent_registered = payloads[..index].iter().any(|earlier| {
                    matches!(earlier, Payload::RootRegistration(root)
                        if parent == Some(Path::new(&root.path)))
                });
                if review.missing == 2 && !parent_registered {
                    return Err(OutputFolderError::ParentNotRegistered { output_folder_id });
                }
            }
            Payload::Revocation(revocation) if removes(revocation) && answered.is_some() => {
                return Err(OutputFolderError::RequestMismatch {
                    output_folder_id: removed_id(revocation),
                });
            }
            _ => {}
        }
        seq += 1;
        folders.apply(seq, &recorded_at, payload)?;
    }
    Ok(())
}

impl Store {
    /// The registered output folders, from the whole current chain verified now against the key
    /// and head. A chain that fails verification is [`StoreError::Lockdown`], and a history that
    /// establishes no set is [`StoreError::OutputFolder`]: neither is ever read as no folders.
    pub fn registered_output_folders(&mut self) -> Result<OutputFolders, StoreError> {
        let read = {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Deferred)?;
            read_chain(&tx, &*self.keys, self.lockdown)?
        };
        self.observe(&read);
        match read.integrity {
            Integrity::Verified => Ok(OutputFolders::replay(&read.records)?),
            Integrity::Lockdown(lockdown) => Err(StoreError::Lockdown(lockdown)),
        }
    }
}

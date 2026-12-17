//! What a principal reads of a run with the capabilities in force (`spec/protocol/principals.md`,
//! reading scheduled runs; `spec/protocol/operations.md`, runs): `runs.observe_own` reads the
//! runs the principal requested, `runs.observe_all` every run, and `runs.observe_scheduled` what a
//! scheduled run reported: its record, its result, its state changes and its history entry, and
//! never its output or files.
//!
//! These are the rules alone, so `spec/protocol/fixtures/observation.json` drives them without a
//! store; the operations apply them to the run they read.

use overcoil_protocol::ops::{Capability, OperationName};

/// How a principal reaches a run it may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// It requested the run.
    Own,
    /// A schedule requested the run, and the principal reads it only through
    /// `runs.observe_scheduled`.
    Scheduled,
    /// It reads every run.
    All,
}

impl Reach {
    /// The capability granted apart the principal reads the run through, none when it reads the
    /// run without one.
    pub const fn granted_apart(self) -> Option<Capability> {
        match self {
            Self::Scheduled => Some(Capability::RunsObserveScheduled),
            Self::Own | Self::All => None,
        }
    }
}

/// How the principal holding `capabilities` reaches a run, or none for a run it can't read,
/// which every run operation answers with `run_not_found`. `requested_it` says the principal
/// requested the run, and `scheduled` that a schedule did.
pub fn reach(capabilities: &[Capability], requested_it: bool, scheduled: bool) -> Option<Reach> {
    if capabilities.contains(&Capability::RunsObserveAll) {
        Some(Reach::All)
    } else if requested_it && capabilities.contains(&Capability::RunsObserveOwn) {
        Some(Reach::Own)
    } else if scheduled && capabilities.contains(&Capability::RunsObserveScheduled) {
        Some(Reach::Scheduled)
    } else {
        None
    }
}

/// Whether an operation that reads a run serves one the principal reaches this way, or the
/// capability its `capability_denied` names. Output and files are never read through
/// `runs.observe_scheduled`.
pub fn serves(op: OperationName, reach: Reach) -> Result<(), Capability> {
    match (op, reach) {
        (
            OperationName::RunOutput | OperationName::ArtifactList | OperationName::ArtifactRead,
            Reach::Scheduled,
        ) => Err(Capability::RunsObserveAll),
        _ => Ok(()),
    }
}

/// Whether `run.watch` sends `run.output` events: when the client asks for them and reads the
/// run's output, never for a run read through `runs.observe_scheduled`.
pub const fn sends_output(include_output: bool, reach: Reach) -> bool {
    include_output && !matches!(reach, Reach::Scheduled)
}

/// Whether the principal may cancel a run it can read, or the capability its `capability_denied`
/// names: `runs.cancel_own` covers only the runs it requested, `runs.cancel_all` every run.
pub fn cancels(capabilities: &[Capability], requested_it: bool) -> Result<(), Capability> {
    if capabilities.contains(&Capability::RunsCancelAll)
        || (requested_it && capabilities.contains(&Capability::RunsCancelOwn))
    {
        Ok(())
    } else {
        Err(Capability::RunsCancelAll)
    }
}

/// Which runs a principal's run listings read: `history.list` and a command's last run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listed {
    /// Every run.
    All,
    /// The runs it requested, and every run a schedule requested.
    OwnAndScheduled,
    /// The runs it requested.
    Own,
}

impl Listed {
    /// Whether a run is among the runs listed, given whether the principal requested it and
    /// whether a schedule did.
    pub const fn includes(self, requested_it: bool, scheduled: bool) -> bool {
        match self {
            Self::All => true,
            Self::OwnAndScheduled => requested_it || scheduled,
            Self::Own => requested_it,
        }
    }
}

/// Which runs the principal holding `capabilities` lists.
pub fn listed(capabilities: &[Capability]) -> Listed {
    if capabilities.contains(&Capability::RunsObserveAll) {
        Listed::All
    } else if capabilities.contains(&Capability::RunsObserveScheduled) {
        Listed::OwnAndScheduled
    } else {
        Listed::Own
    }
}

/// Whether `history.list` lists schedule occurrences to the principal holding `capabilities`.
pub fn lists_occurrences(capabilities: &[Capability]) -> bool {
    capabilities.contains(&Capability::RunsObserveAll)
        || capabilities.contains(&Capability::RunsObserveScheduled)
}

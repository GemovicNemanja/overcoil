//! The capability sets of `spec/protocol/capabilities.json`: the set the runtime proposes for
//! each client kind a client can enroll as, which is also the most an enrollment of that kind
//! grants, and the capabilities no enrollment grants, which the person grants to one enrolled
//! principal at a time (`granted_by_decision`). The person only narrows a proposed set.
//!
//! The registry is embedded and read where it applies, never copied into constants.

use std::fmt;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::ops::{Capability, ClientKind};

const CAPABILITIES_JSON: &str = include_str!("../../../spec/protocol/capabilities.json");

#[derive(Debug, Deserialize)]
struct Registry {
    proposed: Vec<Proposed>,
    /// Capabilities that allow no operation and that no set proposes, which enrollments
    /// recorded before they retired still hold.
    retired: Vec<Capability>,
    /// What an enrollment recorded with a capability a set no longer proposes holds in its
    /// place.
    narrowed: Vec<Narrowed>,
    granted_by_decision: Vec<GrantedApart>,
}

#[derive(Debug, Deserialize)]
struct Narrowed {
    capability: Capability,
    to: Vec<Capability>,
}

#[derive(Debug, Deserialize)]
struct Proposed {
    kind: ClientKind,
    capabilities: Vec<Capability>,
}

/// A capability no enrollment grants: the client kinds that may hold it, and what an
/// enrollment must hold before the person can grant it (`spec/policy/decisions.md`,
/// capabilities granted apart).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GrantedApart {
    pub capability: Capability,
    pub kinds: Vec<ClientKind>,
    pub requires: Vec<Capability>,
    /// Whether a client may ask for it for itself with a request; one that isn't the person
    /// grants only on their own initiative.
    pub requestable: bool,
}

/// Why the embedded registry could not be read, or has no set for a kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryError(pub String);

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "capabilities.json: {}", self.0)
    }
}

impl std::error::Error for RegistryError {}

fn registry() -> Result<&'static Registry, RegistryError> {
    static REGISTRY: OnceLock<Result<Registry, String>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| serde_json::from_str(CAPABILITIES_JSON).map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| RegistryError(e.clone()))
}

/// The set the runtime proposes for a client that claims `kind`, and the most an enrollment of
/// that kind grants. The app kind has none: it is never enrolled.
pub fn proposed(kind: ClientKind) -> Result<Vec<Capability>, RegistryError> {
    registry()?
        .proposed
        .iter()
        .find(|set| set.kind == kind)
        .map(|set| set.capabilities.clone())
        .ok_or_else(|| RegistryError(format!("no set is proposed for {}", kind.as_str())))
}

/// What an enrollment recorded with `recorded` for a client of `kind` holds now: each recorded
/// capability, or for one the registry's `narrowed` lists the narrower ones in its place, that
/// its kind's set still proposes, and every retired one, which allows nothing, each once in the
/// order recorded. A capability its kind's set no longer proposes is held only through a grant
/// (`spec/protocol/principals.md`, default sets), so an enrollment recorded before a set narrowed
/// is read as the narrower set and keeps what the narrower capabilities allow.
pub fn held(kind: ClientKind, recorded: &[Capability]) -> Result<Vec<Capability>, RegistryError> {
    let registry = registry()?;
    let proposed = proposed(kind)?;
    let mut held: Vec<Capability> = Vec::new();
    for capability in recorded {
        let read_as = registry
            .narrowed
            .iter()
            .find(|narrowed| narrowed.capability == *capability)
            .map_or_else(|| vec![*capability], |narrowed| narrowed.to.clone());
        for capability in read_as {
            let kept = proposed.contains(&capability) || registry.retired.contains(&capability);
            if kept && !held.contains(&capability) {
                held.push(capability);
            }
        }
    }
    Ok(held)
}

/// Every capability granted apart, with its entry, in the registry's order.
pub fn granted_by_decision() -> Result<Vec<GrantedApart>, RegistryError> {
    Ok(registry()?.granted_by_decision.clone())
}

/// The registry's entry for a capability granted apart, or none for one an enrollment grants.
pub fn granted_apart(capability: Capability) -> Result<Option<GrantedApart>, RegistryError> {
    Ok(registry()?
        .granted_by_decision
        .iter()
        .find(|entry| entry.capability == capability)
        .cloned())
}

impl GrantedApart {
    /// Whether an enrollment of `kind` holding `held` can hold the capability: its kind is
    /// listed and its set holds everything `requires` lists.
    pub fn qualifies(&self, kind: ClientKind, held: &[Capability]) -> bool {
        self.kinds.contains(&kind) && self.requires.iter().all(|required| held.contains(required))
    }
}

/// Whether a principal of `kind` can hold any capability granted apart, so its capabilities in
/// force can differ from its enrollment's set.
pub fn grantable_to(kind: ClientKind) -> Result<bool, RegistryError> {
    Ok(registry()?
        .granted_by_decision
        .iter()
        .any(|entry| entry.kinds.contains(&kind)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_enrollable_kind_has_a_set_and_the_app_none() {
        for kind in [
            ClientKind::Cli,
            ClientKind::Mcp,
            ClientKind::Raycast,
            ClientKind::StreamDeck,
        ] {
            assert!(!proposed(kind).unwrap().is_empty(), "{kind:?}");
        }
        // No set reads every run or every repair package: a client reads what it didn't start
        // only through a grant.
        for kind in [
            ClientKind::Cli,
            ClientKind::Mcp,
            ClientKind::Raycast,
            ClientKind::StreamDeck,
        ] {
            let set = proposed(kind).unwrap();
            assert!(set.contains(&Capability::RunsObserveOwn), "{kind:?}");
            assert!(!set.contains(&Capability::RunsObserveAll), "{kind:?}");
            assert!(!set.contains(&Capability::RepairReadAll), "{kind:?}");
        }
        assert!(proposed(ClientKind::App).is_err());
    }

    #[test]
    fn reading_scheduled_runs_is_granted_apart_to_agents_and_the_command_line_holding_own_reads() {
        let entry = granted_apart(Capability::RunsObserveScheduled)
            .unwrap()
            .unwrap();
        assert_eq!(entry.kinds, [ClientKind::Cli, ClientKind::Mcp]);
        assert_eq!(entry.requires, [Capability::RunsObserveOwn]);
        assert!(entry.requestable);
        assert_eq!(granted_apart(Capability::RunsObserveOwn).unwrap(), None);
        assert!(granted_by_decision().unwrap().contains(&entry));
        assert!(entry.qualifies(ClientKind::Mcp, &[Capability::RunsObserveOwn]));
        assert!(!entry.qualifies(ClientKind::Mcp, &[Capability::CatalogueRead]));
        assert!(entry.qualifies(ClientKind::Cli, &[Capability::RunsObserveOwn]));
        assert!(!entry.qualifies(ClientKind::Raycast, &[Capability::RunsObserveOwn]));
        assert!(grantable_to(ClientKind::Mcp).unwrap());
        assert!(grantable_to(ClientKind::Cli).unwrap());
        for kind in [ClientKind::Raycast, ClientKind::StreamDeck, ClientKind::App] {
            assert!(!grantable_to(kind).unwrap(), "{kind:?}");
        }
    }

    /// Running without approval is granted apart to agent hosts that may request runs, and only
    /// on the person's initiative: no client asks for it (`spec/policy/approval.md`, condition 8).
    #[test]
    fn running_without_approval_is_granted_apart_to_mcp_clients_and_never_asked_for() {
        let entry = granted_apart(Capability::RunsWithoutApproval)
            .unwrap()
            .unwrap();
        assert_eq!(entry.kinds, [ClientKind::Mcp]);
        assert_eq!(entry.requires, [Capability::RunsRequest]);
        assert!(!entry.requestable);
        assert!(entry.qualifies(ClientKind::Mcp, &[Capability::RunsRequest]));
        assert!(!entry.qualifies(ClientKind::Mcp, &[Capability::CatalogueRead]));
        for kind in [ClientKind::Cli, ClientKind::Raycast, ClientKind::StreamDeck] {
            assert!(
                !entry.qualifies(kind, &[Capability::RunsRequest]),
                "{kind:?}"
            );
        }
    }

    /// An enrollment recorded before its kind's set narrowed holds only what the set still
    /// proposes, and the retired capabilities, which allow nothing.
    #[test]
    fn an_enrollment_holds_what_its_kind_still_proposes() {
        let recorded = [
            Capability::CatalogueRead,
            Capability::RunsObserveAll,
            Capability::RepairReadAll,
            Capability::SchedulesPropose,
            Capability::RunsObserveOwn,
        ];
        assert_eq!(
            held(ClientKind::Cli, &recorded).unwrap(),
            [
                Capability::CatalogueRead,
                Capability::RunsObserveOwn,
                Capability::RepairReadShared,
                Capability::RepairReadOwn,
                Capability::SchedulesPropose,
            ]
        );
        assert_eq!(
            held(ClientKind::StreamDeck, &[Capability::ProposalsWrite]).unwrap(),
            []
        );
        // A kind whose set doesn't propose the narrower one holds nothing in its place.
        assert_eq!(
            held(ClientKind::StreamDeck, &[Capability::RunsObserveAll]).unwrap(),
            [Capability::RunsObserveOwn]
        );
        assert_eq!(
            held(ClientKind::Raycast, &[Capability::RepairReadAll]).unwrap(),
            []
        );
    }

    /// Access to every run is one grant to a command-line client, which a client may ask for,
    /// and never an agent host's (`spec/protocol/principals.md`, no kind reads what it didn't
    /// start).
    #[test]
    fn access_to_every_run_is_granted_apart_to_command_line_clients_only() {
        let entry = granted_apart(Capability::RunsObserveAll).unwrap().unwrap();
        assert_eq!(entry.kinds, [ClientKind::Cli]);
        assert!(entry.requestable);
        let set = proposed(ClientKind::Cli).unwrap();
        assert!(entry.qualifies(ClientKind::Cli, &set));
        assert!(!entry.qualifies(ClientKind::Mcp, &proposed(ClientKind::Mcp).unwrap()));
        assert!(set.contains(&Capability::RepairReadOwn));
        assert_eq!(granted_apart(Capability::RepairReadAll).unwrap(), None);
    }

    /// Only the Stream Deck kind records keys, and it is offered nothing that changes, cancels,
    /// opens the app or reads beyond its own runs (`spec/export/stream-deck.md`, connecting).
    #[test]
    fn only_the_stream_deck_kind_records_keys() {
        for kind in [ClientKind::Cli, ClientKind::Mcp, ClientKind::Raycast] {
            assert!(
                !proposed(kind).unwrap().contains(&Capability::KeysRecord),
                "{kind:?}"
            );
        }
        assert_eq!(
            proposed(ClientKind::StreamDeck).unwrap(),
            [
                Capability::CatalogueRead,
                Capability::RunsRequest,
                Capability::RunsObserveOwn,
                Capability::KeysRecord,
            ]
        );
    }
}

//! Whether a flow can run with nobody there, as the engine resolves it now
//! (`spec/policy/flows.md`, effective risk and unattended runs), and what each of its steps does
//! when its schedule requests it (`spec/scheduling/schedules.md`, flows).
//!
//! Both are readings of author statements and the person's grants, never a judgement that a flow
//! is safe (`ARCHITECTURE.md` §4.8): a step runs unattended because its author marked its child `low` and
//! the person granted it `allow_scoped`. The verdict is computed again wherever it decides
//! something, from the step grants and pins in force, and never read from the one an admission
//! recorded.

use overcoil_catalogue::{Catalogue, Composition};
use overcoil_format::Risk;
use overcoil_format::v2::Person;
use overcoil_protocol::scheduling::{StepForecast, StepForecastKind};
use overcoil_store::chain::ChainRecord;
use overcoil_store::policy::{UnattendedReasonKind, UnattendedVerdict};
use overcoil_store::profiles::ProfileRow;

use crate::composite::facts::{PinNow, World};
use crate::unapproved::WithoutApproval;

/// A flow's effective risk and unattended verdict now, with its call steps and services in
/// written order, each with its `person`.
#[derive(Debug, Clone, PartialEq)]
pub struct Unattended {
    pub effective_risk: Risk,
    pub verdict: UnattendedVerdict,
    pub steps: Vec<(String, Option<Person>)>,
}

impl Unattended {
    /// Whether the flow has a step with `person: wait`, so only a person starts it.
    pub fn waits(&self) -> bool {
        self.verdict
            .reasons
            .iter()
            .any(|reason| reason.reason == UnattendedReasonKind::WaitingStep)
    }

    /// What each step does when the flow's schedule requests it.
    pub fn forecasts(&self) -> Vec<StepForecast> {
        forecasts(&self.steps, &self.verdict)
    }
}

/// What each call step and service does when a schedule requests its flow, in written order,
/// from its `person` and the verdict (`spec/scheduling/schedules.md`, flows): a step with a
/// `person` is offered, skipped or waits whatever the verdict says of it; any other is blocked
/// with the first reason the verdict names it for, and runs unattended when it names none.
pub fn forecasts(
    steps: &[(String, Option<Person>)],
    verdict: &UnattendedVerdict,
) -> Vec<StepForecast> {
    steps
        .iter()
        .map(|(step, person)| {
            let (forecast, reason) = match person {
                Some(Person::Offer) => (StepForecastKind::Offered, None),
                Some(Person::Skip) => (StepForecastKind::Skipped, None),
                Some(Person::Wait) => (StepForecastKind::Waits, None),
                None => match verdict.reasons.iter().find(|reason| reason.step == *step) {
                    Some(reason) => (
                        StepForecastKind::Blocked,
                        Some(reason.reason.as_str().to_owned()),
                    ),
                    None => (StepForecastKind::Unattended, None),
                },
            };
            StepForecast {
                step: step.clone(),
                forecast,
                reason,
            }
        })
        .collect()
}

/// The flow `flow` judged against `records` over one catalogue snapshot: its effective risk and
/// its verdict with the step grants and pins of its current admission, each grant against its
/// child's policy in force and each pin as it holds now, as an unattended run's boundary computes
/// them. A flow that runs without approval is judged by each step's child instead. Any other flow
/// with no approval has no grant, and nothing it pins yet, so each step that runs
/// without a person is blocked by its grant alone.
pub(crate) fn of(
    catalogue: &Catalogue,
    records: &[ChainRecord],
    profiles: &[ProfileRow],
    key: &[u8],
    without_approval: Option<WithoutApproval<'_>>,
    flow: &overcoil_format::v2::Command,
) -> Unattended {
    let composition = Composition::from_catalogue(catalogue);
    let world = World {
        catalogue,
        composition: &composition,
        records,
        profiles,
        key,
        without_approval,
    };
    judged(&world, flow)
}

/// A flow's reading over `world`, its children one level below it.
pub(crate) fn judged(world: &World<'_>, flow: &overcoil_format::v2::Command) -> Unattended {
    let facts = world.flow_facts(flow);
    let children = world.children_facts(&facts, 1);
    let entry = crate::flows::flow_entry(world.catalogue, &facts.command_id);
    let admitted =
        entry.is_some_and(|entry| world.flow_admits(flow, entry, &children, &[]).is_ok());
    let without_approval = !admitted
        && world.without_approval.as_ref().is_some_and(|facts| {
            entry.is_some_and(|entry| {
                crate::unapproved::runs_without_approval(entry, &world.chain(), facts)
            })
        });
    let (effective_risk, verdict) = match world.chain().admission(&facts.command_id) {
        _ if without_approval => world.verdict_without_approval(&facts, &children),
        Some(admission) => world.verdict_now(&facts, &children, &admission.payload),
        None => world.verdict(&facts, &children, &[], |_| PinNow::Matches),
    };
    Unattended {
        effective_risk,
        verdict,
        steps: facts
            .steps
            .iter()
            .map(|step| (step.id.clone(), step.person))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use overcoil_store::policy::UnattendedReason;

    fn reason(reason: UnattendedReasonKind, step: &str) -> UnattendedReason {
        UnattendedReason {
            reason,
            step: step.to_owned(),
        }
    }

    /// A step with a `person` is forecast by it even when the verdict names it, and a step
    /// without one is blocked by the first reason naming it.
    #[test]
    fn a_person_decides_before_the_verdict() {
        let steps = vec![
            ("scan".to_owned(), None),
            ("remove".to_owned(), Some(Person::Offer)),
        ];
        let verdict = UnattendedVerdict {
            eligible: false,
            reasons: vec![
                reason(UnattendedReasonKind::StepGrant, "scan"),
                reason(UnattendedReasonKind::ChildChanged, "scan"),
                reason(UnattendedReasonKind::ChildChanged, "remove"),
            ],
        };
        let forecast = forecasts(&steps, &verdict);
        assert_eq!(forecast[0].forecast, StepForecastKind::Blocked);
        assert_eq!(forecast[0].reason.as_deref(), Some("step_grant"));
        assert_eq!(forecast[1].forecast, StepForecastKind::Offered);
        assert_eq!(forecast[1].reason, None);
    }
}

//! What a `decision.admit` that composes appends (`spec/policy/decisions.md`, flows): the
//! admission of each child a flow's tap approves with it, the flow's admission with its pins,
//! step grants and verdict, and each flow it re-acknowledges, every one judged against the records with everything the decision appends
//! before it. Nothing is written here; the caller appends what is built in one transaction.

use std::collections::BTreeMap;
use std::ops::Range;

use serde_json::json;

use overcoil_catalogue::{Catalogue, Composition};
use overcoil_format::v2;
use overcoil_protocol::decisions::AdmissionDecision;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_store::chain::ChainRecord;
use overcoil_store::instant::to_time;
use overcoil_store::open::Store;
use overcoil_store::policy::{Admission, ChildPin, FlowAdmission, Payload, UnattendedVerdict};
use overcoil_store::profiles::ProfileRow;

use super::approve::{self, Approved, ChildFacts, FlowDecision, WithFlow};
use super::carry::{self, Appended};
use super::facts::{self, PinNow, World};
use super::rules::{self, Fact};
use crate::chain::ChainView;
use crate::decisions::{self, ExamplesSeen};
use crate::error;
use crate::server::Shared;
use crate::unapproved::Read;

/// What a decision reads besides its parameters, in one hold on the store.
pub(crate) struct Deciding<'a> {
    pub shared: &'a Shared,
    pub store: &'a Store,
    pub catalogue: &'a Catalogue,
    pub composition: &'a Composition,
    pub records: &'a [ChainRecord],
    pub rows: &'a [ProfileRow],
    /// The examples revision of each command the decision names, read under the writer lock.
    pub examples: &'a BTreeMap<String, Option<String>>,
    pub key: [u8; 32],
    pub now: i64,
}

/// One admission a decision appends.
#[derive(Debug, Clone)]
pub(crate) struct Group {
    pub admission: Admission,
}

impl Group {
    /// The record the admission appends.
    pub fn payload(&self) -> Payload {
        Payload::Admission(self.admission.clone())
    }
}

/// The commands a decision gives new generations, in the order it appends them: the decision's
/// own command and the flows it names. `at` is the decision's pointer.
pub(crate) fn appended_of(at: &str, decision: &AdmissionDecision) -> Vec<Appended> {
    let mut appended = Vec::new();
    appended.push(Appended::Head(decision.command_id.clone()));
    for (position, named) in decision.reacknowledge.iter().enumerate() {
        appended.push(Appended::Named {
            command_id: named.command_id.clone(),
            field: format!("{at}/reacknowledge/{position}"),
        });
    }
    appended
}

/// The positions of `appended` the list of the head at `head` holds.
pub(crate) fn list_after(appended: &[Appended], head: usize) -> Range<usize> {
    let end = appended[head + 1..]
        .iter()
        .position(|item| matches!(item, Appended::Head(_)))
        .map_or(appended.len(), |offset| head + 1 + offset);
    head + 1..end
}

/// The records as if `pending` were appended after them.
pub(crate) fn extended(records: &[ChainRecord], pending: &[Payload], now: i64) -> Vec<ChainRecord> {
    let mut extended = records.to_vec();
    for payload in pending {
        extended.push(ChainRecord {
            chain_id: records.last().map_or(0, |record| record.chain_id),
            seq: extended.last().map_or(1, |record| record.seq + 1),
            recorded_at: to_time(now),
            payload: payload.clone(),
        });
    }
    extended
}

fn refused(command_id: &str, reason: &str, fact: Option<Fact>) -> Box<ProtocolError> {
    let mut details = json!({"command_id": command_id, "reason": reason});
    if let (Some(fact), Some(details)) = (fact, details.as_object_mut()) {
        details.insert("fact".to_owned(), json!(fact.as_str()));
    }
    error::error(
        "reacknowledgment_refused",
        "The flow can\u{2019}t be re-acknowledged without its own review.",
        None,
        details,
    )
}

/// A flow's verdict as the record schema's `flow_verdict` holds it.
pub(crate) type Verdict = (overcoil_format::Risk, UnattendedVerdict);

/// A flow the conditions let a decision carry: the admission its re-acknowledgment appends, but
/// for its `examples`, which the caller records, and its verdict after.
#[derive(Debug, Clone)]
pub(crate) struct Carried {
    pub admission: Admission,
    pub after: Verdict,
}

/// What judging a flow found: the verdict its admission in force recorded, and either what the
/// re-acknowledgment appends or the refusal, with the verdict computed again when the conditions
/// got that far.
pub(crate) struct Judged {
    pub before: Option<Verdict>,
    pub outcome: Result<Carried, (Box<ProtocolError>, Option<Verdict>)>,
}

/// The safety key that decides whether a child's approval may re-acknowledge the flows that pin
/// it.
pub const REACKNOWLEDGE_FLOWS_WITH_CHILD: &str = "approval.reacknowledge_flows_with_child";

/// Whether a child's approval may re-acknowledge the flow `flow_id`:
/// `approval.reacknowledge_flows_with_child` in force for the flow on the chain `records`, its
/// strictest value, false, when the chain can't answer.
pub(crate) fn reacknowledgeable(records: &[ChainRecord], flow_id: &str) -> bool {
    crate::settings_file::safety::in_force_bool(
        records,
        REACKNOWLEDGE_FLOWS_WITH_CHILD,
        &crate::settings_file::resolve::Context {
            command: Some(flow_id),
            ..Default::default()
        },
    )
    .unwrap_or(false)
}

/// Judges a flow by the four conditions of `spec/policy/flows.md` (re-acknowledging the flows),
/// against `records`, which hold every admission the decision appends before it, with `moved` the
/// commands whose pins its re-acknowledgment moves.
pub(crate) fn judge(
    ctx: &Deciding<'_>,
    records: &[ChainRecord],
    flow_id: &str,
    moved: &[String],
) -> Judged {
    // What can't be read lets no changed child run without approval.
    let read = Read::of(ctx.shared, ctx.store, records).ok().flatten();
    let world = World {
        catalogue: ctx.catalogue,
        composition: ctx.composition,
        records,
        profiles: ctx.rows,
        key: &ctx.key,
        without_approval: read.as_ref().map(Read::view),
    };
    let chain = world.chain();
    let current = chain.admission(flow_id);
    let before = current
        .as_ref()
        .and_then(|current| current.payload.flow.as_ref())
        .map(|flow| (flow.effective_risk, flow.unattended.clone()));
    let fail = |reason: &str, fact: Option<Fact>, after: Option<Verdict>| Judged {
        before: before.clone(),
        outcome: Err((refused(flow_id, reason, fact), after)),
    };
    // 1. The flow is otherwise in force, and the approval keys in force let a child's approval
    // re-acknowledge it: with `approval.reacknowledge_flows_with_child` false for the flow, it
    // goes to its own review.
    if !reacknowledgeable(records, flow_id) {
        return fail("flow_needs_review", None, None);
    }
    let (Some(current), Some((flow, entry))) = (current, world.flow(flow_id)) else {
        return fail("flow_needs_review", None, None);
    };
    let flow_facts = world.flow_facts(flow);
    let children = world.children_facts(&flow_facts, 1);
    let in_force = current.payload;
    if chain.admission_revoked(flow_id, in_force.generation)
        || world.flow_admits(flow, entry, &children, moved).is_err()
    {
        return fail("flow_needs_review", None, None);
    }
    let Some(granted) = in_force.flow.clone() else {
        return fail("flow_needs_review", None, None);
    };
    // 2. No trust-relevant fact of a moved child changed.
    let mut pinned_params: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for command_id in moved {
        let Some(pin) = granted
            .children
            .iter()
            .find(|pin| pin.command_id == *command_id)
        else {
            return fail("flow_needs_review", None, None);
        };
        let pinned_admission = records.iter().find_map(|record| match &record.payload {
            Payload::Admission(admission)
                if admission.command_id == *command_id
                    && admission.generation == pin.generation =>
            {
                Some(admission.clone())
            }
            _ => None,
        });
        let now_admission = chain.admission(command_id).map(|current| current.payload);
        let now_bytes = world
            .member(command_id)
            .and_then(|member| {
                ctx.catalogue
                    .entries
                    .iter()
                    .find(|entry| entry.root.name == member.root && entry.path == member.path)
            })
            .map(|entry| entry.bytes.clone());
        let child_digest = children
            .get(command_id)
            .map(|child| child.executable_digest.clone());
        // Every fact a file holds is a member its executable digest covers, so a pin of the
        // current digest reads the current file; any other is the revision the store kept.
        let pinned_bytes = if child_digest.as_deref() == Some(pin.executable_digest.as_str()) {
            now_bytes.clone()
        } else {
            pinned_admission.as_ref().and_then(|admission| {
                ctx.store
                    .revision_source(command_id, &admission.full_file_revision)
                    .ok()
                    .flatten()
                    .flatten()
            })
        };
        let is_flow = children.get(command_id).is_some_and(|child| child.is_flow);
        let (pinned, now) = if is_flow {
            (
                pinned_admission.as_ref().and_then(facts::flow_trust_facts),
                now_admission.as_ref().and_then(facts::flow_trust_facts),
            )
        } else {
            (
                pinned_admission
                    .as_ref()
                    .zip(pinned_bytes.as_ref())
                    .and_then(|(admission, bytes)| facts::trust_facts(bytes, admission)),
                now_admission
                    .as_ref()
                    .zip(now_bytes.as_ref())
                    .and_then(|(admission, bytes)| facts::trust_facts(bytes, admission)),
            )
        };
        // A revision the store no longer holds, or one whose checks this runtime doesn't run,
        // shows none of the facts unchanged, so the first is named.
        let (Some(pinned), Some(now)) = (pinned, now) else {
            return fail("trust_relevant_change", Some(Fact::Risk), None);
        };
        if let Some(fact) = rules::trust_change(&pinned, &now) {
            return fail("trust_relevant_change", Some(fact), None);
        }
        pinned_params.insert(
            command_id.clone(),
            pinned_bytes
                .and_then(|bytes| overcoil_format::parse_document(&bytes).document)
                .map(|document| {
                    overcoil_catalogue::Member {
                        root: String::new(),
                        path: String::new(),
                        document,
                    }
                    .params()
                    .iter()
                    .map(|param| param.name().to_owned())
                    .collect()
                })
                .unwrap_or_default(),
        );
    }
    // 3. What the flow passes is granted as before.
    if flow_facts.composition_error {
        return fail("step_grants_changed", None, None);
    }
    let mut grants = granted.step_grants.clone();
    for grant in grants
        .iter_mut()
        .filter(|grant| moved.contains(&grant.command_id))
    {
        let Some(step) = flow_facts.steps.iter().find(|step| step.id == grant.step) else {
            return fail("step_grants_changed", None, None);
        };
        let Some(child) = children.get(&grant.command_id) else {
            return fail("step_grants_changed", None, None);
        };
        let Ok(derived) = rules::derive_again(grant, &child.params, &step.bindings, &ctx.key)
        else {
            return fail("step_grants_changed", None, None);
        };
        let before_params = pinned_params
            .get(&grant.command_id)
            .cloned()
            .unwrap_or_default();
        let added: Vec<String> = child
            .params
            .iter()
            .map(|param| param.name().to_owned())
            .filter(|name| {
                !before_params.contains(name)
                    && !step.bindings.iter().any(|(bound, _)| bound == name)
            })
            .collect();
        let within = child
            .approved()
            .is_some_and(|approved| approved.policy.exceeded_by(&derived).is_none());
        if !within || !rules::keeps_grant(grant, &derived, &added) {
            return fail("step_grants_changed", None, None);
        }
        *grant = derived;
    }
    // 4. The verdict is unchanged.
    let takes_changed = world.takes_changed_children(flow_id);
    let after = world.verdict(&flow_facts, &children, &grants, |child| {
        granted
            .children
            .iter()
            .find(|pin| pin.command_id == child && !moved.contains(&pin.command_id))
            .map_or(PinNow::Matches, |pin| {
                world.pin_now(takes_changed, pin, &children)
            })
    });
    if Some(&after) != before.as_ref() {
        return fail("unattended_changed", None, Some(after));
    }
    let generation = in_force.generation + 1;
    let children_pins = granted
        .children
        .iter()
        .map(|pin| match moved.contains(&pin.command_id) {
            true => overcoil_store::policy::ChildPin {
                command_id: pin.command_id.clone(),
                executable_digest: children.get(&pin.command_id).map_or_else(
                    || pin.executable_digest.clone(),
                    |child| child.executable_digest.clone(),
                ),
                generation: chain
                    .admission(&pin.command_id)
                    .map_or(pin.generation, |current| current.payload.generation),
            },
            false => pin.clone(),
        })
        .collect();
    let admission = Admission {
        generation,
        flow: Some(Box::new(FlowAdmission {
            children: children_pins,
            step_grants: grants,
            ..*granted
        })),
        ..in_force
    };
    Judged {
        before,
        outcome: Ok(Carried { admission, after }),
    }
}

/// The `examples` an admission of a command records, from the status the runtime holds for the
/// executable digest it admits, with no override: `examples_failing` when that status failed.
fn examples_of(
    ctx: &Deciding<'_>,
    command_id: &str,
    executable_digest: &str,
) -> Result<Option<Box<overcoil_store::policy::ExamplesBasis>>, Box<ProtocolError>> {
    let seen = ExamplesSeen::read(
        ctx.store,
        command_id,
        ctx.examples.get(command_id).cloned().flatten(),
    )?;
    decisions::examples_basis(
        "",
        ctx.catalogue,
        executable_digest,
        &seen,
        false,
        decisions::override_needed(ctx.records, command_id),
    )
    .map_err(|mut refusal| {
        refusal.field = None;
        refusal
    })
}

/// The re-acknowledgments of the named entries in `range` of `appended`, each checked as
/// `reacknowledge` is checked, judged against the records with every admission `pending` holds,
/// and then its examples; each one's admission is added to `pending` before the next is judged.
pub(crate) fn reacknowledge(
    ctx: &Deciding<'_>,
    appended: &[Appended],
    range: Range<usize>,
    pending: &mut Vec<Payload>,
) -> Result<Vec<Group>, Box<ProtocolError>> {
    let chain = ChainView::new(ctx.records);
    let pins = |command_id: &str| {
        chain
            .admission(command_id)
            .and_then(|current| current.payload.flow)
            .map(|flow| {
                flow.children
                    .into_iter()
                    .map(|pin| pin.command_id)
                    .collect()
            })
    };
    carry::check(appended, range, pins, |position, moved| {
        let Appended::Named { command_id, .. } = &appended[position] else {
            return Err(decisions::internal(
                "a head judged as a named flow".to_owned(),
            ));
        };
        let records = extended(ctx.records, pending, ctx.now);
        let mut carried = match judge(ctx, &records, command_id, moved).outcome {
            Ok(carried) => carried,
            Err((refusal, _)) => return Err(refusal),
        };
        carried.admission.examples =
            examples_of(ctx, command_id, &carried.admission.executable_digest)?;
        let group = Group {
            admission: carried.admission,
        };
        pending.push(group.payload());
        Ok(group)
    })
}

/// The flow member of a flow's admission, as its approval builds it, and the admission of each
/// child approved with it, appended before the flow's.
pub(crate) struct FlowPlan {
    pub flow: FlowAdmission,
    pub children: Vec<Group>,
}

/// Reads which of a flow's children its tap would approve with it (`spec/policy/flows.md`,
/// children approved with the flow): each command and sub-flow with no approval in force that
/// admits its file and that needs no approval, as `needs_approval` reads it for the catalogue's
/// entry, gets the admission the tap would append, a sub-flow only once everything below it is
/// approved or would be too. A runtime that can't start a run without approval at all reads
/// every command as needing approval, so it approves none with a flow.
pub(crate) fn offer_with_flow(
    ctx: &Deciding<'_>,
    children: &mut BTreeMap<String, ChildFacts>,
) -> Result<(), Box<ProtocolError>> {
    if !children.values().any(unapproved_child) {
        return Ok(());
    }
    let read = Read::of(ctx.shared, ctx.store, ctx.records).map_err(decisions::store_error)?;
    let world = World {
        catalogue: ctx.catalogue,
        composition: ctx.composition,
        records: ctx.records,
        profiles: ctx.rows,
        key: &ctx.key,
        without_approval: read.as_ref().map(Read::view),
    };
    match &read {
        Some(read) => offer(ctx, &world, read, children, 1),
        None => Ok(()),
    }
}

fn unapproved_child(child: &ChildFacts) -> bool {
    child
        .approval
        .as_ref()
        .is_err_and(|refusal| refusal.code == "not_approved")
}

/// [`offer_with_flow`] for the children of a flow `depth` levels down, 1 for the flow decided.
fn offer(
    ctx: &Deciding<'_>,
    world: &World<'_>,
    read: &Read,
    children: &mut BTreeMap<String, ChildFacts>,
    depth: u32,
) -> Result<(), Box<ProtocolError>> {
    for (id, child) in children.iter_mut() {
        if !unapproved_child(child) {
            continue;
        }
        let entries: Vec<_> = ctx
            .catalogue
            .by_id(id)
            .into_iter()
            .filter(|entry| entry.is_present())
            .collect();
        let [entry] = entries.as_slice() else {
            continue;
        };
        let needs_none =
            crate::unapproved::runs_without_approval(entry, &world.chain(), &read.view());
        if !needs_none {
            continue;
        }
        // A file this rule can't build an approval for keeps needing its own.
        let Ok(mut admission) =
            decisions::child_admission("", ctx.catalogue, id, ctx.records, ctx.rows)
        else {
            continue;
        };
        let mut below = Vec::new();
        let mut runs_unattended = false;
        if child.is_flow {
            let Some(derived) = offer_sub_flow(ctx, world, read, id, depth)? else {
                continue;
            };
            runs_unattended = derived.0.unattended.eligible;
            admission.flow = Some(Box::new(derived.0));
            below = derived.1;
        }
        // The status its saved examples hold on its file, failed included, which the forecast
        // reports and the decision's rule 5 refuses.
        let seen = ExamplesSeen::read(ctx.store, id, ctx.examples.get(id).cloned().flatten())?;
        admission.examples =
            decisions::examples_held(ctx.catalogue, &admission.executable_digest, &seen)
                .map(Box::new);
        child.with_flow = Some(WithFlow {
            approved: Approved {
                policy: world.policy_in_force(id, &admission),
                admission,
            },
            below,
            runs_unattended,
        });
    }
    Ok(())
}

/// What a sub-flow's admission would hold were it approved with the flow above it, as its own
/// page's tap would derive it, and the admissions it needs beside it: the pins and the grants of
/// its steps, with every child of its own that needs no approval approved with it. None while one
/// of its children needs an approval of its own, or a grant doesn't lie within its child, so the
/// sub-flow can't be approved yet.
fn offer_sub_flow(
    ctx: &Deciding<'_>,
    world: &World<'_>,
    read: &Read,
    id: &str,
    depth: u32,
) -> Result<Option<(FlowAdmission, Vec<Admission>)>, Box<ProtocolError>> {
    if depth > overcoil_catalogue::MAX_FLOW_DEPTH {
        return Ok(None);
    }
    let Some((flow, _)) = world.flow(id) else {
        return Ok(None);
    };
    let facts = world.flow_facts(flow);
    if facts.composition_error {
        return Ok(None);
    }
    let mut children = world.children_facts(&facts, depth + 1);
    offer(ctx, world, read, &mut children, depth + 1)?;
    let (children, below) = approve::with_flow_applied(&children);
    let mut pins = Vec::new();
    for named in rules::children_of(&facts.steps) {
        let Some((child, generation)) = children
            .get(&named)
            .filter(|child| child.approved().is_some())
            .and_then(|child| Some((child, child.generation?)))
        else {
            return Ok(None);
        };
        pins.push(ChildPin {
            command_id: named,
            executable_digest: child.executable_digest.clone(),
            generation,
        });
    }
    let mut step_grants = Vec::new();
    for step in facts.steps.iter().filter(|step| step.takes_a_grant()) {
        let Some(child) = children.get(&step.child) else {
            return Ok(None);
        };
        match approve::derived(step, child, &ctx.key) {
            Ok(Some((grant, None))) => step_grants.push(grant),
            _ => return Ok(None),
        }
    }
    let (effective_risk, unattended) = approve::verdict_with(&facts, &children, &step_grants);
    Ok(Some((
        FlowAdmission {
            children: pins,
            effective_risk,
            step_grants,
            unattended,
        },
        below,
    )))
}

/// The `examples` the admission of a child approved with a flow records: the status the runtime
/// holds for its executable digest, with no override, since the flow's decision overrides no
/// child's examples; `examples_failing` at its entry, `at`, when that status failed.
fn child_examples(
    ctx: &Deciding<'_>,
    at: &str,
    admission: &Admission,
) -> Result<Option<Box<overcoil_store::policy::ExamplesBasis>>, Box<ProtocolError>> {
    let seen = ExamplesSeen::read(
        ctx.store,
        &admission.command_id,
        ctx.examples.get(&admission.command_id).cloned().flatten(),
    )?;
    decisions::examples_basis(
        at,
        ctx.catalogue,
        &admission.executable_digest,
        &seen,
        false,
        decisions::override_needed(ctx.records, &admission.command_id),
    )
    .map_err(|mut refusal| {
        refusal.field = Some(at.to_owned());
        refusal
    })
}

/// The rules a flow's approval adds (`spec/policy/decisions.md`, approving a flow, rules 1 to 4),
/// after `decision.admit`'s own: `at` is the decision's pointer.
pub(crate) fn plan_flow(
    ctx: &Deciding<'_>,
    at: &str,
    decision: &AdmissionDecision,
    flow: &v2::Command,
) -> Result<FlowPlan, Box<ProtocolError>> {
    let read = Read::of(ctx.shared, ctx.store, ctx.records).map_err(decisions::store_error)?;
    let world = World {
        catalogue: ctx.catalogue,
        composition: ctx.composition,
        records: ctx.records,
        profiles: ctx.rows,
        key: &ctx.key,
        without_approval: read.as_ref().map(Read::view),
    };
    let flow_facts = world.flow_facts(flow);
    let mut children: BTreeMap<String, ChildFacts> = world.children_facts(&flow_facts, 1);
    offer_with_flow(ctx, &mut children)?;
    let checked = approve::check(
        &flow_facts,
        &children,
        &FlowDecision {
            at,
            policy: approve::policy_of(decision.policy),
            children: decision.children.as_deref(),
            step_grants: decision.step_grants.as_deref(),
            approve_children: &decision.approve_children,
        },
        &ctx.key,
    )?;
    // Rule 5: each child approved with the flow records its examples, and none failed.
    let mut approved = Vec::with_capacity(checked.approved_with.len());
    for (index, admission) in checked.approved_with.into_iter().enumerate() {
        let examples = child_examples(ctx, &format!("{at}/approve_children/{index}"), &admission)?;
        approved.push(Group {
            admission: Admission {
                examples,
                ..admission
            },
        });
    }
    Ok(FlowPlan {
        flow: FlowAdmission {
            children: checked.pins,
            effective_risk: checked.effective_risk,
            step_grants: checked.grants,
            unattended: checked.unattended,
        },
        children: approved,
    })
}

//! What the rules of a flow's approval read, gathered from the catalogue, the composition of its
//! valid files, a chain's records and the stored profiles: a flow's steps, each child's
//! declarations and its approval in force, whether a flow's approval admits its file, a flow's
//! verdict as its approval grants it now, and a child's trust-relevant facts at a revision.
//!
//! The records may hold admissions a decision has yet to append, so a re-acknowledgment is
//! judged against the generations the same decision gives the commands below it.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use overcoil_catalogue::{Catalogue, Composition, Entry, MAX_FLOW_DEPTH, Member};
use overcoil_engine::bind::Bound;
use overcoil_format::v2::{self, Kind};
use overcoil_format::{Document, Risk, RunSetting, Severity, parse_document};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_store::chain::ChainRecord;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::{Admission, Policy, StepGrant, UnattendedVerdict};
use overcoil_store::profiles::ProfileRow;

use super::approve::{Approved, ChildFacts, FlowFacts};
use super::rules::{self, ChildPolicy, GrantStep, TrustFacts, VerdictStep};
use crate::chain::{ChainView, Current};
use crate::digests;
use crate::error;
use crate::gates;
use crate::unapproved::{self, WithoutApproval};

/// What the rules read: the catalogue the decision took one snapshot of, the composition of its
/// valid files, the records, the stored profiles and the commitment key; and what decides a run
/// without approval, where a flow without approval is judged.
pub(crate) struct World<'a> {
    pub catalogue: &'a Catalogue,
    pub composition: &'a Composition,
    pub records: &'a [ChainRecord],
    pub profiles: &'a [ProfileRow],
    pub key: &'a [u8],
    pub without_approval: Option<WithoutApproval<'a>>,
}

/// How a flow's pin of a child stands now (`spec/policy/flows.md`, when a pin holds). The pin holds
/// in the first two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PinNow {
    /// The child is as the flow pinned it ([`World::pin_matches`]), so its steps run under their
    /// grants.
    Matches,
    /// The child changed and needs no approval, so its steps run without one.
    WithoutApproval,
    Changed,
}

fn not_approved(reason: &str, message: &str) -> Box<ProtocolError> {
    error::error("not_approved", message, None, json!({"reason": reason}))
}

/// The refusal for a child this runtime can't judge: a version 2 service.
fn unsupported_child() -> Box<ProtocolError> {
    error::error(
        "unsupported_format_version",
        "This runtime doesn\u{2019}t approve a flow whose child is a version 2 service.",
        None,
        json!({"version": v2::FORMAT_VERSION}),
    )
}

impl<'a> World<'a> {
    pub fn chain(&self) -> ChainView<'a> {
        ChainView::new(self.records)
    }

    /// The one valid file that claims an ID.
    pub fn member(&self, command_id: &str) -> Option<&'a Member> {
        self.composition.resolve(command_id)
    }

    /// A flow's file: the one valid version 2 flow that claims the ID, with its catalogue entry.
    pub fn flow(&self, command_id: &str) -> Option<(&'a v2::Command, &'a Entry)> {
        let member = self.member(command_id)?;
        let flow = member.flow()?;
        let entry = crate::flows::flow_entry(self.catalogue, command_id)?;
        Some((flow, entry))
    }

    /// Whether the version an entry holds runs without approval as a child of a flow; false where
    /// nothing that decides it was given.
    fn child_runs_without_approval(&self, entry: &Entry) -> bool {
        self.without_approval.as_ref().is_some_and(|facts| {
            unapproved::child_runs_without_approval(entry, &self.chain(), facts)
        })
    }

    /// What a flow's file holds that its approval reads.
    pub fn flow_facts(&self, flow: &v2::Command) -> FlowFacts {
        FlowFacts {
            command_id: flow.frontmatter.id.clone(),
            risk: flow.frontmatter.risk,
            composition_error: self
                .composition
                .check(flow)
                .iter()
                .any(|diagnostic| diagnostic.severity == Severity::Error),
            steps: rules::grant_steps(flow),
        }
    }

    /// The facts of every child a flow's steps name.
    pub fn children_facts(&self, flow: &FlowFacts, depth: u32) -> BTreeMap<String, ChildFacts> {
        rules::children_of(&flow.steps)
            .into_iter()
            .filter_map(|id| Some((id.clone(), self.child_facts(&id, depth)?)))
            .collect()
    }

    /// The policy in force of a command's admission: its latest `run_policy` record's, or its own.
    pub fn policy_in_force(&self, command_id: &str, admission: &Admission) -> ChildPolicy {
        let (policy, scope, target, _, _) = gates::invocation(
            &self.chain(),
            command_id,
            admission,
            &Bound::new(),
            self.key,
        );
        ChildPolicy {
            policy,
            scope,
            target,
        }
    }

    /// What a child is now: its declarations, its current file's digests, its current
    /// generation and whether its approval in force admits its file. None for an ID no valid
    /// file claims.
    pub fn child_facts(&self, command_id: &str, depth: u32) -> Option<ChildFacts> {
        let member = self.member(command_id)?;
        let document = &member.document;
        let generation = self
            .chain()
            .admission(command_id)
            .map(|current| current.payload.generation);
        let mut facts = ChildFacts {
            command_id: command_id.to_owned(),
            is_flow: member.flow().is_some(),
            risk: member.risk(),
            effective_risk: member.risk(),
            params: member.params(),
            executable_digest: document.executable_digest(),
            schema_digest: document.schema_digest(),
            full_file_revision: String::new(),
            generation,
            approval: Err(unsupported_child()),
            without_approval: None,
            runs_unattended: false,
            with_flow: None,
        };
        // A version 2 work command's or service's approval is judged as a version 1 command's.
        let runs_a_process = match document {
            Document::V1(_) => true,
            Document::V2(command) => command.kind != Kind::Flow,
        };
        match document {
            _ if runs_a_process => {
                let entries: Vec<&Entry> = self
                    .catalogue
                    .by_id(command_id)
                    .into_iter()
                    .filter(|entry| entry.is_present())
                    .collect();
                let [entry] = entries.as_slice() else {
                    facts.approval = Err(error::simple(
                        "identity_conflict",
                        "More than one file claims the child\u{2019}s identity.",
                    ));
                    return Some(facts);
                };
                facts.full_file_revision = entry.full_file_revision.clone().unwrap_or_default();
                facts.without_approval = self
                    .child_runs_without_approval(entry)
                    .then(|| document.run_setting());
                facts.approval = gates::definition_of(entry, command_id, &entry.bytes, None)
                    .and_then(|definition| {
                        gates::admission(&self.chain(), entry, &definition, self.profiles)
                    })
                    .and_then(|admitted| {
                        admitted.admission.ok_or_else(|| {
                            not_approved("never_approved", "The child has never been approved.")
                        })
                    })
                    .map(|admission| Approved {
                        policy: self.policy_in_force(command_id, &admission.payload),
                        admission: admission.payload,
                    });
            }
            Document::V2(command) if command.kind == Kind::Flow => {
                let Some(entry) = crate::flows::flow_entry(self.catalogue, command_id) else {
                    return Some(facts);
                };
                facts.full_file_revision = entry.full_file_revision.clone().unwrap_or_default();
                if depth > MAX_FLOW_DEPTH {
                    facts.effective_risk = Risk::Destructive;
                    facts.approval = Err(error::simple(
                        "command_invalid",
                        "The flow nests deeper than composition allows.",
                    ));
                    return Some(facts);
                }
                let flow = self.flow_facts(command);
                let children = self.children_facts(&flow, depth + 1);
                facts.effective_risk = super::approve::effective_risk(&flow, &children);
                facts.approval =
                    self.flow_admits(command, entry, &children, &[])
                        .map(|admission| Approved {
                            policy: self.policy_in_force(command_id, &admission.payload),
                            admission: admission.payload,
                        });
                facts.without_approval = self
                    .child_runs_without_approval(entry)
                    .then(|| document.run_setting());
                facts.runs_unattended = match facts.approved() {
                    Some(approved) => {
                        self.verdict_now(&flow, &children, &approved.admission)
                            .1
                            .eligible
                    }
                    None => {
                        facts.without_approval.is_some()
                            && self.verdict_without_approval(&flow, &children).1.eligible
                    }
                };
            }
            _ => {
                facts.full_file_revision = overcoil_format::full_file_revision(
                    &self
                        .catalogue
                        .entries
                        .iter()
                        .find(|entry| entry.root.name == member.root && entry.path == member.path)
                        .map(|entry| entry.bytes.clone())
                        .unwrap_or_default(),
                );
            }
        }
        Some(facts)
    }

    /// The admission gate of a flow's run (`spec/policy/flows.md`, at the flow's boundary): its
    /// root is registered; its current generation is unrevoked, names this file's digests and
    /// root, was recorded after the root's registration, carries no widening run policy and
    /// approves a flow; and every pin holds but those in `moved`, which the caller judges.
    /// Answers the admission.
    pub fn flow_admits(
        &self,
        flow: &v2::Command,
        entry: &Entry,
        children: &BTreeMap<String, ChildFacts>,
        moved: &[String],
    ) -> Result<Current<Admission>, Box<ProtocolError>> {
        let chain = self.chain();
        let flow_id = &flow.frontmatter.id;
        let root = chain.root(&entry.root.root_id).ok_or_else(|| {
            not_approved("revoked", "The flow\u{2019}s root is no longer registered.")
        })?;
        let admission = chain
            .admission(flow_id)
            .ok_or_else(|| not_approved("never_approved", "The flow has never been approved."))?;
        if chain.admission_revoked(flow_id, admission.payload.generation) {
            return Err(not_approved(
                "revoked",
                "The flow\u{2019}s approval was revoked.",
            ));
        }
        let document = Document::V2(Box::new(flow.clone()));
        let admitted = &admission.payload;
        let unchanged = admitted.executable_digest == document.executable_digest()
            && admitted.schema_digest == document.schema_digest()
            && admitted.root == entry.root.root_id
            && root.seq <= admission.seq
            && admitted.flow.is_some()
            && !chain
                .run_policy(flow_id, admitted.generation)
                .is_some_and(|record| gates::widens(admitted, &record.payload));
        if !unchanged {
            return Err(not_approved(
                "changed_since_approval",
                "This version of the flow hasn\u{2019}t been approved.",
            ));
        }
        let pins = admitted
            .flow
            .as_ref()
            .map(|flow| flow.children.clone())
            .unwrap_or_default();
        let named = rules::children_of(&rules::grant_steps(flow));
        if pins.iter().map(|pin| &pin.command_id).ne(named.iter()) {
            return Err(gates::child_changed());
        }
        let takes_changed = self.takes_changed_children(flow_id);
        let holds = |pin| self.pin_now(takes_changed, pin, children) != PinNow::Changed;
        if !pins
            .iter()
            .filter(|pin| !moved.contains(&pin.command_id))
            .all(holds)
        {
            return Err(gates::child_changed());
        }
        Ok(admission)
    }

    /// The flows back to review because a pin their approval records no longer holds
    /// (`spec/policy/flows.md`, child revisions): each flow [`World::back_to_review`] names.
    pub fn flows_back_to_review(&self) -> BTreeSet<String> {
        self.composition
            .members()
            .iter()
            .filter(|member| self.back_to_review(member.id()))
            .map(|member| member.id().to_owned())
            .collect()
    }

    /// Whether a flow is back to review because a pin its approval records no longer holds
    /// (`spec/policy/flows.md`, child revisions): its admission gate, as a run of it would meet it
    /// now, refuses with reason `child_changed` alone, its own file still the one its approval
    /// names. False for any command that isn't a flow with an admission.
    pub fn back_to_review(&self, command_id: &str) -> bool {
        if self.chain().admission(command_id).is_none() {
            return false;
        }
        let Some((flow, entry)) = self.flow(command_id) else {
            return false;
        };
        let facts = self.flow_facts(flow);
        let children = self.children_facts(&facts, 1);
        self.flow_admits(flow, entry, &children, &[])
            .err()
            .is_some_and(|refused| {
                refused
                    .details
                    .get("reason")
                    .and_then(serde_json::Value::as_str)
                    == Some("child_changed")
            })
    }

    /// Whether a flow's approval stays in force for a changed child that needs none: the flow
    /// needs approval itself and has no composition error. One that needs none leaves its approval
    /// behind instead and runs without one (`spec/policy/flows.md`, a flow without approval).
    pub fn takes_changed_children(&self, flow_id: &str) -> bool {
        self.without_approval.as_ref().is_some_and(|facts| {
            self.flow(flow_id).is_some_and(|(flow, entry)| {
                let needs =
                    unapproved::Needs::of_entry(&self.chain(), entry, None, &facts.unapproved);
                unapproved::frontmatter_needs_approval(&flow.frontmatter, &facts.unapproved, &needs)
                    && !self.flow_facts(flow).composition_error
            })
        })
    }

    /// How a flow's pin of a child stands now, with `takes_changed` the flow's
    /// [`World::takes_changed_children`].
    pub fn pin_now(
        &self,
        takes_changed: bool,
        pin: &overcoil_store::policy::ChildPin,
        children: &BTreeMap<String, ChildFacts>,
    ) -> PinNow {
        if self.pin_matches(pin, children) {
            PinNow::Matches
        } else if takes_changed
            && children
                .get(&pin.command_id)
                .is_some_and(|child| self.enabled(child) && self.needs_none(child, 1))
        {
            PinNow::WithoutApproval
        } else {
            PinNow::Changed
        }
    }

    /// Whether neither the person nor its file disables a child.
    fn enabled(&self, child: &ChildFacts) -> bool {
        !self.chain().disabled(&child.command_id)
            && self
                .member(&child.command_id)
                .is_some_and(|member| match &member.document {
                    Document::V1(command) => command.frontmatter.enabled != Some(false),
                    Document::V2(command) => command.frontmatter.enabled != Some(false),
                })
    }

    /// Whether a child, `depth` flows below the one judged, runs without approval as it is now,
    /// as the flow's boundary decides it: its own file needs none, and for a sub-flow every step
    /// that runs without a person has a child that needs none either or has its own approval in
    /// force.
    fn needs_none(&self, child: &ChildFacts, depth: u32) -> bool {
        if child.without_approval.is_none() {
            return false;
        }
        if !child.is_flow {
            return true;
        }
        let Some((flow, _)) = self.flow(&child.command_id) else {
            return false;
        };
        if depth > MAX_FLOW_DEPTH {
            return false;
        }
        let facts = self.flow_facts(flow);
        let children = self.children_facts(&facts, depth + 1);
        !facts.composition_error
            && facts
                .steps
                .iter()
                .filter(|step| step.runs_without_a_person())
                .all(|step| {
                    children.get(&step.child).is_some_and(|below| {
                        below.approved().is_some() || self.needs_none(below, depth + 1)
                    })
                })
    }

    /// Whether a pin matches its child: the child's current generation is the pinned one,
    /// unrevoked, its current file has the pinned digest, and its approval admits that file.
    pub fn pin_matches(
        &self,
        pin: &overcoil_store::policy::ChildPin,
        children: &BTreeMap<String, ChildFacts>,
    ) -> bool {
        let chain = self.chain();
        children.get(&pin.command_id).is_some_and(|child| {
            child.generation == Some(pin.generation)
                && !chain.admission_revoked(&pin.command_id, pin.generation)
                && child.executable_digest == pin.executable_digest
                && child.approval.is_ok()
        })
    }

    /// A flow's verdict as an admission of it grants its steps now: each grant against its
    /// child's policy in force, and each pin as it holds now. A step whose changed child runs
    /// without approval is judged by the child's run setting, as in a flow without approval.
    pub fn verdict_now(
        &self,
        flow: &FlowFacts,
        children: &BTreeMap<String, ChildFacts>,
        admission: &Admission,
    ) -> (Risk, UnattendedVerdict) {
        let granted = admission.flow.as_ref();
        let grants: Vec<StepGrant> = granted
            .map(|flow| flow.step_grants.clone())
            .unwrap_or_default();
        let pins = granted
            .map(|flow| flow.children.clone())
            .unwrap_or_default();
        let takes_changed = self.takes_changed_children(&flow.command_id);
        self.verdict(flow, children, &grants, |child| {
            pins.iter()
                .find(|pin| pin.command_id == child)
                .map_or(PinNow::Changed, |pin| {
                    self.pin_now(takes_changed, pin, children)
                })
        })
    }

    /// The verdict of a flow that runs without approval (`spec/policy/flows.md`, a flow without
    /// approval): each step is judged as its child runs now, without approval or under its own
    /// approval, which must cover any inputs, and there is no pin to check.
    pub fn verdict_without_approval(
        &self,
        flow: &FlowFacts,
        children: &BTreeMap<String, ChildFacts>,
    ) -> (Risk, UnattendedVerdict) {
        let steps: Vec<VerdictStep> = flow
            .steps
            .iter()
            .map(|step| {
                let child = children.get(&step.child);
                let automatic = child.and_then(|child| match child.without_approval {
                    Some(setting) => Some(setting == RunSetting::Automatic),
                    None => child.approved().map(|approved| {
                        approved.policy.policy == Policy::AllowScoped
                            && approved.policy.scope == Some(Scope::AnyValid)
                    }),
                });
                VerdictStep {
                    grant: automatic.map(|automatic| {
                        if automatic {
                            (Policy::AllowScoped, true)
                        } else {
                            (Policy::Confirm, true)
                        }
                    }),
                    ..verdict_step(
                        step,
                        child,
                        &[],
                        if child.is_some() {
                            PinNow::Matches
                        } else {
                            PinNow::Changed
                        },
                    )
                }
            })
            .collect();
        rules::verdict(flow.risk, &steps)
    }

    /// A flow's verdict with `grants`, each judged against its child's policy in force, and
    /// `pin_now` saying how each child's pin stands.
    pub fn verdict(
        &self,
        flow: &FlowFacts,
        children: &BTreeMap<String, ChildFacts>,
        grants: &[StepGrant],
        pin_now: impl Fn(&str) -> PinNow,
    ) -> (Risk, UnattendedVerdict) {
        let steps: Vec<VerdictStep> = flow
            .steps
            .iter()
            .map(|step| {
                verdict_step(
                    step,
                    children.get(&step.child),
                    grants,
                    pin_now(&step.child),
                )
            })
            .collect();
        rules::verdict(flow.risk, &steps)
    }
}

/// What the verdict reads of one step, with the child as `child` holds it.
fn verdict_step(
    step: &GrantStep,
    child: Option<&ChildFacts>,
    grants: &[StepGrant],
    pin: PinNow,
) -> VerdictStep {
    let grant = grants.iter().find(|grant| grant.step == step.id);
    let setting = child
        .and_then(|child| child.without_approval)
        .filter(|_| pin == PinNow::WithoutApproval);
    VerdictStep {
        id: step.id.clone(),
        person: step.person,
        grant: match setting {
            Some(RunSetting::Automatic) => Some((Policy::AllowScoped, true)),
            Some(RunSetting::TouchId) => Some((Policy::Confirm, true)),
            None => grant.map(|grant| {
                let within = child
                    .and_then(ChildFacts::approved)
                    .is_some_and(|approved| approved.policy.exceeded_by(grant).is_none());
                (grant.policy, within)
            }),
        },
        child_risk: child.map_or(Risk::Destructive, |child| child.effective_risk),
        child_declares_sensitive: child
            .is_none_or(|child| rules::declares_sensitive(&child.params)),
        child_is_flow: child.is_some_and(|child| child.is_flow),
        child_runs_unattended: child.is_some_and(|child| child.runs_unattended),
        pin_holds: pin != PinNow::Changed,
    }
}

/// A command's trust-relevant facts at one revision of its file, with the profiles and secret
/// grants of the admission that names it (`spec/policy/flows.md`, re-acknowledging the flows,
/// condition 2): a version 1 command's, or a version 2 work command's, whose checks read it as
/// version 1 writes its members (`v2::Command::version_1`). None for bytes that hold neither: a
/// flow's are [`flow_trust_facts`], and a service is no child this runtime approves.
pub fn trust_facts(bytes: &[u8], admission: &Admission) -> Option<TrustFacts> {
    let (command, effects, exclusive) = match parse_document(bytes).document? {
        // A version 1 command declares no `effects`, so it has the default.
        Document::V1(command) => (*command, v2::Effects::Local, Vec::new()),
        Document::V2(command) if command.kind == Kind::Work => {
            let mut exclusive = command.frontmatter.exclusive.clone().unwrap_or_default();
            exclusive.sort();
            exclusive.dedup();
            (
                command.version_1()?,
                command.frontmatter.effects.unwrap_or(v2::Effects::Local),
                exclusive,
            )
        }
        Document::V2(_) => return None,
    };
    let mut check_findings: BTreeMap<String, u32> = BTreeMap::new();
    for advisory in overcoil_engine::advisories::analyze(bytes, &command).ok()? {
        *check_findings.entry(advisory.kind).or_default() += 1;
    }
    for finding in overcoil_engine::findings::scan(bytes, &command).ok()? {
        if finding.severity == overcoil_engine::findings::Severity::Warning {
            *check_findings.entry(finding.code).or_default() += 1;
        }
    }
    Some(TrustFacts {
        risk: command.frontmatter.risk,
        effects: Some(effects.as_str().to_owned()),
        exclusive,
        profiles: admission
            .profiles
            .iter()
            .map(|profile| profile.name.clone())
            .collect(),
        secret_grants: admission.secret_grants.clone(),
        check_findings,
        agent_routine: overcoil_engine::findings::is_agent_routine(bytes, &command).ok()?,
        run_block: digests::sha256_hex(command.run.source.as_bytes()),
    })
}

/// A flow's trust-relevant facts, as the admission that names it holds them: a flow runs no
/// process, so it has no `effects`, `exclusive` names, profiles, secret grants, findings or
/// agent, and its `risk` is the effective risk the admission's verdict records, which
/// composition makes the flow's own (`spec/policy/flows.md`, effective risk). The catalogue
/// keeps no earlier revision of a version 2 file, so a flow pinned at an earlier generation is
/// read from that generation's admission. None for an admission of no flow.
pub fn flow_trust_facts(admission: &Admission) -> Option<TrustFacts> {
    let verdict = admission.flow.as_ref()?;
    Some(TrustFacts {
        risk: verdict.effective_risk,
        effects: None,
        exclusive: Vec::new(),
        profiles: Vec::new(),
        secret_grants: Vec::new(),
        check_findings: BTreeMap::new(),
        agent_routine: false,
        run_block: String::new(),
    })
}

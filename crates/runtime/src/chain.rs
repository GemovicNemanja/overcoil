//! A view over the current chain's records: which admission, policy, enrollment, root and
//! disable record is current for a command or a principal (`spec/policy/records.json` says what
//! each kind decides and supersedes). The records are read inside the transaction that decides.

use overcoil_format::Button;
use overcoil_protocol::Time;
use overcoil_protocol::capabilities;
use overcoil_protocol::ops::Capability;
use overcoil_store::chain::ChainRecord;
use overcoil_store::policy::{
    Admission, CapabilityGrant, ClientEnrollment, CommandDisable, CommandSettings, FileMove,
    FinishNotification, Moved, Payload, ProfileDefinition, RevocationSubject, RootRegistration,
    RunPolicyRecord, ScheduleEnablement,
};

/// A record with its sequence number, which a preparation's basis names, and when it was
/// recorded.
#[derive(Debug, Clone, PartialEq)]
pub struct Current<T> {
    pub seq: u64,
    pub recorded_at: Time,
    pub payload: T,
}

pub struct ChainView<'a> {
    records: &'a [ChainRecord],
}

impl<'a> ChainView<'a> {
    pub fn new(records: &'a [ChainRecord]) -> Self {
        Self { records }
    }

    /// The records this view reads.
    pub fn records(&self) -> &'a [ChainRecord] {
        self.records
    }

    /// The buttons an admission of this view's chain records, as the gates read them: those its
    /// record holds, and `raycast` too when it holds none and a `file_move` record of the
    /// one-time move of the Raycast exports carries it over: one that names the admission's
    /// command, generation and executable digest (`spec/policy/approval.md`, buttons).
    pub fn recorded_buttons(&self, admission: &Current<Admission>) -> Vec<Button> {
        let payload = &admission.payload;
        let carried = payload.buttons.is_none()
            && self.records.iter().any(|record| match &record.payload {
                Payload::FileMove(moved) => {
                    moved.moved == Moved::Raycast
                        && moved.command_id == payload.command_id
                        && moved.generation == payload.generation
                        && moved.executable_digest == payload.executable_digest
                }
                _ => false,
            });
        if carried {
            vec![Button::Raycast]
        } else {
            payload.recorded_buttons().to_vec()
        }
    }

    /// The `file_move` record the move of the Raycast exports appended for a command, if any.
    pub fn raycast_move(&self, command_id: &str) -> Option<&'a FileMove> {
        self.records
            .iter()
            .find_map(|record| match &record.payload {
                Payload::FileMove(moved)
                    if moved.moved == Moved::Raycast && moved.command_id == command_id =>
                {
                    Some(moved)
                }
                _ => None,
            })
    }

    fn revoked(&self, matches: impl Fn(&overcoil_store::policy::Revocation) -> bool) -> bool {
        self.records.iter().any(|record| match &record.payload {
            Payload::Revocation(revocation) => matches(revocation),
            _ => false,
        })
    }

    /// The command's current admission generation: the highest one in the chain, whether or not
    /// a revocation withdrew it (`spec/policy/admission.md`). `admission_revoked` says whether
    /// one did, and `admission_in_force` gives it only when none did.
    pub fn admission(&self, command_id: &str) -> Option<Current<Admission>> {
        let current = self
            .records
            .iter()
            .filter_map(|record| match &record.payload {
                Payload::Admission(admission) if admission.command_id == command_id => {
                    Some(Current {
                        seq: record.seq,
                        recorded_at: record.recorded_at.clone(),
                        payload: admission.clone(),
                    })
                }
                _ => None,
            })
            .max_by_key(|current| current.payload.generation)?;
        Some(current)
    }

    /// The command's current admission generation unless a revocation withdrew it: the
    /// approval in force, which the presence conditions compare a new decision with.
    pub fn admission_in_force(&self, command_id: &str) -> Option<Current<Admission>> {
        self.admission(command_id)
            .filter(|current| !self.admission_revoked(command_id, current.payload.generation))
    }

    /// A profile's current definition: its latest `profile_definition` record, unless a later
    /// `profile_deletion` deleted it (`spec/policy/records.json`: each supersedes the earlier
    /// records of the name).
    pub fn profile(&self, name: &str) -> Option<Current<ProfileDefinition>> {
        self.records
            .iter()
            .rev()
            .find_map(|record| match &record.payload {
                Payload::ProfileDefinition(definition) if definition.name == name => {
                    Some(Some(Current {
                        seq: record.seq,
                        recorded_at: record.recorded_at.clone(),
                        payload: definition.clone(),
                    }))
                }
                Payload::ProfileDeletion(deletion) if deletion.name == name => Some(None),
                _ => None,
            })
            .flatten()
    }

    /// The highest revision any record gave the name, deleted or not: the next profile stored
    /// under it takes the one after (`spec/policy/decisions.md`).
    pub fn last_profile_revision(&self, name: &str) -> Option<u64> {
        self.records
            .iter()
            .filter_map(|record| match &record.payload {
                Payload::ProfileDefinition(definition) if definition.name == name => {
                    Some(definition.revision)
                }
                Payload::ProfileDeletion(deletion) if deletion.name == name => {
                    Some(deletion.revision)
                }
                _ => None,
            })
            .max()
    }

    /// The commands whose current, unrevoked admission names the profile, ordered by ID: the
    /// `used_by_admitted_command` condition of `spec/policy/presence.md` holds when there is one.
    pub fn admitted_users(&self, name: &str) -> Vec<String> {
        let mut ids: Vec<String> = self
            .records
            .iter()
            .filter_map(|record| match &record.payload {
                Payload::Admission(admission) => Some(admission.command_id.clone()),
                _ => None,
            })
            .collect();
        ids.sort();
        ids.dedup();
        ids.retain(|id| {
            self.admission_in_force(id)
                .is_some_and(|current| current.payload.profiles.iter().any(|p| p.name == name))
        });
        ids
    }

    /// Whether a revocation withdrew the admission generation.
    pub fn admission_revoked(&self, command_id: &str, generation: u64) -> bool {
        self.revoked(|revocation| {
            revocation.subject == RevocationSubject::Admission
                && revocation.command_id.as_deref() == Some(command_id)
                && revocation.generation.is_none_or(|g| g == generation)
        })
    }

    /// The latest `run_policy` record inside the generation, which only makes things stricter.
    pub fn run_policy(
        &self,
        command_id: &str,
        generation: u64,
    ) -> Option<Current<RunPolicyRecord>> {
        self.records
            .iter()
            .rev()
            .find_map(|record| match &record.payload {
                Payload::RunPolicy(policy)
                    if policy.command_id == command_id && policy.generation == generation =>
                {
                    Some(Current {
                        seq: record.seq,
                        recorded_at: record.recorded_at.clone(),
                        payload: policy.clone(),
                    })
                }
                _ => None,
            })
    }

    /// Whether the latest disable record for the command sets `disabled`.
    pub fn disabled(&self, command_id: &str) -> bool {
        self.disabled_at(command_id).is_some()
    }

    /// When the chain recorded the disable record that disables the command: its latest one,
    /// when that sets `disabled`. None while the command is not disabled.
    pub fn disabled_at(&self, command_id: &str) -> Option<Time> {
        self.records
            .iter()
            .rev()
            .find_map(|record| match &record.payload {
                Payload::CommandDisable(CommandDisable {
                    command_id: id,
                    disabled,
                }) if id == command_id => Some(disabled.then(|| record.recorded_at.clone())),
                _ => None,
            })
            .flatten()
    }

    /// When the chain recorded the latest admission naming the command's revision; none when no
    /// admission in it does.
    pub fn approved_at(&self, command_id: &str, full_file_revision: &str) -> Option<Time> {
        self.records
            .iter()
            .rev()
            .find_map(|record| match &record.payload {
                Payload::Admission(admission)
                    if admission.command_id == command_id
                        && admission.full_file_revision == full_file_revision =>
                {
                    Some(record.recorded_at.clone())
                }
                _ => None,
            })
    }

    /// Whether the latest `command_settings` record for the command allows it parallel runs.
    /// A command with none runs one at a time.
    pub fn parallel_runs(&self, command_id: &str) -> bool {
        self.records
            .iter()
            .rev()
            .find_map(|record| match &record.payload {
                Payload::CommandSettings(CommandSettings {
                    command_id: id,
                    allow_parallel_runs,
                }) if id == command_id => Some(*allow_parallel_runs),
                _ => None,
            })
            .unwrap_or(false)
    }

    /// Whether the latest `finish_notification` record for the command turns the finish
    /// notification on. A command with none posts no finish notification.
    pub fn notify_when_finished(&self, command_id: &str) -> bool {
        self.records
            .iter()
            .rev()
            .find_map(|record| match &record.payload {
                Payload::FinishNotification(FinishNotification {
                    command_id: id,
                    notify,
                }) if id == command_id => Some(*notify),
                _ => None,
            })
            .unwrap_or(false)
    }

    /// The principal's latest enrollment record, revoked or not.
    pub fn latest_enrollment(&self, principal_id: &str) -> Option<Current<ClientEnrollment>> {
        self.records
            .iter()
            .rev()
            .find_map(|record| match &record.payload {
                Payload::ClientEnrollment(enrollment)
                    if enrollment.principal_id == principal_id =>
                {
                    Some(Current {
                        seq: record.seq,
                        recorded_at: record.recorded_at.clone(),
                        payload: enrollment.clone(),
                    })
                }
                _ => None,
            })
    }

    /// The principal's enrollment, unless revoked, with the capabilities it holds now: those its
    /// kind's set still proposes, and the retired ones (`capabilities::held`). One the set no
    /// longer proposes, such as a command-line client's `runs.observe_all` recorded before the
    /// set narrowed, is held only through a grant; while the registry can't be read the
    /// enrollment holds none.
    pub fn enrollment(&self, principal_id: &str) -> Option<Current<ClientEnrollment>> {
        let mut enrollment = self.latest_enrollment(principal_id)?;
        if self.principal_revoked(principal_id) {
            return None;
        }
        enrollment.payload.capabilities = capabilities::held(
            enrollment.payload.client_kind,
            &enrollment.payload.capabilities,
        )
        .unwrap_or_default();
        Some(enrollment)
    }

    /// Every principal's enrollment in force, in the order the chain first enrolled each.
    pub fn enrolled(&self) -> Vec<Current<ClientEnrollment>> {
        let mut seen: Vec<&str> = Vec::new();
        let mut enrolled = Vec::new();
        for record in self.records {
            if let Payload::ClientEnrollment(enrollment) = &record.payload
                && !seen.contains(&enrollment.principal_id.as_str())
            {
                seen.push(&enrollment.principal_id);
                enrolled.extend(self.enrollment(&enrollment.principal_id));
            }
        }
        enrolled
    }

    /// The names of every principal the chain holds a current enrollment for, which no new
    /// enrollment may take (`spec/protocol/principals.md`).
    pub fn enrolled_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for record in self.records {
            if let Payload::ClientEnrollment(enrollment) = &record.payload
                && let Some(current) = self.enrollment(&enrollment.principal_id)
                && !names.contains(&current.payload.name)
            {
                names.push(current.payload.name);
            }
        }
        names
    }

    /// Whether a revocation withdrew the principal's enrollment.
    pub fn principal_revoked(&self, principal_id: &str) -> bool {
        self.revoked(|revocation| {
            revocation.subject == RevocationSubject::ClientEnrollment
                && revocation.principal_id.as_deref() == Some(principal_id)
        })
    }

    /// The grant of a capability granted apart that is in force for the principal: the latest
    /// `capability_grant` naming both, with no revocation of it after it, while the principal's
    /// enrollment is in force and qualifies for the capability (`spec/policy/decisions.md`,
    /// capabilities granted apart). A record naming a capability the registry doesn't grant
    /// apart, or one the enrollment's kind and set don't qualify for, grants nothing, and so
    /// does every record while the registry can't be read.
    pub fn grant_in_force(
        &self,
        principal_id: &str,
        capability: Capability,
    ) -> Option<Current<CapabilityGrant>> {
        let enrollment = self.enrollment(principal_id)?.payload;
        let entry = capabilities::granted_apart(capability).ok()??;
        if !entry.qualifies(enrollment.client_kind, &enrollment.capabilities) {
            return None;
        }
        let latest = self
            .records
            .iter()
            .rev()
            .find_map(|record| match &record.payload {
                Payload::CapabilityGrant(grant)
                    if grant.principal_id == principal_id && grant.capability == capability =>
                {
                    Some(Current {
                        seq: record.seq,
                        recorded_at: record.recorded_at.clone(),
                        payload: grant.clone(),
                    })
                }
                _ => None,
            })?;
        let withdrawn = self.records.iter().any(|record| match &record.payload {
            Payload::Revocation(revocation) => {
                record.seq > latest.seq
                    && revocation.subject == RevocationSubject::CapabilityGrant
                    && revocation.principal_id.as_deref() == Some(principal_id)
                    && revocation.capability == Some(capability)
            }
            _ => false,
        });
        (!withdrawn).then_some(latest)
    }

    /// Every grant in force for the principal, in the registry's order; none while the
    /// registry can't be read.
    pub fn grants_in_force(&self, principal_id: &str) -> Vec<Current<CapabilityGrant>> {
        capabilities::granted_by_decision()
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| self.grant_in_force(principal_id, entry.capability))
            .collect()
    }

    /// The principal's capabilities in force: its enrollment's set and every grant in force,
    /// or none while it isn't enrolled.
    pub fn capabilities_in_force(&self, principal_id: &str) -> Option<Vec<Capability>> {
        let mut capabilities = self.enrollment(principal_id)?.payload.capabilities;
        for grant in self.grants_in_force(principal_id) {
            if !capabilities.contains(&grant.payload.capability) {
                capabilities.push(grant.payload.capability);
            }
        }
        Some(capabilities)
    }

    /// Every current root registration: the latest per root ID, unless revoked.
    pub fn roots(&self) -> Vec<Current<RootRegistration>> {
        let mut roots: Vec<Current<RootRegistration>> = Vec::new();
        for record in self.records {
            if let Payload::RootRegistration(registration) = &record.payload {
                roots.retain(|root| root.payload.root_id != registration.root_id);
                roots.push(Current {
                    seq: record.seq,
                    recorded_at: record.recorded_at.clone(),
                    payload: registration.clone(),
                });
            }
        }
        roots.retain(|root| {
            !self.revoked(|revocation| {
                revocation.subject == RevocationSubject::RootRegistration
                    && revocation.root_id.as_deref() == Some(&root.payload.root_id)
            })
        });
        roots
    }

    /// One current root registration.
    pub fn root(&self, root_id: &str) -> Option<Current<RootRegistration>> {
        self.roots()
            .into_iter()
            .find(|root| root.payload.root_id == root_id)
    }

    /// The schedule's latest `schedule_enablement` record, enabling or pausing, unless a
    /// revocation withdrew it (`spec/policy/records.json`: each supersedes the earlier ones of the
    /// schedule). None for a schedule never enabled in this chain.
    pub fn schedule_enablement(&self, schedule_id: &str) -> Option<Current<ScheduleEnablement>> {
        let latest = self
            .records
            .iter()
            .rev()
            .find_map(|record| match &record.payload {
                Payload::ScheduleEnablement(enablement)
                    if enablement.schedule_id == schedule_id =>
                {
                    Some(Current {
                        seq: record.seq,
                        recorded_at: record.recorded_at.clone(),
                        payload: enablement.clone(),
                    })
                }
                _ => None,
            })?;
        let revoked = self.records.iter().any(|record| match &record.payload {
            Payload::Revocation(revocation) => {
                record.seq > latest.seq
                    && revocation.subject == RevocationSubject::ScheduleEnablement
                    && revocation.schedule_id.as_deref() == Some(schedule_id)
            }
            _ => false,
        });
        (!revoked).then_some(latest)
    }
}

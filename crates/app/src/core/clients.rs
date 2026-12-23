//! Clients and their requests to connect (`spec/protocol/principals.md`,
//! `spec/policy/decisions.md`, `spec/design/core-screens.md`, the decision window): the requests a
//! client began itself, which a Connect page decides; the agent hosts Overcoil can add its server
//! to; and the decision an approval sends.
//!
//! Approving grants the set a request asks for, within the set `spec/protocol/capabilities.json`
//! gives the kind it claims, and when that set holds `proposals.write`, every registered folder
//! as a writable root. The decision is fixed when the person presses Connect: the challenge binds
//! it, and the same decision goes with the assertion. The enrollments a host card's press began
//! are decided by that press and never listed here.

use overcoil_protocol::capabilities;
use overcoil_protocol::decisions::PendingEnrollment;
use overcoil_protocol::ops::{Capability, ClientKind, EnrollmentState};

use super::channel::{EnrollClient, RejectClient};
use super::error::ActionError;
use super::model::Model;
use super::state::AgentHost;
use super::{AppCore, ApprovalChannel, Decision, ProtocolClient, agents};

/// The principal name a host's server runs under (`hosts::client_name`).
pub(crate) fn client_name(host: AgentHost) -> &'static str {
    crate::hosts::client_name(host)
}

/// The host whose server runs under this enrollment name, if any.
pub(crate) fn host_of(name: &str) -> Option<AgentHost> {
    AgentHost::ALL
        .into_iter()
        .find(|host| client_name(*host) == name)
}

/// The requests waiting for the person: every one `client.pending` listed but those a host
/// card's press began, which its card decides.
pub(crate) fn requests(model: &Model) -> impl Iterator<Item = &PendingEnrollment> {
    model
        .enrollment_requests
        .iter()
        .flatten()
        .filter(move |request| !agents::host_began(model, &request.enrollment_id))
}

/// Whether a client of the host's name is enrolled, as the last `client.list` said.
pub(crate) fn enrolled(model: &Model, host: AgentHost) -> bool {
    model
        .clients
        .as_ref()
        .and_then(|clients| clients.clients.as_ref())
        .is_some_and(|entries| {
            entries.iter().any(|entry| {
                entry.name == client_name(host) && entry.state == EnrollmentState::Enrolled
            })
        })
}

/// What approving grants: the capabilities the request asks for that its kind's set holds, in
/// that set's order.
fn granted(request: &PendingEnrollment) -> Result<Vec<Capability>, ActionError> {
    Ok(capabilities::proposed(request.kind)
        .map_err(|error| ActionError::Registry(error.to_string()))?
        .into_iter()
        .filter(|capability| request.proposed_capabilities.contains(capability))
        .collect())
}

/// The decision Approve sends for a request: its name, the set it asks for and, when that set
/// holds `proposals.write`, every registered folder writable.
pub(crate) fn decision(
    model: &Model,
    request: &PendingEnrollment,
) -> Result<EnrollClient, ActionError> {
    let capabilities = granted(request)?;
    let writable_roots = if capabilities.contains(&Capability::ProposalsWrite) {
        model
            .roots
            .iter()
            .map(|root| root.root_id.clone())
            .collect()
    } else {
        Vec::new()
    };
    let grants = if allows_runs(model, request) {
        vec![Capability::RunsWithoutApproval]
    } else {
        Vec::new()
    };
    Ok(EnrollClient {
        enrollment_id: request.enrollment_id.clone(),
        name: request.name.clone(),
        capabilities,
        writable_roots,
        grants,
    })
}

/// Whether the Connect page of an agent's own request has its switch on, which lets that agent
/// run low-risk commands without approval once connected (`spec/policy/approval.md`, agents the
/// person allows); on until the person turns it off, and never where there is no switch.
pub(crate) fn allows_runs(model: &Model, request: &PendingEnrollment) -> bool {
    may_allow_runs(request)
        && !model
            .connect_agent_runs_off
            .contains(&request.enrollment_id)
}

/// Whether that page has the switch: only an agent's, whose request asks to run commands, can
/// hold the grant.
pub(crate) fn may_allow_runs(request: &PendingEnrollment) -> bool {
    request.kind == ClientKind::Mcp
        && request
            .proposed_capabilities
            .contains(&Capability::RunsRequest)
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Whether setup, where a host is connected, is up.
    pub(crate) fn agents_open(&mut self) -> Result<(), ActionError> {
        if self.model.setup.is_some() {
            Ok(())
        } else {
            Err(ActionError::NoSetupOpen)
        }
    }

    /// An agent host's request begun elsewhere, which its card in setup and its row in the
    /// Connections window offer to reject.
    fn shown_request(&mut self, enrollment_id: &str) -> Result<PendingEnrollment, ActionError> {
        if !self.model.windows.connections_open {
            self.agents_open()?;
        }
        requests(&self.model)
            .filter(|request| host_of(&request.name).is_some())
            .find(|request| request.enrollment_id == enrollment_id)
            .cloned()
            .ok_or_else(|| ActionError::UnknownEnrollment(enrollment_id.to_owned()))
    }

    /// Reject on a request pane, which needs no presence, then the requests read again.
    pub(crate) fn reject_request(&mut self, enrollment_id: &str) -> Result<(), ActionError> {
        let request = self.shown_request(enrollment_id)?;
        self.channel.send(
            &Decision::RejectClient(RejectClient {
                enrollment_id: request.enrollment_id,
                note: None,
            }),
            None,
        )?;
        self.read_clients()
    }
}

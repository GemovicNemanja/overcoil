//! Composite admission (`ARCHITECTURE.md` §4.9; `spec/policy/flows.md`, `spec/policy/decisions.md`,
//! flows; decisions 0013 and 0020): a flow's approval with its pins, the step grants derived from
//! its children and its verdict, the re-acknowledgment of the flows that pin a command a decision
//! gives a new generation, up through the flows that pin those, and the forecast of all of it
//! before the person decides. No decision widens a child.
//!
//! Every one of these is a `decision.admit` or an `admission.forecast` on the approval endpoint:
//! nothing here is reachable from the protocol endpoint, and what a decision appends is checked
//! for presence and appended in one transaction by `crate::decisions`.
//!
//! The rules are functions of values ([`rules`], [`approve`], [`carry`] and
//! [`forecast::flow_forecast`]), so the policy fixtures drive them as the decisions do; [`facts`]
//! gathers the values from the catalogue, the chain and the store, and [`decide`] builds what a
//! decision appends.

pub mod approve;
pub mod carry;
pub(crate) mod decide;
pub(crate) mod facts;
pub mod forecast;
pub mod rules;

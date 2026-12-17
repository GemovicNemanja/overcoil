//! Which flows a decision re-acknowledges, and in what order, as functions of values
//! (`spec/policy/decisions.md`, re-acknowledging flows and `admission.forecast`; decision 0020).
//!
//! A decision gives commands new generations in the order it appends them: its own command, then
//! the flows it re-acknowledges. The order is read as heads, each followed by the flows named in
//! its list; with no decision widening a child, the decision's own command is the one head. [`check`] runs the checks of `reacknowledge` over that order; the
//! conditions of `spec/policy/flows.md` a flow must meet are the caller's `judge`. [`forecast`]
//! lists the flows each list could name, up the chain of flows that pin flows.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use overcoil_protocol::envelope::ProtocolError;

use crate::error;

/// One command a decision gives a new generation, in the order the decision appends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Appended {
    /// The decision's own command: what a list of `reacknowledge` hangs from.
    Head(String),
    /// A flow named in the list of the latest head, with the pointer of its entry.
    Named { command_id: String, field: String },
}

impl Appended {
    pub fn command_id(&self) -> &str {
        match self {
            Self::Head(command_id) | Self::Named { command_id, .. } => command_id,
        }
    }
}

fn not_a_dependent(command_id: &str) -> Box<ProtocolError> {
    error::error(
        "reacknowledgment_refused",
        "The flow pins neither the command the decision approves nor a flow named before it.",
        None,
        json!({"command_id": command_id, "reason": "not_a_dependent"}),
    )
}

/// The checks of `spec/policy/decisions.md` (re-acknowledging flows) over the flows a decision
/// names at the positions `range` of `appended`, the order the decision appends everything in,
/// each before the next: named once in the decision; a flow pinning its list's head or a flow
/// named before it in the list (`reacknowledgment_refused` with `not_a_dependent`); pinning
/// nothing the decision gives a new generation after it (`invalid_params` at its entry); then
/// `judge`, with the commands whose pins its re-acknowledgment moves, in append order, for the
/// conditions and every check after them. `pins` is what a command's current admission pins,
/// none for a command that is no flow.
pub fn check<T>(
    appended: &[Appended],
    range: std::ops::Range<usize>,
    pins: impl Fn(&str) -> Option<Vec<String>>,
    mut judge: impl FnMut(usize, &[String]) -> Result<T, Box<ProtocolError>>,
) -> Result<Vec<T>, Box<ProtocolError>> {
    let mut judged = Vec::new();
    for position in range {
        let Some(Appended::Named { command_id, field }) = appended.get(position) else {
            continue;
        };
        let head = appended[..position]
            .iter()
            .rposition(|item| matches!(item, Appended::Head(_)))
            .unwrap_or(0);
        if appended[..position]
            .iter()
            .any(|earlier| earlier.command_id() == command_id)
        {
            return Err(error::error(
                "invalid_params",
                "A flow is named once in a decision.",
                Some(field),
                json!({}),
            ));
        }
        let pinned = pins(command_id).unwrap_or_default();
        let list = &appended[head..position];
        if !list
            .iter()
            .any(|earlier| pinned.iter().any(|pin| pin == earlier.command_id()))
        {
            return Err(not_a_dependent(command_id));
        }
        if appended[position + 1..]
            .iter()
            .any(|later| pinned.iter().any(|pin| pin == later.command_id()))
        {
            return Err(error::error(
                "invalid_params",
                "The flow pins a command the decision gives a new generation after it, so its pin would name a superseded generation.",
                Some(field),
                json!({}),
            ));
        }
        let moved: Vec<String> = appended[..position]
            .iter()
            .map(Appended::command_id)
            .filter(|earlier| pinned.iter().any(|pin| pin == earlier))
            .map(str::to_owned)
            .collect();
        judged.push(judge(position, &moved)?);
    }
    Ok(judged)
}

/// One flow a list of the forecast holds: the flows listed before it that it pins and that could
/// be re-acknowledged, in the order a decision would append them, and the caller's judgment.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed<J> {
    pub command_id: String,
    pub pins_flows: Vec<String>,
    pub judgment: J,
}

/// What a flow's judgment says about the flows above it: whether it could be re-acknowledged.
pub trait Carries {
    fn carried(&self) -> bool;
}

struct Status<J> {
    listed: bool,
    placement: usize,
    judgment: Option<J>,
    carried: bool,
}

/// What deciding each reachable flow's status reads, and the statuses decided so far.
struct Settling<'s, J> {
    heads: &'s [String],
    excluded: Option<&'s str>,
    reachable: &'s [String],
    pins: &'s dyn Fn(&str) -> Vec<String>,
    judge: &'s mut dyn FnMut(&str, &[String], usize) -> J,
    statuses: BTreeMap<String, Status<J>>,
}

impl<J: Carries> Settling<'_, J> {
    /// Decides a flow's status after the statuses of the flows it pins: whether it is listed, in
    /// which list, its judgment and whether it could be carried.
    fn settle(&mut self, flow: &str, depth: usize) {
        if self.statuses.contains_key(flow) {
            return;
        }
        let pinned = (self.pins)(flow);
        let mut moved = Vec::new();
        let mut placement = None;
        for (index, head) in self.heads.iter().enumerate() {
            if pinned.contains(head) {
                placement = Some(index);
                moved.push(head.clone());
            }
        }
        // A chain of flows pinning flows ends within the nesting composition allows; the bound
        // keeps a cycle in records a person never approved from recursing without end.
        if depth < 16 {
            for below in pinned
                .iter()
                .filter(|below| self.reachable.contains(below) && below.as_str() != flow)
            {
                self.settle(below, depth + 1);
                if let Some(status) = self.statuses.get(below)
                    && status.listed
                    && status.carried
                {
                    placement = Some(
                        placement.map_or(status.placement, |at: usize| at.max(status.placement)),
                    );
                    moved.push(below.clone());
                }
            }
        }
        let head = self.heads.iter().any(|head| head == flow);
        let status = match placement {
            Some(placement) if Some(flow) != self.excluded && !head => {
                let judgment = (self.judge)(flow, &moved, placement);
                Status {
                    listed: true,
                    placement,
                    carried: judgment.carried(),
                    judgment: Some(judgment),
                }
            }
            _ => Status {
                listed: false,
                placement: 0,
                judgment: None,
                carried: false,
            },
        };
        self.statuses.insert(flow.to_owned(), status);
    }
}

/// The flows each list of a decision could re-acknowledge (`spec/policy/decisions.md`,
/// `admission.forecast`), one list per head in `heads`, the order a decision appends them in:
/// the decision's own command alone, since no decision widens a child.
///
/// A flow is listed when it pins a head or a listed flow that could be re-acknowledged, never
/// when it is `excluded`, the flow being approved, or a head itself; once, in the last list that
/// holds a head or
/// such a flow it pins. Within a list, the flows that pin the head come in `dependents` order,
/// each that could be re-acknowledged followed by the flows that pin it in turn, so a flow comes
/// after every listed flow it pins that could be. `dependents` names the flows whose approval in
/// force pins a command, in `command.dependents` order; `pins` what a flow's approval pins; and
/// `judge` decides a flow with the commands whose pins its re-acknowledgment would move and the
/// index of the list it is in.
pub fn forecast<J: Carries>(
    heads: &[String],
    excluded: Option<&str>,
    dependents: impl Fn(&str) -> Vec<String>,
    pins: impl Fn(&str) -> Vec<String>,
    mut judge: impl FnMut(&str, &[String], usize) -> J,
) -> Vec<Vec<Listed<J>>> {
    // Every flow reachable from a head, below each flow it pins: a flow's status rests on the
    // statuses of the flows it pins, which composition keeps free of cycles.
    let mut reachable: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut frontier: Vec<String> = heads.to_vec();
    while let Some(command) = frontier.pop() {
        for flow in dependents(&command) {
            if seen.insert(flow.clone()) {
                reachable.push(flow.clone());
                frontier.push(flow);
            }
        }
    }
    let mut settling = Settling {
        heads,
        excluded,
        reachable: &reachable,
        pins: &pins,
        judge: &mut judge,
        statuses: BTreeMap::new(),
    };
    for flow in &reachable {
        settling.settle(flow, 0);
    }
    let mut statuses = settling.statuses;

    let mut emitted: Vec<String> = Vec::new();
    let mut lists: Vec<Vec<Listed<J>>> = (0..heads.len()).map(|_| Vec::new()).collect();
    for (index, head) in heads.iter().enumerate() {
        let mut stack: Vec<(String, std::vec::IntoIter<String>)> =
            vec![(head.clone(), dependents(head).into_iter())];
        while let Some((node, mut rest)) = stack.pop() {
            let Some(flow) = rest.next() else {
                continue;
            };
            stack.push((node.clone(), rest));
            if emitted.contains(&flow) {
                continue;
            }
            let Some(status) = statuses.get(&flow) else {
                continue;
            };
            if !status.listed || status.placement != index {
                continue;
            }
            let pinned = pins(&flow);
            let anchors: Vec<&String> = pinned
                .iter()
                .filter(|below| {
                    statuses.get(*below).is_some_and(|status| {
                        status.listed && status.carried && status.placement == index
                    })
                })
                .collect();
            let anchored_here = if anchors.is_empty() {
                node == *head
            } else {
                anchors.iter().all(|anchor| emitted.contains(anchor))
                    && anchors
                        .iter()
                        .max_by_key(|anchor| emitted.iter().position(|e| e == **anchor))
                        .is_some_and(|last| **last == node)
            };
            if !anchored_here {
                continue;
            }
            let pins_flows: Vec<String> = emitted
                .iter()
                .filter(|earlier| {
                    pinned.contains(earlier)
                        && statuses.get(*earlier).is_some_and(|status| status.carried)
                })
                .cloned()
                .collect();
            emitted.push(flow.clone());
            let carried = status.carried;
            if let Some(status) = statuses.get_mut(&flow)
                && let Some(judgment) = status.judgment.take()
                && let Some(list) = lists.get_mut(index)
            {
                list.push(Listed {
                    command_id: flow.clone(),
                    pins_flows,
                    judgment,
                });
            }
            if carried {
                stack.push((flow.clone(), dependents(&flow).into_iter()));
            }
        }
    }
    lists
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    struct Ok(bool);

    impl Carries for Ok {
        fn carried(&self) -> bool {
            self.0
        }
    }

    #[test]
    fn a_flow_that_pins_two_listed_flows_follows_the_later_one() {
        // c is pinned by a and b; b pins a too; d pins b and a.
        let dependents = |command: &str| -> Vec<String> {
            match command {
                "c" => vec!["b".to_owned(), "a".to_owned()],
                "a" => vec!["b".to_owned(), "d".to_owned()],
                "b" => vec!["d".to_owned()],
                _ => Vec::new(),
            }
        };
        let pins = |flow: &str| -> Vec<String> {
            match flow {
                "a" => vec!["c".to_owned()],
                "b" => vec!["a".to_owned(), "c".to_owned()],
                "d" => vec!["a".to_owned(), "b".to_owned()],
                _ => Vec::new(),
            }
        };
        let mut judged = Vec::new();
        let lists = forecast(
            &["c".to_owned()],
            None,
            dependents,
            pins,
            |flow, moved, _| {
                judged.push((flow.to_owned(), moved.to_vec()));
                Ok(true)
            },
        );
        let order: Vec<(&str, Vec<String>)> = lists[0]
            .iter()
            .map(|listed| (listed.command_id.as_str(), listed.pins_flows.clone()))
            .collect();
        assert_eq!(
            order,
            vec![
                ("a", vec![]),
                ("b", vec!["a".to_owned()]),
                ("d", vec!["a".to_owned(), "b".to_owned()]),
            ]
        );
        assert!(judged.contains(&("d".to_owned(), vec!["a".to_owned(), "b".to_owned()])));
    }

    #[test]
    fn a_flow_named_twice_or_out_of_order_is_refused() {
        let pins = |flow: &str| match flow {
            "f" => Some(vec!["c".to_owned()]),
            "g" => Some(vec!["c".to_owned(), "f".to_owned()]),
            _ => None,
        };
        let named = |id: &str, at: usize| Appended::Named {
            command_id: id.to_owned(),
            field: format!("/params/decision/reacknowledge/{at}"),
        };
        let head = Appended::Head("c".to_owned());
        let twice = check(
            &[head.clone(), named("f", 0), named("f", 1)],
            0..3,
            pins,
            |_, _| Result::<(), Box<ProtocolError>>::Ok(()),
        )
        .unwrap_err();
        assert_eq!(
            (twice.code.as_str(), twice.field.as_deref()),
            ("invalid_params", Some("/params/decision/reacknowledge/1"))
        );
        let early = check(
            &[head.clone(), named("g", 0), named("f", 1)],
            0..3,
            pins,
            |_, _| Result::<(), Box<ProtocolError>>::Ok(()),
        )
        .unwrap_err();
        assert_eq!(
            early.field.as_deref(),
            Some("/params/decision/reacknowledge/0")
        );
        let none = check(&[head.clone(), named("x", 0)], 0..2, pins, |_, _| {
            Result::<(), Box<ProtocolError>>::Ok(())
        })
        .unwrap_err();
        assert_eq!(none.details["reason"], "not_a_dependent");
        let mut moved = Vec::new();
        check(
            &[head, named("f", 0), named("g", 1)],
            0..3,
            pins,
            |_, pinned| {
                moved.push(pinned.to_vec());
                Result::<(), Box<ProtocolError>>::Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            moved,
            vec![vec!["c".to_owned()], vec!["c".to_owned(), "f".to_owned()]]
        );
    }
}

//! The commands inside a low-risk sub-flow on the outer flow's page (`spec/design/core-screens.md`,
//! review and approve changed; `spec/policy/flows.md`, children approved with the flow): the
//! ones the same Touch ID approves are listed under the sub-flow's step with what each uses, at
//! any depth, and counted in the footer; a changed one shows its change; and one that needs
//! approval of its own is named in place of Approve.

use std::cell::RefCell;
use std::rc::Rc;

use overcoil_app::core::{Action, Decision, DecisionBody, DecisionPage, LineMark, strings};
use overcoil_protocol::decisions::ChildApprovalForecast;
use overcoil_protocol::ops::{
    Approval, ApprovalFlow, ChildRole, CommandRunner, ExamplesStatus, Pin, ReviewState,
};
use serde_json::{Map, json};

use crate::decision_window::helpers::{no_straight_apostrophes, page_of, presence, refreshed};
use crate::flow_approval::cases::{Child, FLOW, digest, morning_cleanup};
use crate::support::{self, World};

#[cfg(test)]
pub(crate) mod cases {
    use super::*;

    /// The canvas's morning cleanup: two approved commands, then the sub-flow that sends the
    /// report.
    pub(crate) const STEPS: [Child; 3] = [
        Child {
            step: "scan",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a21",
            name: "find-cleanup-candidates",
            title: "Find what the morning cleanup can clear",
            approved: true,
            needs_approval: true,
        },
        Child {
            step: "caches",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a22",
            name: "clear-developer-caches",
            title: "Clear developer caches",
            approved: true,
            needs_approval: true,
        },
        Child {
            step: "report",
            id: REPORT,
            name: "send-cleanup-report",
            title: "Send the cleanup report",
            approved: false,
            needs_approval: false,
        },
    ];

    pub(crate) const REPORT: &str = "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a23";
    pub(crate) const SPACE: &str = "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a24";
    pub(crate) const POST: &str = "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a25";
    pub(crate) const TIDY: &str = "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a26";
    pub(crate) const BRANCHES: &str = "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a27";

    /// A command or flow inside a sub-flow.
    #[derive(Clone, Copy)]
    pub(crate) struct Inner {
        pub(crate) id: &'static str,
        pub(crate) title: &'static str,
        pub(crate) flow: bool,
        pub(crate) approved: bool,
        pub(crate) needs_approval: bool,
        pub(crate) secrets: &'static [&'static str],
        pub(crate) profiles: &'static [&'static str],
    }

    /// A low-risk command that uses nothing.
    pub(crate) const fn low(id: &'static str, title: &'static str) -> Inner {
        Inner {
            id,
            title,
            flow: false,
            approved: false,
            needs_approval: false,
            secrets: &[],
            profiles: &[],
        }
    }

    pub(crate) const MEASURE: Inner = low(SPACE, "Measure free space");
    pub(crate) const TO_SLACK: Inner = Inner {
        secrets: &["slack_token"],
        ..low(POST, "Post the report to Slack")
    };
    pub(crate) const TIDY_UP: Inner = Inner {
        flow: true,
        ..low(TIDY, "Tidy the repositories")
    };
    pub(crate) const DELETE: Inner = Inner {
        needs_approval: true,
        ..low(BRANCHES, "Delete old branches")
    };

    /// Makes the command `parent` a flow whose steps call `children`, adding each to the library.
    pub(crate) fn nest(world: &Rc<RefCell<World>>, parent: &str, children: &[Inner]) {
        let mut held = world.borrow_mut();
        let of = |id: Option<&String>, wanted: &str| id.map(String::as_str) == Some(wanted);
        let entry = held
            .commands
            .iter()
            .find(|entry| of(entry.core.id.as_ref(), STEPS[0].id))
            .cloned()
            .unwrap();
        let show = held
            .shows
            .iter()
            .find(|show| of(show.core.id.as_ref(), STEPS[0].id))
            .cloned()
            .unwrap();
        for child in children {
            let (mut entry, mut show) = (entry.clone(), show.clone());
            for core in [&mut entry.core, &mut show.core] {
                core.id = Some(child.id.to_owned());
                core.name = Some(child.title.to_lowercase().replace(' ', "-"));
                core.executable_digest = Some(digest(child.id));
                core.schema_digest = Some(digest(child.id));
                core.needs_approval = Some(child.needs_approval);
                if !child.approved {
                    core.review_state = Some(ReviewState::Proposed);
                    core.approval = None;
                }
            }
            entry.authored.as_mut().unwrap().title = child.title.to_owned();
            let authored = show.authored.as_mut().unwrap();
            authored.title = child.title.to_owned();
            authored.profiles = child
                .profiles
                .iter()
                .map(|name| (*name).to_owned())
                .collect();
            authored.env = child
                .secrets
                .iter()
                .map(|slot| {
                    serde_json::from_value(json!({
                        "name": slot.to_uppercase(), "kind": "secret", "slot": slot
                    }))
                    .unwrap()
                })
                .collect();
            held.commands.push(entry);
            held.shows.push(show);
        }
        held.shows
            .iter_mut()
            .find(|show| of(show.core.id.as_ref(), parent))
            .and_then(|show| show.authored.as_mut())
            .unwrap()
            .runner = CommandRunner::Flow;
        for graph in held.graphs.values_mut() {
            for child in graph
                .children
                .iter_mut()
                .filter(|child| child.command_id == parent)
            {
                child.kind = ChildRole::Flow;
            }
        }
        let graph = json!({
            "command": {"id": parent, "root": "personal", "name": "inner", "title": "Inner"},
            "full_file_revision": digest(parent), "executable_digest": digest(parent),
            "flow": {"steps": []},
            "steps": children.iter().enumerate().map(|(index, child)| json!({
                "step": format!("step-{index}"), "kind": "call", "scope": null,
                "child": child.id, "follows": [], "always": false, "detached": false
            })).collect::<Vec<_>>(),
            "children": children.iter().map(|child| json!({
                "command_id": child.id, "kind": if child.flow { "flow" } else { "command" },
                "resolved": true, "name": "inner", "title": child.title, "risk": "low",
                "review_state": if child.approved { "approved" } else { "proposed" },
                "agent_routine": false, "pin": null
            })).collect::<Vec<_>>(),
            "edges": [], "scratch": []
        });
        held.graphs
            .insert(parent.to_owned(), serde_json::from_value(graph).unwrap());
    }

    /// Has the forecast list exactly `listed` as approved with the flow, each at `generation`,
    /// `failing` among them with failed examples, and derive no grant for the sub-flow's step
    /// when it isn't listed.
    pub(crate) fn forecast(
        world: &Rc<RefCell<World>>,
        listed: &[&str],
        generation: u64,
        failing: Option<&'static str>,
    ) {
        let mut held = world.borrow_mut();
        let earlier = held.admission_forecast.take().unwrap();
        let mut listed: Vec<ChildApprovalForecast> = listed
            .iter()
            .map(|id| ChildApprovalForecast {
                command_id: (*id).to_owned(),
                executable_digest: digest(id),
                schema_digest: digest(id),
                generation,
                examples: (failing == Some(*id)).then_some(ExamplesStatus::Failed),
            })
            .collect();
        listed.sort_by(|a, b| a.command_id.cmp(&b.command_id));
        held.admission_forecast = Some(Box::new(move |params| {
            let mut answer = earlier(params)?;
            let flow = answer.flow.as_mut().unwrap();
            flow.approve_children = listed.clone();
            if !listed.iter().any(|child| child.command_id == REPORT) {
                for step in flow
                    .steps
                    .iter_mut()
                    .filter(|step| step.command_id == REPORT)
                {
                    step.grant = None;
                }
            }
            Ok(answer)
        }));
    }

    /// The canvas's page: the sub-flow runs two low-risk commands, one with a saved secret.
    pub(crate) fn canvas() -> Rc<RefCell<World>> {
        let world = morning_cleanup(&STEPS);
        nest(&world, REPORT, &[MEASURE, TO_SLACK]);
        forecast(&world, &[REPORT, SPACE, POST], 1, None);
        world
    }

    /// The commands listed under each step of the page, each with what it uses.
    pub(crate) fn inside(app: &support::Core) -> Vec<Vec<(String, Option<String>)>> {
        let steps = match page_of(app).body {
            DecisionBody::Review { review } => review.steps,
            DecisionBody::Changed { changed } => changed.steps,
            other => panic!("a version's page: {other:?}"),
        };
        steps
            .into_iter()
            .map(|step| {
                step.inner
                    .into_iter()
                    .map(|inner| (inner.title, inner.uses))
                    .collect()
            })
            .collect()
    }

    pub(crate) fn listed(title: &str, uses: Option<&str>) -> (String, Option<String>) {
        (title.to_owned(), uses.map(str::to_owned))
    }

    /// Shows the outer flow's page, which waits behind each command that needs its own approval.
    pub(crate) fn show_flow(app: &mut support::Core) {
        app.dispatch(Action::ShowDecision {
            page: DecisionPage::Command {
                command_id: FLOW.to_owned(),
            },
        })
        .unwrap();
    }

    /// Records `id` as approved at generation 1 with an earlier file, or with its current one,
    /// and back to review.
    pub(crate) fn approved_before(world: &Rc<RefCell<World>>, id: &str, own_file_changed: bool) {
        let mut held = world.borrow_mut();
        let held = &mut *held;
        let template = held
            .shows
            .iter()
            .find(|show| show.core.id.as_deref() == Some(STEPS[0].id))
            .and_then(|show| show.core.approval.clone())
            .unwrap();
        for core in held
            .commands
            .iter_mut()
            .map(|entry| &mut entry.core)
            .chain(held.shows.iter_mut().map(|show| &mut show.core))
            .filter(|core| core.id.as_deref() == Some(id))
        {
            core.review_state = Some(ReviewState::NeedsReview);
            core.approval = Some(Approval {
                generation: 1,
                executable_digest: if own_file_changed {
                    "0".repeat(64)
                } else {
                    core.executable_digest.clone().unwrap()
                },
                full_file_revision: if own_file_changed {
                    before(id)
                } else {
                    core.full_file_revision.clone().unwrap()
                },
                flow: (id == FLOW).then(|| ApprovalFlow {
                    step_grants: Vec::new(),
                    verdict: Map::new(),
                }),
                ..template.clone()
            });
        }
    }

    /// The revision of `id`'s file its approval covered.
    pub(crate) fn before(id: &str) -> String {
        format!("sha256:{}", digest(id))
    }

    /// The pins `flow`'s approval recorded, each holding but those of `broken`.
    pub(crate) fn pins(world: &Rc<RefCell<World>>, flow: &str, broken: &[&str]) {
        let mut held = world.borrow_mut();
        for child in &mut held.graphs.get_mut(flow).unwrap().children {
            child.pin = Some(Pin {
                generation: 1,
                executable_digest: digest(&child.command_id),
                holds: !broken.contains(&child.command_id.as_str()),
            });
        }
    }

    /// The canvas's flow approved with its sub-flow two levels deep, after the command that
    /// posts to Slack changed: its file gained a line.
    pub(crate) fn changed_inside() -> Rc<RefCell<World>> {
        let world = morning_cleanup(&STEPS);
        nest(&world, REPORT, &[MEASURE, TIDY_UP]);
        nest(&world, TIDY, &[TO_SLACK]);
        forecast(&world, &[REPORT, TIDY, POST], 2, None);
        for (id, own_file) in [(FLOW, false), (REPORT, false), (TIDY, false), (POST, true)] {
            approved_before(&world, id, own_file);
        }
        {
            let mut held = world.borrow_mut();
            let held = &mut *held;
            for core in held
                .commands
                .iter_mut()
                .map(|entry| &mut entry.core)
                .chain(held.shows.iter_mut().map(|show| &mut show.core))
                .filter(|core| core.id.as_deref() == Some(SPACE))
            {
                core.review_state = Some(ReviewState::Approved);
            }
            let lines = ["printf report", "printf sent"];
            let mut kept = support::file_with(held, &lines[..1]);
            kept.full_file_revision = before(POST);
            held.revision_sources.insert(before(POST), kept);
            let now = support::file_with(held, &lines);
            held.sources.insert(POST.to_owned(), now);
        }
        pins(&world, FLOW, &[REPORT]);
        pins(&world, REPORT, &[TIDY]);
        pins(&world, TIDY, &[POST]);
        world
    }
}

use cases::*;

/// The canvas's page: under the sub-flow's step, the two commands inside it that the same tap
/// approves, the one that uses a saved secret saying so; the footer counts the three commands,
/// and one Touch ID sends one decision that names them all and pins only the flow's own children.
#[test]
fn a_sub_flows_commands_are_listed_and_approved_in_one_touch_id() {
    let world = canvas();
    let mut app = refreshed(&world);
    let page = page_of(&app);
    assert_eq!(
        inside(&app),
        [
            vec![],
            vec![],
            vec![
                listed("Measure free space", None),
                listed("Post the report to Slack", Some("uses slack_token")),
            ]
        ]
    );
    assert_eq!(
        page.footer,
        "Approves this flow and 3 commands with it.\nChanging the flow asks again."
    );
    assert_eq!(page.refusal, None);
    no_straight_apostrophes(&app);

    app.dispatch(Action::Decide).unwrap();
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let sent = world.borrow().decisions.clone();
    let [(Decision::Admission(admission), Some(_))] = sent.as_slice() else {
        panic!("one admission with its assertion: {sent:?}");
    };
    let flow = admission.flow.as_ref().unwrap();
    let approved: Vec<&str> = flow
        .approve_children
        .iter()
        .map(|child| child.command_id.as_str())
        .collect();
    assert_eq!(approved, [REPORT, SPACE, POST]);
    let pinned: Vec<&str> = flow
        .children
        .iter()
        .map(|pin| pin.command_id.as_str())
        .collect();
    assert_eq!(pinned, [STEPS[0].id, STEPS[1].id, REPORT]);
}

/// Two levels deep, a sub-flow's own sub-flow comes before what it runs, each once; a command
/// approved already isn't listed, since the tap doesn't approve it; and secrets and profiles are
/// separated by commas.
#[test]
fn a_sub_flow_two_levels_deep_lists_what_the_tap_approves() {
    let world = morning_cleanup(&STEPS);
    let posting = Inner {
        secrets: &["slack_token", "github_token"],
        profiles: &["node-tools"],
        ..TO_SLACK
    };
    nest(&world, REPORT, &[TIDY_UP, MEASURE]);
    let deleting = Inner {
        approved: true,
        ..DELETE
    };
    nest(&world, TIDY, &[deleting, posting]);
    forecast(&world, &[REPORT, TIDY, SPACE, POST], 1, None);
    let app = refreshed(&world);
    assert_eq!(
        inside(&app)[2],
        [
            listed("Tidy the repositories", None),
            listed(
                "Post the report to Slack",
                Some("uses slack_token, github_token, node-tools")
            ),
            listed("Measure free space", None),
        ]
    );
    assert_eq!(
        page_of(&app).footer,
        strings::approve_flow_with_commands_footer(4)
    );
}

/// A high-risk command inside the sub-flow, two levels down, with no approval: the outer page
/// names it in place of Approve and lists nothing the tap would approve, and its page comes
/// before the outer flow's.
#[test]
fn a_high_risk_command_inside_a_sub_flow_is_approved_first() {
    let world = morning_cleanup(&STEPS);
    nest(&world, REPORT, &[MEASURE, TIDY_UP]);
    nest(&world, TIDY, &[TO_SLACK, DELETE]);
    forecast(&world, &[], 1, None);
    let mut app = refreshed(&world);
    let waiting: Vec<DecisionPage> = support::waiting(&app)
        .into_iter()
        .map(|row| row.page)
        .collect();
    assert_eq!(
        waiting,
        [BRANCHES, FLOW].map(|id| DecisionPage::Command {
            command_id: id.to_owned()
        })
    );
    show_flow(&mut app);
    let page = page_of(&app);
    assert_eq!(page.decide, None);
    assert_eq!(
        page.refusal.as_deref(),
        Some(
            "\u{201c}Delete old branches\u{201d} needs your approval first, then you can approve this flow."
        )
    );
    assert_eq!(inside(&app), [vec![], vec![], vec![]]);
    support::record_screen("engine-approve-flow-inner-blocked", &app);
}

/// A sub-flow that needs approval of its own is named itself, as a flow, whatever it runs.
#[test]
fn a_sub_flow_that_needs_its_own_approval_is_named_itself() {
    let mut steps = STEPS;
    steps[2].needs_approval = true;
    let world = morning_cleanup(&steps);
    nest(&world, REPORT, &[DELETE]);
    forecast(&world, &[], 1, None);
    let mut app = refreshed(&world);
    show_flow(&mut app);
    assert_eq!(
        page_of(&app).refusal,
        Some(strings::flow_sub_flow_not_approved(
            "Send the cleanup report"
        ))
    );
}

/// A command inside whose saved examples failed is named before the person presses Approve, and
/// the sub-flow that runs it isn't approved with the flow.
#[test]
fn a_command_inside_whose_examples_failed_is_named() {
    let world = canvas();
    forecast(&world, &[REPORT, SPACE, POST], 1, Some(POST));
    let app = refreshed(&world);
    let page = page_of(&app);
    assert_eq!(page.decide, None);
    assert_eq!(
        page.refusal,
        Some(strings::flow_child_examples_failed(
            "Post the report to Slack"
        ))
    );
    assert_eq!(inside(&app)[2], []);
}

/// A command two levels down that changed since the flow's last approval shows as a changed step
/// does: What changed names it, not the sub-flows whose own files are the same, and a panel holds
/// its diff.
#[test]
fn a_changed_command_inside_a_sub_flow_shows_its_change() {
    let world = changed_inside();
    let app = refreshed(&world);
    let page = page_of(&app);
    let DecisionBody::Changed { changed } = &page.body else {
        panic!("a changed page: {:?}", page.body);
    };
    let chips: Vec<&str> = changed
        .changes
        .iter()
        .map(|chip| chip.text.as_str())
        .collect();
    assert_eq!(chips, ["\u{201c}Post the report to Slack\u{201d} changed"]);
    let [child] = changed.children.as_slice() else {
        panic!("one changed command: {:?}", changed.children);
    };
    assert_eq!(
        child.label,
        "Also approves \u{201c}Post the report to Slack\u{201d}"
    );
    let added: Vec<&str> = child
        .diff
        .iter()
        .filter(|line| line.mark == LineMark::Added)
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(added, ["printf sent"]);
    assert_eq!(
        inside(&app)[2],
        [
            listed("Tidy the repositories", None),
            listed("Post the report to Slack", Some("uses slack_token")),
        ]
    );
    assert_eq!(
        page.footer,
        "Approves version 2 and 3 commands with it.\nChanging the flow asks again."
    );
    support::record_screen("engine-approve-flow-inner-changed", &app);
}

/// A sub-flow whose own file changed shows that change too, before what changed inside it, so
/// the one Touch ID covers no change the page leaves out.
#[test]
fn a_sub_flow_whose_own_file_changed_shows_it() {
    let world = changed_inside();
    approved_before(&world, TIDY, true);
    let app = refreshed(&world);
    let DecisionBody::Changed { changed } = page_of(&app).body else {
        panic!("a changed page");
    };
    let shown: Vec<&str> = changed
        .children
        .iter()
        .map(|child| child.command_id.as_str())
        .collect();
    assert_eq!(shown, [TIDY, POST]);
}

/// One command reads in the singular.
#[test]
fn the_footer_counts_one_command() {
    assert_eq!(
        strings::approve_flow_with_commands_footer(1),
        "Approves this flow and 1 command with it.\nChanging the flow asks again."
    );
}

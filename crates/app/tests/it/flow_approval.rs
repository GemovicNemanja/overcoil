//! A flow's decision page (`spec/design/core-screens.md`, Review; `spec/policy/flows.md`,
//! children approved with the flow) against the fake runtime and approval channel: a flow whose
//! children include one that needs no approval and has none lists it under Steps as approved with
//! the flow, counts it in its footer, and one Touch ID sends a decision that approves it with the
//! flow, pinning the generation the forecast says it gets; a flow with a child that needs its own
//! approval names that child in place of Approve. A flow's dynamic edges are listed under
//! "Decided at run time" and accepted by approving it (`spec/policy/flows.md`, step grants), and
//! a fact its decision records that the page couldn't read is named in place of Approve.
//! A flow changed to add a schedule waits under Needs you exactly while the menu bar icon is
//! badged, from the launch onward.

#[cfg(test)]
pub(crate) mod cases {
    use crate::decision_window::helpers::{
        no_straight_apostrophes, page_of, presence, proposed, refreshed,
    };
    use crate::support::{self, World, shared};

    use std::cell::RefCell;
    use std::rc::Rc;

    use overcoil_app::core::{
        Action, Decision, DecisionBody, DecisionPage, WaitingIcon, WindowAction, strings,
    };
    use overcoil_protocol::decisions::{
        AdmissionForecastResult, ChildApproval, ChildApprovalForecast, FlowForecast, GrantForecast,
    };
    use overcoil_protocol::ops::{
        ApprovalFlow, CommandRunner, ExamplesStatus, Pin, ReviewState, RunPolicy,
    };
    use overcoil_protocol::scheduling::ScheduleState;
    use serde_json::{Map, Value, json};

    pub(crate) const FLOW: &str = "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a01";

    /// The morning clean-up's children: each step's name, its child's ID and title, and whether the
    /// child is approved; `needs_approval` says whether an unapproved one needs approval of its own.
    pub(crate) struct Child {
        pub(crate) step: &'static str,
        pub(crate) id: &'static str,
        pub(crate) name: &'static str,
        pub(crate) title: &'static str,
        pub(crate) approved: bool,
        pub(crate) needs_approval: bool,
    }

    pub(crate) const CHILDREN: [Child; 4] = [
        Child {
            step: "caches",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a11",
            name: "clear-developer-caches",
            title: "Clear developer caches",
            approved: true,
            needs_approval: true,
        },
        Child {
            step: "worktrees",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a12",
            name: "prune-worktrees",
            title: "Prune worktrees",
            approved: false,
            needs_approval: false,
        },
        Child {
            step: "trash",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a13",
            name: "empty-trash",
            title: "Empty the Trash",
            approved: true,
            needs_approval: true,
        },
        Child {
            step: "report",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a14",
            name: "post-cleanup-report",
            title: "Post the clean-up report",
            approved: true,
            needs_approval: true,
        },
    ];

    pub(crate) fn digest(id: &str) -> String {
        id.chars().last().unwrap().to_string().repeat(64)
    }

    fn object(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            _ => Map::new(),
        }
    }

    /// Each step's grant as the runtime derives it for an automatic child: `allow_scoped` with
    /// the step's mixed scope, whose `any_valid` lists the step's dynamic edges.
    fn grant(child: &Child, any_valid: &[&str]) -> Map<String, Value> {
        object(json!({
            "step": child.step, "command_id": child.id, "policy": "allow_scoped", "target": null,
            "scope": {"kind": "mixed", "exact": {}, "any_valid": any_valid}
        }))
    }

    /// A flow for a test: its children, its flow block as `command.graph` reports it, the steps
    /// whose `person` is `offer`, which `step_grants` leaves out, each step's dynamic edges as
    /// its scope's `any_valid` lists them, and the graph's edges.
    pub(crate) struct Shape<'a> {
        pub(crate) name: &'static str,
        pub(crate) title: &'static str,
        pub(crate) children: &'a [Child],
        pub(crate) flow: Value,
        pub(crate) offers: &'a [&'static str],
        pub(crate) any_valid: &'a [(&'static str, &'static [&'static str])],
        pub(crate) edges: Value,
    }

    /// The morning clean-up as a new flow waiting for its one tap, over `children`, with the forecast
    /// the runtime would answer: each child the tap approves with the flow listed at generation 1,
    /// and a grant for every step whose child is approved or approved with the flow.
    pub(crate) fn morning_cleanup(children: &[Child]) -> Rc<RefCell<World>> {
        morning_cleanup_listing(children, 1, None)
    }

    /// The morning clean-up as [`morning_cleanup`] has it, with the forecast listing each child
    /// it approves with the flow at `generation` and with its saved examples at `examples`.
    fn morning_cleanup_listing(
        children: &[Child],
        generation: u64,
        examples: Option<ExamplesStatus>,
    ) -> Rc<RefCell<World>> {
        flow_world(
            &Shape {
                name: "morning-cleanup",
                title: "Morning clean-up",
                children,
                flow: json!({"steps": []}),
                offers: &[],
                any_valid: &[],
                edges: json!([]),
            },
            generation,
            examples,
        )
    }

    /// `shape` as a new flow waiting for its one tap, with the forecast the runtime would answer:
    /// each child the tap approves with the flow listed at `generation` with its saved examples
    /// at `examples`, and a grant for every step but an offer's whose child is approved or
    /// approved with the flow.
    pub(crate) fn flow_world(
        shape: &Shape<'_>,
        generation: u64,
        examples: Option<ExamplesStatus>,
    ) -> Rc<RefCell<World>> {
        let children = shape.children;
        let world = shared();
        // Each child is the example command, approved, under its own name.
        let template = {
            let held = world.borrow();
            (held.commands[0].clone(), held.shows[0].clone())
        };
        proposed(&world);
        {
            let mut held = world.borrow_mut();
            for child in children {
                let (mut entry, mut show) = template.clone();
                for core in [&mut entry.core, &mut show.core] {
                    core.id = Some(child.id.to_owned());
                    core.name = Some(child.name.to_owned());
                    core.executable_digest = Some(digest(child.id));
                    core.schema_digest = Some(digest(child.id));
                    core.needs_approval = Some(child.needs_approval);
                    core.effective_policy = Some(RunPolicy::AllowScoped);
                    if child.approved {
                        core.review_state = Some(ReviewState::Approved);
                    } else {
                        core.review_state = Some(ReviewState::Proposed);
                        core.approval = None;
                    }
                }
                if child.approved {
                    let generation = |core: &mut overcoil_protocol::ops::CommandCore| {
                        if let Some(approval) = core.approval.as_mut() {
                            approval.generation = 3;
                        }
                    };
                    generation(&mut entry.core);
                    generation(&mut show.core);
                }
                if let Some(authored) = entry.authored.as_mut() {
                    authored.title = child.title.to_owned();
                }
                if let Some(authored) = show.authored.as_mut() {
                    authored.title = child.title.to_owned();
                }
                held.commands.push(entry);
                held.shows.push(show);
            }
            let (entry, show) = held.command_mut();
            for core in [&mut entry.core, &mut show.core] {
                core.id = Some(FLOW.to_owned());
                core.name = Some(shape.name.to_owned());
            }
            if let Some(authored) = entry.authored.as_mut() {
                authored.title = shape.title.to_owned();
            }
            if let Some(authored) = show.authored.as_mut() {
                authored.title = shape.title.to_owned();
                authored.runner = CommandRunner::Flow;
            }
            let graph = json!({
                "command": {"id": FLOW, "root": "personal", "name": shape.name,
                            "title": shape.title},
                "full_file_revision": digest(FLOW),
                "executable_digest": digest(FLOW),
                "flow": shape.flow,
                "steps": children.iter().map(|child| json!({
                    "step": child.step, "kind": "call", "scope": null, "child": child.id,
                    "follows": [], "always": false, "detached": false
                })).collect::<Vec<_>>(),
                "children": children.iter().map(|child| json!({
                    "command_id": child.id, "kind": "command", "resolved": true,
                    "name": child.name, "title": child.title, "risk": "low",
                    "review_state": if child.approved { "approved" } else { "proposed" },
                    "agent_routine": false, "pin": null
                })).collect::<Vec<_>>(),
                "edges": shape.edges, "scratch": []
            });
            held.graphs
                .insert(FLOW.to_owned(), serde_json::from_value(graph).unwrap());
            let any_valid = |step: &str| {
                shape
                    .any_valid
                    .iter()
                    .find(|(named, _)| *named == step)
                    .map_or(&[][..], |(_, members)| *members)
            };
            let steps: Vec<GrantForecast> = children
                .iter()
                .filter(|child| !shape.offers.contains(&child.step))
                .map(|child| GrantForecast {
                    step: child.step.to_owned(),
                    command_id: child.id.to_owned(),
                    scope: object(json!({
                        "kind": "mixed", "exact": {}, "any_valid": any_valid(child.step)
                    })),
                    grant: (child.approved || !child.needs_approval)
                        .then(|| grant(child, any_valid(child.step))),
                    exceeds: None,
                })
                .collect();
            let approve_children: Vec<ChildApprovalForecast> = children
                .iter()
                .filter(|child| !child.approved && !child.needs_approval)
                .map(|child| ChildApprovalForecast {
                    command_id: child.id.to_owned(),
                    executable_digest: digest(child.id),
                    schema_digest: digest(child.id),
                    generation,
                    examples,
                })
                .collect();
            held.admission_forecast = Some(Box::new(move |params| {
                Ok(AdmissionForecastResult {
                    command_id: params.command_id.clone(),
                    flow: Some(FlowForecast {
                        steps: steps.clone(),
                        approve_children: approve_children.clone(),
                        verdict: object(json!({
                            "effective_risk": "low",
                            "unattended": {"eligible": true, "reasons": []}
                        })),
                    }),
                    reacknowledgments: Vec::new(),
                })
            }));
        }
        world
    }

    /// The page's steps, each as its child's title and how it runs.
    pub(crate) fn steps(app: &support::Core) -> Vec<(String, String)> {
        let DecisionBody::Review { review } = page_of(app).body else {
            panic!("a review page");
        };
        review
            .steps
            .into_iter()
            .map(|step| (step.child, step.runs))
            .collect()
    }

    /// The morning clean-up's shape: of its four children, three are approved and one, which needs
    /// no approval, has none. Its step reads "approved with this flow", the footer counts it, and one
    /// Touch ID sends one decision that approves it with the flow: the flow's pin of it names the
    /// generation the forecast says its admission records, and `approve_children` names it at the
    /// digests the page read.
    #[test]
    fn a_child_that_needs_no_approval_is_approved_with_its_flow_in_one_touch_id() {
        let world = morning_cleanup(&CHILDREN);
        let mut app = refreshed(&world);
        let page = page_of(&app);
        assert_eq!(page.title, "Morning clean-up");
        assert_eq!(
            steps(&app),
            [
                ("Clear developer caches", strings::STEP_RUNS_AUTOMATICALLY),
                ("Prune worktrees", strings::STEP_APPROVED_WITH_FLOW),
                ("Empty the Trash", strings::STEP_RUNS_AUTOMATICALLY),
                ("Post the clean-up report", strings::STEP_RUNS_AUTOMATICALLY),
            ]
            .map(|(child, runs)| (child.to_owned(), runs.to_owned()))
        );
        assert_eq!(page.footer, strings::approve_flow_with_steps_footer(1));
        assert_eq!(
            page.footer,
            "Approves this flow and 1 step with it.\nChanging the flow asks again."
        );
        assert_eq!(page.refusal, None);
        let decide = page.decide.clone().expect("Approve is offered");
        assert!(decide.touch_id);
        app.dispatch(Action::Decide).unwrap();
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .unwrap();
        let sent = world.borrow().decisions.clone();
        assert_eq!(sent.len(), 1, "one decision, under one assertion");
        let (Decision::Admission(admission), Some(_)) = &sent[0] else {
            panic!("an admission with its assertion: {sent:?}");
        };
        assert_eq!(admission.command_id, FLOW);
        let flow = admission.flow.as_ref().unwrap();
        let pruned = &CHILDREN[1];
        assert_eq!(
            flow.approve_children,
            [ChildApproval {
                command_id: pruned.id.to_owned(),
                executable_digest: digest(pruned.id),
                schema_digest: digest(pruned.id),
            }]
        );
        let pins: Vec<(&str, u64)> = flow
            .children
            .iter()
            .map(|pin| (pin.command_id.as_str(), pin.generation))
            .collect();
        assert_eq!(
            pins,
            [
                (CHILDREN[0].id, 3),
                (CHILDREN[1].id, 1),
                (CHILDREN[2].id, 3),
                (CHILDREN[3].id, 3)
            ]
        );
        assert_eq!(flow.step_grants.len(), 4);
    }

    /// Shows the flow's own page, which waits behind each child that needs approval of its own.
    fn show_flow(app: &mut support::Core) {
        app.dispatch(Action::ShowDecision {
            page: DecisionPage::Command {
                command_id: FLOW.to_owned(),
            },
        })
        .unwrap();
    }

    /// A child that needs approval of its own has no grant in the forecast and isn't approved with
    /// the flow: its step reads "not approved yet", and in place of Approve the page names it by its
    /// title, the first such step's child in written order.
    #[test]
    fn a_child_that_needs_its_own_approval_is_named_in_place_of_approve() {
        let mut children = CHILDREN;
        children[2].approved = false;
        let world = morning_cleanup(&children);
        let mut app = refreshed(&world);
        show_flow(&mut app);
        let page = page_of(&app);
        assert_eq!(steps(&app)[1].1, strings::STEP_APPROVED_WITH_FLOW);
        assert_eq!(steps(&app)[2].1, strings::STEP_NOT_APPROVED);
        assert_eq!(page.decide, None);
        assert_eq!(
            page.refusal.as_deref(),
            Some(
                "\u{201c}Empty the Trash\u{201d} isn\u{2019}t approved yet, so this flow can\u{2019}t be approved until it is"
            )
        );
        assert_eq!(page.footer, strings::approve_flow_with_steps_footer(1));
        support::record_screen("engine-approve-flow-blocked", &app);
    }

    /// A sub-flow is approved on its own page first, never with its parent: the page says the child
    /// it names is a flow.
    #[test]
    fn a_sub_flow_that_isnt_approved_is_named_as_a_flow() {
        let mut children = CHILDREN;
        children[0].approved = false;
        let world = morning_cleanup(&children);
        {
            let mut held = world.borrow_mut();
            let show = held
                .shows
                .iter_mut()
                .find(|show| show.core.id.as_deref() == Some(CHILDREN[0].id))
                .unwrap();
            show.authored.as_mut().unwrap().runner = CommandRunner::Flow;
        }
        let mut app = refreshed(&world);
        show_flow(&mut app);
        assert_eq!(
            page_of(&app).refusal,
            Some(strings::flow_sub_flow_not_approved(
                "Clear developer caches"
            ))
        );
        assert_eq!(
            strings::flow_sub_flow_not_approved("Weekly digest"),
            "\u{201c}Weekly digest\u{201d} is a flow that isn\u{2019}t approved yet, so this flow can\u{2019}t be approved until it is"
        );
    }

    /// The footer counts the steps the tap approves with the flow, and a changed flow's names the
    /// version it approves.
    #[test]
    fn the_footer_counts_the_steps_approved_with_the_flow() {
        assert_eq!(
            strings::approve_flow_with_steps_footer(2),
            "Approves this flow and 2 steps with it.\nChanging the flow asks again."
        );
        assert_eq!(
            strings::approve_version_with_steps_footer(4, 1),
            "Approves version 4 and 1 step with it.\nChanging the flow asks again."
        );
    }

    /// The file `Prune worktrees` was approved with, which its current file no longer is.
    fn pruned_before() -> String {
        "0".repeat(64)
    }

    /// The morning clean-up approved at generation 1 with `Prune worktrees`, which needs no
    /// approval, approved with it; then that child's file changed. The flow's own file is the one
    /// its approval names, but its pin of the child no longer holds, so the runtime reports the
    /// flow `needs_review`, and the forecast lists the child again at its next generation, with
    /// its saved examples at `examples`.
    fn changed_prune(examples: Option<ExamplesStatus>) -> Rc<RefCell<World>> {
        let world = morning_cleanup_listing(&CHILDREN, 2, examples);
        {
            let mut held = world.borrow_mut();
            let approved = held
                .shows
                .iter()
                .find(|show| show.core.id.as_deref() == Some(CHILDREN[0].id))
                .and_then(|show| show.core.approval.clone())
                .unwrap();
            let pruned = CHILDREN[1].id;
            for entry in held
                .commands
                .iter_mut()
                .filter(|entry| entry.core.id.as_deref() == Some(pruned))
            {
                entry.core.review_state = Some(ReviewState::NeedsReview);
                entry.core.approval = Some(overcoil_protocol::ops::Approval {
                    generation: 1,
                    executable_digest: pruned_before(),
                    ..approved.clone()
                });
            }
            for show in held
                .shows
                .iter_mut()
                .filter(|show| show.core.id.as_deref() == Some(pruned))
            {
                show.core.review_state = Some(ReviewState::NeedsReview);
                show.core.approval = Some(overcoil_protocol::ops::Approval {
                    generation: 1,
                    executable_digest: pruned_before(),
                    ..approved.clone()
                });
            }
            let (entry, show) = held.command_mut();
            for core in [&mut entry.core, &mut show.core] {
                core.review_state = Some(ReviewState::NeedsReview);
                core.approval = Some(overcoil_protocol::ops::Approval {
                    generation: 1,
                    executable_digest: core.executable_digest.clone().unwrap(),
                    full_file_revision: core.full_file_revision.clone().unwrap(),
                    flow: Some(ApprovalFlow {
                        step_grants: Vec::new(),
                        verdict: Map::new(),
                    }),
                    ..approved.clone()
                });
            }
            let graph = held.graphs.get_mut(FLOW).unwrap();
            for child in &mut graph.children {
                child.pin = Some(Pin {
                    generation: if child.command_id == pruned { 1 } else { 3 },
                    executable_digest: if child.command_id == pruned {
                        pruned_before()
                    } else {
                        digest(&child.command_id)
                    },
                    holds: child.command_id != pruned,
                });
                if child.command_id == pruned {
                    child.review_state = Some(ReviewState::NeedsReview);
                }
            }
        }
        world
    }

    /// `spec/policy/flows.md`, child revisions: a flow whose child approved with it changed is back
    /// under Needs you, its row reading "A step changed", on the changed page: the line names the
    /// command that changed, What changed names it as a chip, its step reads "approved with this
    /// flow" again, and the footer is a changed flow's, naming the version the tap records. One
    /// Touch ID sends one decision that approves the child with the flow at its new digests,
    /// pinning the generation the forecast gives it.
    #[test]
    fn a_flow_whose_child_changed_is_back_under_needs_you_and_approves_it_again() {
        let world = changed_prune(None);
        let mut app = refreshed(&world);
        let waiting = support::waiting(&app);
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        assert_eq!(
            (waiting[0].title.as_str(), waiting[0].words.as_str()),
            ("Morning clean-up", strings::ITEM_STEP_CHANGED)
        );
        assert_eq!(waiting[0].icon, WaitingIcon::Changed);
        let page = page_of(&app);
        assert_eq!(
            support::words_of(&page.asked),
            format!(
                "{}{}",
                strings::STEP_OF_FLOW_CHANGED,
                strings::SOURCE_SEPARATOR
            )
        );
        let DecisionBody::Changed { changed } = &page.body else {
            panic!("a changed page: {:?}", page.body);
        };
        assert_eq!(
            changed.changes.first().map(|chip| chip.text.as_str()),
            Some("\u{201c}Prune worktrees\u{201d} changed")
        );
        assert!(support::words_of(&changed.line).contains(&strings::until_approved(2)));
        let runs: Vec<(&str, &str)> = changed
            .steps
            .iter()
            .map(|step| (step.child.as_str(), step.runs.as_str()))
            .collect();
        assert_eq!(
            runs[1],
            ("Prune worktrees", strings::STEP_APPROVED_WITH_FLOW)
        );
        assert_eq!(
            page.footer,
            strings::approve_version_with_steps_footer(2, 1)
        );
        assert_eq!(page.refusal, None);
        assert!(page.decide.clone().expect("Approve is offered").touch_id);
        no_straight_apostrophes(&app);
        support::record_screen("engine-approve-flow-step-changed", &app);

        app.dispatch(Action::Decide).unwrap();
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .unwrap();
        let sent = world.borrow().decisions.clone();
        assert_eq!(sent.len(), 1, "one decision, under one assertion");
        let (Decision::Admission(admission), Some(_)) = &sent[0] else {
            panic!("an admission with its assertion: {sent:?}");
        };
        assert_eq!(admission.command_id, FLOW);
        let flow = admission.flow.as_ref().unwrap();
        let pruned = &CHILDREN[1];
        assert_eq!(
            flow.approve_children,
            [ChildApproval {
                command_id: pruned.id.to_owned(),
                executable_digest: digest(pruned.id),
                schema_digest: digest(pruned.id),
            }]
        );
        assert_ne!(digest(pruned.id), pruned_before(), "the child's new file");
        let pinned = flow
            .children
            .iter()
            .find(|pin| pin.command_id == pruned.id)
            .map(|pin| (pin.executable_digest.clone(), pin.generation));
        assert_eq!(pinned, Some((digest(pruned.id), 2)));
    }

    /// The revision of the flow's file its approval covered, before its schedule was added.
    const FLOW_BEFORE: &str =
        "sha256:f10f0000f10f0000f10f0000f10f0000f10f0000f10f0000f10f0000f10f0000";
    /// The revision of `Prune worktrees`'s file its approval with the flow covered.
    const PRUNE_BEFORE: &str =
        "sha256:9e0e0000aaaa0000aaaa0000aaaa0000aaaa0000aaaa0000aaaa0000aaaa0000";

    /// The morning clean-up as [`changed_prune`] has it, whose own file changed too: its new
    /// version adds a weekly schedule. Both files' earlier revisions are kept, so the page can
    /// show what changed in each, and approving the version turns its schedule on.
    fn scheduled_with_changed_prune() -> Rc<RefCell<World>> {
        let world = changed_prune(None);
        {
            let mut held = world.borrow_mut();
            let lines = ["git worktree prune", "git worktree list"];
            let mut approved_flow = support::file_with(&held, &["printf %s \"$WORD\""]);
            approved_flow.full_file_revision = FLOW_BEFORE.to_owned();
            let mut flow = approved_flow.clone();
            flow.content = flow.content.replace(
                "timeout_seconds: 10\n",
                "timeout_seconds: 10\nschedule:\n  - timing: {kind: weekly, days: [monday], times: [\"07:00\"], time_zone: Europe/Belgrade}\n",
            );
            flow.size = flow.content.len() as u64;
            let mut approved_prune = support::file_with(&held, &lines[..1]);
            approved_prune.full_file_revision = PRUNE_BEFORE.to_owned();
            let prune = support::file_with(&held, &lines);
            held.sources.insert(FLOW.to_owned(), flow);
            held.revision_sources
                .insert(FLOW_BEFORE.to_owned(), approved_flow);
            held.sources.insert(CHILDREN[1].id.to_owned(), prune);
            held.revision_sources
                .insert(PRUNE_BEFORE.to_owned(), approved_prune);
            let (entry, show) = held.command_mut();
            for core in [&mut entry.core, &mut show.core] {
                core.executable_digest = Some("2".repeat(64));
                if let Some(approval) = core.approval.as_mut() {
                    approval.full_file_revision = FLOW_BEFORE.to_owned();
                    approval.executable_digest = "1".repeat(64);
                }
            }
            let all = &mut *held;
            for core in all
                .commands
                .iter_mut()
                .map(|entry| &mut entry.core)
                .chain(all.shows.iter_mut().map(|show| &mut show.core))
                .filter(|core| core.id.as_deref() == Some(CHILDREN[1].id))
            {
                if let Some(approval) = core.approval.as_mut() {
                    approval.full_file_revision = PRUNE_BEFORE.to_owned();
                }
            }
            let mut schedule = held.schedules[0].clone();
            schedule.command_id = FLOW.to_owned();
            schedule.state = ScheduleState::Enabled;
            schedule.enabled = true;
            held.schedules.clear();
            held.file_schedules.insert(FLOW.to_owned(), vec![schedule]);
        }
        world
    }

    /// The owner's weekly triage: a flow approved with a child that needs no approval, whose
    /// new version adds a schedule after that child's file changed too. The flow's page names
    /// the flow's own change and the child's, shows the child's diff in a panel headed "Also
    /// approves" with the tag "changed", and its step reads "approved with this flow". One
    /// Touch ID approves the flow and the child together through `approve_children`, pinning the
    /// child's next generation, and the schedule the version holds is turned on. A decision
    /// that left the child out would be refused, as the runtime refuses it.
    #[test]
    fn a_new_version_with_a_changed_child_shows_it_and_approves_both_in_one_touch_id() {
        let world = scheduled_with_changed_prune();
        let mut app = refreshed(&world);
        let page = page_of(&app);
        let DecisionBody::Changed { changed } = &page.body else {
            panic!("a changed page: {:?}", page.body);
        };
        let chips: Vec<&str> = changed
            .changes
            .iter()
            .map(|chip| chip.text.as_str())
            .collect();
        assert!(chips.contains(&strings::SCHEDULE_ADDED), "{chips:?}");
        assert_eq!(
            chips.last().copied(),
            Some("\u{201c}Prune worktrees\u{201d} changed")
        );
        assert_eq!(changed.children.len(), 1, "{:?}", changed.children);
        let child = &changed.children[0];
        assert_eq!(child.command_id, CHILDREN[1].id);
        assert_eq!(child.label, "Also approves \u{201c}Prune worktrees\u{201d}");
        assert_eq!(child.tag, strings::CHILD_CHANGED_TAG);
        let added: Vec<&str> = child
            .diff
            .iter()
            .filter(|line| line.mark == overcoil_app::core::LineMark::Added)
            .map(|line| line.text.as_str())
            .collect();
        assert_eq!(added, ["git worktree list"]);
        assert_eq!(steps_of(changed)[1].1, strings::STEP_APPROVED_WITH_FLOW);
        assert_eq!(
            page.footer,
            strings::approve_version_with_steps_footer(2, 1)
        );
        assert_eq!(page.refusal, None);
        no_straight_apostrophes(&app);
        support::record_screen("engine-approve-flow-and-changed-step", &app);

        app.dispatch(Action::Decide).unwrap();
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .unwrap();
        let sent = world.borrow().decisions.clone();
        assert_eq!(sent.len(), 1, "one decision, under one assertion");
        let (Decision::Admission(admission), Some(_)) = &sent[0] else {
            panic!("an admission with its assertion: {sent:?}");
        };
        let flow = admission.flow.as_ref().unwrap();
        let pruned = &CHILDREN[1];
        assert_eq!(
            flow.approve_children,
            [ChildApproval {
                command_id: pruned.id.to_owned(),
                executable_digest: digest(pruned.id),
                schema_digest: digest(pruned.id),
            }]
        );
        let pinned = flow
            .children
            .iter()
            .find(|pin| pin.command_id == pruned.id)
            .map(|pin| pin.generation);
        assert_eq!(pinned, Some(2));
        app.dispatch(Action::Refresh).unwrap();
        let row = app.state().menu.clone().unwrap().schedules;
        assert_eq!(row.detail, strings::engine_menu_schedules(1, 0));

        // The same decision without the child is the refusal the person saw.
        let world = scheduled_with_changed_prune();
        let mut without = admission.clone();
        without.flow.as_mut().unwrap().approve_children.clear();
        assert_eq!(
            world
                .borrow()
                .schedule_refusal(&without)
                .map(|error| error.details["reason"].clone()),
            Some(json!("flow_not_unattended"))
        );
    }

    /// The weekly triage's steps: `pick` waits for the person to choose the issues.
    const TRIAGE: [Child; 3] = [
        Child {
            step: "fetch",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a51",
            name: "fetch-issues",
            title: "Fetch the week\u{2019}s issues",
            approved: true,
            needs_approval: true,
        },
        Child {
            step: "pick",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a52",
            name: "pick-issues",
            title: "Pick the issues",
            approved: true,
            needs_approval: true,
        },
        Child {
            step: "fix",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a53",
            name: "fix-issues",
            title: "Fix the picked issues",
            approved: true,
            needs_approval: true,
        },
    ];

    /// The weekly triage approved at version 1, whose version 2 adds a weekly schedule while its
    /// `pick` step waits for the person: the page the canvas's refused schedule draws.
    pub(crate) fn triage_waiting_for_a_person() -> Rc<RefCell<World>> {
        let world = flow_world(
            &Shape {
                name: "observability-weekly",
                title: "Weekly observability triage",
                children: &TRIAGE,
                flow: json!({"steps": []}),
                offers: &[],
                any_valid: &[],
                edges: json!([]),
            },
            1,
            None,
        );
        {
            let mut held = world.borrow_mut();
            let approved = held
                .shows
                .iter()
                .find(|show| show.core.id.as_deref() == Some(TRIAGE[0].id))
                .and_then(|show| show.core.approval.clone())
                .unwrap();
            let mut approved_flow = support::file_with(&held, &["printf %s \"$WORD\""]);
            approved_flow.full_file_revision = FLOW_BEFORE.to_owned();
            let mut flow = approved_flow.clone();
            flow.content = flow.content.replace(
                "timeout_seconds: 10\n",
                "timeout_seconds: 10\nschedule:\n  - timing: {kind: weekly, days: [monday], times: [\"07:00\"], time_zone: Europe/Belgrade}\n",
            );
            flow.size = flow.content.len() as u64;
            held.sources.insert(FLOW.to_owned(), flow);
            held.revision_sources
                .insert(FLOW_BEFORE.to_owned(), approved_flow);
            let (entry, show) = held.command_mut();
            for core in [&mut entry.core, &mut show.core] {
                core.review_state = Some(ReviewState::NeedsReview);
                core.executable_digest = Some("2".repeat(64));
                core.approval = Some(overcoil_protocol::ops::Approval {
                    generation: 1,
                    executable_digest: "1".repeat(64),
                    full_file_revision: FLOW_BEFORE.to_owned(),
                    flow: Some(ApprovalFlow {
                        step_grants: Vec::new(),
                        verdict: Map::new(),
                    }),
                    ..approved.clone()
                });
            }
        }
        world
    }

    /// The steps of a changed page, each as its child's title and how it runs.
    fn steps_of(changed: &overcoil_app::core::ChangedPageView) -> Vec<(String, String)> {
        changed
            .steps
            .iter()
            .map(|step| (step.child.clone(), step.runs.clone()))
            .collect()
    }

    /// `spec/policy/decisions.md`, `admission.forecast`: a child the forecast lists with the flow
    /// whose saved examples failed on its file blocks the flow before the person presses
    /// anything. Its step reads "not approved yet", the page names it in place of Approve, and
    /// nothing is sent.
    #[test]
    fn a_child_whose_examples_failed_is_named_before_approve() {
        let world = morning_cleanup_listing(&CHILDREN, 1, Some(ExamplesStatus::Failed));
        let mut app = refreshed(&world);
        let page = page_of(&app);
        assert_eq!(steps(&app)[1].1, strings::STEP_NOT_APPROVED);
        assert_eq!(page.decide, None);
        assert_eq!(
            page.refusal.as_deref(),
            Some(
                "\u{201c}Prune worktrees\u{201d} failed its saved examples, so this flow can\u{2019}t be approved until they pass"
            )
        );
        let _ = app.dispatch(Action::Decide);
        assert!(world.borrow().decisions.is_empty(), "nothing is sent");
        no_straight_apostrophes(&app);

        // Passed or unverified examples block nothing.
        for status in [ExamplesStatus::Passed, ExamplesStatus::Unverified] {
            let world = morning_cleanup_listing(&CHILDREN, 1, Some(status));
            let app = refreshed(&world);
            assert_eq!(steps(&app)[1].1, strings::STEP_APPROVED_WITH_FLOW);
            assert_eq!(page_of(&app).refusal, None);
        }
    }

    /// Gives the morning clean-up one schedule, the only one listed, in `state`, as
    /// `schedule.list` reports it.
    fn schedule_flow(world: &Rc<RefCell<World>>, state: ScheduleState) {
        let mut held = world.borrow_mut();
        let mut schedule = held.schedules[0].clone();
        schedule.command_id = FLOW.to_owned();
        schedule.state = state;
        schedule.enabled = state == ScheduleState::Enabled;
        held.schedules = vec![schedule];
    }

    /// `spec/scheduling/schedules.md`, flows: a flow back to review because a child it runs changed
    /// has its schedule under review, which the runtime lists as `needs_review`. The menu's
    /// Schedules row never counts it as active or paused, and the Commands
    /// window says the flow waits for approval, naming the version its tap records, where an
    /// approved flow's schedule is on.
    #[test]
    fn a_flows_schedule_held_for_a_changed_step_isnt_on() {
        let world = morning_cleanup(&CHILDREN);
        schedule_flow(&world, ScheduleState::Enabled);
        let app = refreshed(&world);
        let row = app.state().menu.clone().unwrap().schedules;
        assert_eq!(row.label, strings::ENGINE_MENU_SCHEDULES);
        assert_eq!(row.detail, strings::engine_menu_schedules(1, 0));

        let world = changed_prune(None);
        schedule_flow(&world, ScheduleState::NeedsReview);
        let mut app = refreshed(&world);
        assert_eq!(
            app.state().menu.clone().unwrap().schedules.detail,
            None,
            "a schedule under review is neither active nor paused"
        );
        app.dispatch(Action::from(WindowAction::OpenCommandsWindow))
            .unwrap();
        let window = app.state().commands_window.clone().unwrap();
        let flow = window
            .folders
            .iter()
            .flat_map(|folder| &folder.rows)
            .find(|row| row.command_id == FLOW)
            .expect("the flow's row");
        assert_eq!(flow.line, strings::commands_window_waiting(2));
        assert!(flow.attention);
        no_straight_apostrophes(&app);
    }

    /// The owner's morning clean-up: `scan` reads the flow's inputs, `caches` and `worktrees`
    /// take what it found when it found something, and `scratchpads`, a destructive child, is
    /// offered to the person. `Remove clean, merged worktrees` needs no approval and is approved
    /// with the flow.
    const MORNING: [Child; 4] = [
        Child {
            step: "scan",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a31",
            name: "cleanup-scan",
            title: "Find what the morning cleanup can clear",
            approved: true,
            needs_approval: true,
        },
        Child {
            step: "caches",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a32",
            name: "cleanup-caches",
            title: "Clear developer caches",
            approved: true,
            needs_approval: true,
        },
        Child {
            step: "worktrees",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a33",
            name: "prune-worktrees",
            title: "Remove clean, merged worktrees",
            approved: false,
            needs_approval: false,
        },
        Child {
            step: "scratchpads",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a34",
            name: "remove-scratchpads",
            title: "Remove stale Claude scratchpads",
            approved: true,
            needs_approval: true,
        },
    ];

    fn morning_shape() -> Shape<'static> {
        let command = |child: &Child| json!({"id": child.id, "name": child.name});
        Shape {
            name: "morning-cleanup",
            title: "Morning cleanup",
            children: &MORNING,
            flow: json!({"steps": [
                {"id": "scan", "command": command(&MORNING[0]), "inputs": {
                    "min_age_days": {"input": "min_age_days"},
                    "min_cache_gb": {"input": "min_cache_gb"}}},
                {"id": "caches", "command": command(&MORNING[1]), "needs": ["scan"],
                 "on_failure": "continue",
                 "when": {"step": "scan",
                          "assert": {"check": "count", "min": 1, "path": "/clearable_kinds"}},
                 "inputs": {
                    "dry_run": {"input": "dry_run"},
                    "go_trim_hours": {"input": "go_trim_hours"},
                    "kinds": {"from": "scan", "output": "/clearable_kinds"}}},
                {"id": "worktrees", "command": command(&MORNING[2]), "needs": ["scan"],
                 "on_failure": "continue",
                 "when": {"step": "scan",
                          "assert": {"check": "count", "min": 1, "path": "/removable_worktrees"}},
                 "inputs": {
                    "dry_run": {"input": "dry_run"},
                    "min_age_days": {"input": "min_age_days"},
                    "paths": {"from": "scan", "output": "/removable_worktrees"}}},
                {"id": "scratchpads", "command": command(&MORNING[3]), "needs": ["scan"],
                 "person": "offer", "offer_seconds": 43200,
                 "when": {"step": "scan",
                          "assert": {"check": "count", "min": 1, "path": "/stale_scratchpads"}},
                 "inputs": {
                    "count": {"from": "scan", "output": "/stale_scratchpad_count"},
                    "dry_run": {"input": "dry_run"},
                    "paths": {"from": "scan", "output": "/stale_scratchpads"}}}
            ]}),
            offers: &["scratchpads"],
            any_valid: &[
                ("scan", &["min_age_days", "min_cache_gb"]),
                ("caches", &["dry_run", "go_trim_hours", "kinds"]),
                ("worktrees", &["dry_run", "min_age_days", "paths"]),
            ],
            edges: json!([
                {"agent_fed": false, "field": "/steps/1/when", "from": "scan", "to": "caches",
                 "via": "condition"},
                {"agent_fed": false, "field": "/steps/1/inputs/kinds", "from": "scan",
                 "to": "caches", "via": "binding"},
                {"agent_fed": false, "field": "/steps/2/inputs/paths", "from": "scan",
                 "to": "worktrees", "via": "binding"}
            ]),
        }
    }

    /// The owner's weekly observability triage: `days` lists the week, `langfuse` fans out over
    /// its days, `posthog` and `aggregate` read it, and `analyze`, an agent routine, reads the
    /// aggregate's deliverable. The two commands proposed need no approval and are approved with
    /// the flow.
    const WEEKLY: [Child; 5] = [
        Child {
            step: "days",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a41",
            name: "obs-days",
            title: "List the last seven local dates",
            approved: false,
            needs_approval: false,
        },
        Child {
            step: "langfuse",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a42",
            name: "langfuse-fetch-day",
            title: "Fetch one day of Langfuse observations",
            approved: true,
            needs_approval: true,
        },
        Child {
            step: "posthog",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a43",
            name: "posthog-exceptions",
            title: "Fetch a week of PostHog exceptions",
            approved: true,
            needs_approval: true,
        },
        Child {
            step: "aggregate",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a44",
            name: "obs-aggregate",
            title: "Reduce a week of observability data",
            approved: false,
            needs_approval: false,
        },
        Child {
            step: "analyze",
            id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a45",
            name: "obs-analyze",
            title: "Pick the week\u{2019}s observability issues",
            approved: true,
            needs_approval: true,
        },
    ];

    fn weekly_shape(agent_fed_posthog: bool) -> Shape<'static> {
        let command = |child: &Child| json!({"id": child.id, "name": child.name});
        Shape {
            name: "observability-weekly",
            title: "Weekly observability triage",
            children: &WEEKLY,
            flow: json!({"steps": [
                {"id": "days", "command": command(&WEEKLY[0]),
                 "inputs": {"days": {"input": "days"}}},
                {"id": "langfuse", "command": command(&WEEKLY[1]), "needs": ["days"],
                 "on_failure": "continue",
                 "for_each": {"as": "day", "max_items": 14, "max_parallel": 2,
                              "over": {"from": "days", "output": "/days"}},
                 "inputs": {
                    "date": {"each": "day", "path": "/date"},
                    "from": {"each": "day", "path": "/from"},
                    "to": {"each": "day", "path": "/to"}}},
                {"id": "posthog", "command": command(&WEEKLY[2]), "needs": ["days"],
                 "on_failure": "continue",
                 "inputs": {
                    "from": {"from": "days", "output": "/from"},
                    "to": {"from": "days", "output": "/to"}}},
                {"id": "aggregate", "command": command(&WEEKLY[3]),
                 "needs": ["langfuse", "posthog"],
                 "inputs": {"dates": {"from": "days", "output": "/dates"}}},
                {"id": "analyze", "command": command(&WEEKLY[4]), "needs": ["aggregate"],
                 "when": {"step": "aggregate", "task": ["complete", "incomplete"]},
                 "inputs": {
                    "aggregate": {"from": "aggregate", "deliverable": "aggregate"},
                    "budget_usd": {"input": "budget_usd"}}}
            ]}),
            offers: &[],
            any_valid: &[
                ("days", &["days"]),
                ("langfuse", &["date", "from", "to"]),
                ("posthog", &["from", "to"]),
                ("aggregate", &["dates"]),
                ("analyze", &["aggregate", "budget_usd"]),
            ],
            edges: json!([
                {"agent_fed": false, "field": "/steps/1/for_each/over", "from": "days",
                 "to": "langfuse", "via": "for_each"},
                {"agent_fed": agent_fed_posthog, "field": "/steps/2/inputs/from", "from": "days",
                 "to": "posthog", "via": "binding"},
                {"agent_fed": false, "field": "/steps/2/inputs/to", "from": "days",
                 "to": "posthog", "via": "binding"},
                {"agent_fed": false, "field": "/steps/3/inputs/dates", "from": "days",
                 "to": "aggregate", "via": "binding"},
                {"agent_fed": false, "field": "/steps/4/when", "from": "aggregate",
                 "to": "analyze", "via": "condition"},
                {"agent_fed": false, "field": "/steps/4/inputs/aggregate", "from": "aggregate",
                 "to": "analyze", "via": "binding"},
                {"agent_fed": true, "field": "/outputs/issues", "from": "analyze", "to": null,
                 "via": "output"}
            ]),
        }
    }

    /// The page's dynamic edges, each as its text and its note.
    fn edges(app: &support::Core) -> Vec<(String, Option<String>)> {
        let DecisionBody::Review { review } = page_of(app).body else {
            panic!("a review page");
        };
        assert_eq!(review.edges_label, strings::FLOW_EDGES);
        review
            .edges
            .into_iter()
            .map(|edge| (edge.text, edge.note))
            .collect()
    }

    /// Every `step.input` the sent decision's step grants list in their scopes' `any_valid`, in
    /// order: the dynamic edges its one Touch ID covers.
    fn accepted(world: &Rc<RefCell<World>>) -> Vec<String> {
        let sent = world.borrow().decisions.clone();
        assert_eq!(sent.len(), 1, "one decision, under one assertion: {sent:?}");
        let (Decision::Admission(admission), Some(_)) = &sent[0] else {
            panic!("an admission with its assertion: {sent:?}");
        };
        assert_eq!(admission.command_id, FLOW);
        let flow = admission.flow.as_ref().unwrap();
        flow.step_grants
            .iter()
            .flat_map(|grant| {
                let step = grant["step"].as_str().unwrap().to_owned();
                grant["scope"]["any_valid"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(move |input| format!("{step}.{}", input.as_str().unwrap()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Presses Approve and answers its Touch ID.
    fn approve(app: &mut support::Core) {
        app.dispatch(Action::Decide).unwrap();
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(app),
        })
        .unwrap();
    }

    /// `spec/policy/flows.md`, step grants: every input a step binds from a flow input or an
    /// earlier step's output is a dynamic edge, which the decision window lists and the person
    /// accepts by approving the flow. The morning clean-up, whose steps take what `scan` found
    /// under a `when` and whose last step is an offer with no grant, lists each edge of its
    /// three grants under "Decided at run time", offers Approve, and one Touch ID sends one
    /// decision whose grants carry exactly the edges listed.
    #[test]
    fn a_flow_with_dynamic_edges_lists_them_and_approves_in_one_touch_id() {
        let world = flow_world(&morning_shape(), 1, None);
        let mut app = refreshed(&world);
        let page = page_of(&app);
        assert_eq!(page.title, "Morning cleanup");
        assert_eq!(page.refusal, None, "nothing stands in place of Approve");
        assert!(page.decide.clone().expect("Approve is offered").touch_id);
        assert_eq!(page.footer, strings::approve_flow_with_steps_footer(1));
        let listed = edges(&app);
        let expected = [
            "scan.min_age_days \u{2190} min_age_days",
            "scan.min_cache_gb \u{2190} min_cache_gb",
            "caches.dry_run \u{2190} dry_run",
            "caches.go_trim_hours \u{2190} go_trim_hours",
            "caches.kinds \u{2190} scan /clearable_kinds",
            "worktrees.dry_run \u{2190} dry_run",
            "worktrees.min_age_days \u{2190} min_age_days",
            "worktrees.paths \u{2190} scan /removable_worktrees",
        ];
        assert_eq!(
            listed,
            expected.map(|text| (text.to_owned(), None)).to_vec()
        );
        no_straight_apostrophes(&app);
        support::record_screen("engine-approve-flow-edges", &app);

        approve(&mut app);
        let keys: Vec<String> = expected
            .iter()
            .map(|text| text.split(' ').next().unwrap().to_owned())
            .collect();
        assert_eq!(accepted(&world), keys, "the grants carry every edge listed");
        let sent = world.borrow().decisions.clone();
        let Decision::Admission(admission) = &sent[0].0 else {
            unreachable!()
        };
        let steps: Vec<&str> = admission
            .flow
            .as_ref()
            .unwrap()
            .step_grants
            .iter()
            .map(|grant| grant["step"].as_str().unwrap())
            .collect();
        assert_eq!(
            steps,
            ["scan", "caches", "worktrees"],
            "the offer has no grant"
        );
    }

    /// The weekly observability triage fans `langfuse` out over the days `days` lists: each
    /// input an item fills reads as the step and output its list comes from, the agent
    /// routine's input from the aggregate's deliverable is listed too, and one Touch ID approves
    /// the flow with its two children that need no approval.
    #[test]
    fn a_fan_out_over_an_earlier_steps_output_lists_its_items_and_approves() {
        let world = flow_world(&weekly_shape(false), 1, None);
        let mut app = refreshed(&world);
        let page = page_of(&app);
        assert_eq!(page.refusal, None, "nothing stands in place of Approve");
        assert!(page.decide.clone().expect("Approve is offered").touch_id);
        assert_eq!(page.footer, strings::approve_flow_with_steps_footer(2));
        let expected = [
            "days.days \u{2190} days",
            "langfuse.date \u{2190} days /days",
            "langfuse.from \u{2190} days /days",
            "langfuse.to \u{2190} days /days",
            "posthog.from \u{2190} days /from",
            "posthog.to \u{2190} days /to",
            "aggregate.dates \u{2190} days /dates",
            "analyze.aggregate \u{2190} aggregate aggregate",
            "analyze.budget_usd \u{2190} budget_usd",
        ];
        assert_eq!(
            edges(&app),
            expected.map(|text| (text.to_owned(), None)).to_vec()
        );
        no_straight_apostrophes(&app);

        approve(&mut app);
        let keys: Vec<String> = expected
            .iter()
            .map(|text| text.split(' ').next().unwrap().to_owned())
            .collect();
        assert_eq!(accepted(&world), keys, "the grants carry every edge listed");
        let sent = world.borrow().decisions.clone();
        let Decision::Admission(admission) = &sent[0].0 else {
            unreachable!()
        };
        let approved: Vec<&str> = admission
            .flow
            .as_ref()
            .unwrap()
            .approve_children
            .iter()
            .map(|child| child.command_id.as_str())
            .collect();
        assert_eq!(approved, [WEEKLY[0].id, WEEKLY[3].id]);
    }

    /// An edge an agent's output decides, as `command.graph` marks it, says so beside it; the
    /// others say nothing more.
    #[test]
    fn an_edge_an_agent_decides_says_so() {
        let world = flow_world(&weekly_shape(true), 1, None);
        let app = refreshed(&world);
        let notes: Vec<(String, Option<String>)> = edges(&app)
            .into_iter()
            .filter(|(_, note)| note.is_some())
            .collect();
        assert_eq!(
            notes,
            [(
                "posthog.from \u{2190} days /from".to_owned(),
                Some(strings::EDGE_FROM_AGENT.to_owned())
            )]
        );
    }

    /// A flow with no dynamic edge lists none, and its panel is left out.
    #[test]
    fn a_flow_with_no_dynamic_edge_lists_none() {
        let world = morning_cleanup(&CHILDREN);
        let app = refreshed(&world);
        assert_eq!(edges(&app), []);
    }

    /// Each fact a flow's decision records that the page couldn't read is named in place of
    /// Approve, never the generic sentence: its steps, the forecast of its grants, or a step's
    /// grant, by the step's child's title. Nothing is sent.
    #[test]
    fn what_a_flows_decision_lacks_is_named_in_place_of_approve() {
        // The runtime serves no forecast.
        let world = flow_world(&morning_shape(), 1, None);
        world.borrow_mut().admission_forecast = None;
        let app = refreshed(&world);
        let page = page_of(&app);
        assert_eq!(page.decide, None);
        assert_eq!(page.refusal.as_deref(), Some(strings::FLOW_FORECAST_UNREAD));

        // The forecast derives no grant for an approved child's step.
        let world = flow_world(&morning_shape(), 1, None);
        {
            let mut held = world.borrow_mut();
            let answer = held.admission_forecast.take().unwrap();
            held.admission_forecast = Some(Box::new(move |params| {
                let mut result = answer(params)?;
                result.flow.as_mut().unwrap().steps[1].grant = None;
                Ok(result)
            }));
        }
        let mut app = refreshed(&world);
        let page = page_of(&app);
        assert_eq!(page.decide, None);
        assert_eq!(
            page.refusal.as_deref(),
            Some(
                "Overcoil couldn\u{2019}t tell how \u{201c}Clear developer caches\u{201d} would run in this flow, so nothing was asked"
            )
        );
        let _ = app.dispatch(Action::Decide);
        assert!(world.borrow().decisions.is_empty(), "nothing is sent");
        no_straight_apostrophes(&app);

        // The runtime answers no graph for the flow.
        let world = flow_world(&morning_shape(), 1, None);
        world.borrow_mut().graphs.clear();
        let app = refreshed(&world);
        let page = page_of(&app);
        assert_eq!(page.decide, None);
        assert_eq!(page.refusal.as_deref(), Some(strings::FLOW_STEPS_UNREAD));
        no_straight_apostrophes(&app);
        for sentence in [strings::FLOW_FORECAST_UNREAD, strings::FLOW_STEPS_UNREAD] {
            assert_ne!(sentence, strings::DECISION_INCOMPLETE);
        }
    }

    /// The weekly observability triage approved at version 1, and then changed by its agent to
    /// add a schedule, which the runtime reports as `needs_review`.
    fn weekly_with_a_schedule_added() -> Rc<RefCell<World>> {
        use overcoil_protocol::ops::Approval;
        use support::{APPROVED, file_with};
        let world = flow_world(&weekly_shape(false), 2, None);
        {
            let mut held = world.borrow_mut();
            let mut approved = file_with(&held, &["obs-weekly"]);
            approved.full_file_revision = APPROVED.to_owned();
            let mut current = approved.clone();
            current.content = current.content.replacen(
                "timeout_seconds: 10\n",
                "timeout_seconds: 10\nschedule:\n  - timing: {kind: weekly, days: [monday], times: [\"08:00\"], time_zone: Europe/Belgrade}\n",
                1,
            );
            current.size = current.content.len() as u64;
            current.full_file_revision = digest(FLOW);
            held.sources.insert(FLOW.to_owned(), current);
            held.revision_sources.insert(APPROVED.to_owned(), approved);
            held.set_review_state(ReviewState::NeedsReview);
            let (entry, show) = held.command_mut();
            for core in [&mut entry.core, &mut show.core] {
                core.needs_approval = Some(true);
                core.approval = Some(Approval {
                    generation: 1,
                    recorded_at: "2026-12-08T09:00:00.000Z".to_owned(),
                    full_file_revision: APPROVED.to_owned(),
                    executable_digest: digest(FLOW),
                    scope: None,
                    target: None,
                    secret_grants: Vec::new(),
                    profiles: Vec::new(),
                    examples: None,
                    flow: Some(ApprovalFlow {
                        step_grants: Vec::new(),
                        verdict: Map::new(),
                    }),
                });
            }
        }
        world
    }

    /// The menu bar icon's badge and the menu's Needs you come from one snapshot: whenever the
    /// icon says something waits, the menu lists it, and the other way round.
    fn badge_matches_needs_you(app: &support::Core, moment: &str) -> bool {
        let state = app.state();
        let Some(menu) = state.menu.as_ref() else {
            return false;
        };
        assert_eq!(
            menu.icon.needs_you,
            !menu.needs_you.is_empty(),
            "{moment}: the badge shows exactly while Needs you lists a page"
        );
        assert_eq!(
            menu.needs_you_label.is_some(),
            !menu.needs_you.is_empty(),
            "{moment}: Needs you is labelled exactly while it lists a page"
        );
        menu.icon.needs_you
    }

    /// The owner's weekly observability triage, changed by its agent to add a schedule, waits
    /// from the launch onward: the app's start, its first reads on the timer and a read the
    /// person asks for each leave a snapshot whose icon badge and Needs you agree, and once the
    /// runtime was read both show the flow, its row opening the changed page, which names the
    /// schedule added.
    #[test]
    fn a_flow_whose_new_version_adds_a_schedule_is_under_needs_you_while_the_icon_badges() {
        let world = weekly_with_a_schedule_added();
        let mut app = support::core(&world);
        badge_matches_needs_you(&app, "before the launch");
        app.dispatch(Action::Launched { at_login: false }).unwrap();
        assert!(badge_matches_needs_you(&app, "after the launch"));
        for tick in 0..3 {
            app.dispatch(Action::RefreshPending).unwrap();
            assert!(badge_matches_needs_you(
                &app,
                &format!("after the timer's read {tick}")
            ));
        }
        app.dispatch(Action::Refresh).unwrap();
        assert!(badge_matches_needs_you(
            &app,
            "after a read the person asked for"
        ));

        let waiting = support::waiting(&app);
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        assert_eq!(waiting[0].title, "Weekly observability triage");
        assert_eq!(waiting[0].icon, WaitingIcon::Changed);
        app.dispatch(waiting[0].open.clone()).unwrap();
        assert!(badge_matches_needs_you(&app, "with the page open"));
        let DecisionBody::Changed { changed } = &page_of(&app).body else {
            panic!("a changed page: {:?}", page_of(&app).body);
        };
        assert!(
            changed
                .changes
                .iter()
                .any(|chip| chip.text == strings::SCHEDULE_ADDED),
            "{:?}",
            changed.changes
        );
        app.dispatch(Action::CloseDecisions).unwrap();
        assert!(badge_matches_needs_you(&app, "with the window closed"));
    }

    /// A launch that finds the runtime not answering yet, as when the helper is still starting
    /// after the person quit and reopened Overcoil, puts the menu in the menu bar with no
    /// sections, the icon unbadged; the timer's next read finds the changed flow and both the
    /// badge and Needs you show it. The menu's panel was first laid out without Needs you, so the
    /// shell must give the section its height when it arrives (`EngineMenuStack`).
    #[test]
    fn a_launch_before_the_runtime_answers_badges_and_lists_the_flow_together_once_it_does() {
        let world = weekly_with_a_schedule_added();
        world.borrow_mut().transport_down = true;
        let mut app = support::core(&world);
        assert!(app.dispatch(Action::Launched { at_login: false }).is_err());
        assert!(!badge_matches_needs_you(&app, "while the runtime is away"));
        assert!(
            app.state().menu.is_some(),
            "the icon is in the menu bar already"
        );
        world.borrow_mut().transport_down = false;
        app.dispatch(Action::RefreshPending).unwrap();
        assert!(badge_matches_needs_you(&app, "once the runtime answers"));
        let waiting = support::waiting(&app);
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        assert_eq!(waiting[0].title, "Weekly observability triage");
    }
}

//! The order of what waits (`spec/design/core-screens.md`, the menu's Needs you and the decision
//! window) against the fake runtime: a page that blocks another comes before it, transitively, and
//! pages that block nothing keep their order, oldest first. A command a waiting flow names blocks
//! the flow, which can't be approved until it is (`spec/policy/flows.md`, children approved with
//! the flow), and a secret name nothing is saved under blocks every waiting command that uses it,
//! since it is asked for before the version's tap (`spec/policy/approval.md`, saved secrets). The
//! menu's rows, the window's pager and the page it moves on to after a decision all follow the one
//! order.

// Helpers in a cfg(test) module, so clippy reads them as test code (ENGINEERING.md §5).
#[cfg(test)]
mod cases {
    use crate::decision_window::helpers::{page_of, presence, refreshed, window};
    use crate::support::{self, World, shared};

    use std::cell::RefCell;
    use std::rc::Rc;

    use overcoil_app::core::{Action, DecisionPage};
    use overcoil_protocol::ops::{AuthoredEnv, CommandRunner, EnvKind, ReviewState};
    use serde_json::json;

    /// A command of the test's world: its ID, its title and when its current revision was observed.
    struct Waiting {
        id: &'static str,
        title: &'static str,
        at: &'static str,
    }

    const LATE_FLOW: Waiting = Waiting {
        id: "5b0e1d2c-0000-4000-8000-000000000001",
        title: "Morning clean-up",
        at: "2026-12-01T08:00:00.000Z",
    };
    const SUB_FLOW: Waiting = Waiting {
        id: "5b0e1d2c-0000-4000-8000-000000000002",
        title: "Clean-up scan",
        at: "2026-12-01T08:10:00.000Z",
    };
    const CACHES: Waiting = Waiting {
        id: "5b0e1d2c-0000-4000-8000-000000000003",
        title: "Clear caches",
        at: "2026-12-01T08:20:00.000Z",
    };
    const WORKTREES: Waiting = Waiting {
        id: "5b0e1d2c-0000-4000-8000-000000000004",
        title: "Prune worktrees",
        at: "2026-12-01T08:30:00.000Z",
    };
    const DIGEST: Waiting = Waiting {
        id: "5b0e1d2c-0000-4000-8000-000000000005",
        title: "Weekly digest",
        at: "2026-12-01T07:00:00.000Z",
    };
    const REPORT: Waiting = Waiting {
        id: "5b0e1d2c-0000-4000-8000-000000000006",
        title: "Post the report",
        at: "2026-12-01T08:15:00.000Z",
    };

    /// A world from the examples whose example command is approved, so only what a test adds waits.
    fn world() -> Rc<RefCell<World>> {
        let world = shared();
        world.borrow_mut().set_review_state(ReviewState::Approved);
        world
    }

    /// Adds `command` to the library as a new version waiting for its one tap: the example command
    /// under its own ID and title, observed at its instant, a flow when `flow` says so.
    fn add(world: &Rc<RefCell<World>>, command: &Waiting, flow: bool) {
        let mut held = world.borrow_mut();
        let (mut entry, mut show) = (held.commands[0].clone(), held.shows[0].clone());
        for core in [&mut entry.core, &mut show.core] {
            core.id = Some(command.id.to_owned());
            core.name = Some(command.title.to_lowercase().replace(' ', "-"));
            core.review_state = Some(ReviewState::Proposed);
            core.needs_approval = Some(true);
            core.approval = None;
            core.current_revision.as_mut().unwrap().observed_at = command.at.to_owned();
        }
        command
            .title
            .clone_into(&mut entry.authored.as_mut().unwrap().title);
        let authored = show.authored.as_mut().unwrap();
        command.title.clone_into(&mut authored.title);
        if flow {
            authored.runner = CommandRunner::Flow;
        }
        held.commands.push(entry);
        held.shows.push(show);
    }

    /// Adds `flow` waiting for its tap, with the graph `command.graph` answers for it: one call
    /// step for each of `children`, in order, each a command or, when it is in `sub_flows`, a flow.
    fn add_flow(
        world: &Rc<RefCell<World>>,
        flow: &Waiting,
        children: &[&Waiting],
        sub_flows: &[&Waiting],
    ) {
        add(world, flow, true);
        add_graph(world, flow, children, sub_flows);
    }

    /// The graph of `flow`, whose steps call `children`.
    fn add_graph(
        world: &Rc<RefCell<World>>,
        flow: &Waiting,
        children: &[&Waiting],
        sub_flows: &[&Waiting],
    ) {
        let is_flow = |child: &Waiting| sub_flows.iter().any(|sub| sub.id == child.id);
        let graph = json!({
            "command": {"id": flow.id, "root": "personal", "name": flow.title, "title": flow.title},
            "full_file_revision": "f".repeat(64),
            "executable_digest": "e".repeat(64),
            "flow": {"steps": []},
            "steps": children.iter().enumerate().map(|(index, child)| json!({
                "step": format!("step-{index}"), "kind": "call", "scope": null, "child": child.id,
                "follows": [], "always": false, "detached": false
            })).collect::<Vec<_>>(),
            "children": children.iter().map(|child| json!({
                "command_id": child.id,
                "kind": if is_flow(child) { "flow" } else { "command" },
                "resolved": true, "name": child.title, "title": child.title, "risk": "low",
                "review_state": "proposed", "agent_routine": false, "pin": null
            })).collect::<Vec<_>>(),
            "edges": [], "scratch": []
        });
        world
            .borrow_mut()
            .graphs
            .insert(flow.id.to_owned(), serde_json::from_value(graph).unwrap());
    }

    /// The page of a command.
    fn command(waiting: &Waiting) -> DecisionPage {
        DecisionPage::Command {
            command_id: waiting.id.to_owned(),
        }
    }

    /// The menu's Needs you rows, each as its page.
    fn rows(app: &support::Core) -> Vec<DecisionPage> {
        support::waiting(app)
            .into_iter()
            .map(|row| row.page)
            .collect()
    }

    /// The pages the window's pager walks, from the page it shows through each Next.
    fn pager(app: &mut support::Core) -> Vec<DecisionPage> {
        let mut pages = vec![page_of(app).key];
        while let Some(next) = window(app).next {
            app.dispatch(next).unwrap();
            pages.push(page_of(app).key);
        }
        pages
    }

    /// A flow waits beside two of its steps that need approval of their own, the flow observed
    /// before either: each step comes before the flow in the menu and in the window, which opens at
    /// the first step, in the order they were observed, and a step that needs no approval is no
    /// page.
    #[test]
    fn a_flows_steps_come_before_the_flow_even_when_the_flow_is_older() {
        let world = world();
        add_flow(&world, &LATE_FLOW, &[&WORKTREES, &CACHES], &[]);
        add(&world, &WORKTREES, false);
        add(&world, &CACHES, false);
        let mut app = refreshed(&world);

        let expected = vec![command(&CACHES), command(&WORKTREES), command(&LATE_FLOW)];
        assert_eq!(rows(&app), expected);
        assert_eq!(
            page_of(&app).key,
            command(&CACHES),
            "the window opens at the first step"
        );
        assert_eq!(pager(&mut app), expected);
    }

    /// A step that needs no approval is approved with its flow and has no page, so it blocks
    /// nothing.
    #[test]
    fn a_step_that_needs_no_approval_blocks_nothing() {
        let world = world();
        add_flow(&world, &LATE_FLOW, &[&CACHES], &[]);
        add(&world, &CACHES, false);
        for core in world
            .borrow_mut()
            .commands
            .iter_mut()
            .map(|entry| &mut entry.core)
            .filter(|core| core.id.as_deref() == Some(CACHES.id))
        {
            core.needs_approval = Some(false);
        }
        let app = refreshed(&world);
        assert_eq!(rows(&app), [command(&LATE_FLOW)]);
    }

    /// A chain: a command blocks the sub-flow that names it, which blocks the flow that names it,
    /// so they wait in that order though each was observed after the one it blocks.
    #[test]
    fn a_chain_of_blockers_waits_from_its_end() {
        let world = world();
        add_flow(&world, &LATE_FLOW, &[&SUB_FLOW], &[&SUB_FLOW]);
        add_flow(&world, &SUB_FLOW, &[&CACHES], &[]);
        add(&world, &CACHES, false);
        let mut app = refreshed(&world);

        let expected = vec![command(&CACHES), command(&SUB_FLOW), command(&LATE_FLOW)];
        assert_eq!(rows(&app), expected);
        assert_eq!(pager(&mut app), expected);
    }

    /// A low-risk sub-flow has no page, and the command inside it that needs approval of its own
    /// comes before the outer flow, also once an edit of the sub-flow's file alone adds another.
    #[test]
    fn a_command_inside_a_sub_flow_comes_before_the_outer_flow() {
        let world = world();
        add_flow(&world, &LATE_FLOW, &[&SUB_FLOW], &[&SUB_FLOW]);
        add_flow(&world, &SUB_FLOW, &[&CACHES], &[]);
        add(&world, &CACHES, false);
        add(&world, &WORKTREES, false);
        let change = |revision: &str| {
            let mut held = world.borrow_mut();
            let held = &mut *held;
            for core in held
                .commands
                .iter_mut()
                .map(|entry| &mut entry.core)
                .chain(held.shows.iter_mut().map(|show| &mut show.core))
                .filter(|core| core.id.as_deref() == Some(SUB_FLOW.id))
            {
                core.needs_approval = Some(false);
                core.full_file_revision = Some(format!("sha256:{}", revision.repeat(64)));
            }
        };
        change("1");
        let mut app = refreshed(&world);
        assert_eq!(
            rows(&app),
            [command(&CACHES), command(&LATE_FLOW), command(&WORKTREES)]
        );

        add_graph(&world, &SUB_FLOW, &[&CACHES, &WORKTREES], &[]);
        change("2");
        app.dispatch(Action::Refresh).unwrap();
        assert_eq!(
            rows(&app),
            [command(&CACHES), command(&WORKTREES), command(&LATE_FLOW)]
        );
    }

    /// Pages that block nothing keep their order, oldest first: a blocker comes up to just before
    /// the first page it blocks, and no further, so a page older than the blocker but younger than
    /// what it blocks stays after both.
    #[test]
    fn pages_that_block_nothing_stay_oldest_first() {
        let world = world();
        add(&world, &DIGEST, false);
        add_flow(&world, &LATE_FLOW, &[&WORKTREES], &[]);
        add(&world, &REPORT, false);
        add(&world, &WORKTREES, false);
        let app = refreshed(&world);
        assert_eq!(
            rows(&app),
            [
                command(&DIGEST),
                command(&WORKTREES),
                command(&LATE_FLOW),
                command(&REPORT),
            ]
        );
    }

    /// A secret name nothing is saved under comes before every waiting command that uses it, the
    /// older one listed after the newer included.
    #[test]
    fn a_secret_comes_before_every_command_that_uses_it() {
        let world = world();
        add(&world, &REPORT, false);
        add(&world, &DIGEST, false);
        for show in world.borrow_mut().shows.iter_mut().filter(
            |show| matches!(show.core.id.as_deref(), Some(id) if id == REPORT.id || id == DIGEST.id),
        ) {
            show.authored.as_mut().unwrap().env.push(AuthoredEnv {
                name: "SLACK_TOKEN".to_owned(),
                kind: EnvKind::Secret,
                slot: Some("slack_token".to_owned()),
            });
        }
        let app = refreshed(&world);
        assert_eq!(
            rows(&app),
            [
                DecisionPage::Secret {
                    name: "slack_token".to_owned()
                },
                command(&DIGEST),
                command(&REPORT),
            ]
        );
    }

    /// Approving a step moves the window on to the next page in the same order: the flow it
    /// blocked, once nothing else does, ahead of a page younger than the flow and older than the
    /// step.
    #[test]
    fn approving_a_blocker_moves_on_to_what_it_blocked() {
        let world = world();
        add_flow(&world, &LATE_FLOW, &[&CACHES], &[]);
        add(&world, &REPORT, false);
        add(&world, &CACHES, false);
        let mut app = refreshed(&world);
        assert_eq!(page_of(&app).key, command(&CACHES));

        app.dispatch(Action::Decide).unwrap();
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .unwrap();
        assert_eq!(
            world
                .borrow()
                .commands
                .iter()
                .find(|entry| entry.core.id.as_deref() == Some(CACHES.id))
                .and_then(|entry| entry.core.review_state),
            Some(ReviewState::Approved),
            "the step was approved"
        );
        assert_eq!(page_of(&app).key, command(&LATE_FLOW));
        assert_eq!(rows(&app), [command(&LATE_FLOW), command(&REPORT)]);
    }

    /// Flows whose steps name each other, which only a composition error can make, still list every
    /// page once, in the same order each time: the cycle is cut at the oldest page, reached again
    /// through the page it waits for.
    #[test]
    fn a_cycle_lists_every_page_once() {
        let world = world();
        add_flow(&world, &LATE_FLOW, &[&SUB_FLOW], &[&SUB_FLOW]);
        add_flow(&world, &SUB_FLOW, &[&LATE_FLOW], &[&LATE_FLOW]);
        let expected = [command(&SUB_FLOW), command(&LATE_FLOW)];
        assert_eq!(rows(&refreshed(&world)), expected);
        assert_eq!(rows(&refreshed(&world)), expected);
    }
}

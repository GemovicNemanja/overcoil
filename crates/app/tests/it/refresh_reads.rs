//! What the shell's timer reads on each tick (`Action::RefreshPending`) with a catalogue of many
//! commands: the command list in pages as long as a page may be, and nothing per command for a
//! file that hasn't changed, whether or not the Commands window is open; a changed file is read
//! again alone.

use crate::support;
use crate::windows::helpers::{act, refreshed, world};

use overcoil_app::core::{Action, WindowAction};
use overcoil_protocol::ops::{CommandSourceResult, OperationName, PAGE_LIMIT_MAX, ReviewState};
use support::{Core, World};

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

#[cfg(test)]
mod helpers {
    use super::*;

    /// The ID of the `index`th command [`catalogue`] lists.
    pub fn id_of(index: usize) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-{index:012}")
    }

    /// The full-file revision of the `index`th command's file at `version`.
    pub fn revision_of(index: usize, version: u32) -> String {
        format!("sha256:{version:08}{index:056}")
    }

    /// A catalogue of `count` commands made from the example: every other one proposed and
    /// needing no approval, whose run setting only its source says, and the rest approved.
    pub fn catalogue(count: usize) -> Rc<RefCell<World>> {
        let world = world();
        {
            let mut held = world.borrow_mut();
            let (entry, show) = (held.commands[0].clone(), held.shows[0].clone());
            let source: CommandSourceResult = held.examples.result(OperationName::CommandSource);
            let mut commands = Vec::new();
            let mut shows = Vec::new();
            for index in 0..count {
                let mut listed = entry.clone();
                listed.core.id = Some(id_of(index));
                listed.core.name = Some(format!("command-{index}"));
                listed.core.full_file_revision = Some(revision_of(index, 1));
                if index % 2 == 0 {
                    listed.core.review_state = Some(ReviewState::Proposed);
                    listed.core.needs_approval = Some(false);
                    listed.core.approval = None;
                    listed.core.effective_policy = None;
                }
                let mut shown = show.clone();
                shown.core = listed.core.clone();
                let mut file = source.clone();
                file.full_file_revision = revision_of(index, 1);
                held.sources.insert(id_of(index), file);
                commands.push(listed);
                shows.push(shown);
            }
            held.commands = commands;
            held.shows = shows;
        }
        world
    }

    /// The `index`th command's file changed: a new revision in the listing, `command.show` and
    /// its source.
    pub fn change(world: &Rc<RefCell<World>>, index: usize) {
        let mut held = world.borrow_mut();
        let revision = revision_of(index, 2);
        held.commands[index].core.full_file_revision = Some(revision.clone());
        held.shows[index].core.full_file_revision = Some(revision.clone());
        held.sources
            .get_mut(&id_of(index))
            .unwrap()
            .full_file_revision = revision;
    }

    /// A core that has read the catalogue, with no decision window, and the Commands window
    /// open when `open` holds.
    pub fn ready(world: &Rc<RefCell<World>>, open: bool) -> Core {
        let mut app = refreshed(world);
        if app.state().decision_window.is_some() {
            app.dispatch(Action::CloseDecisions).unwrap();
        }
        if open {
            app.dispatch(act(WindowAction::OpenCommandsWindow)).unwrap();
        }
        app.dispatch(Action::RefreshPending).unwrap();
        app
    }

    /// How many calls of each operation one tick makes.
    pub fn tick(app: &mut Core, world: &Rc<RefCell<World>>) -> BTreeMap<String, usize> {
        let from = world.borrow().calls.len();
        app.dispatch(Action::RefreshPending).unwrap();
        let mut counts = BTreeMap::new();
        for call in &world.borrow().calls[from..] {
            *counts.entry(call.op.clone()).or_insert(0) += 1;
        }
        counts
    }

    /// The calls of `op` among `counts`.
    pub fn of(counts: &BTreeMap<String, usize>, op: OperationName) -> usize {
        counts.get(op.as_str()).copied().unwrap_or(0)
    }
}

use helpers::*;

/// A tick with nothing changed reads the command list in as few pages as the runtime allows and
/// no command's file, so what it costs is the same for one command and for a full page of them;
/// a catalogue one longer than a page takes one more page and nothing else.
#[test]
fn a_tick_with_nothing_changed_reads_no_command_again() {
    let page = usize::try_from(PAGE_LIMIT_MAX).unwrap();
    for open in [false, true] {
        let mut costs = Vec::new();
        for count in [1, page, page + 1] {
            let world = catalogue(count);
            let shows = |world: &Rc<RefCell<World>>| {
                world.borrow().calls_of(OperationName::CommandShow).len()
            };
            let sources = |world: &Rc<RefCell<World>>| {
                world.borrow().calls_of(OperationName::CommandSource).len()
            };
            let mut app = ready(&world, open);
            if open {
                assert!(shows(&world) >= count, "opening reads every file's inputs");
                assert!(
                    sources(&world) >= count.div_ceil(2),
                    "and the run setting of every file that needs no approval"
                );
            }
            let mut counts = tick(&mut app, &world);
            assert_eq!(of(&counts, OperationName::CommandShow), 0, "{count} {open}");
            assert_eq!(
                of(&counts, OperationName::CommandSource),
                0,
                "{count} {open}"
            );
            assert_eq!(
                of(&counts, OperationName::CommandList),
                count.div_ceil(page),
                "{count} {open}"
            );
            assert!(
                world
                    .borrow()
                    .calls_of(OperationName::CommandList)
                    .iter()
                    .all(|call| call.params["page"]["limit"] == PAGE_LIMIT_MAX),
                "every page is as long as a page may be"
            );
            counts.remove(OperationName::CommandList.as_str());
            costs.push(counts);
        }
        assert!(
            costs.iter().all(|counts| *counts == costs[0]),
            "the rest of a tick doesn't grow with the catalogue: {costs:?}"
        );
    }
}

/// With the Commands window open, a tick after one file changed reads that file again and no
/// other: its inputs, and its run setting when it needs no approval.
#[test]
fn a_tick_reads_again_only_the_file_that_changed() {
    let world = catalogue(50);
    let mut app = ready(&world, true);
    for (index, needs_no_approval) in [(10, true), (11, false)] {
        change(&world, index);
        let from = world.borrow().calls.len();
        let counts = tick(&mut app, &world);
        assert_eq!(of(&counts, OperationName::CommandShow), 1);
        assert_eq!(
            of(&counts, OperationName::CommandSource),
            usize::from(needs_no_approval)
        );
        assert!(
            world.borrow().calls[from..]
                .iter()
                .filter(|call| {
                    call.op == OperationName::CommandShow.as_str()
                        || call.op == OperationName::CommandSource.as_str()
                })
                .all(|call| call.params["command"] == id_of(index).as_str())
        );
        let counts = tick(&mut app, &world);
        assert_eq!(of(&counts, OperationName::CommandShow), 0);
        assert_eq!(of(&counts, OperationName::CommandSource), 0);
    }
}

//! The engine app's surfaces holding more than the canvas's samples do, recorded for `make
//! snapshots`, which draws each one beside its ordinary sample and checks that no surface grows
//! wider than its canvas width (`spec/design/visual-system.md`, long content): a script line of
//! 300 characters and scripts of 120 and 400 lines, a path of 200, a description of 600, a
//! result's summary of 1,000, a secret name too long for its row, 30 secrets, 30 schedules, 60
//! commands with 20 archived, and a menu crowded with waiting pages and runs.

#[cfg(test)]
mod samples {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::decision_window::helpers as decisions;
    use crate::support::{self, Core, World, core, shared};
    use crate::windows::helpers as windows;
    use overcoil_app::core::{Action, DecisionBody, WindowAction};
    use overcoil_protocol::ops::{ClientKind, ReviewState, RunState};
    use serde_json::{Value, json};

    /// Words, `length` characters of them, as an agent's long description or summary reads.
    fn prose(length: usize) -> String {
        let words = "the routine reads every new message since the last run and writes one file \
                     per day while it skips what the disk janitor already cleaned up ";
        words.chars().cycle().take(length).collect()
    }

    /// One token of `length` characters with no space to break at, as a path, a key or a slot
    /// name is.
    fn token(prefix: &str, length: usize) -> String {
        let mut token = prefix.to_owned();
        let filler = "_segment";
        while token.len() < length {
            token.push_str(filler);
        }
        token.truncate(length);
        token
    }

    /// A path from the home folder, `length` characters long.
    fn long_path(length: usize) -> String {
        let mut path = format!("{}/Code/workspaces", support::SAMPLE_HOME);
        let mut index = 0;
        while path.len() < length {
            path.push_str(&format!("/scratchpad-folder-{index:02}"));
            index += 1;
        }
        path.truncate(length);
        path
    }

    /// A Bash line of 300 characters, as agents write a pipeline on one line.
    fn long_line() -> String {
        let mut line = "go build -trimpath ./... && for dir in $(find \"$HOME/Library/Caches\" \
                        -maxdepth 2 -type d -name 'go-build*' -mtime +7); do"
            .to_owned();
        while line.len() < 300 {
            line.push_str(" du -sh \"$dir\" | tee -a \"$OC_STATE/janitor.log\";");
        }
        line.truncate(300);
        line
    }

    /// The example command under `title`, with `description`.
    fn titled(world: &Rc<RefCell<World>>, title: &str, description: Option<&str>) {
        let mut held = world.borrow_mut();
        let (entry, show) = held.command_mut();
        if let Some(authored) = entry.authored.as_mut() {
            authored.title = title.to_owned();
        }
        if let Some(authored) = show.authored.as_mut() {
            authored.title = title.to_owned();
            authored.description = description.map(str::to_owned);
        }
    }

    fn refreshed(world: &Rc<RefCell<World>>) -> Core {
        let mut app = core(world);
        app.dispatch(Action::Refresh).unwrap();
        app
    }

    fn body(app: &Core) -> DecisionBody {
        app.state()
            .decision_window
            .clone()
            .map(|window| window.page)
            .expect("a page shows")
            .body
    }

    /// The longest line a state's code block holds.
    fn widest(lines: impl IntoIterator<Item = String>) -> usize {
        lines
            .into_iter()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0)
    }

    /// A proposal with a 600 character description, a long title, a saved secret whose name has
    /// no space to break at, a working folder and a file whose paths are 200 characters long, and
    /// a script of 400 lines, one of them 300 characters long.
    #[test]
    fn approve_new() {
        let world = shared();
        decisions::proposed(&world);
        let description = prose(600);
        titled(
            &world,
            "Clean up the Go build cache, the npm cache and every stale scratchpad folder that agents left behind in the workspaces",
            Some(&description),
        );
        let slot = token("langfuse_public_key", 90);
        decisions::naming_secret(&world, &slot);
        let folder = long_path(200);
        {
            let mut held = world.borrow_mut();
            held.secrets = vec![windows::secret(&slot, None)];
            let (entry, show) = held.command_mut();
            entry.core.source.path = format!("{}.md", token("disk-janitor", 120));
            if let Some(authored) = show.authored.as_mut() {
                authored.cwd = Some(overcoil_format::Cwd::Absolute(folder.clone()));
            }
            let id = held.commands[0].core.id.clone().unwrap();
            let long = long_line();
            let mut lines: Vec<String> = vec![long];
            lines.extend((2..=400).map(|line| format!("echo \"step {line} of 400\"")));
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            let source = support::file_with(&held, &lines);
            held.sources.insert(id, source);
        }
        let app = refreshed(&world);
        let DecisionBody::Review { review } = body(&app) else {
            panic!("a review page");
        };
        let block = review.run_block.expect("the Run block shows");
        assert_eq!(block.lines.len(), 400);
        assert_eq!(widest(block.lines.into_iter().map(|line| line.text)), 300);
        assert_eq!(review.description.as_deref(), Some(description.as_str()));
        assert!(!block.shown);
        support::record_screen("long-approve-new", &app);
        let mut app = app;
        app.dispatch(Action::ToggleRunCode).unwrap();
        support::record_screen("long-approve-new-shown", &app);
    }

    /// A proposal whose page reads as the canvas's sample but whose script is 120 lines long,
    /// some of them 300 characters long and some indented, with its code shown: the decision
    /// window stops at its tallest and its page scrolls once, the script inline in its Run block
    /// with each long line wrapped, each line numbered from 1 at the block's first line, though
    /// the block sits further down its file.
    #[test]
    fn approve_long_command() {
        let world = shared();
        decisions::proposed(&world);
        {
            let mut held = world.borrow_mut();
            let id = held.commands[0].core.id.clone().unwrap();
            let long = long_line();
            let lines: Vec<String> = (1..=120)
                .map(|line| {
                    if line % 10 == 2 {
                        long.clone()
                    } else if line % 10 == 5 {
                        format!("  echo \"step {line} of 120, indented\"")
                    } else {
                        format!("echo \"step {line} of 120\"")
                    }
                })
                .collect();
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            let source = support::file_with(&held, &lines);
            held.sources.insert(id, source);
        }
        let mut app = refreshed(&world);
        app.dispatch(Action::ToggleRunCode).unwrap();
        let DecisionBody::Review { review } = body(&app) else {
            panic!("a review page");
        };
        let block = review.run_block.expect("the Run block shows");
        assert!(block.shown);
        assert_eq!(block.lines.len(), 120);
        let numbers: Vec<u64> = block.lines.iter().map(|line| line.number).collect();
        assert_eq!(numbers, (1..=120).collect::<Vec<u64>>());
        assert_eq!(block.lines[4].text, "  echo \"step 5 of 120, indented\"");
        assert_eq!(widest(block.lines.into_iter().map(|line| line.text)), 300);
        support::record_screen("long-approve-command", &app);
    }

    /// A changed version whose diff adds a 300 character line.
    #[test]
    fn approve_changed() {
        use overcoil_protocol::ops::Approval;
        use support::{APPROVED, file_with};
        let world = shared();
        {
            let mut held = world.borrow_mut();
            let id = held.commands[0].core.id.clone().unwrap();
            let long = long_line();
            let current = file_with(&held, &["set -euo pipefail", &long, "echo done"]);
            let mut approved = file_with(&held, &["set -euo pipefail", "echo done"]);
            approved.full_file_revision = APPROVED.to_owned();
            held.sources.insert(id, current);
            held.revision_sources.insert(APPROVED.to_owned(), approved);
            held.set_review_state(ReviewState::NeedsReview);
            let approval = Approval {
                generation: 3,
                recorded_at: "2026-09-12T09:00:00.000Z".to_owned(),
                full_file_revision: APPROVED.to_owned(),
                executable_digest: "sha256:bbbb".to_owned(),
                scope: None,
                target: None,
                secret_grants: Vec::new(),
                profiles: Vec::new(),
                examples: None,
                flow: None,
            };
            let (entry, show) = held.command_mut();
            for core in [&mut entry.core, &mut show.core] {
                core.approval = Some(approval.clone());
                core.needs_approval = Some(true);
            }
        }
        titled(&world, "Disk janitor", None);
        let app = refreshed(&world);
        let DecisionBody::Changed { changed } = body(&app) else {
            panic!("a changed page");
        };
        assert_eq!(widest(changed.diff.into_iter().map(|line| line.text)), 300);
        support::record_screen("long-approve-changed", &app);
    }

    /// A run waiting for Touch ID with an input of 300 characters and a long invocation.
    #[test]
    fn run_with_touch_id() {
        let world = shared();
        let message = prose(300);
        let path = long_path(200);
        world.borrow_mut().add_pending(
            "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
            "confirm",
            Value::Null,
            json!({ "message": message }),
            json!(["/usr/bin/printf", "%s\n", message, path]),
        );
        let app = refreshed(&world);
        assert!(matches!(body(&app), DecisionBody::Run { .. }));
        support::record_screen("long-run-touch-id", &app);
    }

    /// Save a secret for a name with no space to break at.
    #[test]
    fn give_secret() {
        let world = shared();
        decisions::proposed(&world);
        titled(&world, "Disk janitor", None);
        decisions::naming_secret(&world, &token("langfuse_public_key", 90));
        let app = refreshed(&world);
        assert!(matches!(body(&app), DecisionBody::Secret { .. }));
        support::record_screen("long-give-secret", &app);
    }

    /// A failed run whose summary is 1,000 characters long, with 40 lines of output, some of them
    /// 300 characters long, and a file in a folder whose path is 200 characters long.
    #[test]
    fn result_failure() {
        let world = windows::world();
        titled(&world, "Disk janitor", None);
        windows::approved_automatic(&world);
        let long = long_line();
        let mut lines: Vec<(&str, String)> = (1..=36)
            .map(|line| ("stdout", format!("janitor: checked folder {line} of 36")))
            .collect();
        lines.push(("stdout", long.clone()));
        lines.push(("stderr", format!("janitor: {long}")));
        lines.push(("stderr", token("error:/private/var/folders/xz", 300)));
        lines.push(("stdout", "janitor: done".to_owned()));
        let lines: Vec<(&str, &str)> = lines
            .iter()
            .map(|(stream, line)| (*stream, line.as_str()))
            .collect();
        let folder = long_path(200);
        windows::end_run(
            &world,
            &windows::Ending {
                state: RunState::Failed,
                started_at: "2026-09-11T07:00:00.000Z",
                seconds: 31,
                exit_code: 1,
                report: Some(json!({
                    "overcoil_result": 1,
                    "status": "failed",
                    "summary": prose(1000),
                    "deliverables": [{
                        "path": format!("{folder}/{}.log", token("janitor-report", 80)),
                        "label": "Janitor report"
                    }],
                    "checks": [
                        {"name": prose(240), "ok": false},
                        {"name": token("checked:/Users/example/Library/Caches", 160), "ok": true}
                    ]
                })),
                lines: &lines,
            },
        );
        let run_id = world.borrow().runs.keys().next().unwrap().clone();
        let mut app = support::core_at_home(&world);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::CloseDecisions).ok();
        app.dispatch(Action::from(WindowAction::OpenResult { run_id }))
            .unwrap();
        let window = app.state().result_window.clone().expect("the result opens");
        assert_eq!(window.summary.as_deref().map(str::len), Some(1000));
        assert!(!window.output.as_ref().unwrap().lines.is_empty());
        support::record_screen("long-result-failure", &app);
    }

    /// The menu with a waiting proposal under a long title and a Recent row whose run reported a
    /// summary 1,000 characters long, which the row leaves to the result.
    #[test]
    fn menu() {
        let world = windows::world();
        decisions::proposed(&world);
        titled(
            &world,
            "Clean up the Go build cache, the npm cache and every stale scratchpad folder",
            None,
        );
        windows::end_run(
            &world,
            &windows::Ending {
                state: RunState::Succeeded,
                started_at: "2026-09-15T07:00:00.000Z",
                seconds: 14,
                exit_code: 0,
                report: Some(json!({
                    "overcoil_result": 1,
                    "status": "complete",
                    "summary": format!("go-build (skipped_disk_janitor_running), npm (skipped_disk_janitor_running); {}", prose(900)),
                })),
                lines: &[("stdout", "janitor: done")],
            },
        );
        let mut app = refreshed(&world);
        app.dispatch(Action::CloseDecisions).unwrap();
        let menu = app.state().menu.clone().expect("the menu shows");
        assert_eq!(
            windows::words_of(&menu.recent[0].line),
            "<time> \u{b7} scheduled",
            "the Recent row leaves the summary out"
        );
        support::record_screen("long-menu", &app);
    }

    /// The menu with more than it has room for: 20 commands waiting in Needs you, a run running
    /// and one that ended, so its sections scroll as one between its head and its foot rows. The
    /// fake runtime lists two history entries a page, which is all the menu reads of it.
    #[test]
    fn crowded_menu() {
        let world = windows::world();
        decisions::proposed(&world);
        titled(&world, "Disk janitor", None);
        {
            let mut held = world.borrow_mut();
            let template = held.commands[0].clone();
            let root = template.core.root.clone();
            let more: Vec<_> = (1..20)
                .map(|index| {
                    support::titled(
                        &template,
                        &format!("c1a2b3c4-0000-4000-8000-0000000002{index:02}"),
                        &format!("proposal-{index:02}"),
                        &format!("Proposal number {index}"),
                        &root,
                    )
                })
                .collect();
            held.commands.extend(more);
            let run_id = held.runs.keys().next().unwrap().clone();
            let mut history = Vec::new();
            for (id, state) in [
                ("r_running", RunState::Running),
                ("r_ended", RunState::Succeeded),
            ] {
                let mut run = held.runs[&run_id].clone();
                id.clone_into(&mut run.run_id);
                run.state = state;
                held.runs.insert(id.to_owned(), run);
                let mut entry = held.run_entry(&run_id, state, "A run.");
                entry.entry_id = format!("h_{id}");
                entry.run_id = Some(id.to_owned());
                history.push(entry);
            }
            held.history = history;
        }
        let mut app = refreshed(&world);
        app.dispatch(Action::CloseDecisions).ok();
        let menu = app.state().menu.clone().expect("the menu shows");
        assert_eq!(menu.needs_you.len(), 20);
        assert_eq!(menu.running.len(), 1);
        assert_eq!(menu.recent.len(), 1);
        support::record_screen("long-menu-crowded", &app);
    }

    /// The Secrets window with 30 saved secrets, some with names too long for their row.
    #[test]
    fn secrets_window() {
        let world = windows::world();
        {
            let mut held = world.borrow_mut();
            let command = held.commands[0].core.id.clone().unwrap();
            held.secrets = (0..30)
                .map(|index| {
                    let name = if index % 3 == 0 {
                        token(&format!("service_{index:02}_api_key"), 90)
                    } else {
                        format!("service_{index:02}_token")
                    };
                    windows::secret(&name, (index % 2 == 0).then_some(command.as_str()))
                })
                .collect();
        }
        titled(&world, "Disk janitor", None);
        let mut app = refreshed(&world);
        app.dispatch(Action::from(WindowAction::OpenSecretsWindow))
            .unwrap();
        let window = app
            .state()
            .secrets_window
            .clone()
            .expect("the window opens");
        assert_eq!(window.rows.len(), 30);
        support::record_screen("long-secrets", &app);

        // The add row with a name far longer than a command file can name, which says why.
        app.dispatch(Action::from(WindowAction::SecretsEditName {
            text: token("service_api_key", 90),
        }))
        .unwrap();
        let adding = app.state().secrets_window.clone().unwrap().add_row;
        assert!(adding.save.off);
        support::record_screen("long-secrets-add", &app);
    }

    /// The Commands window with 60 commands, 20 of them archived, some under titles of 200
    /// characters: far taller than the window's 800, so its list scrolls under Add folder and
    /// Done.
    #[test]
    fn commands_window() {
        let world = windows::world();
        titled(&world, "Disk janitor", None);
        {
            let mut held = world.borrow_mut();
            let template = held.commands[0].clone();
            let root = template.core.root.clone();
            // A second folder whose name and path are far longer than its header, holding every
            // third command, and a third that holds none.
            let long_name = token("a-folder-of-commands", 80);
            for (index, (name, path)) in [
                (
                    long_name.clone(),
                    format!("/Users/example/{}", token("deeply/nested/folder", 160)),
                ),
                ("empty".to_owned(), "/Users/example/empty".to_owned()),
            ]
            .into_iter()
            .enumerate()
            {
                held.roots.push(overcoil_protocol::ops::RootEntry {
                    root_id: format!("root_01j8x2z0a2b4c6d8e0f2g4h6l{index}"),
                    name,
                    path,
                    state: overcoil_protocol::ops::RootState::Available,
                    registered_at: "2026-10-02T09:00:00.000Z".to_owned(),
                    writable: true,
                });
            }
            let more: Vec<_> = (1..60)
                .map(|index| {
                    let title = if index % 4 == 0 {
                        prose(200)
                    } else if index % 4 == 1 {
                        token(&format!("command-{index:02}"), 120)
                    } else {
                        format!("Command number {index}")
                    };
                    let mut entry = support::titled(
                        &template,
                        &format!("c1a2b3c4-0000-4000-8000-0000000001{index:02}"),
                        &format!("command-{index:02}"),
                        &title,
                        if index % 3 == 0 { &long_name } else { &root },
                    );
                    if index >= 40 {
                        entry.core.review_state = Some(ReviewState::Archived);
                        entry.core.archived_at = Some("2026-09-12T10:00:00.000Z".to_owned());
                    }
                    entry
                })
                .collect();
            held.commands.extend(more);
        }
        let mut app = refreshed(&world);
        app.dispatch(Action::CloseDecisions).ok();
        app.dispatch(Action::from(WindowAction::OpenCommandsWindow))
            .unwrap();
        let window = app
            .state()
            .commands_window
            .clone()
            .expect("the window opens");
        assert_eq!(
            window
                .folders
                .iter()
                .map(|folder| folder.rows.len())
                .sum::<usize>(),
            40
        );
        assert_eq!(window.folders.len(), 3);
        assert_eq!(window.archived.len(), 20);
        support::record_screen("long-commands", &app);

        // The question under the long folder's header.
        let remove = window.folders[1].remove.clone().unwrap();
        app.dispatch(remove.action).unwrap();
        assert!(
            app.state().commands_window.clone().unwrap().folders[1]
                .removing
                .is_some()
        );
        support::record_screen("long-commands-remove-folder", &app);
    }

    /// The Connections window with a client whose name has no space to break at.
    #[test]
    fn connections_window() {
        let world = windows::world();
        {
            let mut held = world.borrow_mut();
            let mut clients = held.clients.clone().unwrap_or_default();
            clients.insert(
                0,
                windows::client(
                    &token("an-agent-host-with-a-very-long-name", 120),
                    ClientKind::Mcp,
                    decisions::AGENT,
                ),
            );
            held.clients = Some(clients);
        }
        let mut app = refreshed(&world);
        app.dispatch(Action::from(WindowAction::OpenConnectionsWindow))
            .unwrap();
        assert!(app.state().connections_window.is_some());
        support::record_screen("long-connections", &app);
    }

    /// The Schedules window with 30 schedules in every state, every third of a command whose
    /// title runs to 200 characters.
    #[test]
    fn schedules_window() {
        let world = windows::world();
        crate::schedules_window::helpers::canvas(&world);
        {
            let mut held = world.borrow_mut();
            let template_command = held.commands[0].clone();
            let root = template_command.core.root.clone();
            let samples: Vec<_> = held.schedules.clone();
            let mut schedules = Vec::new();
            for index in 0..30_usize {
                let mut core = samples[index % samples.len()].clone();
                let id = format!("sch_01j8x3k9m2p4q6r8s0t2v4w6{index:02}");
                let command_id = format!("c1a2b3c4-0000-4000-8000-0000000001{index:02}");
                let title = if index % 3 == 0 {
                    prose(200)
                } else {
                    format!("Scheduled routine {index}")
                };
                held.commands.push(support::titled(
                    &template_command,
                    &command_id,
                    &format!("scheduled-routine-{index}"),
                    &title,
                    &root,
                ));
                let mut detail = held.schedule_details[&core.schedule_id].clone();
                core.schedule_id = id.clone();
                core.command_id = command_id.clone();
                detail.core = core.clone();
                detail.schedule.schedule_id = id.clone();
                detail.schedule.command_id = command_id;
                held.schedule_details.insert(id, detail);
                schedules.push(core);
            }
            held.schedules = schedules;
        }
        let mut app = refreshed(&world);
        app.dispatch(Action::from(WindowAction::OpenSchedulesWindow))
            .unwrap();
        let window = app
            .state()
            .schedules_window
            .clone()
            .expect("the window opens");
        assert_eq!(window.rows.len(), 30);
        support::record_screen("long-schedules", &app);
    }
}

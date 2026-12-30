//! The engine app's menu and decision window as the design canvas draws them
//! (`spec/design/core-screens.md`; the canvas pages "Engine app" and "Engine app (dark)"): each
//! artboard's state, with the canvas's titles where the fake runtime lets a sample carry them,
//! recorded for `make snapshots`, which draws each in light and dark beside its artboard. Each
//! sample also says what the shell reads of it, so a state the shell can't draw fails here.

#[cfg(test)]
pub(crate) mod samples {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::decision_window::helpers as decisions;
    use crate::support::{self, Core, World, core, shared};
    use crate::windows::helpers as windows;
    use overcoil_app::core::{
        Action, ConnectIcon, DecisionBody, DecisionPage, FactIcon, RowIcon, StepLineMark, Tone,
        WaitingIcon, WindowAction, strings,
    };
    use overcoil_format::Button;
    use overcoil_protocol::ops::{ClientRequestKind, ReviewState, RunPolicy, RunState};
    use overcoil_protocol::scheduling::ScheduleState;
    use serde_json::{Value, json};

    /// The example command under the canvas's title, with the canvas's description.
    pub(crate) fn titled(world: &Rc<RefCell<World>>, title: &str, description: Option<&str>) {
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

    /// The canvas's Recent: Fetch Slack feedback by its schedule at 9:00, Morning cleanup Codex
    /// started and the person stopped at 8:52, Weekly metrics report Claude Code started that
    /// failed on Friday, and Mark Slack messages as read the person ran on Friday, newest first,
    /// each a command of its own the catalogue doesn't list. The two that succeeded reported a
    /// summary, "12 new" and "38 marked", which Recent leaves to their results.
    pub(crate) fn canvas_recent(world: &Rc<RefCell<World>>) {
        use crate::windows::refusals::asked_by;
        use overcoil_protocol::ops::{
            ClientKind, RequesterKind, ResultFileState, ResultGetResult, TaskOutcome, TaskStatus,
        };
        use windows::CODEX;
        let rows: [(&str, &str, &str, RunState, Option<&str>); 4] = [
            (
                "Fetch Slack feedback",
                "2026-09-15T06:59:40.000Z",
                "2026-09-15T07:00:00.000Z",
                RunState::Succeeded,
                Some("12 new"),
            ),
            (
                "Morning cleanup",
                "2026-09-15T06:50:10.000Z",
                "2026-09-15T06:52:00.000Z",
                RunState::Cancelled,
                None,
            ),
            (
                "Weekly metrics report",
                "2026-09-11T07:00:00.000Z",
                "2026-09-11T07:01:30.000Z",
                RunState::Failed,
                None,
            ),
            (
                "Mark Slack messages as read",
                "2026-09-11T06:30:00.000Z",
                "2026-09-11T06:30:20.000Z",
                RunState::Succeeded,
                Some("38 marked"),
            ),
        ];
        let mut held = world.borrow_mut();
        let example = held.runs.values().next().unwrap().clone();
        let mut history = Vec::new();
        for (index, (title, started, ended, state, summary)) in rows.into_iter().enumerate() {
            let run_id = format!("run_01j8x9a0b2c4d6e8f0g2h4j{index:03}");
            let mut run = example.clone();
            run.run_id.clone_from(&run_id);
            run.command.id = format!("7c1e0d2a-4b3f-4e5a-9c8d-1f2e3a4b5c{index:02}");
            run.command.title = Some(title.to_owned());
            run.state = state;
            run.requested_at = started.to_owned();
            run.started_at = Some(started.to_owned());
            run.ended_at = Some(ended.to_owned());
            run.cancellation = None;
            run.offer = None;
            run.parent = None;
            run.requested_by = match index {
                0 => {
                    let mut by = example.requested_by.clone();
                    by.kind = RequesterKind::Schedule;
                    by.principal_id = None;
                    by.principal_name = None;
                    by.principal_kind = None;
                    by.schedule_id = Some("sch_01j8x5a0b2c4d6e8f0g2h4j6k8".to_owned());
                    by
                }
                1 => asked_by(ClientKind::Mcp, "codex", CODEX),
                2 => asked_by(
                    ClientKind::Mcp,
                    "claude-code",
                    "prn_01j8x3p0a2b4c6d8e0f2g4h6c2",
                ),
                _ => asked_by(ClientKind::App, "app", support::APP_PRINCIPAL),
            };
            let task_outcome = TaskOutcome {
                outputs_accepted: None,
                status: summary.map(|_| TaskStatus::Complete),
                result_file: if summary.is_some() {
                    ResultFileState::Valid
                } else {
                    ResultFileState::Missing
                },
            };
            run.task_outcome = Some(task_outcome.clone());
            if let Some(summary) = summary {
                held.results.insert(
                    run_id.clone(),
                    ResultGetResult {
                        run_id: run_id.clone(),
                        state,
                        process_outcome: run.process_outcome.clone(),
                        task_outcome: Some(task_outcome.clone()),
                        result:
                            json!({"overcoil_result": 1, "status": "complete", "summary": summary})
                                .as_object()
                                .cloned(),
                        result_diagnostics: Vec::new(),
                        flow_result: None,
                    },
                );
            }
            let mut entry = held.run_entry(&run_id, state, "");
            entry.command_id = Some(run.command.id.clone());
            entry.at = started.to_owned();
            entry.task_outcome = Some(task_outcome);
            held.runs.insert(run_id, run);
            history.push(entry);
        }
        held.history = history;
        // The runtime answers the menu's limit in one page, so the menu reads all four.
        held.history_page = 50;
    }

    /// The example command's current version as `name`'s managed write, with `name` listed as a
    /// connected client so the window names it.
    fn written_by(world: &Rc<RefCell<World>>, name: &str, principal: &str) {
        use overcoil_protocol::ops::{ClientKind, CurrentRevision, RevisionOrigin};
        let mut held = world.borrow_mut();
        let mut clients = held.clients.clone().unwrap_or_default();
        clients.push(windows::client(name, ClientKind::Mcp, principal));
        held.clients = Some(clients);
        let revision = CurrentRevision {
            origin: RevisionOrigin::ManagedWrite,
            principal_id: Some(principal.to_owned()),
            observed_at: "2026-09-15T07:47:00.000Z".to_owned(),
        };
        let (entry, show) = held.command_mut();
        entry.core.current_revision = Some(revision.clone());
        show.core.current_revision = Some(revision);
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

    /// Decision Approve New Command: a proposal with a saved secret.
    #[test]
    fn approve_new() {
        let world = shared();
        decisions::proposed(&world);
        titled(
            &world,
            "Fetch Slack feedback",
            Some(
                "Reads new messages in #ideas since the last run and saves them as one Markdown file per day in your Feedback folder.",
            ),
        );
        decisions::naming_secret(&world, "slack_token");
        {
            let mut held = world.borrow_mut();
            held.secrets = vec![windows::secret("slack_token", None)];
            let id = held.commands[0].core.id.clone().unwrap();
            let mut source = support::file_with(
                &held,
                &[
                    "since=$(cat \"$OC_STATE/last-run\" 2>/dev/null || echo 0)",
                    "curl -sf -H \"Authorization: Bearer $SLACK_TOKEN\" \\",
                    "  \"https://slack.com/api/conversations.history?oldest=$since&limit=200&inclusive=false\" \\",
                    "  | jq -r '.messages[].text' >> ~/Feedback/$(date +%F).md",
                    "date +%s > \"$OC_STATE/last-run\"",
                ],
            );
            // The canvas's folder, schedule and button.
            source.content = source
                .content
                .replace("  path: \".\"\n", "  path: \"./Feedback\"\n")
                .replace(
                    "timeout_seconds: 10\n",
                    "timeout_seconds: 10\nbuttons: [raycast]\nschedule:\n  - timing: {kind: weekly, days: [monday, tuesday, wednesday, thursday, friday], times: [\"09:00\"], time_zone: Europe/Belgrade}\n",
                );
            source.size = source.content.len() as u64;
            held.sources.insert(id, source);
            let (_, show) = held.command_mut();
            if let Some(authored) = show.authored.as_mut() {
                authored.cwd = Some(overcoil_format::Cwd::Workspace {
                    workspace: "home".to_owned(),
                    path: "./Feedback".to_owned(),
                });
            }
        }
        written_by(&world, "claude-code", decisions::AGENT);
        let app = refreshed(&world);
        assert_eq!(support::waiting(&app)[0].words, "Proposed by Claude Code");
        let DecisionBody::Review { review } = body(&app) else {
            panic!("a review page");
        };
        assert_eq!(review.facts[0].icon, Some(FactIcon::Runs));
        assert_eq!(review.notice, None, "a low-risk command shows no notice");
        assert!(review.run_block.is_some_and(|block| !block.shown));
        support::record_screen("engine-approve-new", &app);
        // Decision Approve New Command · Code Shown: the same page with its code shown.
        let mut app = app;
        app.dispatch(Action::ToggleRunCode).unwrap();
        let DecisionBody::Review { review } = body(&app) else {
            panic!("a review page");
        };
        assert!(review.run_block.is_some_and(|block| block.shown));
        support::record_screen("engine-approve-new-code-shown", &app);
    }

    /// The example command proposed as the canvas's "Clear old build caches": `risk` and `run` as
    /// `frontmatter` writes them, the canvas's folder, its six lines of Bash, the schedules
    /// `schedule` holds and a Raycast button, with two saved examples that passed.
    fn proposed_clear_caches(world: &Rc<RefCell<World>>, frontmatter: &str, schedule: &str) {
        use overcoil_protocol::ops::{
            ExampleCase, ExampleListResult, ExampleVerification, VerificationStatus,
        };
        decisions::proposed(world);
        titled(
            world,
            "Clear old build caches",
            Some(
                "Deletes build folders in your Projects folder that haven\u{2019}t changed in 14 days. Deleted files don\u{2019}t go to the Trash.",
            ),
        );
        let mut held = world.borrow_mut();
        let id = held.commands[0].core.id.clone().unwrap();
        let mut source = support::file_with(
            &held,
            &[
                "cd ~/Projects",
                "find . -type d \\( -name build -o -name dist -o -name .next \\) \\",
                "  -prune -mtime +14 -print > \"$OC_STATE/cleared\"",
                "while IFS= read -r folder; do",
                "  rm -rf \"$folder\"",
                "done < \"$OC_STATE/cleared\"",
            ],
        );
        assert!(source.content.contains("risk: low\n"), "{}", source.content);
        source.content = source
            .content
            .replace("risk: low\n", frontmatter)
            .replace("  path: \".\"\n", "  path: \"./Projects\"\n")
            .replace(
                "timeout_seconds: 10\n",
                &format!("timeout_seconds: 10\nbuttons: [raycast]\n{schedule}"),
            );
        source.size = source.content.len() as u64;
        held.sources.insert(id.clone(), source);
        let digest = {
            let (entry, show) = held.command_mut();
            if let Some(authored) = show.authored.as_mut() {
                authored.cwd = Some(overcoil_format::Cwd::Workspace {
                    workspace: "home".to_owned(),
                    path: "./Projects".to_owned(),
                });
            }
            entry.core.source.path = "clear-build-caches.md".to_owned();
            show.core.source.path = "clear-build-caches.md".to_owned();
            show.core.executable_digest.clone().unwrap_or_default()
        };
        held.example_listing = Some(ExampleListResult {
            command_id: id,
            examples_revision: Some("e".repeat(64)),
            cases: ["one-old-folder", "nothing-old"]
                .iter()
                .map(|name| ExampleCase {
                    name: (*name).to_owned(),
                    files: None,
                })
                .collect(),
            verification: vec![ExampleVerification {
                executable_digest: digest,
                examples_revision: "e".repeat(64),
                status: VerificationStatus::Passed,
                verification_id: None,
            }],
        });
    }

    /// Decision Approve High Risk: a version its file marks high risk that runs without asking, on
    /// a schedule. The notice under its description says so, and the Risk row leads its Details
    /// as the author's statement.
    #[test]
    fn approve_high_risk() {
        let world = shared();
        proposed_clear_caches(
            &world,
            "risk: high\nrun: automatic\n",
            "schedule:\n  - timing: {kind: weekly, days: [sunday], times: [\"20:00\"], time_zone: Europe/Belgrade}\n",
        );
        written_by(&world, "claude-code", decisions::AGENT);
        let app = refreshed(&world);
        let DecisionBody::Review { review } = body(&app) else {
            panic!("a review page");
        };
        assert_eq!(
            review.notice.as_deref(),
            Some(
                "Its file marks it high risk.\nOnce you approve it, it runs without asking you, on its schedule too."
            )
        );
        assert_eq!(review.facts[0].label, strings::FACT_RISK);
        assert_eq!(review.facts[0].values[0].text, "High, as its file says");
        assert_eq!(review.facts[0].icon, None);
        assert_eq!(review.facts[1].icon, Some(FactIcon::Runs));
        assert_eq!(
            review.facts[1].values[0].text,
            strings::RUN_SETTING_AUTOMATIC_REVIEW
        );
        support::record_screen("engine-approve-high-risk", &app);
    }

    /// The earlier word `destructive` means high too, and with no schedule the notice names none.
    /// One that leaves `run` out asks on every run and shows neither the notice nor the Risk row,
    /// and neither does the earlier word `confirm`, which means low.
    #[test]
    fn only_a_high_risk_version_that_runs_by_itself_says_so() {
        let review = |head: &str| {
            let world = shared();
            proposed_clear_caches(&world, head, "");
            let DecisionBody::Review { review } = body(&refreshed(&world)) else {
                panic!("a review page");
            };
            review
        };
        let earlier = review("risk: destructive\nrun: automatic\n");
        assert_eq!(
            earlier.notice.as_deref(),
            Some("Its file marks it high risk.\nOnce you approve it, it runs without asking you.")
        );
        assert_eq!(earlier.facts[0].label, strings::FACT_RISK);
        for (head, setting) in [
            ("risk: high\n", strings::RUN_SETTING_TOUCH_ID_REVIEW),
            (
                "risk: confirm\nrun: automatic\n",
                strings::RUN_SETTING_AUTOMATIC_REVIEW,
            ),
        ] {
            let review = review(head);
            assert_eq!(review.notice, None, "{head}");
            assert_eq!(review.facts[0].icon, Some(FactIcon::Runs), "{head}");
            assert_eq!(review.facts[0].values[0].text, setting, "{head}");
        }
    }

    /// Decision Approve Changed Command: a changed version with its diff against the version
    /// approved before.
    #[test]
    fn approve_changed() {
        use overcoil_protocol::ops::Approval;
        use support::{APPROVED, file_with};
        let world = shared();
        {
            let mut held = world.borrow_mut();
            let id = held.commands[0].core.id.clone().unwrap();
            let current = file_with(
                &held,
                &[
                    "week=$(date -v-7d +%F)",
                    "python3 report.py --since \"$week\" \\",
                    "  --traffic \"$(ga-export --since \"$week\")\" \\",
                    "  > report.md",
                    "open report.md",
                ],
            );
            let mut approved = file_with(
                &held,
                &[
                    "week=$(date -v-7d +%F)",
                    "python3 report.py --since \"$week\" > report.md",
                    "open report.md",
                ],
            );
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
        titled(&world, "Weekly metrics report", None);
        written_by(&world, "codex", windows::CODEX);
        let app = refreshed(&world);
        assert_eq!(support::waiting(&app)[0].words, "Changed by Codex");
        let DecisionBody::Changed { changed } = body(&app) else {
            panic!("a changed page");
        };
        assert!(
            changed
                .diff
                .iter()
                .any(|line| line.mark == overcoil_app::core::LineMark::Added)
        );
        assert_eq!(support::waiting(&app)[0].icon, WaitingIcon::Changed);
        support::record_screen("engine-approve-changed", &app);
    }

    /// Decision Run With Touch ID: a run waiting for the person.
    #[test]
    fn run_with_touch_id() {
        let world = shared();
        world.borrow_mut().add_pending(
            "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
            "confirm",
            Value::Null,
            json!({"message": "main"}),
            json!(["/usr/bin/printf", "%s\n", "main"]),
        );
        let app = refreshed(&world);
        assert!(matches!(body(&app), DecisionBody::Run { .. }));
        support::record_screen("engine-run-touch-id", &app);
    }

    /// Decision Refused · Touch ID Missing, Expired, Used, Unknown and Changed Meanwhile: the
    /// run's page after the runtime refused its confirmation with `presence_required`, the
    /// reason's sentence in the footer.
    #[test]
    fn run_refused() {
        use overcoil_app::core::{ApprovalStage, FailureCause, PresenceResult, strings};
        use overcoil_protocol::presence::PresenceMethod;
        for (screen, reason) in [
            ("missing", "missing"),
            ("expired", "expired"),
            ("used", "used"),
            ("unknown", "unknown_challenge"),
            ("changed", "decision_mismatch"),
        ] {
            let world = shared();
            world.borrow_mut().add_pending(
                "run_01j8x4a0b2c4d6e8f0g2h4j6k9",
                "confirm",
                Value::Null,
                json!({"message": "main"}),
                json!(["/usr/bin/printf", "%s\n", "main"]),
            );
            let mut app = refreshed(&world);
            app.dispatch(Action::Decide).unwrap();
            world.borrow_mut().channel_refusal = Some(support::presence_refused(reason));
            app.dispatch(Action::ConfirmPresence {
                presence: PresenceResult {
                    method: PresenceMethod::Biometry,
                    authenticated_at: "2026-09-15T08:00:30.000Z".to_owned(),
                },
                token: support::ask(&app),
            })
            .unwrap_err();
            let page = app
                .state()
                .decision_window
                .clone()
                .map(|window| window.page)
                .expect("the run's page stays");
            assert_eq!(
                page.stage,
                ApprovalStage::Failed {
                    cause: FailureCause::Refused,
                    message: strings::presence_refused(reason).unwrap().to_owned(),
                }
            );
            assert!(page.decide.is_some_and(|decide| decide.enabled));
            support::record_screen(&format!("engine-run-refused-{screen}"), &app);
        }
    }

    /// A proposal whose approval can't be put together: the profile it names is neither saved
    /// nor shipped, so the footer says why in place of Approve.
    #[test]
    fn approve_unbuildable() {
        use overcoil_app::core::strings;
        let world = shared();
        decisions::proposed(&world);
        titled(&world, "Clean up caches", None);
        decisions::naming_profile_with_required_input(&world, "node-tools");
        written_by(&world, "claude-code", decisions::AGENT);
        let app = refreshed(&world);
        let page = decisions::page_of(&app);
        assert_eq!(page.decide, None);
        assert_eq!(
            page.refusal.as_deref(),
            Some(strings::profile_missing("node-tools").as_str())
        );
        support::record_screen("engine-approve-unbuildable", &app);
    }

    /// A proposal's Approve pressed while the runtime refuses its challenge: the box at the top of
    /// the page says why in the core's words with its next step, the footer keeps its sentence,
    /// and Approve stays offered.
    #[test]
    fn approve_refused() {
        use overcoil_app::core::{ApprovalStage, strings};
        let world = shared();
        decisions::proposed(&world);
        titled(&world, "Clean up caches", None);
        written_by(&world, "claude-code", decisions::AGENT);
        let mut app = refreshed(&world);
        world.borrow_mut().challenge_refusal = Some(support::refusal(
            "revision_conflict",
            "The file changed since it was read. Read it again.",
        ));
        app.dispatch(Action::Decide).unwrap_err();
        let page = decisions::page_of(&app);
        assert_eq!(page.stage, ApprovalStage::Deciding);
        let refused = page.refused.clone().expect("the refusal's box");
        assert_eq!(refused.title, strings::REFUSED_APPROVAL_TITLE);
        assert_eq!(
            refused.text,
            strings::refused_file_changed("Clean up caches")
        );
        assert_eq!(
            refused.action.map(|action| action.label),
            Some(strings::REFUSED_READ_AGAIN.to_owned())
        );
        assert!(page.decide.is_some_and(|decide| decide.enabled));
        support::record_screen("engine-approve-refused", &app);
    }

    /// Decision Approve Refused · Schedule: a flow's new version adds a schedule while one of
    /// its steps waits for the person, so its tap is refused with `flow_waits_for_person`, and
    /// the box names the step by its command's title and offers Open file.
    #[test]
    fn approve_refused_schedule() {
        use overcoil_app::core::strings;
        let world = crate::flow_approval::cases::triage_waiting_for_a_person();
        written_by(&world, "claude-code", decisions::AGENT);
        let mut app = refreshed(&world);
        let mut refusal = support::refusal(
            "schedule_refused",
            "The schedule decision doesn\u{2019}t satisfy the rules for this schedule.",
        );
        refusal.details = support::object(serde_json::json!({
            "reason": "flow_waits_for_person", "entry": 1, "step": "pick",
            "step_reason": "waiting_step"
        }));
        world.borrow_mut().challenge_refusal = Some(refusal);
        app.dispatch(Action::Decide).unwrap_err();
        let page = decisions::page_of(&app);
        let refused = page.refused.clone().expect("the refusal's box");
        assert_eq!(refused.title, "It can\u{2019}t be approved yet");
        assert_eq!(
            refused.text,
            "Its schedule runs it with nobody there, but the step Pick the issues waits for you to answer, so it can only be started by hand. Remove the schedule or the waiting step from the file."
        );
        let action = refused.action.expect("its next step");
        assert_eq!(action.label, strings::OPEN_FILE);
        assert_eq!(action.action, Action::OpenDecisionFile);
        support::record_screen("engine-approve-refused-schedule", &app);
    }

    /// Decision Give Secret: a name the proposal uses with nothing saved.
    #[test]
    fn give_secret() {
        let world = shared();
        decisions::proposed(&world);
        titled(&world, "Fetch Slack feedback", None);
        decisions::naming_secret(&world, "slack_token");
        let app = refreshed(&world);
        assert!(matches!(body(&app), DecisionBody::Secret { .. }));
        support::record_screen("engine-give-secret", &app);

        // The same while the person asks for approval of some low-risk commands.
        world.borrow_mut().runtime.settings.approval.other = true;
        let app = refreshed(&world);
        support::record_screen("engine-give-secret-chosen", &app);
    }

    /// Decision Scheduled Runs Access: Claude Code asks to see scheduled runs.
    #[test]
    fn scheduled_runs_access() {
        let world = shared();
        world.borrow_mut().requests = vec![decisions::pending_request(
            "req_01j8x3n1b3c5d7e9f1g3h5j7k1",
            ClientRequestKind::GrantCapability,
            json!({"principal_id": decisions::AGENT, "capability": "runs.observe_scheduled"}),
        )];
        let app = refreshed(&world);
        assert!(matches!(body(&app), DecisionBody::Access { .. }));
        support::record_screen("engine-scheduled-runs", &app);
    }

    /// Decision Every Run Access: the command line asks to see every run.
    #[test]
    fn every_run_access() {
        let world = shared();
        // The command-line tool asks, for itself.
        let mut asked = decisions::pending_request(
            "req_01j8x3n1b3c5d7e9f1g3h5j7k4",
            ClientRequestKind::GrantCapability,
            json!({"principal_id": "prn_01j8x3p0a2b4c6d8e0f2g4h6c1", "capability": "runs.observe_all"}),
        );
        asked.requester.principal_id = "prn_01j8x3p0a2b4c6d8e0f2g4h6c1".to_owned();
        asked.requester.name = "cli".to_owned();
        world.borrow_mut().requests = vec![asked];
        let app = refreshed(&world);
        let page = app
            .state()
            .decision_window
            .clone()
            .map(|window| window.page)
            .expect("a page shows");
        assert_eq!(page.title, "Let the command line see every run?");
        let DecisionBody::Access { access } = &page.body else {
            panic!("an access page");
        };
        assert_eq!(
            access.can,
            [
                "See every run and its outcome",
                "Read their output and the packages Fix with hands an agent"
            ]
        );
        assert_eq!(
            access.cannot,
            [
                "Doesn\u{2019}t change which commands it can run",
                "Can\u{2019}t see secrets"
            ]
        );
        support::record_screen("engine-every-run-access", &app);
    }

    /// An agent's own Connect page: its pairing code, what it can do, and the switch that lets
    /// it run commands without approval, off.
    #[test]
    fn connect_agent() {
        let world = shared();
        let enrollment = serde_json::from_value(json!({
            "enrollment_id": "enr_01j8x3n1b3c5d7e9f1g3h5j7m1",
            "principal_id": decisions::AGENT,
            "name": "claude-code",
            "kind": "mcp",
            "display_name": "Claude Code",
            "client_version": "2.1.0",
            "claimed_info": {},
            "pairing_code": "482-913",
            "proposed_capabilities": overcoil_protocol::capabilities::proposed(
                overcoil_protocol::ops::ClientKind::Mcp
            )
            .unwrap(),
            "begun_at": "2026-09-15T07:59:00.000Z",
            "expires_at": "2026-09-15T08:09:00.000Z"
        }))
        .unwrap();
        world.borrow_mut().pending_enrollments = vec![enrollment];
        let app = refreshed(&world);
        let DecisionBody::Connect { connect } = body(&app) else {
            panic!("a connect page");
        };
        assert_eq!(
            connect.line,
            "Once connected, it can write commands and ask to run them."
        );
        assert!(connect.can.contains(
            &"Add and change command files in your folders. High-risk changes wait for your review"
                .to_owned()
        ));
        assert!(connect.can.contains(
            &"Ask to run commands. Each run passes every check, and asks you first when the command needs it"
                .to_owned()
        ));
        assert_eq!(
            connect.cannot,
            [
                "Can\u{2019}t approve anything: high-risk commands wait for you",
                "Can\u{2019}t see secrets"
            ]
        );
        let runs = connect.agent_runs.clone().expect("an agent's switch");
        assert!(runs.on);
        assert_eq!(runs.title, "Let agents run low-risk commands");
        assert_eq!(
            runs.detail,
            "Lets Claude Code run your low-risk commands without asking you, including ones that \
             use your saved secrets or protected folders. They run outside its own sandbox."
        );
        support::record_screen("engine-connect-agent", &app);

        // The same while low-risk commands ask before using secrets or protected folders.
        world.borrow_mut().runtime.settings.approval.access = true;
        let app = refreshed(&world);
        support::record_screen("engine-connect-agent-asking", &app);
    }

    /// The switch on an agent's own Connect page is read by its Connect: on, as it starts, the
    /// challenge binds the enrollment with `runs.without_approval` granted beside it, whatever
    /// setup's was, and off it grants nothing. Raycast's page has none, nor has an agent's whose
    /// request asks for no runs, which could hold no such grant.
    #[test]
    fn connect_agent_switch_grants_with_the_connection() {
        use overcoil_app::core::Decision;
        use overcoil_protocol::ops::Capability;
        let world = shared();
        let enrollment = |name: &str, kind: &str, id: &str| {
            serde_json::from_value::<overcoil_protocol::decisions::PendingEnrollment>(json!({
                "enrollment_id": id,
                "principal_id": decisions::AGENT,
                "name": name,
                "kind": kind,
                "display_name": name,
                "client_version": "1.0",
                "claimed_info": {},
                "pairing_code": "482-913",
                "proposed_capabilities": ["catalogue.read", "runs.request"],
                "begun_at": "2026-09-15T07:59:00.000Z",
                "expires_at": "2026-09-15T08:09:00.000Z"
            }))
            .unwrap()
        };
        world.borrow_mut().pending_enrollments = vec![enrollment(
            "claude-code",
            "mcp",
            "enr_01j8x3n1b3c5d7e9f1g3h5j7m2",
        )];
        let mut app = refreshed(&world);
        let DecisionBody::Connect { connect } = body(&app) else {
            panic!("a connect page");
        };
        let on = connect.agent_runs.unwrap();
        assert!(on.on);
        app.dispatch(Action::SetAgentRuns { on: false }).unwrap();
        app.dispatch(Action::Decide).unwrap();
        assert!(matches!(
            world.borrow().challenges.last(),
            Some(Decision::EnrollClient(decision))
                if decision.grants == [Capability::RunsWithoutApproval]
        ));

        let token = support::ask(&app);
        app.dispatch(Action::PresenceCancelled { token }).unwrap();
        app.dispatch(on.toggle).unwrap();
        let DecisionBody::Connect { connect } = body(&app) else {
            panic!("a connect page");
        };
        assert!(!connect.agent_runs.unwrap().on);
        app.dispatch(Action::Decide).unwrap();
        assert!(matches!(
            world.borrow().challenges.last(),
            Some(Decision::EnrollClient(decision)) if decision.grants.is_empty()
        ));

        let world = shared();
        let mut reads = enrollment("codex", "mcp", "enr_01j8x3n1b3c5d7e9f1g3h5j7m4");
        reads.proposed_capabilities = vec![Capability::CatalogueRead];
        world.borrow_mut().pending_enrollments = vec![reads];
        let DecisionBody::Connect { connect } = body(&refreshed(&world)) else {
            panic!("a connect page");
        };
        assert_eq!(connect.agent_runs, None);

        let world = shared();
        world.borrow_mut().pending_enrollments = vec![enrollment(
            "raycast",
            "raycast",
            "enr_01j8x3n1b3c5d7e9f1g3h5j7m3",
        )];
        let app = refreshed(&world);
        let DecisionBody::Connect { connect } = body(&app) else {
            panic!("a connect page");
        };
        assert_eq!(connect.agent_runs, None);
    }

    /// Decision Connect Stream Deck: a client asks to connect, with the pairing code it shows.
    #[test]
    fn connect() {
        let world = shared();
        let enrollment = serde_json::from_value(json!({
            "enrollment_id": "enr_01j8x3n1b3c5d7e9f1g3h5j7k9",
            "principal_id": decisions::AGENT,
            "name": "raycast",
            "kind": "raycast",
            "display_name": "Raycast",
            "client_version": "1.0",
            "claimed_info": {},
            "pairing_code": "123-456",
            "proposed_capabilities": ["catalogue.read", "runs.request"],
            "begun_at": "2026-09-15T07:59:00.000Z",
            "expires_at": "2026-09-15T08:09:00.000Z"
        }))
        .unwrap();
        world.borrow_mut().pending_enrollments = vec![enrollment];
        let app = refreshed(&world);
        // The client began the request, so the page shows its pairing code.
        assert!(matches!(
            body(&app),
            DecisionBody::Connect { connect }
                if connect.code.as_ref().is_some_and(|code| code.code == "123-456")
        ));
        assert_eq!(support::waiting(&app)[0].icon, WaitingIcon::Connect);
        support::record_screen("engine-connect", &app);
    }

    /// Decision Connect Stream Deck: the plugin asked to connect itself, so the page shows its
    /// pairing code beside what the connection can and can't do.
    #[test]
    fn connect_stream_deck() {
        let world = shared();
        let enrollment = serde_json::from_value(json!({
            "enrollment_id": "enr_01j8x3n1b3c5d7e9f1g3h5j7m1",
            "principal_id": "prn_01j8x3n1b3c5d7e9f1g3h5j7m1",
            "name": "stream-deck",
            "kind": "stream_deck",
            "display_name": "Stream Deck",
            "client_version": "0.5.0",
            "claimed_info": {},
            "pairing_code": "123-456",
            "proposed_capabilities": ["catalogue.read", "runs.request", "runs.observe_own", "keys.record"],
            "begun_at": "2026-09-15T07:59:00.000Z",
            "expires_at": "2026-09-15T08:09:00.000Z"
        }))
        .unwrap();
        world.borrow_mut().pending_enrollments = vec![enrollment];
        let app = refreshed(&world);
        let DecisionBody::Connect { connect } = body(&app) else {
            panic!("a Connect page");
        };
        assert_eq!(connect.icon, ConnectIcon::StreamDeck);
        assert_eq!(
            connect.code.map(|code| code.code).as_deref(),
            Some("123-456")
        );
        assert_eq!(
            connect.line,
            "The Overcoil plugin asked to connect a moment ago. Once connected, commands with a Stream Deck button can be put on keys in the Stream Deck app."
        );
        assert_eq!(
            connect.can,
            [
                "List and run the commands that have a Stream Deck button",
                "Show each run on its key: running, done or failed",
                "Record which commands its keys name",
            ]
        );
        assert_eq!(
            connect.cannot,
            [
                "Can\u{2019}t approve, change or schedule commands",
                "Can\u{2019}t see secrets, or runs it didn\u{2019}t start",
            ]
        );
        support::record_screen("engine-connect-stream-deck", &app);
    }

    /// Decision Folder Request: Claude Code asks to add a command folder Overcoil creates.
    #[test]
    fn folder_request() {
        let world = shared();
        world.borrow_mut().requests = vec![decisions::pending_request(
            "req_01j8x3n1b3c5d7e9f1g3h5j7k4",
            ClientRequestKind::RegisterRoot,
            json!({"name": "scripts", "path": "/Users/person/Projects/scripts", "create": true}),
        )];
        let app = refreshed(&world);
        let DecisionBody::Request { request } = body(&app) else {
            panic!("a request page");
        };
        assert_eq!(request.facts[0].icon, Some(FactIcon::Folder));
        assert_eq!(request.facts[1].icon, Some(FactIcon::Name));
        support::record_screen("engine-folder-request", &app);
    }

    /// The canvas's import: three secrets from secrets.yaml under the home folder, the last
    /// already saved, asked a minute before the samples' clock.
    fn secret_import_world() -> Rc<RefCell<World>> {
        let world = shared();
        {
            let mut held = world.borrow_mut();
            let mut request = decisions::pending_request(
                "req_01j8x3n1b3c5d7e9f1g3h5j7k6",
                ClientRequestKind::SecretImport,
                json!({"file": format!("{}/Documents/Code/harbor-core/secrets.yaml", support::SAMPLE_HOME),
                "entries": [
                    {"slot": "events_public_key", "key": "EVENTS_PUBLIC_KEY"},
                    {"slot": "events_secret_key", "key": "EVENTS_SECRET_KEY"},
                    {"slot": "metrics_personal_api_key", "key": "METRICS_API_KEY"},
                ]}),
            );
            request.created_at = "2026-09-15T08:00:00.000Z".to_owned();
            held.requests = vec![request];
            held.secrets = vec![decisions::saved_secret("metrics_personal_api_key")];
        }
        world
    }

    /// Decision Secret Import: Claude Code asks to save three secrets from a file.
    #[test]
    fn secret_import() {
        let world = secret_import_world();
        let mut app = support::core_at_home(&world);
        app.dispatch(Action::Refresh).unwrap();
        let DecisionBody::Secrets { secrets } = body(&app) else {
            panic!("a secrets page");
        };
        assert_eq!(secrets.from, "~/Documents/Code/harbor-core/secrets.yaml");
        support::record_screen("engine-secret-import", &app);
    }

    /// Decision Secret Typed: the command line asks to save the value typed into it.
    #[test]
    fn secret_typed() {
        let world = shared();
        let mut request = decisions::pending_request(
            "req_01j8x3n1b3c5d7e9f1g3h5j7k7",
            ClientRequestKind::SecretAdd,
            json!({"slot": "openai_api_key"}),
        );
        request.requester.name = "cli".to_owned();
        request.created_at = support::NOW.to_owned();
        world.borrow_mut().requests = vec![request];
        let app = refreshed(&world);
        assert!(matches!(body(&app), DecisionBody::Secrets { .. }));
        support::record_screen("engine-secret-typed", &app);
    }

    /// Decision Secret Import Partly Saved: after the touch, the import's third key wasn't in
    /// the file.
    #[test]
    fn secret_import_partly_saved() {
        use overcoil_protocol::decisions::{SecretImportFailure, SecretImportReason};
        let world = secret_import_world();
        world.borrow_mut().import_failures = vec![SecretImportFailure {
            entry: 2,
            slot: "metrics_personal_api_key".to_owned(),
            reason: SecretImportReason::KeyNotFound,
        }];
        let mut app = support::core_at_home(&world);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::Decide).unwrap();
        app.dispatch(Action::ConfirmPresence {
            presence: decisions::presence(),
            token: support::ask(&app),
        })
        .unwrap();
        let DecisionBody::Secrets { secrets } = body(&app) else {
            panic!("a secrets page");
        };
        assert!(secrets.done);
        support::record_screen("engine-secret-import-partly", &app);
    }

    /// Decision Settings Change: the settings file asks for two safety values, a looser approval
    /// key everywhere and a stricter retention key for one command.
    #[test]
    fn settings_change() {
        use overcoil_protocol::decisions::{
            PendingSetting, SettingDirection, SettingScope, SettingsPage,
        };
        let world = shared();
        titled(&world, "Weekly metrics report", None);
        let command = world.borrow_mut().command_mut().0.core.id.clone().unwrap();
        world.borrow_mut().settings_pages = vec![SettingsPage {
            page_id: "set_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            read: 4,
            read_at: support::NOW.to_owned(),
            changes: vec![
                PendingSetting {
                    key: "approval.needed_when.secret".to_owned(),
                    scope: SettingScope::Global,
                    in_force: json!(true),
                    asked: json!(false),
                    direction: SettingDirection::Looser,
                    reaches_new_commands: true,
                },
                PendingSetting {
                    key: "retention.run_payload_age_days".to_owned(),
                    scope: SettingScope::Command { name: command },
                    in_force: json!(30),
                    asked: json!(7),
                    direction: SettingDirection::Stricter,
                    reaches_new_commands: false,
                },
            ],
        }];
        let app = refreshed(&world);
        let DecisionBody::Settings { settings } = body(&app) else {
            panic!("a settings page");
        };
        assert_eq!(settings.rows.len(), 2);
        assert_eq!(
            settings.rows[1].scope,
            strings::settings_for("Weekly metrics report")
        );
        support::record_screen("engine-settings-change", &app);
    }

    /// Decision Retention Request: Claude Code asks to keep less run history.
    #[test]
    fn retention_request() {
        let world = shared();
        world.borrow_mut().requests = vec![decisions::pending_request(
            "req_01j8x3n1b3c5d7e9f1g3h5j7k5",
            ClientRequestKind::Retention,
            json!({"artifact_budget_bytes": 524_288_000_u64, "artifact_max_age_ms": null,
                   "command_id": null, "metadata_only": false,
                   "run_max_age_ms": 2_592_000_000_u64, "run_max_count": 50,
                   "run_max_output_bytes": 10_485_760_u64}),
        )];
        let app = refreshed(&world);
        let DecisionBody::Request { request } = body(&app) else {
            panic!("a request page");
        };
        assert!(request.facts.iter().all(|row| row.icon.is_none()));
        support::record_screen("engine-retention-request", &app);
    }

    /// Decision Waiting Step: a flow's step parked on the person, with the steps before it done.
    #[test]
    fn waiting_step() {
        use overcoil_protocol::ops::StepLane;
        use support::flows;
        let mut listed = flows::waiting_step();
        // Parked four minutes before the samples' clock.
        listed.made_at = "2026-09-15T07:57:00.000Z".to_owned();
        let world = flows::world(vec![listed.clone()]);
        {
            let mut held = world.borrow_mut();
            // The canvas's flow, "Release", and its steps' children by their titles.
            flows::list_flow(&mut held);
            if let Some(authored) = held
                .commands
                .last_mut()
                .and_then(|flow| flow.authored.as_mut())
            {
                authored.title = "Release".to_owned();
            }
            let at = held.graphs[flows::FLOW_ID]
                .steps
                .iter()
                .position(|step| step.step == listed.step)
                .unwrap_or(0);
            // The canvas's steps, the one waiting "Your answer", as many done before it as the
            // fixture's flow has.
            let done = ["Build", "Deploy staging", "Smoke tests"];
            let title = |index: usize| match index.cmp(&at) {
                std::cmp::Ordering::Less => {
                    done[(done.len() + index).saturating_sub(at) % done.len()]
                }
                std::cmp::Ordering::Equal => "Your answer",
                std::cmp::Ordering::Greater => "Deploy production",
            };
            let graph = held.graphs.get_mut(flows::FLOW_ID).unwrap();
            let children: Vec<(usize, String)> = graph
                .steps
                .iter()
                .enumerate()
                .filter_map(|(index, step)| step.child.clone().map(|child| (index, child)))
                .collect();
            for (index, child) in &children {
                let index = *index;
                if let Some(entry) = graph
                    .children
                    .iter_mut()
                    .find(|entry| &entry.command_id == child)
                {
                    entry.title = Some(title(index).to_owned());
                }
            }
            let steps: Vec<String> = held.graphs[flows::FLOW_ID]
                .steps
                .iter()
                .map(|step| step.step.clone())
                .collect();
            let at = steps
                .iter()
                .position(|step| *step == listed.step)
                .unwrap_or(0);
            let rows = steps
                .iter()
                .enumerate()
                .map(|(index, step)| {
                    let lane = match index.cmp(&at) {
                        std::cmp::Ordering::Less => StepLane::Settled,
                        std::cmp::Ordering::Equal => StepLane::Parked,
                        std::cmp::Ordering::Greater => StepLane::Pending,
                    };
                    let mut row = support::flow_runs::row(step, lane);
                    if index == at {
                        row.items = listed.items.clone();
                    }
                    if lane == StepLane::Settled {
                        // Each step before the waiting one took 1m 12s.
                        row.began_at = Some("2026-10-16T05:00:00.000Z".to_owned());
                        row.settled_at = Some("2026-10-16T05:01:12.000Z".to_owned());
                    }
                    row
                })
                .collect();
            held.step_rows.insert(flows::FLOW_RUN.to_owned(), rows);
        }
        let mut app = refreshed(&world);
        let page = support::waiting(&app)
            .iter()
            .find(|row| matches!(row.page, DecisionPage::Step { .. }))
            .map(|row| row.open.clone())
            .expect("the waiting step waits");
        app.dispatch(page).unwrap();
        let DecisionBody::Step { step } = body(&app) else {
            panic!("a step page");
        };
        // "Release · started <time> · waiting <how long>".
        let page = app
            .state()
            .decision_window
            .clone()
            .map(|window| window.page)
            .unwrap();
        let line = support::words_of(&page.asked);
        assert!(line.starts_with("Release \u{b7} started "), "{line}");
        assert!(line.ends_with(" \u{b7} waiting 4 min"), "{line}");
        assert_eq!(page.title, "Your answer");
        let waiting = step
            .steps
            .iter()
            .find(|line| line.mark == StepLineMark::Waiting)
            .expect("one step waits");
        assert_eq!(waiting.state, overcoil_app::core::strings::STEP_WAITING);
        // Each row is its child's title, a step done with how long it took.
        assert!(
            step.steps
                .iter()
                .all(|line| !line.title.starts_with("Step "))
        );
        if let Some(done) = step
            .steps
            .iter()
            .find(|line| line.mark == StepLineMark::Done)
        {
            assert_eq!(done.state, "1m 12s");
        }
        support::record_screen("engine-waiting-step", &app);
    }

    /// The canvas's morning cleanup's title, summary and file, whose steps call `children`.
    fn morning_file(world: &Rc<RefCell<World>>, children: &[crate::flow_approval::cases::Child]) {
        titled(
            world,
            "Morning cleanup",
            Some(
                "Scans developer caches and worktrees, clears the large caches and removes clean, merged worktrees.",
            ),
        );
        {
            // The flow's own file, calling its three steps' commands, and no folder, which the
            // canvas's flow names none of.
            let mut held = world.borrow_mut();
            let id = held.command_mut().1.core.id.clone().unwrap();
            let mut lines = vec![
                "---".to_owned(),
                "overcoil: 2".to_owned(),
                format!("id: \"{id}\""),
                "name: morning-cleanup".to_owned(),
                "title: Morning cleanup".to_owned(),
                "description: Scans developer caches and worktrees, clears the large caches and removes clean, merged worktrees.".to_owned(),
                "risk: low".to_owned(),
                "timeout_seconds: 3600".to_owned(),
                "---".to_owned(),
                String::new(),
                "# Morning cleanup".to_owned(),
                String::new(),
                "## Run".to_owned(),
                String::new(),
                "```flow".to_owned(),
                "steps:".to_owned(),
            ];
            for child in children {
                lines.push(format!("  - id: {}", child.step));
                lines.push(format!(
                    "    command: {{id: \"{}\", name: {}}}",
                    child.id, child.name
                ));
            }
            lines.push("```".to_owned());
            let mut source = support::file_with(&held, &[]);
            source.content = lines.join("\n") + "\n";
            source.size = source.content.len() as u64;
            let (_, show) = held.command_mut();
            if let Some(authored) = show.authored.as_mut() {
                authored.cwd = None;
            }
            held.sources.insert(id, source);
        }
    }

    /// Decision Approve Flow Inner Flow: the canvas's morning cleanup, whose last step is a
    /// low-risk sub-flow of two commands, one with a saved secret, listed under it.
    #[test]
    fn approve_flow_inner_flow() {
        use crate::inner_flow::cases::{STEPS, canvas, inside, listed};
        let world = canvas();
        morning_file(&world, &STEPS);
        written_by(&world, "claude-code", decisions::AGENT);
        let app = refreshed(&world);
        assert_eq!(
            inside(&app)[2],
            [
                listed("Measure free space", None),
                listed("Post the report to Slack", Some("uses slack_token")),
            ]
        );
        support::record_screen("engine-approve-flow-inner", &app);
    }

    /// Decision Approve Flow: the canvas's morning cleanup, which Claude Code proposed, with its
    /// three steps, the last one's child needing no approval and having none, so the tap approves
    /// it with the flow; then the same page with its code shown, the Run block still its last
    /// panel.
    #[test]
    fn approve_flow() {
        use crate::flow_approval::cases::{Child, morning_cleanup, steps};
        use overcoil_app::core::strings;
        const CANVAS: [Child; 3] = [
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
                step: "worktrees",
                id: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a23",
                name: "remove-merged-worktrees",
                title: "Remove clean, merged worktrees",
                approved: false,
                needs_approval: false,
            },
        ];
        let world = morning_cleanup(&CANVAS);
        morning_file(&world, &CANVAS);
        written_by(&world, "claude-code", decisions::AGENT);
        let mut app = refreshed(&world);
        assert_eq!(support::waiting(&app)[0].words, "Proposed by Claude Code");
        let DecisionBody::Review { review } = body(&app) else {
            panic!("a review page");
        };
        assert_eq!(
            review.run_block.map(|block| block.head),
            Some(strings::run_block_head("flow"))
        );
        assert_eq!(
            steps(&app),
            [
                (CANVAS[0].title, strings::STEP_RUNS_AUTOMATICALLY),
                (CANVAS[1].title, strings::STEP_RUNS_AUTOMATICALLY),
                (CANVAS[2].title, strings::STEP_APPROVED_WITH_FLOW),
            ]
            .map(|(child, runs)| (child.to_owned(), runs.to_owned()))
        );
        support::record_screen("engine-approve-flow", &app);
        app.dispatch(Action::ToggleRunCode).unwrap();
        let DecisionBody::Review { review } = body(&app) else {
            panic!("a review page");
        };
        assert!(review.run_block.is_some_and(|block| block.shown));
        support::record_screen("engine-approve-flow-shown", &app);
    }

    /// Lists six commands waiting for approval, after what the world lists.
    fn six_waiting(world: &Rc<RefCell<World>>) {
        let titles = [
            "Clear developer caches",
            "Summarize open pull requests",
            "Fetch Slack feedback",
            "Weekly metrics report",
            "Deploy staging",
            "Mark Slack messages as read",
        ];
        let mut held = world.borrow_mut();
        let template = held.commands[0].clone();
        let root = template.core.root.clone();
        for (index, title) in titles.into_iter().enumerate() {
            let mut command = support::titled(
                &template,
                &format!("c1a2b3c4-0000-4000-8000-0000000003{index:02}"),
                &format!("waiting-{index:02}"),
                title,
                &root,
            );
            command.core.review_state = Some(ReviewState::NeedsReview);
            command.core.needs_approval = Some(true);
            command.core.disabled = false;
            // The decision window reads each one's file.
            let mut show = held.shows[0].clone();
            show.core = command.core.clone();
            held.shows.push(show);
            held.commands.push(command);
        }
    }

    /// Menu Separate Sections: a running flow, six commands waiting and five runs that ended, the
    /// first of them under the question Stop asks too, then Recent alone and Needs you alone. The
    /// label and the icon count all six, whatever the menu has room to show.
    #[test]
    fn menu_sections() {
        use crate::cleanup::helpers as flow;
        let world = flow::world();
        flow::no_stop(&world);
        six_waiting(&world);
        let running = world.borrow().history[0].clone();
        canvas_recent(&world);
        {
            let mut held = world.borrow_mut();
            let last = held.history.last().unwrap().clone();
            let mut fifth = held.runs[last.run_id.as_ref().unwrap()].clone();
            fifth.run_id = "run_01j8x9a0b2c4d6e8f0g2h4j009".to_owned();
            fifth.command.title = Some("Clear developer caches".to_owned());
            fifth.command.id = "7c1e0d2a-4b3f-4e5a-9c8d-1f2e3a4b5c09".to_owned();
            let mut entry = held.run_entry(&fifth.run_id, fifth.state, "");
            entry.command_id = Some(fifth.command.id.clone());
            held.runs.insert(fifth.run_id.clone(), fifth);
            held.history.push(entry);
            held.history.insert(0, running);
            held.history_page = 50;
        }
        let mut app = refreshed(&world);
        app.dispatch(Action::CloseDecisions).ok();
        let menu = app.state().menu.clone().expect("the menu shows");
        assert_eq!(
            (menu.running.len(), menu.needs_you.len(), menu.recent.len()),
            (1, 6, 5)
        );
        assert_eq!(
            menu.needs_you_label.as_deref(),
            Some("Needs you \u{b7} 6"),
            "every one counts"
        );
        assert_eq!(menu.icon.label, strings::status_item_label(6, 1, 0));
        support::record_screen("engine-menu-sections", &app);
        app.dispatch(menu.running[0].stop.clone().unwrap().action.unwrap())
            .unwrap();
        assert!(
            app.state().menu.clone().unwrap().running[0]
                .stop_question
                .is_some()
        );
        support::record_screen("engine-menu-sections-stop-question", &app);

        let world = windows::world();
        canvas_recent(&world);
        world.borrow_mut().history_page = 50;
        let app = refreshed(&world);
        let menu = app.state().menu.clone().unwrap();
        assert!(menu.running.is_empty() && menu.needs_you.is_empty());
        assert_eq!((menu.running_label, menu.needs_you_label), (None, None));
        assert_eq!(menu.recent.len(), 4);
        support::record_screen("engine-menu-sections-recent", &app);

        let world = windows::world();
        six_waiting(&world);
        world.borrow_mut().history.clear();
        let mut app = refreshed(&world);
        app.dispatch(Action::CloseDecisions).ok();
        let menu = app.state().menu.clone().unwrap();
        assert!(menu.running.is_empty() && menu.recent.is_empty());
        assert_eq!((menu.running_label, menu.recent_label), (None, None));
        assert_eq!(menu.needs_you.len(), 6);
        support::record_screen("engine-menu-sections-needs-you", &app);
    }

    /// Decision Skip Clean-up: the canvas's Release, which Codex stopped a minute ago, its first
    /// clean-up step running for 12 seconds and its second still to come, opened from its row in
    /// the menu's Running.
    #[test]
    fn skip_cleanup() {
        let world = crate::cleanup::helpers::world();
        let mut app = refreshed(&world);
        let open = crate::cleanup::helpers::row(&app).open;
        app.dispatch(open).unwrap();
        let window = app
            .state()
            .decision_window
            .clone()
            .expect("the window opens");
        assert_eq!(window.title, overcoil_app::core::strings::STOPPING);
        let DecisionBody::Cleanup { cleanup } = body(&app) else {
            panic!("a clean-up page");
        };
        assert_eq!(cleanup.steps.len(), 3);
        assert_eq!(cleanup.cleanup.len(), 2);
        support::record_screen("engine-skip-cleanup", &app);
    }

    /// Menu Notifications Off, Menu Notifications Refused and Menu Notifications Blocked: the row first in Needs you over a
    /// changed command, counted with it, and "Asking" while the request waits.
    #[test]
    fn menu_notifications() {
        use overcoil_protocol::ops::Notifications;
        let world = windows::world();
        crate::schedules_window::helpers::canvas(&world);
        decisions::proposed(&world);
        canvas_recent(&world);
        for (state, name) in [
            (Notifications::NotAsked, "engine-menu-notifications-off"),
            (Notifications::Asking, "engine-menu-notifications-asking"),
            (Notifications::Refused, "engine-menu-notifications-refused"),
            (Notifications::Off, "engine-menu-notifications-blocked"),
        ] {
            world.borrow_mut().runtime.notifications = state;
            let mut app = refreshed(&world);
            app.dispatch(Action::CloseDecisions).unwrap();
            let menu = app.state().menu.clone().expect("the menu shows");
            assert!(menu.notifications.is_some());
            let counted = strings::engine_menu_needs_you(menu.needs_you.len() + 1);
            assert_eq!(menu.needs_you_label, Some(counted));
            support::record_screen(name, &app);
        }
    }

    /// Menu Bar Menu, with the icon's states: what waits, a run that runs, the runs that ended
    /// and the counts of each window's rows, the canvas's schedules counted "2 active · 1
    /// paused".
    #[test]
    fn menu() {
        let world = windows::world();
        crate::schedules_window::helpers::canvas(&world);
        decisions::proposed(&world);
        decisions::naming_secret(&world, "ga_api_key");
        titled(&world, "Fetch Slack feedback", None);
        canvas_recent(&world);
        let mut app = refreshed(&world);
        // The menu opens nothing by itself; the decision window that opened is closed.
        app.dispatch(Action::CloseDecisions).unwrap();
        let menu = app.state().menu.clone().expect("the menu shows");
        assert!(menu.icon.needs_you && !menu.icon.running);
        // The canvas's Recent: a scheduled, a stopped, a failed and a manual row, each with its
        // mark's tone, which alone says how it ended, then when it ended and who started it.
        let recent: Vec<(String, Tone, String)> = menu
            .recent
            .iter()
            .map(|row| (row.title.clone(), row.tone, windows::words_of(&row.line)))
            .collect();
        assert_eq!(
            recent,
            [
                (
                    "Fetch Slack feedback",
                    Tone::Success,
                    "<time> \u{b7} scheduled"
                ),
                ("Morning cleanup", Tone::Neutral, "<time> \u{b7} Codex"),
                (
                    "Weekly metrics report",
                    Tone::Failure,
                    "<time> \u{b7} Claude Code"
                ),
                (
                    "Mark Slack messages as read",
                    Tone::Success,
                    "<time> \u{b7} manually"
                ),
            ]
            .map(|(title, tone, line)| (title.to_owned(), tone, line.to_owned()))
        );
        assert_eq!(
            menu.schedules.detail.as_deref(),
            Some("2 active \u{b7} 1 paused")
        );
        support::record_screen("engine-menu", &app);

        // The idle icon: nothing waits and nothing runs.
        let world = windows::world();
        let app = refreshed(&world);
        let menu = app.state().menu.clone().unwrap();
        assert!(!menu.icon.needs_you && !menu.icon.running);
        assert_eq!(menu.icon.label, strings::status_item_label(0, 0, 0));
        support::record_screen("engine-menu-idle", &app);

        // A run that runs: the coil flows, and the count is said in words and the menu only.
        let world = windows::world();
        {
            let mut held = world.borrow_mut();
            let run_id = held.runs.keys().next().unwrap().clone();
            held.runs.get_mut(&run_id).unwrap().state = RunState::Running;
            held.history = vec![held.run_entry(&run_id, RunState::Running, "A run.")];
        }
        let app = refreshed(&world);
        let menu = app.state().menu.clone().unwrap();
        assert!(menu.icon.running && !menu.icon.needs_you);
        assert_eq!(menu.icon.label, strings::status_item_label(0, 1, 0));
        assert_eq!(menu.running.len(), 1);
        support::record_screen("engine-menu-running", &app);

        // Menu Row Schedules Paused: none active and two paused.
        let world = windows::world();
        {
            use crate::schedules_window::helpers::{CACHES, SLACK, canvas};
            canvas(&world);
            let mut held = world.borrow_mut();
            held.set_schedule(SLACK, ScheduleState::Paused, Some("person"), Some(1));
            held.set_schedule(
                CACHES,
                ScheduleState::NeedsReview,
                Some("file_changed"),
                Some(1),
            );
        }
        let app = refreshed(&world);
        let row = app.state().menu.clone().unwrap().schedules;
        assert_eq!(row.detail.as_deref(), Some("2 paused"));
        assert_eq!(row.action, Action::from(WindowAction::OpenSchedulesWindow));
        support::record_screen("engine-menu-schedules-paused", &app);
    }

    /// Schedules Window: the canvas's four schedules, two on, one paused and one under review.
    #[test]
    fn schedules_window() {
        let world = windows::world();
        crate::schedules_window::helpers::canvas(&world);
        let mut app = refreshed(&world);
        app.dispatch(Action::from(WindowAction::OpenSchedulesWindow))
            .unwrap();
        let window = app
            .state()
            .schedules_window
            .clone()
            .expect("the window opens");
        assert_eq!(window.rows.len(), 4);
        support::record_screen("engine-schedules", &app);
    }

    /// Schedules Edit: the canvas's four schedules with Fetch Slack feedback's timing open in
    /// the panel under its row, weekly on Monday to Friday at 09:00.
    #[test]
    fn schedules_edit() {
        use crate::schedules_window::helpers::SLACK;
        let world = windows::world();
        crate::schedules_window::helpers::canvas(&world);
        let mut app = refreshed(&world);
        app.dispatch(Action::from(WindowAction::OpenSchedulesWindow))
            .unwrap();
        app.dispatch(Action::from(WindowAction::SchedulesEdit {
            schedule_id: SLACK.to_owned(),
        }))
        .unwrap();
        let window = app
            .state()
            .schedules_window
            .clone()
            .expect("the window opens");
        let panel = window.rows[0].editor.clone().expect("the panel is open");
        assert_eq!(panel.times, ["09:00"]);
        assert_eq!(
            panel.days.iter().filter(|day| day.selected).count(),
            5,
            "Monday to Friday"
        );
        support::record_screen("engine-schedules-edit", &app);
    }

    /// Result Success and Result Failure: a run's result window. The run finished in 14s with
    /// the canvas's file, checks and 18 lines of output, then failed with exit 1 after 31s on
    /// the canvas's three lines, with Fix with's default target set. Each routine's report agrees
    /// with its run, so neither shows the outcome pair, and the command runs on its own, so Run
    /// again draws the circular arrow.
    #[test]
    fn result_windows() {
        let world = windows::world();
        titled(&world, "Fetch Slack feedback", None);
        windows::approved_automatic(&world);
        let lines: Vec<String> = (1..=18)
            .map(|line| format!("fetch-feedback: step {line} of 18"))
            .collect();
        let lines: Vec<(&str, &str)> = lines.iter().map(|line| ("stdout", line.as_str())).collect();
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
                    "summary": "Saved 12 new messages from #ideas.",
                    "deliverables": [{
                        "path": format!("{}/Feedback/2026-11-24.md", support::SAMPLE_HOME),
                        "label": "Feedback"
                    }],
                    "checks": [
                        {"name": "Every new message is in the file", "ok": true},
                        {"name": "The next run starts after the newest message", "ok": true}
                    ]
                })),
                lines: &lines,
            },
        );
        let run_id = world.borrow().runs.keys().next().unwrap().clone();
        let mut app = support::core_at_home(&world);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::CloseDecisions).ok();
        app.dispatch(Action::from(WindowAction::OpenResult {
            run_id: run_id.clone(),
        }))
        .unwrap();
        let window = app
            .state()
            .result_window
            .clone()
            .expect("the result window opens");
        assert!(window.output.as_ref().unwrap().folded);
        assert_eq!(window.output.as_ref().unwrap().size, "18 lines");
        assert!(window.fix_with.is_none());
        assert!(window.outcome.is_none());
        assert_eq!(window.files.len(), 1);
        assert_eq!(window.files[0].folder, "~/Feedback");
        assert_eq!(window.checks.len(), 2);
        assert_eq!(window.checks_title.as_deref(), Some("Checks"));
        assert_eq!(window.checks_caption.as_deref(), Some("2 of 2 passed"));
        assert!(!window.run_again.unwrap().touch_id);
        support::record_screen("engine-result-success", &app);

        let world = windows::world();
        titled(&world, "Weekly metrics report", None);
        windows::approved_automatic(&world);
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
                    "summary": "Step 2 stopped: report.py couldn\u{2019}t read Linear\u{2019}s reply."
                })),
                lines: &[
                    ("stdout", "report.py: collecting week 47"),
                    ("stdout", "report.py: requesting issues from Linear"),
                    ("stderr", "report.py: KeyError: 'cycle' in parse_issues()"),
                ],
            },
        );
        {
            let mut held = world.borrow_mut();
            held.runtime.settings.agent.agent = Some(overcoil_protocol::ops::AgentName::ClaudeCode);
            held.runtime.settings.agent.terminal = overcoil_protocol::ops::AgentTerminal::Iterm;
        }
        let mut app = refreshed(&world);
        app.dispatch(Action::CloseDecisions).ok();
        app.dispatch(Action::from(WindowAction::OpenResult {
            run_id: run_id.clone(),
        }))
        .unwrap();
        // The window asks what is on this Mac; the canvas's Mac has every target, iTerm the
        // default terminal, so the split button carries its terminal mark.
        app.dispatch(Action::FixTargetsFound {
            targets: crate::fix_press::helpers::every_target(),
            terminal: Some(overcoil_app::core::TerminalApp::Iterm),
        })
        .unwrap();
        let window = app.state().result_window.clone().unwrap();
        assert!(!window.output.as_ref().unwrap().folded);
        assert_eq!(window.output.as_ref().unwrap().lines.len(), 3);
        assert_eq!(
            window.output.as_ref().unwrap().exit.as_deref(),
            Some("Exit code 1 \u{b7} this command accepts 0")
        );
        assert!(window.outcome.is_none());
        assert!(window.fix_with.is_some());
        assert!(!window.run_again.unwrap().touch_id);
        support::record_screen("engine-result-failure", &app);

        // Result Copied: the moment after Copy details, its check and "Copied" in its place.
        let mut app = app;
        app.dispatch(window.copy_details.action).unwrap();
        crate::copied::helpers::accepted(&mut app);
        let window = app.state().result_window.clone().unwrap();
        assert_eq!(window.copy_details.label, strings::COPIED);
        assert!(window.copy_details_copied);
        support::record_screen("engine-result-copied", &app);
    }

    /// A run that failed and printed nothing: the Output panel stays for its exit code.
    #[test]
    fn result_silent_failure() {
        let world = windows::world();
        titled(&world, "Prune worktrees", None);
        windows::approved_automatic(&world);
        windows::end_run(
            &world,
            &windows::Ending {
                state: RunState::Failed,
                started_at: "2026-09-15T07:00:00.000Z",
                seconds: 2,
                exit_code: 1,
                report: None,
                lines: &[],
            },
        );
        let run_id = world.borrow().runs.keys().next().unwrap().clone();
        let mut app = refreshed(&world);
        app.dispatch(Action::CloseDecisions).ok();
        app.dispatch(Action::from(WindowAction::OpenResult { run_id }))
            .unwrap();
        let output = app.state().result_window.clone().unwrap().output.unwrap();
        assert_eq!(output.label, strings::RESULT_OUTPUT);
        assert_eq!(
            output.empty.as_deref(),
            Some(strings::RESULT_PRINTED_NOTHING)
        );
        assert!(output.lines.is_empty() && output.fold.is_none());
        assert_eq!(
            output.exit.as_deref(),
            Some("Exit code 1 \u{b7} this command accepts 0")
        );
        support::record_screen("engine-result-silent-failure", &app);
    }

    /// Result Message: a run whose file is its message, shown in full, with the link it reports;
    /// its output is the same text, so no output panel. Then files that keep their cards, one at
    /// the top of the artifact directory with no folder and one under it, and a long file line.
    #[test]
    fn result_message() {
        let message = [
            "Good morning. Three things need you today.",
            "",
            "1. Review pull request 100. It changes how sign-in retries after a timeout, and two people wait for it.",
            "2. Answer the design question in #ideas about the empty state.",
            "3. The nightly build failed once and passed on the retry. The log is at https://ci.example.com/builds/200.",
            "",
            "Nothing else changed overnight.",
        ];
        let lines: Vec<(&str, &str)> = message.iter().map(|line| ("stdout", *line)).collect();
        let world = windows::world();
        titled(&world, "Morning message", None);
        windows::approved_automatic(&world);
        let report = |files: serde_json::Value| {
            json!({
                "overcoil_result": 2,
                "status": "complete",
                "summary": "Wrote today\u{2019}s message.",
                "deliverables": files,
                "checks": [],
                "findings": null,
                "links": [{
                    "label": "Pull request 100",
                    "url": "https://code.example.com/acme/app/pull/100"
                }],
            })
        };
        let show = |files: serde_json::Value, lines: &[(&str, &str)]| {
            windows::end_run(
                &world,
                &windows::Ending {
                    state: RunState::Succeeded,
                    started_at: "2026-09-15T07:00:00.000Z",
                    seconds: 14,
                    exit_code: 0,
                    report: Some(report(files)),
                    lines,
                },
            );
            let run_id = world.borrow().runs.keys().next().unwrap().clone();
            let mut app = support::core_at_home(&world);
            app.dispatch(Action::Refresh).unwrap();
            app.dispatch(Action::CloseDecisions).ok();
            app.dispatch(Action::from(WindowAction::OpenResult { run_id }))
                .unwrap();
            app
        };
        windows::keep_artifact(&world, "message.md", message.join("\n").as_bytes());
        windows::keep_artifact(&world, "chart.png", b"\x89PNG\r\n");
        windows::keep_artifact(&world, "charts/week.png", b"\x89PNG\r\n");

        let app = show(json!([{"path": "message.md", "label": "Message"}]), &lines);
        let window = app.state().result_window.clone().unwrap();
        assert_eq!(window.files[0].text.as_deref(), Some(&*message.join("\n")));
        assert_eq!(window.links.len(), 1);
        assert_eq!(window.output, None);
        support::record_screen("engine-result-message", &app);

        let app = show(
            json!([
                {"path": "chart.png", "label": "Chart"},
                {"path": "charts/week.png", "label": "Week"}
            ]),
            &[(
                "stdout",
                "chart: drew 10 days from the saved numbers, and left out the days with none",
            )],
        );
        let window = app.state().result_window.clone().unwrap();
        assert!(window.files.iter().all(|file| file.text.is_none()));
        assert_eq!(window.files[0].folder, "");
        assert!(!window.output.unwrap().folded);
        support::record_screen("engine-result-cards", &app);
    }

    /// Secrets Window: three saved secrets, one no command uses, under the add row; then Replace's
    /// field open under slack_token, Delete's question asked for github_token, which no command
    /// uses, and the window with nothing saved.
    #[test]
    fn secrets_window() {
        let world = windows::world();
        titled(&world, "Fetch Slack feedback", None);
        {
            // The canvas's secrets: one used by Weekly metrics report, one by no command and one
            // by Fetch Slack feedback and Mark Slack messages as read, each saved on its own day.
            let mut held = world.borrow_mut();
            let template = held.commands[0].clone();
            let root = template.core.root.clone();
            let fetch = template.core.id.clone().unwrap();
            let weekly = support::titled(
                &template,
                "c1a2b3c4-0000-4000-8000-0000000000b1",
                "weekly-metrics-report",
                "Weekly metrics report",
                &root,
            );
            let mark = support::titled(
                &template,
                "c1a2b3c4-0000-4000-8000-0000000000b2",
                "mark-slack-read",
                "Mark Slack messages as read",
                &root,
            );
            let saved = |mut entry: overcoil_protocol::ops::SecretEntry, day: &str| {
                entry.created_at = format!("{day}T09:00:00.000Z");
                entry.value_set_at = entry.created_at.clone();
                entry
            };
            let mut slack = saved(windows::secret("slack_token", Some(&fetch)), "2026-11-18");
            slack
                .referenced_by
                .extend(windows::secret("slack_token", mark.core.id.as_deref()).referenced_by);
            held.secrets = vec![
                slack,
                saved(
                    windows::secret("ga_api_key", weekly.core.id.as_deref()),
                    "2026-11-24",
                ),
                saved(windows::secret("github_token", None), "2026-11-03"),
            ];
            held.commands.extend([weekly, mark]);
        }
        let mut app = refreshed(&world);
        app.dispatch(Action::from(WindowAction::OpenSecretsWindow))
            .unwrap();
        let window = app
            .state()
            .secrets_window
            .clone()
            .expect("the Secrets window opens");
        assert_eq!(window.rows.len(), 3);
        assert_eq!(
            windows::words_of(&window.rows[2].line),
            "Used by Fetch Slack feedback, Mark Slack messages as read \u{b7} saved <time>"
        );
        // Replace and Delete only open something; what they open asks for Touch ID.
        assert!(!window.rows[0].replace.touch_id && !window.rows[0].delete.touch_id);
        support::record_screen("engine-secrets", &app);

        app.dispatch(Action::from(WindowAction::SecretsReplace {
            name: "slack_token".to_owned(),
        }))
        .unwrap();
        let window = app.state().secrets_window.clone().unwrap();
        assert!(window.replacing.expect("the field opens").save.touch_id);
        support::record_screen("engine-secrets-replace", &app);

        app.dispatch(Action::from(WindowAction::SecretsCancel))
            .unwrap();
        app.dispatch(Action::from(WindowAction::SecretsDelete {
            name: "github_token".to_owned(),
        }))
        .unwrap();
        let window = app.state().secrets_window.clone().unwrap();
        assert!(window.replacing.is_none());
        assert!(window.deleting.expect("the question asks").confirm.touch_id);
        // The add row shows in every state of the window, empty with Save off, and its Save
        // asks for Touch ID.
        let adding = window.add_row;
        assert_eq!(adding.name, "");
        assert_eq!(adding.hint, strings::SECRETS_WINDOW_NAME_HINT);
        assert!(adding.save.touch_id && adding.save.off);
        support::record_screen("engine-secrets-delete", &app);

        // With nothing saved, the row sits over "No secrets saved yet.".
        world.borrow_mut().secrets.clear();
        app.dispatch(Action::from(WindowAction::CloseSecretsWindow))
            .unwrap();
        let mut app = refreshed(&world);
        app.dispatch(Action::from(WindowAction::OpenSecretsWindow))
            .unwrap();
        let window = app.state().secrets_window.clone().unwrap();
        assert_eq!(window.empty.as_deref(), Some(strings::SECRETS_WINDOW_EMPTY));
        support::record_screen("engine-secrets-empty", &app);
    }

    /// Commands Window: the commands folder by folder, each with its switches and actions, and
    /// Commands Remove Folder: the question Remove asks under the Work folder's header.
    #[test]
    fn commands_window() {
        use overcoil_protocol::ops::{RootEntry, RootState};
        let world = windows::world();
        titled(&world, "Fetch Slack feedback", None);
        {
            // The canvas's folders: Commands in ~/Overcoil, and Work in ~/Code/work-commands.
            let mut held = world.borrow_mut();
            let root = "Commands".to_owned();
            let work = "Work".to_owned();
            held.roots[0].name = root.clone();
            held.roots[0].path = format!("{}/Overcoil", support::SAMPLE_HOME);
            held.roots.push(RootEntry {
                root_id: "root_01j8x2z0a2b4c6d8e0f2g4h6w1".to_owned(),
                name: work.clone(),
                path: format!("{}/Code/work-commands", support::SAMPLE_HOME),
                state: RootState::Available,
                registered_at: "2026-10-02T09:00:00.000Z".to_owned(),
                writable: true,
            });
            for entry in &mut held.commands {
                entry.core.root = root.clone();
                entry.core.source.root = root.clone();
            }
            // The canvas's other rows: a version waiting, one turned off and one archived.
            let template = held.commands[0].clone();
            let mut waiting = support::titled(
                &template,
                "c1a2b3c4-0000-4000-8000-0000000000a1",
                "weekly-metrics-report",
                "Weekly metrics report",
                &root,
            );
            waiting.core.review_state = Some(ReviewState::NeedsReview);
            waiting.core.needs_approval = Some(true);
            let mut off = support::titled(
                &template,
                "c1a2b3c4-0000-4000-8000-0000000000a2",
                "mark-slack-read",
                "Mark Slack messages as read",
                &work,
            );
            off.core.disabled = true;
            off.core.disabled_at = Some("2026-09-14T08:00:00.000Z".to_owned());
            let mut archived = support::titled(
                &template,
                "c1a2b3c4-0000-4000-8000-0000000000a3",
                "standup-notes",
                "Standup notes",
                &root,
            );
            archived.core.review_state = Some(ReviewState::Archived);
            archived.core.archived_at = Some("2026-11-02T09:00:00.000Z".to_owned());
            // Version 4 waits: the approval in force is the third.
            if let Some(approval) = waiting.core.approval.as_mut() {
                approval.generation = 3;
            }
            let mut deploy = support::titled(
                &template,
                "c1a2b3c4-0000-4000-8000-0000000000a4",
                "deploy-staging",
                "Deploy staging",
                &root,
            );
            deploy.core.review_state = Some(ReviewState::Approved);
            deploy.core.needs_approval = Some(true);
            deploy.core.effective_policy = Some(RunPolicy::Confirm);
            deploy.core.buttons = vec![Button::Raycast, Button::StreamDeck];
            let mut summarize = support::titled(
                &template,
                "c1a2b3c4-0000-4000-8000-0000000000a5",
                "summarize-pull-requests",
                "Summarize open pull requests",
                &work,
            );
            summarize.core.review_state = Some(ReviewState::Proposed);
            summarize.core.needs_approval = Some(false);
            summarize.core.buttons = Vec::new();
            // The canvas's first row runs on its own on its schedule, weekdays at 9:00, with a
            // Raycast button.
            {
                let first = &mut held.commands[0];
                first.core.review_state = Some(ReviewState::Approved);
                first.core.effective_policy = Some(RunPolicy::AllowScoped);
                first.core.buttons = vec![Button::Raycast];
            }
            let first_id = held.commands[0].core.id.clone().unwrap();
            for schedule in &mut held.schedules {
                schedule.command_id = first_id.clone();
            }
            for detail in held.schedule_details.values_mut() {
                detail.schedule.command_id = first_id.clone();
                detail.schedule.timing = serde_json::from_value(json!({
                    "kind": "weekly",
                    "days": ["monday", "tuesday", "wednesday", "thursday", "friday"],
                    "times": ["09:00"],
                    "time_zone": "Europe/Belgrade"
                }))
                .unwrap();
            }
            waiting.core.buttons = Vec::new();
            off.core.buttons = Vec::new();
            // The decision window reads the waiting version's file.
            let mut show = held.shows[0].clone();
            show.core = waiting.core.clone();
            held.shows.push(show);
            held.commands
                .extend([waiting, deploy, summarize, off, archived]);
        }
        let mut app = support::core_at_home(&world);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::CloseDecisions).ok();
        app.dispatch(Action::from(WindowAction::OpenCommandsWindow))
            .unwrap();
        let window = app
            .state()
            .commands_window
            .clone()
            .expect("the Commands window opens");
        let headers: Vec<(&str, Option<&str>, &str)> = window
            .folders
            .iter()
            .map(|folder| {
                (
                    folder.name.as_str(),
                    folder.path.as_deref(),
                    folder.count.as_str(),
                )
            })
            .collect();
        assert_eq!(
            headers,
            [
                ("Commands", Some("~/Overcoil"), "\u{b7} 3 commands"),
                ("Work", Some("~/Code/work-commands"), "\u{b7} 2 commands"),
            ]
        );
        let lines: Vec<&str> = window
            .folders
            .iter()
            .flat_map(|folder| &folder.rows)
            .map(|row| row.line.as_str())
            .collect();
        assert_eq!(
            lines,
            [
                "Runs automatically \u{b7} weekdays at 9:00",
                "Waiting for your approval \u{b7} version 4",
                "Touch ID on every run",
                "Runs without approval",
                "Turned off",
            ]
        );
        // Each row's actions as the canvas draws them: Run, Disable or Enable and Archive, or
        // Review and Archive for the waiting version, with Run off on the row turned off.
        let actions: Vec<(Option<bool>, Option<RowIcon>, bool, bool)> = window
            .folders
            .iter()
            .flat_map(|folder| &folder.rows)
            .map(|row| {
                (
                    row.run.as_ref().map(|run| run.action.is_some()),
                    row.lifecycle.as_ref().map(|button| button.icon),
                    row.review.is_some(),
                    row.archive.is_some(),
                )
            })
            .collect();
        assert_eq!(
            actions,
            [
                (Some(true), Some(RowIcon::Disable), false, true),
                (None, None, true, true),
                (Some(true), Some(RowIcon::Disable), false, true),
                (Some(true), Some(RowIcon::Disable), false, true),
                (Some(false), Some(RowIcon::Enable), false, true),
            ]
        );
        assert_eq!(
            windows::words_of(&window.archived[0].line),
            "Archived <time> \u{b7} from Commands"
        );
        assert_eq!(
            window.note.as_deref(),
            Some(
                "Turning on Raycast or Deck for an approved command, enabling, restoring and adding a folder ask for Touch ID."
            )
        );
        // Each header has Show in Finder before Remove, and the full paths are the help of the
        // shortened ones and of the archived row's "from".
        let full: Vec<Option<&str>> = window
            .folders
            .iter()
            .map(|folder| folder.full_path.as_deref())
            .collect();
        assert_eq!(
            full,
            [
                Some(format!("{}/Overcoil", support::SAMPLE_HOME).as_str()),
                Some(format!("{}/Code/work-commands", support::SAMPLE_HOME).as_str()),
            ]
        );
        assert!(window.folders.iter().all(|folder| {
            folder
                .show_in_finder
                .as_ref()
                .is_some_and(|show| show.label == "Show in Finder" && !show.touch_id)
        }));
        assert_eq!(
            window.archived[0].full_path,
            Some(format!("{}/Overcoil", support::SAMPLE_HOME))
        );
        support::record_screen("engine-commands", &app);

        let remove = window.folders[1].remove.clone().expect("Work has Remove");
        assert!(!remove.touch_id);
        app.dispatch(remove.action).unwrap();
        let window = app.state().commands_window.clone().unwrap();
        let question = window.folders[1]
            .removing
            .clone()
            .expect("the question asks under Work");
        assert!(window.folders[0].removing.is_none());
        assert_eq!(question.title, "Remove the folder Work?");
        assert_eq!(
            question.message,
            "Overcoil stops reading ~/Code/work-commands, and its 2 commands stop and leave \
             this list. The folder and its files stay where they are."
        );
        assert!(!question.confirm.touch_id);
        support::record_screen("engine-commands-remove-folder", &app);
        app.dispatch(question.cancel.action).unwrap();

        // Commands Several Runs: the first command allows several and runs twice, one waits for
        // approval, Deploy staging runs one at a time, and the others allow several, one of them
        // running for most of a day.
        let ids: Vec<String> = window
            .folders
            .iter()
            .flat_map(|folder| &folder.rows)
            .map(|row| row.command_id.clone())
            .collect();
        let allow = |several: bool| {
            for entry in &mut world.borrow_mut().commands {
                let id = entry.core.id.as_ref();
                if [&ids[0], &ids[3], &ids[4]].iter().any(|on| id == Some(*on)) {
                    entry.core.allow_parallel_runs = several;
                }
            }
        };
        let kept = {
            let mut held = world.borrow_mut();
            // One page holds every run, as the runtime answers the menu's limit.
            held.history_page = 50;
            (held.runs.clone(), held.history.clone())
        };
        allow(true);
        for run_id in [
            "run_01j9t0a0b2c4d6e8f0g2h4j6s1",
            "run_01j9t0a0b2c4d6e8f0g2h4j6s2",
        ] {
            crate::command_runs::helpers::add_of(&world, &ids[0], run_id, RunState::Running);
        }
        let long = "run_01j9t0a0b2c4d6e8f0g2h4j6s3";
        crate::command_runs::helpers::add_of(&world, &ids[3], long, RunState::Running);
        world.borrow_mut().runs.get_mut(long).unwrap().started_at =
            Some("2026-09-14T10:12:00.000Z".to_owned());
        app.dispatch(Action::Refresh).unwrap();
        let shown = app.state().commands_window.clone().unwrap();
        let states: Vec<(String, Option<bool>)> = shown
            .folders
            .into_iter()
            .flat_map(|folder| folder.rows)
            .map(|row| {
                (
                    row.run_line.map_or(row.line, |line| line.words),
                    row.several.map(|several| several.filled),
                )
            })
            .collect();
        let state = |words: &str, on| (words.to_owned(), on);
        assert_eq!(
            states,
            [
                state("2 running \u{b7} several at once", Some(true)),
                state("Waiting for your approval \u{b7} version 4", None),
                state("Touch ID on every run", Some(false)),
                state("Running \u{b7} 21h 49m", Some(true)),
                state("Turned off", Some(true)),
            ]
        );
        support::record_screen("engine-commands-several", &app);
        allow(false);
        {
            let mut held = world.borrow_mut();
            (held.runs, held.history) = kept;
        }
        app.dispatch(Action::Refresh).unwrap();

        // Commands Running: the first command runs with Stop in Run's place, Deploy staging's Run
        // was just pressed, one run finished and one failed.
        use crate::command_runs::helpers::{add_of, becomes};
        let runs = [
            "run_01j9t0a0b2c4d6e8f0g2h4j6r1",
            "run_01j9t0a0b2c4d6e8f0g2h4j6r2",
            "run_01j9t0a0b2c4d6e8f0g2h4j6r3",
        ];
        add_of(&world, &ids[0], runs[0], RunState::Running);
        add_of(&world, &ids[3], runs[1], RunState::Running);
        add_of(&world, &ids[4], runs[2], RunState::Running);
        app.dispatch(Action::RefreshPending).unwrap();
        let ended = Some("2026-09-15T08:00:55.000Z");
        becomes(&world, runs[1], RunState::Succeeded, ended);
        becomes(&world, runs[2], RunState::Failed, ended);
        app.dispatch(Action::RefreshPending).unwrap();
        app.dispatch(Action::from(WindowAction::CommandsRun {
            command_id: ids[2].clone(),
        }))
        .unwrap();
        let rows = |app: &support::Core| -> Vec<(Option<String>, Option<RowIcon>)> {
            let window = app.state().commands_window.clone().unwrap();
            window
                .folders
                .into_iter()
                .flat_map(|folder| folder.rows)
                .map(|row| {
                    (
                        row.run_line.map(|line| line.words),
                        row.run.map(|run| run.icon),
                    )
                })
                .collect()
        };
        assert_eq!(
            rows(&app),
            [
                (Some("Running \u{b7} 12s".to_owned()), Some(RowIcon::Stop)),
                (None, None),
                (None, Some(RowIcon::Starting)),
                (
                    Some("Finished \u{b7} took 7s".to_owned()),
                    Some(RowIcon::Run)
                ),
                (Some("Failed".to_owned()), Some(RowIcon::Run)),
            ]
        );
        support::record_screen("engine-commands-running", &app);
        app.dispatch(Action::from(WindowAction::CommandsStopRun {
            run_id: runs[0].to_owned(),
        }))
        .unwrap();
        support::record_screen("engine-commands-stop-question", &app);
    }

    /// Connections Window Agent Grants: Claude Code with its scheduled-runs grant and allowed to
    /// run commands without approval, Codex not allowed, Raycast, Stream Deck, and the Terminal
    /// with access to every run.
    #[test]
    fn connections_window() {
        use overcoil_protocol::ops::{CapabilityGrantEntry, ClientKind};
        let world = windows::world();
        {
            let mut held = world.borrow_mut();
            let mut claude = windows::client("claude-code", ClientKind::Mcp, decisions::AGENT);
            claude.capability_grants = vec![
                serde_json::from_value::<CapabilityGrantEntry>(json!({
                    "capability": "runs.observe_scheduled",
                    "recorded_at": "2026-09-14T08:00:00.000Z"
                }))
                .unwrap(),
                serde_json::from_value::<CapabilityGrantEntry>(json!({
                    "capability": "runs.without_approval",
                    "recorded_at": "2026-09-14T08:00:00.000Z"
                }))
                .unwrap(),
            ];
            let mut clients = held.clients.clone().unwrap_or_default();
            clients.insert(0, claude);
            clients.push(windows::client(
                "stream-deck",
                ClientKind::StreamDeck,
                "prn_01j8x3p0a2b4c6d8e0f2g4h6d3",
            ));
            // The command-line tool, granted access to every run.
            let mut terminal =
                windows::client("cli", ClientKind::Cli, "prn_01j8x3p0a2b4c6d8e0f2g4h6d2");
            terminal.capability_grants = vec![
                serde_json::from_value::<CapabilityGrantEntry>(json!({
                    "capability": "runs.observe_all",
                    "recorded_at": "2026-09-14T08:00:00.000Z"
                }))
                .unwrap(),
            ];
            clients.push(terminal);
            held.clients = Some(clients);
        }
        // Under the sample home, so Raycast's folder reads with `~` as the canvas writes it.
        let mut app = support::core_at_home(&world);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(Action::from(WindowAction::OpenConnectionsWindow))
            .unwrap();
        // Stream Deck holds no plugin yet, so its row offers the installer.
        app.dispatch(Action::StreamDeckChecked {
            found: overcoil_app::core::StreamDeckFound {
                app_installed: true,
                plugin_version: None,
            },
        })
        .unwrap();
        let window = app
            .state()
            .connections_window
            .clone()
            .expect("the Connections window opens");
        assert_eq!(window.rows.len(), 5);
        // The shell keeps each row by its key, so no two rows share one.
        let keys: std::collections::BTreeSet<&str> =
            window.rows.iter().map(|row| row.key.as_str()).collect();
        assert_eq!(keys.len(), window.rows.len());
        assert_eq!(window.rows[4].name, "Terminal");
        assert_eq!(window.rows[4].line, "Runs commands and reads its own runs");
        assert_eq!(window.rows[3].grants[0].button.label, "Install plugin");
        let lines = |row: usize| -> Vec<(String, String, bool)> {
            window.rows[row]
                .grants
                .iter()
                .map(|grant| {
                    (
                        grant.label.clone(),
                        grant.button.label.clone(),
                        grant.button.touch_id,
                    )
                })
                .collect()
        };
        assert_eq!(
            lines(0),
            [
                (
                    "Sees scheduled runs".to_owned(),
                    "Withdraw".to_owned(),
                    false
                ),
                (
                    "Runs commands without approval".to_owned(),
                    "Withdraw".to_owned(),
                    false
                ),
            ]
        );
        assert_eq!(
            lines(1),
            [(
                "Runs only commands you approved".to_owned(),
                "Allow".to_owned(),
                true
            )]
        );
        assert!(lines(2).is_empty(), "Raycast reads no such grant");
        assert_eq!(
            window.rows[2]
                .folder
                .as_ref()
                .map(|folder| folder.path.as_str()),
            Some("~/Library/Application Support/Overcoil/exports/raycast")
        );
        assert_eq!(
            lines(4),
            [("Sees every run".to_owned(), "Withdraw".to_owned(), false)]
        );
        support::record_screen("engine-connections", &app);

        // Icon Button Copied: the moment after Raycast's Copy path, its check and its tooltip.
        let copy = window.rows[2].folder.clone().unwrap().copy;
        let mut app = app;
        app.dispatch(copy).unwrap();
        crate::copied::helpers::accepted(&mut app);
        let folder = app.state().connections_window.clone().unwrap().rows[2]
            .folder
            .clone()
            .unwrap();
        assert!(folder.copied);
        assert_eq!(folder.copy_label, strings::COPIED);
        support::record_screen("engine-connections-copied", &app);
    }

    /// Connections Window Not Connected: Claude Code with its scheduled-runs grant and Codex
    /// connected, and Raycast and Stream Deck, whose app is on the Mac, offering Connect.
    #[test]
    fn connections_window_not_connected() {
        use overcoil_protocol::ops::{CapabilityGrantEntry, ClientKind};
        let world = windows::world();
        {
            let mut held = world.borrow_mut();
            let mut claude = windows::client("claude-code", ClientKind::Mcp, decisions::AGENT);
            claude.capability_grants = vec![
                serde_json::from_value::<CapabilityGrantEntry>(json!({
                    "capability": "runs.observe_scheduled",
                    "recorded_at": "2026-09-14T08:00:00.000Z"
                }))
                .unwrap(),
            ];
            let clients = held.clients.get_or_insert_with(Vec::new);
            clients.retain(|client| client.kind != ClientKind::Raycast);
            clients.insert(0, claude);
        }
        let mut app = refreshed(&world);
        app.dispatch(Action::from(WindowAction::OpenConnectionsWindow))
            .unwrap();
        app.dispatch(Action::StreamDeckChecked {
            found: overcoil_app::core::StreamDeckFound {
                app_installed: true,
                plugin_version: None,
            },
        })
        .unwrap();
        let window = app
            .state()
            .connections_window
            .clone()
            .expect("the Connections window opens");
        let rows: Vec<_> = window
            .rows
            .iter()
            .map(|row| {
                (
                    row.name.as_str(),
                    row.pill.as_str(),
                    row.line.as_str(),
                    row.button
                        .as_ref()
                        .map(|button| (button.label.as_str(), button.touch_id))
                        .or(row.disconnect.as_ref().map(|button| {
                            assert_eq!(button.icon, RowIcon::Disconnect);
                            (button.label.as_str(), button.touch_id)
                        })),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (
                    "Claude Code",
                    "Connected",
                    "Runs commands and reads its own runs",
                    Some(("Disconnect", false))
                ),
                (
                    "Codex",
                    "Connected",
                    "Runs commands and reads its own runs",
                    Some(("Disconnect", false))
                ),
                (
                    "Raycast",
                    "Not connected",
                    "Puts commands with a Raycast button in Raycast",
                    Some(("Connect", true))
                ),
                (
                    "Stream Deck",
                    "Not connected",
                    "Puts commands with a Stream Deck button on its keys",
                    Some(("Connect", true))
                ),
            ]
        );
        assert_eq!(window.rows[0].grants[0].label, "Sees scheduled runs");
        support::record_screen("engine-connections-not-connected", &app);

        // Connections Agent Connect: Codex disconnected, with the switch its Connect reads.
        world
            .borrow_mut()
            .clients
            .get_or_insert_with(Vec::new)
            .retain(|client| client.name != "codex");
        app.dispatch(Action::Refresh).unwrap();
        let window = app.state().connections_window.clone().unwrap();
        assert_eq!(window.rows[1].name, "Codex");
        assert!(window.rows[1].agent_runs.as_ref().unwrap().on);
        support::record_screen("engine-connections-agent-connect", &app);
    }

    /// Stop Running Flows Question: disconnecting a client while a flow it started runs.
    #[test]
    fn stop_question() {
        use overcoil_protocol::ops::RequesterKind;
        let world = windows::world();
        {
            let mut held = world.borrow_mut();
            let mut flow = support::flow_runs::flow_run(windows::FLOW_RUN, RunState::Running);
            flow.requested_by.kind = RequesterKind::Principal;
            flow.requested_by.schedule_id = None;
            flow.requested_by.principal_id = Some(windows::CODEX.to_owned());
            let mut entry = held.run_entry(windows::FLOW_RUN, RunState::Running, "A run.");
            entry.principal_id = Some(windows::CODEX.to_owned());
            held.history.insert(0, entry);
            held.step_rows
                .insert(windows::FLOW_RUN.to_owned(), Vec::new());
            held.runs.insert(windows::FLOW_RUN.to_owned(), flow);
        }
        let mut app = refreshed(&world);
        app.dispatch(Action::from(WindowAction::ConnectionsDisconnect {
            principal_id: windows::CODEX.to_owned(),
        }))
        .unwrap();
        assert!(app.state().stop_question.is_some());
        support::record_screen("engine-stop-question", &app);
    }
}

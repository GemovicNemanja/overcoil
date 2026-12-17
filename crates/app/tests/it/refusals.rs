//! A refused approval's box (`spec/design/core-screens.md`, a refused approval) against the fake
//! runtime and approval channel: every `schedule_refused` reason `spec/scheduling/errors.json`
//! lists, and every other refusal a version's approval can get, said in the core's words, naming
//! the command or the step, with its one next step; a presence refusal stays the Touch ID
//! area's, and nothing on the page says the command is safe.

#[cfg(test)]
mod cases {
    use crate::decision_window::helpers::{no_straight_apostrophes, page_of, refreshed};
    use crate::flow_approval::cases::{CHILDREN, morning_cleanup, triage_waiting_for_a_person};
    use crate::support::{self, World};

    use std::cell::RefCell;
    use std::rc::Rc;

    use overcoil_app::core::{
        Action, ApprovalStage, DecisionPage, RefusalBoxView, WindowAction, strings,
    };
    use overcoil_protocol::ops::ReviewState;
    use serde_json::{Value, json};

    const TRIAGE: &str = "Weekly observability triage";
    const PICK_ID: &str = "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a52";

    /// The box the page shows once Approve is pressed and the challenge is refused with `code`,
    /// `details` and `field`.
    fn refused_with(
        world: &Rc<RefCell<World>>,
        code: &str,
        details: Value,
        field: Option<&str>,
    ) -> RefusalBoxView {
        let mut app = refreshed(world);
        let mut refusal = support::refusal(code, "The runtime\u{2019}s own sentence.");
        refusal.details = support::object(details);
        refusal.field = field.map(str::to_owned);
        world.borrow_mut().challenge_refusal = Some(refusal);
        app.dispatch(Action::Decide).unwrap_err();
        no_straight_apostrophes(&app);
        let page = page_of(&app);
        assert_eq!(
            page.stage,
            ApprovalStage::Deciding,
            "{code}: no footer line"
        );
        page.refused.expect("the refusal's box")
    }

    fn label(refused: &RefusalBoxView) -> Option<&str> {
        refused.action.as_ref().map(|action| action.label.as_str())
    }

    /// Every word a box shows keeps the rules for the app's words: the curly apostrophe, no
    /// ellipsis, and no claim that anything is safe.
    fn kept_to_the_rules(refused: &RefusalBoxView) {
        for words in [&refused.title, &refused.text] {
            assert!(
                !words.contains('\u{2026}') && !words.contains("..."),
                "{words}"
            );
            assert!(!words.contains('\''), "{words}");
            assert!(!words.to_lowercase().contains("safe"), "{words}");
        }
        if let Some(action) = &refused.action {
            assert!(!action.label.contains('\u{2026}'), "{}", action.label);
        }
    }

    /// Each `schedule_refused` reason of the registry has words of its own, never the fallback
    /// for a reason this app doesn't know, saying what happened, why and what to do, with the
    /// next step that matches; the entry and the step are named when the refusal names them.
    #[test]
    fn every_schedule_refusal_has_its_own_words_and_next_step() {
        let registry = overcoil_fixtures::spec_json("scheduling/errors.json").unwrap();
        let reasons: Vec<String> = registry["codes"][0]["details"]["properties"]["reason"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|reason| reason.as_str().unwrap().to_owned())
            .collect();
        let world = triage_waiting_for_a_person();
        for reason in &reasons {
            let mut details = json!({"reason": reason, "entry": 1});
            if reason == "flow_waits_for_person" {
                details["step"] = json!("pick");
                details["step_reason"] = json!("waiting_step");
            }
            let refused = refused_with(&world, "schedule_refused", details, None);
            kept_to_the_rules(&refused);
            assert_eq!(refused.title, strings::REFUSED_APPROVAL_TITLE, "{reason}");
            assert_ne!(refused.text, strings::REFUSED_SCHEDULE_OTHER, "{reason}");
            let (text, next) = match reason.as_str() {
                "generation_not_current" => (
                    strings::REFUSED_NOT_CURRENT.to_owned(),
                    strings::REFUSED_READ_AGAIN,
                ),
                "service_only" => (strings::refused_service(TRIAGE), strings::OPEN_FILE),
                "policy_not_allow_scoped" => (
                    strings::REFUSED_ASKS_EVERY_RUN.to_owned(),
                    strings::OPEN_FILE,
                ),
                "scope_does_not_cover" => {
                    (strings::refused_inputs(TRIAGE, Some(1)), strings::OPEN_FILE)
                }
                "revision_stale" => (
                    strings::REFUSED_SCHEDULE_STALE.to_owned(),
                    strings::REFUSED_READ_AGAIN,
                ),
                "state_mismatch" => (
                    strings::REFUSED_SCHEDULE_MOVED.to_owned(),
                    strings::REFUSED_READ_AGAIN,
                ),
                "allow_scoped_in_force" => (
                    strings::REFUSED_ALREADY_ALLOWED.to_owned(),
                    strings::REFUSED_READ_AGAIN,
                ),
                "risk_forbids_allow_scoped" => (strings::refused_risk(TRIAGE), strings::OPEN_FILE),
                "flow_waits_for_person" => (
                    strings::refused_waits(Some("Pick the issues")),
                    strings::OPEN_FILE,
                ),
                "flow_not_unattended" => (
                    strings::REFUSED_NOT_UNATTENDED.to_owned(),
                    strings::REFUSED_SHOW_IN_COMMANDS,
                ),
                "file_changed" => (
                    strings::refused_file_changed(TRIAGE),
                    strings::REFUSED_READ_AGAIN,
                ),
                "approval_differs" => (
                    strings::refused_approval_differs(TRIAGE),
                    strings::REFUSED_READ_AGAIN,
                ),
                other => panic!("{other} has no words in this test"),
            };
            assert_eq!(refused.text, text, "{reason}");
            assert_eq!(label(&refused), Some(next), "{reason}");
        }
        assert_eq!(reasons.len(), 12, "a new reason gets words and a case here");
        // Without the entry, the inputs' refusal speaks of its schedule.
        let refused = refused_with(
            &world,
            "schedule_refused",
            json!({"reason": "scope_does_not_cover"}),
            None,
        );
        assert_eq!(refused.text, strings::refused_inputs(TRIAGE, None));
    }

    /// `flow_not_unattended` names the step its verdict names, by its command's title, with
    /// what stops it, for each reason the record schema gives.
    #[test]
    fn a_flow_that_cant_run_unattended_names_the_step_and_why() {
        let world = triage_waiting_for_a_person();
        let pick = "Pick the issues";
        for (step_reason, text, next) in [
            (
                "step_grant",
                strings::refused_step_grant(pick),
                strings::REFUSED_SHOW_IN_COMMANDS,
            ),
            (
                "sensitive_parameter",
                strings::refused_sensitive(pick),
                strings::OPEN_FILE,
            ),
            (
                "sub_flow",
                strings::refused_sub_flow(pick),
                strings::REFUSED_SHOW_IN_COMMANDS,
            ),
            (
                "child_changed",
                strings::refused_step_changed(pick),
                strings::REFUSED_SHOW_IN_COMMANDS,
            ),
            (
                "waiting_step",
                strings::refused_waits(Some(pick)),
                strings::OPEN_FILE,
            ),
        ] {
            let refused = refused_with(
                &world,
                "schedule_refused",
                json!({"reason": "flow_not_unattended", "entry": 1, "step": "pick",
                       "step_reason": step_reason}),
                None,
            );
            kept_to_the_rules(&refused);
            assert_eq!(refused.text, text, "{step_reason}");
            assert!(refused.text.contains(pick), "{step_reason}");
            assert_eq!(label(&refused), Some(next), "{step_reason}");
        }
        assert_eq!(
            strings::refused_step_changed("Reduce a week of observability data"),
            "Its schedule runs it with nobody there, but the step Reduce a week of observability data changed and isn\u{2019}t approved yet. Approve Reduce a week of observability data first, then this flow."
        );
    }

    /// A step whose command waits on its own page is reviewed there: the next step reads
    /// "Review" and shows that page, and otherwise "Show in Commands" opens the Commands window.
    #[test]
    fn review_opens_the_steps_own_page_when_it_waits() {
        let world = triage_waiting_for_a_person();
        let mut app = refreshed(&world);
        let mut refusal = support::refusal("schedule_refused", "The runtime\u{2019}s sentence.");
        refusal.details = support::object(json!({"reason": "flow_not_unattended", "entry": 1,
            "step": "pick", "step_reason": "child_changed"}));
        world.borrow_mut().challenge_refusal = Some(refusal);
        app.dispatch(Action::Decide).unwrap_err();
        let refused = page_of(&app).refused.expect("the refusal's box");
        assert_eq!(
            refused.action.map(|action| action.action),
            Some(Action::from(WindowAction::OpenCommandsWindow))
        );
        // The step's command changed under the page, and now waits on a page of its own.
        world
            .borrow_mut()
            .set_review_state_of(PICK_ID, ReviewState::NeedsReview);
        app.dispatch(Action::Refresh).unwrap();
        let action = page_of(&app)
            .refused
            .and_then(|refused| refused.action)
            .expect("its next step");
        assert_eq!(action.label, strings::REFUSED_REVIEW);
        let review = Action::ShowDecision {
            page: DecisionPage::Command {
                command_id: PICK_ID.to_owned(),
            },
        };
        assert_eq!(action.action, review);
        app.dispatch(review).unwrap();
        assert_eq!(
            page_of(&app).key,
            DecisionPage::Command {
                command_id: PICK_ID.to_owned()
            }
        );
    }

    /// The other refusals a version's approval can get, each in its own words with its next
    /// step; one at a flow's child's entry names that child, and Read it again shows the page
    /// again, which leaves the box.
    #[test]
    fn every_other_refusal_has_its_own_words_and_next_step() {
        let world = triage_waiting_for_a_person();
        let cases = [
            (
                "revision_conflict",
                json!({"current_revision": null}),
                None,
                strings::refused_file_changed(TRIAGE),
                Some(strings::REFUSED_READ_AGAIN),
            ),
            (
                "command_invalid",
                json!({}),
                None,
                strings::refused_invalid(TRIAGE),
                Some(strings::OPEN_FILE),
            ),
            (
                "examples_failing",
                json!({"examples_revision": "r1", "verification_id": "ver_01j8x3n1b3c5d7e9f1g3h5j7k0"}),
                None,
                strings::refused_examples(TRIAGE),
                Some(strings::REFUSED_READ_AGAIN),
            ),
            (
                "not_approved",
                json!({"reason": "child_changed"}),
                None,
                strings::refused_not_approved(TRIAGE),
                Some(strings::REFUSED_READ_AGAIN),
            ),
            (
                "step_grant_exceeds_child",
                json!({"step": "pick", "command_id": PICK_ID, "reason": "scope"}),
                None,
                strings::refused_grant_exceeds("Pick the issues"),
                Some(strings::OPEN_FILE),
            ),
            (
                "reacknowledgment_refused",
                json!({"command_id": PICK_ID, "reason": "flow_needs_review"}),
                None,
                strings::REFUSED_REACKNOWLEDGMENT.to_owned(),
                Some(strings::REFUSED_READ_AGAIN),
            ),
            (
                "invalid_params",
                json!({}),
                Some("/params/decision"),
                strings::refused_schedule_entry("The runtime\u{2019}s own sentence."),
                Some(strings::OPEN_FILE),
            ),
            (
                "internal",
                json!({}),
                None,
                strings::refused_other("The runtime\u{2019}s own sentence."),
                None,
            ),
        ];
        for (code, details, field, text, next) in cases {
            let refused = refused_with(&world, code, details, field);
            kept_to_the_rules(&refused);
            assert_eq!(refused.title, strings::REFUSED_APPROVAL_TITLE, "{code}");
            assert_eq!(refused.text, text, "{code}");
            assert_eq!(label(&refused), next, "{code}");
        }

        // Read it again shows the page again, and the box goes with what it said.
        let mut app = refreshed(&world);
        world.borrow_mut().challenge_refusal = Some(support::refusal(
            "revision_conflict",
            "The file changed since it was read.",
        ));
        app.dispatch(Action::Decide).unwrap_err();
        let action = page_of(&app).refused.unwrap().action.unwrap().action;
        world.borrow_mut().challenge_refusal = None;
        app.dispatch(action).unwrap();
        assert_eq!(page_of(&app).refused, None);
    }

    /// A refusal at a flow's child's entry names that child: its saved examples, its file
    /// changed, or its approval missing, by the entry `approve_children` or `children` holds.
    #[test]
    fn a_refusal_at_a_childs_entry_names_the_child() {
        let world = morning_cleanup(&CHILDREN);
        let pruned = "Prune worktrees";
        let refused = refused_with(
            &world,
            "examples_failing",
            json!({"examples_revision": "r1", "verification_id": "ver_01j8x3n1b3c5d7e9f1g3h5j7k0"}),
            Some("/params/decision/approve_children/0"),
        );
        assert_eq!(refused.text, strings::refused_child_examples(pruned));
        let refused = refused_with(
            &world,
            "revision_conflict",
            json!({"current_revision": null}),
            Some("/params/decision/approve_children/0/executable_digest"),
        );
        assert_eq!(refused.text, strings::refused_child_changed_file(pruned));
        // `children` is ordered by command ID; the second is the clean-up's worktrees step.
        let refused = refused_with(
            &world,
            "not_approved",
            json!({"reason": "never_approved"}),
            Some("/params/decision/children/1"),
        );
        assert_eq!(refused.text, strings::refused_child_not_approved(pruned));
    }

    /// A presence refusal stays the Touch ID area's: no box, and the footer says it.
    #[test]
    fn a_presence_refusal_gets_no_box() {
        let world = triage_waiting_for_a_person();
        let mut app = refreshed(&world);
        world.borrow_mut().challenge_refusal = Some(support::presence_refused("expired"));
        app.dispatch(Action::Decide).unwrap_err();
        let page = page_of(&app);
        assert_eq!(page.refused, None);
        assert!(matches!(page.stage, ApprovalStage::Failed { .. }));
    }
}

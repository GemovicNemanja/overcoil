//! The menu's rows for the offers flows left (`spec/design/core-screens.md`, the menu): each named
//! by the item it was made for, at most three a flow and then one row for the rest, while the
//! section, the icon and the decision window's pager count every offer.

// Helpers in a cfg(test) module, so clippy reads them as test code (ENGINEERING.md §5).
#[cfg(test)]
mod cases {
    use std::cell::RefCell;
    use std::rc::Rc;

    use overcoil_app::core::{Action, DecisionPage, MenuView, WaitingIcon, strings};
    use overcoil_protocol::ops::{CommandSummary, PendingPerson, ReviewState};

    use crate::decision_window::helpers::{page_of, refreshed, window};
    use crate::support::{self, World, flows};

    const TRIAGE: (&str, &str) = ("5b0e1d2c-0000-4000-8000-0000000000a1", "Weekly triage");
    const SWEEP: (&str, &str) = ("5b0e1d2c-0000-4000-8000-0000000000a2", "Evening sweep");

    /// The ID of the offer made at the second `at`.
    fn offer_id(at: usize) -> String {
        format!("ofr_01j9f1e0f2g4h6j8k0m2n4p{at:03}")
    }

    /// An offer of "Fix issue" that `flow` made at the second `at`, for an item labelled `label`.
    fn offer((id, title): (&str, &str), at: usize, label: Option<&str>) -> PendingPerson {
        let summary = |id: &str, name: &str, title: &str| CommandSummary {
            id: id.to_owned(),
            root: "work".to_owned(),
            name: name.to_owned(),
            title: Some(title.to_owned()),
        };
        PendingPerson {
            offer_id: Some(offer_id(at)),
            flow: summary(id, "a-flow", title),
            child: summary(flows::REMOVE_ID, "fix-issue", "Fix issue"),
            item_label: label.map(str::to_owned),
            made_at: format!("2026-10-16T05:00:{at:02}.000Z"),
            ..flows::offer()
        }
    }

    /// A world where nothing waits but `offers`, which `offer.list` lists newest first.
    fn world(mut offers: Vec<PendingPerson>) -> Rc<RefCell<World>> {
        offers.sort_by(|a, b| b.made_at.cmp(&a.made_at));
        let world = flows::world(offers);
        world.borrow_mut().set_review_state(ReviewState::Approved);
        world
    }

    fn menu(app: &support::Core) -> MenuView {
        app.state().menu.clone().expect("the menu shows")
    }

    /// Each row's title and line.
    fn rows(menu: &MenuView) -> Vec<(&str, &str)> {
        menu.needs_you
            .iter()
            .map(|row| (row.title.as_str(), row.words.as_str()))
            .collect()
    }

    /// Menu Rows Offers: the canvas's eight offers of one flow, three rows and "5 more", which
    /// opens the fourth offer's page.
    #[test]
    fn a_flows_offers_are_three_rows_and_one_for_the_rest() {
        let labels = [
            "Search times out on large files",
            "Export fails without a page name",
            "Sign-in retries twice",
            "Dark mode resets",
            "Sync stalls",
            "Tabs reorder",
            "Undo skips a step",
            "Icons blur",
        ];
        let world = world(
            labels
                .iter()
                .enumerate()
                .map(|(at, label)| offer(TRIAGE, at, Some(label)))
                .collect(),
        );
        let mut app = refreshed(&world);
        app.dispatch(Action::CloseDecisions).ok();
        let shown = menu(&app);
        let line = "Fix issue \u{b7} Weekly triage offers it";
        assert_eq!(
            rows(&shown),
            [
                (labels[0], line),
                (labels[1], line),
                (labels[2], line),
                ("5 more", "Weekly triage offers them"),
            ]
        );
        assert!(
            shown
                .needs_you
                .iter()
                .all(|row| row.icon == WaitingIcon::Offer)
        );
        assert_eq!(
            shown.needs_you_label,
            Some(strings::engine_menu_needs_you(8))
        );
        assert_eq!(shown.icon.label, strings::status_item_label(8, 0, 0));
        support::record_screen("engine-menu-offers", &app);

        app.dispatch(shown.needs_you[3].open.clone()).unwrap();
        assert_eq!(
            page_of(&app).key,
            DecisionPage::Offer {
                offer_id: offer_id(3)
            }
        );
        assert_eq!(
            window(&app).position,
            Some(strings::decision_position(4, 8))
        );
    }

    /// With one left over its own row stands, never "1 more"; with three, nothing does.
    #[test]
    fn a_single_offer_left_over_keeps_its_row() {
        for count in 1..=4 {
            let world = world(
                (0..count)
                    .map(|at| offer(TRIAGE, at, Some(&format!("Issue {at}"))))
                    .collect(),
            );
            let shown = menu(&refreshed(&world));
            let titles: Vec<&str> = rows(&shown).iter().map(|(title, _)| *title).collect();
            let expected: Vec<String> = (0..count).map(|at| format!("Issue {at}")).collect();
            assert_eq!(titles, expected);
        }
    }

    /// Two flows' offers are counted apart, each kept in the window's order, a flow's remaining
    /// ones where its fourth would stand.
    #[test]
    fn each_flow_has_its_own_three() {
        let mut offers: Vec<PendingPerson> = (0..10)
            .step_by(2)
            .map(|at| offer(TRIAGE, at, Some(&format!("Issue {at}"))))
            .collect();
        offers.extend([1, 7, 9].map(|at| offer(SWEEP, at, Some(&format!("Folder {at}")))));
        let shown = menu(&refreshed(&world(offers)));
        let titles: Vec<&str> = rows(&shown).iter().map(|(title, _)| *title).collect();
        assert_eq!(
            titles,
            [
                "Issue 0", "Folder 1", "Issue 2", "Issue 4", "2 more", "Folder 7", "Folder 9"
            ]
        );
        assert_eq!(
            shown.needs_you_label,
            Some(strings::engine_menu_needs_you(8))
        );
    }

    /// An offer of no item is named by its command, and an item's text shows a control character
    /// it holds as an escape, as a run's inputs do.
    #[test]
    fn an_offer_with_no_label_is_named_by_its_command() {
        let shown = menu(&refreshed(&world(vec![
            offer(TRIAGE, 0, None),
            offer(TRIAGE, 1, Some("Fix\u{202e}ed")),
        ])));
        let rows = rows(&shown);
        assert_eq!(rows[0], ("Fix issue", "Weekly triage offers it"));
        assert!(!rows[1].0.contains('\u{202e}'), "{:?}", rows[1]);
    }
}

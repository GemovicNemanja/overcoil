//! A command's state for every condition of `spec/design/core-screens.md`, command states, the
//! precedence between conditions in the gates' order, and the one set of words a timing reads in.

use crate::support;

use overcoil_app::core::{CommandState, labels};
use overcoil_protocol::ops::{CatalogueState, CommandEntry, ReviewState};
use overcoil_protocol::scheduling::{Timing, Weekday};
use support::shared;

/// One condition: how the entry is set, and the chip it must show.
struct Condition {
    name: &'static str,
    catalogue: CatalogueState,
    review: Option<ReviewState>,
    disabled: bool,
    expected: CommandState,
}

const CONDITIONS: [Condition; 7] = [
    Condition {
        name: "valid, not yet admitted",
        catalogue: CatalogueState::Valid,
        review: Some(ReviewState::Proposed),
        disabled: false,
        expected: CommandState::Proposed,
    },
    Condition {
        name: "current admission covers the current digest",
        catalogue: CatalogueState::Valid,
        review: Some(ReviewState::Approved),
        disabled: false,
        expected: CommandState::Approved,
    },
    Condition {
        name: "a new-generation trigger fired",
        catalogue: CatalogueState::Valid,
        review: Some(ReviewState::NeedsReview),
        disabled: false,
        expected: CommandState::NeedsReview,
    },
    Condition {
        name: "current source fails checks",
        catalogue: CatalogueState::Invalid,
        review: None,
        disabled: false,
        expected: CommandState::Invalid,
    },
    Condition {
        name: "two files claim one identity",
        catalogue: CatalogueState::IdentityConflict,
        review: Some(ReviewState::Approved),
        disabled: false,
        expected: CommandState::Conflict,
    },
    Condition {
        name: "source unreachable",
        catalogue: CatalogueState::Unavailable,
        review: Some(ReviewState::Approved),
        disabled: false,
        expected: CommandState::Unavailable,
    },
    Condition {
        name: "a disable record is current",
        catalogue: CatalogueState::Valid,
        review: Some(ReviewState::Approved),
        disabled: true,
        expected: CommandState::Disabled,
    },
];

fn entry_for(template: &CommandEntry, condition: &Condition) -> CommandEntry {
    let mut entry = template.clone();
    entry.core.catalogue_state = condition.catalogue;
    entry.core.review_state = condition.review;
    entry.core.disabled = condition.disabled;
    if condition.catalogue != CatalogueState::Valid {
        entry.core.review_state = condition.review;
    }
    entry
}

#[test]
fn every_condition_has_its_state_and_label() {
    let world = shared();
    let template = world.borrow().commands[0].clone();
    for condition in &CONDITIONS {
        let entry = entry_for(&template, condition);
        let state = labels::state_of(&entry.core);
        assert_eq!(state, condition.expected, "{}", condition.name);
        assert!(!state.label().is_empty(), "{}", condition.name);
    }
}

#[test]
fn overlapping_conditions_follow_the_gate_order() {
    let world = shared();
    let template = world.borrow().commands[0].clone();
    let cases = [
        (
            CatalogueState::Unavailable,
            Some(ReviewState::Proposed),
            true,
            CommandState::Unavailable,
        ),
        (
            CatalogueState::IdentityConflict,
            Some(ReviewState::NeedsReview),
            true,
            CommandState::Conflict,
        ),
        (
            CatalogueState::UnsupportedVersion,
            Some(ReviewState::Approved),
            false,
            CommandState::Invalid,
        ),
        (
            CatalogueState::Missing,
            None,
            false,
            CommandState::Unavailable,
        ),
        (
            CatalogueState::Valid,
            Some(ReviewState::Proposed),
            true,
            CommandState::Proposed,
        ),
        (
            CatalogueState::Valid,
            Some(ReviewState::NeedsReview),
            true,
            CommandState::NeedsReview,
        ),
        (
            CatalogueState::Valid,
            Some(ReviewState::Rejected),
            false,
            CommandState::Proposed,
        ),
        (
            CatalogueState::Valid,
            Some(ReviewState::Archived),
            false,
            CommandState::Proposed,
        ),
        (CatalogueState::Valid, None, false, CommandState::Proposed),
        (
            CatalogueState::Valid,
            Some(ReviewState::Approved),
            true,
            CommandState::Disabled,
        ),
    ];
    for (catalogue, review, disabled, expected) in cases {
        let mut entry = template.clone();
        entry.core.catalogue_state = catalogue;
        entry.core.review_state = review;
        entry.core.disabled = disabled;
        assert_eq!(
            labels::state_of(&entry.core),
            expected,
            "{catalogue:?} {review:?} {disabled}"
        );
    }
}

#[test]
fn timings_read_in_the_one_set_of_words() {
    use overcoil_app::core::timing_words;
    assert_eq!(
        timing_words(&Timing::Daily {
            times: vec!["08:30".to_owned()],
            time_zone: "Europe/Belgrade".to_owned()
        }),
        "Every day at 8:30"
    );
    assert_eq!(
        timing_words(&Timing::Weekly {
            days: vec![Weekday::Friday],
            times: vec!["17:00".to_owned()],
            time_zone: "Europe/Belgrade".to_owned()
        }),
        "Fridays at 17:00"
    );
    assert_eq!(
        timing_words(&Timing::Weekly {
            days: vec![Weekday::Monday, Weekday::Wednesday],
            times: vec!["09:00".to_owned()],
            time_zone: "Europe/Belgrade".to_owned()
        }),
        "Mondays and Wednesdays at 9:00"
    );
    assert_eq!(
        timing_words(&Timing::Interval {
            anchor: "2026-09-15T08:00:00Z".to_owned(),
            every_seconds: 5400
        }),
        "Every 90 minutes"
    );
    assert_eq!(
        timing_words(&Timing::Once {
            local: "2026-10-01T09:00".to_owned(),
            time_zone: "Europe/Belgrade".to_owned()
        }),
        "Once on 2026-10-01 at 9:00"
    );
}

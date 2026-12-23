//! The attention item a flow raises (`ARCHITECTURE.md` §9.5; `spec/design/core-screens.md`,
//! notifications): whatever waits for the person under a flow run, an open offer, a waiting step
//! parked on the person or a step run waiting for its confirmation, posts under one item,
//! `flow.<run ID>`, keyed on the run's origin, the flow run a principal, a schedule or a
//! verification requested. The steps raise no item of their own, and the item clears once nothing
//! with that origin is open in `offer.list` or waiting in `run.pending`: an open offer whose child's
//! file, or whose flow's, is gone waits for nobody until the file is back.
//!
//! The items are read again from the rows after each evaluation of the flows, so an item opens
//! and clears with what the rows say, a restart included: the runtime keeps which items it
//! notified for its own life, so a condition that still holds after a restart notifies once more.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use overcoil_catalogue::Catalogue;
use overcoil_store::chain::StoreError;
use overcoil_store::open::Store;

use crate::notifications::{self, Notice};
use crate::server::Shared;

/// What one origin flow run has waiting for the person: its name, and whether everything
/// waiting is an offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Waiting {
    pub flow: String,
    pub offers_only: bool,
}

/// What waits for the person under each origin flow run, by the origin's run ID.
pub(crate) fn waiting(
    store: &Store,
    catalogue: &Catalogue,
) -> Result<BTreeMap<String, Waiting>, StoreError> {
    let mut waiting: BTreeMap<String, Waiting> = BTreeMap::new();
    let mut add = |store: &Store, flow_run_id: &str, offer: bool| -> Result<(), StoreError> {
        let Some(run) = store.run(flow_run_id)? else {
            return Ok(());
        };
        let origin = crate::ops::origin_of(store, &run)?;
        waiting
            .entry(origin.run_id)
            .and_modify(|waiting| waiting.offers_only &= offer)
            .or_insert(Waiting {
                flow: origin.name,
                offers_only: offer,
            });
        Ok(())
    };
    for row in store.waiting_steps()? {
        add(store, &row.instance.flow_run_id, false)?;
    }
    for flow_run_id in store.flows_awaiting_confirmation()? {
        add(store, &flow_run_id, false)?;
    }
    let mut files = super::person::Files::new(catalogue);
    for offer in store.open_offers()? {
        if !files.hold(store, &offer)? {
            continue;
        }
        add(store, &offer.instance.flow_run_id, true)?;
    }
    Ok(waiting)
}

/// The notice an origin's item posts: the flow waits for the person, or, when all it left is
/// offers, offers them a step. Either names the flow and never a step's inputs.
pub(crate) fn notice(origin_run_id: &str, waiting: &Waiting) -> Notice {
    if waiting.offers_only {
        notifications::offering_flow(origin_run_id, &waiting.flow)
    } else {
        notifications::waiting_flow(origin_run_id, &waiting.flow)
    }
}

/// Opens the item of each origin flow run with something waiting for the person, posting its
/// notice once, and clears the item of each with nothing waiting any more.
pub(crate) async fn reconcile(shared: &Arc<Shared>) {
    let catalogue = shared.catalogue();
    let read = shared
        .with_store(move |store| waiting(store, &catalogue))
        .await;
    let waiting = match read {
        Ok(Ok(waiting)) => waiting,
        Ok(Err(error)) => {
            crate::needs_you::read_failed(
                shared,
                crate::runtime_log::BackgroundRead::FlowAttention,
                &format!("reading what flows leave for the person failed: {error}"),
            );
            return;
        }
        Err(error) => {
            crate::needs_you::read_failed(
                shared,
                crate::runtime_log::BackgroundRead::FlowAttention,
                &format!("reading what flows leave for the person failed: {error}"),
            );
            return;
        }
    };
    let open: BTreeSet<String> = waiting
        .keys()
        .map(|origin| notifications::flow_item(origin))
        .collect();
    for item in shared
        .notified
        .open_with_prefix(&notifications::flow_item(""))
    {
        if !open.contains(&item) {
            shared.notified.clear(shared.notifier.as_ref(), &item);
        }
    }
    for (origin, waiting) in &waiting {
        shared.notified.open_once(
            shared.notifier.as_ref(),
            &notice(origin, waiting),
            shared.settings.when_something_needs_you(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_origin_that_left_only_offers_is_offered_a_step() {
        let offers = Waiting {
            flow: "Sweep".to_owned(),
            offers_only: true,
        };
        assert_eq!(
            notice("run_a", &offers),
            notifications::offering_flow("run_a", "Sweep")
        );
        let waits = Waiting {
            offers_only: false,
            ..offers
        };
        assert_eq!(
            notice("run_a", &waits),
            notifications::waiting_flow("run_a", "Sweep")
        );
    }
}

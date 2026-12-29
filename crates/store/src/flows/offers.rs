//! Offers: the row a step makes in place of a run, and the `offer.close`, `offer.take` and
//! `offer.dismiss` transactions. An offer authorizes nothing and settles its step when it is
//! made (decision 0018); it outlives its flow.

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use super::{
    FlowClock, FlowPoint, Instance, OFFER_COLUMNS, OFFERS_FROM, OfferRow, OfferState, read_offer,
    select_offer, stop_at,
};
use crate::chain::StoreError;
use crate::open::Store;
use crate::runs::{NewRun, Request, RequestDecision, RequestFacts, RequestOutcome, request_in};

/// The offer a step makes: the child and the generation the flow pinned, none for a child that runs
/// without approval, whose captured revision it rests on instead; the bound inputs, each
/// sensitive one as a commitment and never as a value, and how long it stays open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewOffer {
    pub offer_id: String,
    pub command_id: String,
    pub generation: Option<u64>,
    pub inputs_json: String,
    /// How long the offer stays open on the flow's clock, in milliseconds: the lifetime of the
    /// step that makes it (`spec/policy/flows.md`, offers).
    pub lifetime_ms: i64,
}

/// What the `offer.take` transaction did.
#[derive(Debug, Clone, PartialEq)]
pub enum TakeOutcome {
    /// No offer has the ID, or it is no longer open; nothing was written.
    NotOpen,
    /// The decision left the offer open: no run was recorded and nothing was written.
    LeftOpen,
    /// The request transaction's outcome. A created run took the offer in the same commit; a
    /// replay names the run that took it.
    Request(RequestOutcome),
}

/// Inserts the open offer of `instance`, made at the clock's instant and ending its
/// `lifetime_ms` later on the flow's clock.
pub(crate) fn insert_offer(
    tx: &rusqlite::Connection,
    offer: &NewOffer,
    instance: &Instance,
    dedupe_key: Option<&str>,
    now: &FlowClock,
) -> Result<(), StoreError> {
    let expires = now.after(offer.lifetime_ms);
    tx.execute(
        "INSERT INTO offers (offer_id, flow_run_id, step, items_json, command_id, generation,
            inputs_json, dedupe_key, state, made_at, expires_boot, expires_continuous_ms,
            expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'open', ?9, ?10, ?11, ?12)",
        params![
            offer.offer_id,
            instance.flow_run_id,
            instance.step,
            instance.items_json()?,
            offer.command_id,
            // The column holds no null. An offer that rests on no generation is read back so from
            // its flow's dispatch record, never from the 1 that stands here.
            offer.generation.map_or(Ok(1), |generation| {
                i64::try_from(generation).map_err(|_| StoreError::Invalid {
                    what: format!("generation {generation}"),
                })
            })?,
            offer.inputs_json,
            dedupe_key,
            now.wall_ms,
            expires.boot,
            expires.continuous_ms,
            expires.at,
        ],
    )?;
    Ok(())
}

impl Store {
    /// The `offer.close` transaction: each open offer whose end has passed on the continuous
    /// clock ([`FlowClock::has_passed`]) closes `expired`, and each other one for which `child_changed` answers true, its child
    /// no longer the one it rests on, closes `child_changed`, with
    /// `closed_at` the clock's instant, in one commit. Answers each closed offer with how it
    /// closed; with none, nothing is written.
    pub fn close_offers(
        &mut self,
        now: &FlowClock,
        mut child_changed: impl FnMut(&OfferRow) -> bool,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<Vec<(String, OfferState)>, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let open: Vec<OfferRow> = {
            let mut statement = tx.prepare(&format!(
                "SELECT {OFFER_COLUMNS} FROM {OFFERS_FROM} WHERE o.state = 'open'
                 ORDER BY o.made_at, o.rowid"
            ))?;
            statement
                .query_map([], read_offer)?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut closed = Vec::new();
        // The flow runs whose rows name a closed offer.
        let mut flows: Vec<String> = Vec::new();
        for offer in open {
            let state = if now.has_passed(&offer.expires) {
                OfferState::Expired
            } else if child_changed(&offer) {
                OfferState::ChildChanged
            } else {
                continue;
            };
            tx.execute(
                "UPDATE offers SET state = ?2, closed_at = ?3 WHERE offer_id = ?1",
                params![offer.offer_id, state.as_str(), now.wall_ms],
            )?;
            flows.push(offer.instance.flow_run_id);
            closed.push((offer.offer_id, state));
        }
        if closed.is_empty() {
            return Ok(closed);
        }
        stop_at(crash, FlowPoint::OfferCloseBeforeCommit)?;
        tx.commit()?;
        self.run_changes
            .extend(super::steps_changed_in(flows.iter().map(String::as_str)));
        stop_at(crash, FlowPoint::OfferCloseAfterCommit)?;
        Ok(closed)
    }

    /// The `offer.take` transaction, `decision.take_offer`: the request transaction for the app
    /// principal's run of the offer's child, and, when it creates the run, the offer `taken` in
    /// the same commit, with `closed_at` the request's instant and the run in `taken_run_id`. An
    /// offer that isn't open takes nothing, though a request ID already used is replayed or
    /// conflicts as for any request. `decide` answers none when the facts it reads say the offer
    /// is to stay open: the transaction then writes nothing and answers
    /// [`TakeOutcome::LeftOpen`].
    pub fn take_offer(
        &mut self,
        offer_id: &str,
        request: &Request,
        run: &NewRun,
        decide: impl FnOnce(&RequestFacts) -> Option<RequestDecision>,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<TakeOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let offer = select_offer(&tx, offer_id)?;
        let open = offer
            .as_ref()
            .is_some_and(|offer| offer.state == OfferState::Open);
        if !open {
            let used: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM request_dedup WHERE principal_id = ?1 AND request_id = ?2",
                    [&request.principal_id, &request.request_id],
                    |row| row.get(0),
                )
                .optional()?;
            if used.is_none() {
                return Ok(TakeOutcome::NotOpen);
            }
        }
        let Some((outcome, change)) =
            request_in(&tx, &*self.keys, &mut self.lockdown, request, run, decide)?
        else {
            // Dropping the transaction rolls back the run row written before the decision.
            return Ok(TakeOutcome::LeftOpen);
        };
        let Some(change) = change else {
            return Ok(TakeOutcome::Request(outcome));
        };
        tx.execute(
            "UPDATE offers SET state = 'taken', closed_at = ?2, taken_run_id = ?3
             WHERE offer_id = ?1 AND state = 'open'",
            params![offer_id, request.submitted_at, run.run_id],
        )?;
        stop_at(crash, FlowPoint::OfferTakeBeforeCommit)?;
        tx.commit()?;
        if let Some(offer) = offer.filter(|_| open) {
            self.run_changes
                .push(super::steps_changed(&offer.instance.flow_run_id));
        }
        self.run_changes.push(change);
        stop_at(crash, FlowPoint::OfferTakeAfterCommit)?;
        Ok(TakeOutcome::Request(outcome))
    }

    /// The `offer.dismiss` transaction, `decision.dismiss_offer`: an open offer becomes
    /// `dismissed` with `closed_at`, in one commit. Answers whether it was open.
    pub fn dismiss_offer(
        &mut self,
        offer_id: &str,
        at: i64,
        crash: &mut dyn FnMut(FlowPoint) -> bool,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(offer) = select_offer(&tx, offer_id)? else {
            return Ok(false);
        };
        let changed = tx.execute(
            "UPDATE offers SET state = 'dismissed', closed_at = ?2
             WHERE offer_id = ?1 AND state = 'open'",
            params![offer_id, at],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        stop_at(crash, FlowPoint::OfferDismissBeforeCommit)?;
        tx.commit()?;
        self.run_changes
            .push(super::steps_changed(&offer.instance.flow_run_id));
        stop_at(crash, FlowPoint::OfferDismissAfterCommit)?;
        Ok(true)
    }
}

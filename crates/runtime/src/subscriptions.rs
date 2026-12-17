//! Subscriptions (`spec/protocol/envelopes.md`) and the ones this runtime serves, `run.watch`
//! and the `schedules` and `attention` topics of `events.watch` (`spec/protocol/operations.md`).
//!
//! A subscription's events go out on its session's outbound channel, in order, numbered from 1.
//! Every event is read from the store after the commit that holds it returned: the store records
//! each run change once its commit returns ([`overcoil_store::runs::RunChange`]), the runtime
//! broadcasts it (`Shared::run_changes`), and a watch reads the run and its output again from the
//! store. A client that reconnects and watches again from the last `seq` it saw gets the same
//! chunks it would have seen live.
//!
//! A watch of a flow's run also sends `run.step` for each step row that changed: it holds the
//! rows as the subscription opened, reads them again after each commit that recorded a step
//! change of its flow ([`RunChange::Steps`]) or a state change that can change a row
//! (`StepWatch::reads_state_of`), and sends each row that differs from what it last held, in the
//! rows' order. Commits that return before the watch reads again are reported together, each row
//! as the last of them left it. The watch parses the flow's file again only when its bytes
//! change.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use overcoil_protocol::envelope::{Event, EventTag, ProtocolError};
use overcoil_protocol::frame;
use std::collections::BTreeMap;

use overcoil_protocol::ops::{
    AttentionChangedEvent, Capability, EndedReason, EventName, RunEndedEvent, RunOutputEvent,
    RunState, RunStateEvent, RunStepEvent, ScheduleChangedEvent, ScheduleCore, StepRow,
    SubscriptionEnded,
};
use overcoil_store::instant::to_time;
use overcoil_store::runs::{RunChange, RunRow, is_terminal};

use crate::chain::ChainView;
use crate::flows::steps::{ParsedFile, rows_now};
use crate::ops::{OUTPUT_RESPONSE_BYTES, chunk_of, process_outcome, run_state, task_outcome};
use crate::server::Shared;

/// A frame for the session's writer, with how many of its bytes are event bytes the session's
/// event budget holds until the frame is written.
pub type Outbound = (Vec<u8>, u64);

/// The most event bytes a session holds undelivered (`spec/protocol/envelopes.md`).
pub const MAX_EVENT_BYTES: u64 = 4 * 1024 * 1024;

/// How many chunks one store read hands a watch.
const OUTPUT_BATCH: usize = 200;

/// Where a run stands in its lifecycle, so a change a watch has already reported is never
/// reported again: `requested`, then `awaiting_confirmation`, `queued`, `starting`, `running`,
/// then a terminal state.
fn rank(state: &str) -> u8 {
    match state {
        "requested" => 0,
        "awaiting_confirmation" => 1,
        "queued" => 2,
        "starting" => 3,
        "running" => 4,
        _ => 5,
    }
}

/// What asks a subscription to end: the reason its `subscription.ended` gives, and the sender the
/// task acknowledges on once that event is queued.
pub type Stop = oneshot::Sender<(EndedReason, oneshot::Sender<()>)>;

/// How long a session that is shutting down waits for each subscription to queue its end.
pub const END_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Ends a subscription for `reason` and waits, at most [`END_WAIT`], until its
/// `subscription.ended` is queued. A subscription that has already ended is left as it is.
pub async fn end(stop: Stop, reason: EndedReason) {
    let (ack, acked) = oneshot::channel();
    if stop.send((reason, ack)).is_ok() {
        let _ = tokio::time::timeout(END_WAIT, acked).await;
    }
}

/// Sends one subscription's events in order.
pub struct Emitter {
    subscription_id: String,
    protocol: u32,
    seq: u64,
    out: mpsc::Sender<Outbound>,
    pending: Arc<AtomicU64>,
}

/// Why an event was not sent.
enum Unsent {
    /// The session holds too many undelivered event bytes.
    TooSlow,
    /// The event's frame alone is longer than [`MAX_EVENT_BYTES`], or no frame carries it, so
    /// nothing the client reads makes room for it.
    TooLarge,
    /// The session is gone.
    Closed,
}

impl Unsent {
    /// The reason the subscription ends with, or none when the session is gone.
    fn reason(&self) -> Option<EndedReason> {
        match self {
            Self::TooSlow => Some(EndedReason::ClientTooSlow),
            Self::TooLarge => Some(EndedReason::EventTooLarge),
            Self::Closed => None,
        }
    }
}

impl Emitter {
    pub fn new(
        subscription_id: String,
        protocol: u32,
        out: mpsc::Sender<Outbound>,
        pending: Arc<AtomicU64>,
    ) -> Self {
        Self {
            subscription_id,
            protocol,
            seq: 0,
            out,
            pending,
        }
    }

    /// The frame of the subscription's next event, or none when no frame carries it.
    fn frame<T: Serialize>(&self, event: EventName, data: &T) -> Option<Vec<u8>> {
        let event = Event {
            protocol: self.protocol,
            tag: EventTag::Event,
            subscription: Some(self.subscription_id.clone()),
            seq: self.seq + 1,
            event: event.as_str().to_owned(),
            data: serde_json::to_value(data)
                .ok()
                .and_then(|value| value.as_object().cloned())
                .unwrap_or_default(),
        };
        frame::encode(&serde_json::to_vec(&event).ok()?).ok()
    }

    /// Queues one event within the session's budget. An event that isn't queued takes no
    /// sequence number.
    async fn emit<T: Serialize>(&mut self, event: EventName, data: &T) -> Result<(), Unsent> {
        let bytes = match self.frame(event, data) {
            Some(bytes) if bytes.len() as u64 <= MAX_EVENT_BYTES => bytes,
            _ => return Err(Unsent::TooLarge),
        };
        let length = bytes.len() as u64;
        if self.pending.load(Ordering::SeqCst) + length > MAX_EVENT_BYTES {
            return Err(Unsent::TooSlow);
        }
        self.pending.fetch_add(length, Ordering::SeqCst);
        if self.out.send((bytes, length)).await.is_err() {
            self.pending.fetch_sub(length, Ordering::SeqCst);
            return Err(Unsent::Closed);
        }
        self.seq += 1;
        Ok(())
    }

    /// Queues the subscription's last event, whatever the budget holds.
    async fn end(&mut self, reason: EndedReason) {
        // A `subscription.ended` is a few dozen bytes, which every frame carries.
        if let Some(bytes) = self.frame(EventName::SubscriptionEnded, &SubscriptionEnded { reason })
        {
            self.seq += 1;
            let _ = self.out.send((bytes, 0)).await;
        }
    }

    /// Ends the subscription after an event could not be queued, with the reason that says why.
    /// A session that is gone is sent nothing.
    async fn end_unsent(&mut self, unsent: Unsent) {
        if let Some(reason) = unsent.reason() {
            self.end(reason).await;
        }
    }
}

/// Everything a `run.watch` task needs.
pub struct RunWatch {
    pub shared: Arc<Shared>,
    pub emitter: Emitter,
    pub run_id: String,
    pub include_output: bool,
    /// The last chunk sequence number the client has.
    pub after_seq: u64,
    /// The state the `run.watch` response reported.
    pub state: String,
    /// Subscribed before the run was read for the response, so no change is missed.
    pub changes: broadcast::Receiver<RunChange>,
    /// Fired once the response is queued, so no event precedes it.
    pub start: oneshot::Receiver<()>,
    pub stop: oneshot::Receiver<(EndedReason, oneshot::Sender<()>)>,
    /// The session's close signal.
    pub closed: watch::Receiver<bool>,
    /// Called once the subscription has ended, whatever ended it.
    pub on_end: Box<dyn FnOnce() + Send + Sync>,
    /// The capability granted apart the principal reads the run through, when it reads it only
    /// through one; the watch ends with `access_lost` once a withdrawal leaves the principal
    /// without it.
    pub through: Option<Through>,
    /// What the watch holds of a flow's run's steps. None for any other run.
    pub steps: Option<StepWatch>,
}

/// What a watch of a flow's run holds of its steps.
pub struct StepWatch {
    /// The step rows as the watch last saw them: as the subscription opened, then as its last
    /// `run.step` events sent them.
    pub rows: StepRows,
    /// The flow file as the last read of the rows parsed it.
    pub file: ParsedFile,
}

impl StepWatch {
    /// Whether a state change of the run `run_id` can change a row: a held row names it, or a
    /// held row's run is queued, which waits behind runs outside the flow that a commit of the
    /// flow never names.
    fn reads_state_of(&self, run_id: &str) -> bool {
        self.rows.values().any(|row| {
            row.run_state == Some(RunState::Queued)
                || row.run_id.as_deref() == Some(run_id)
                || row.handed_off_run_id.as_deref() == Some(run_id)
                || row.attempts.iter().any(|attempt| attempt.run_id == run_id)
                || row
                    .duplicate_of
                    .as_ref()
                    .is_some_and(|of| of.run_id.as_deref() == Some(run_id))
                || row
                    .waiting
                    .as_ref()
                    .is_some_and(|waiting| waiting.run_ids.iter().any(|named| named == run_id))
        })
    }
}

/// A flow's step rows by the instance each describes: its step and its items path.
pub type StepRows = BTreeMap<(String, Vec<u16>), StepRow>;

/// `rows` keyed as a watch holds them.
pub fn step_rows(rows: Vec<StepRow>) -> StepRows {
    rows.into_iter()
        .map(|row| ((row.step.clone(), row.items.clone()), row))
        .collect()
}

/// The rows of `now` that differ from what `seen` holds, in `now`'s order, with `seen` brought
/// up to `now`.
pub fn changed_rows(seen: &mut StepRows, now: Vec<StepRow>) -> Vec<StepRow> {
    let mut changed = Vec::new();
    for row in now {
        let key = (row.step.clone(), row.items.clone());
        if seen.get(&key) != Some(&row) {
            seen.insert(key, row.clone());
            changed.push(row);
        }
    }
    changed
}

/// A watch that reads its run only through a capability granted apart.
pub struct Through {
    pub principal_id: String,
    pub capability: Capability,
    /// Subscribed before the principal's capabilities were read for the response, so no
    /// withdrawal after that read is missed.
    pub withdrawals: watch::Receiver<u64>,
}

/// How a watch step ended the subscription, if it did.
enum Step {
    Continue,
    Ended,
}

impl RunWatch {
    /// Serves the subscription until the run ends, the client cancels it, the session closes or
    /// the session falls too far behind.
    pub async fn serve(mut self) {
        // Ended before its response was queued: no event may precede the response.
        let started = tokio::select! {
            started = &mut self.start => started.is_ok(),
            stop = &mut self.stop => {
                if let Ok((_, ack)) = stop {
                    let _ = ack.send(());
                }
                false
            }
            _ = self.closed.changed() => false,
        };
        if started {
            self.watch().await;
        }
        (self.on_end)();
    }

    async fn watch(&mut self) {
        if let Step::Ended = self.drain_output().await {
            return;
        }
        if is_terminal(&self.state) {
            self.finish().await;
            return;
        }
        loop {
            tokio::select! {
                stop = &mut self.stop => {
                    // A stop dropped unsent means the session is gone, with nowhere to send to.
                    if let Ok((reason, ack)) = stop {
                        self.emitter.end(reason).await;
                        let _ = ack.send(());
                    }
                    return;
                }
                _ = self.closed.changed() => return,
                withdrawn = withdrawal(self.through.as_mut()) => {
                    if !withdrawn || !self.still_reaches().await {
                        self.emitter.end(EndedReason::AccessLost).await;
                        return;
                    }
                }
                change = self.changes.recv() => {
                    let step = match change {
                        Ok(RunChange::State { run_id, state, at, rejection_json, command_id })
                            if run_id == self.run_id =>
                        {
                            self.state_change(&command_id, &state, at, rejection_json.as_deref())
                                .await
                        }
                        Ok(RunChange::Output { run_id, .. }) if run_id == self.run_id => {
                            self.drain_output().await
                        }
                        Ok(RunChange::Steps { flow_run_id }) if flow_run_id == self.run_id => {
                            self.send_steps().await
                        }
                        Ok(RunChange::State { run_id, .. })
                            if self
                                .steps
                                .as_ref()
                                .is_some_and(|steps| steps.reads_state_of(&run_id)) =>
                        {
                            self.send_steps().await
                        }
                        Ok(_) => Step::Continue,
                        Err(RecvError::Lagged(_)) => self.resync().await,
                        Err(RecvError::Closed) => return,
                    };
                    if let Step::Ended = step {
                        return;
                    }
                }
            }
        }
    }

    /// Whether the principal still holds the capability granted apart the watch reads its run
    /// through, as the chain holds it now. A chain that can't be read fails closed.
    async fn still_reaches(&self) -> bool {
        let Some(through) = &self.through else {
            return true;
        };
        let principal_id = through.principal_id.clone();
        let capability = through.capability;
        matches!(
            self.shared
                .with_store(move |store| {
                    store.records().map(|records| {
                        ChainView::new(&records)
                            .grant_in_force(&principal_id, capability)
                            .is_some()
                    })
                })
                .await,
            Ok(Ok(true))
        )
    }

    /// Ends the subscription when an event could not be queued.
    async fn unsent(&mut self, unsent: Unsent) -> Step {
        self.emitter.end_unsent(unsent).await;
        Step::Ended
    }

    /// Sends every stored chunk after the last one sent.
    async fn drain_output(&mut self) -> Step {
        if !self.include_output {
            return Step::Continue;
        }
        loop {
            let run_id = self.run_id.clone();
            let after = self.after_seq;
            let read = self
                .shared
                .with_store(move |store| {
                    store.output(&run_id, after, OUTPUT_BATCH, None, OUTPUT_RESPONSE_BYTES)
                })
                .await;
            let Ok(Ok((rows, more))) = read else {
                return Step::Continue;
            };
            for row in rows {
                self.after_seq = row.seq;
                let event = RunOutputEvent {
                    run_id: self.run_id.clone(),
                    chunk: chunk_of(row),
                };
                if let Err(unsent) = self.emitter.emit(EventName::RunOutput, &event).await {
                    return self.unsent(unsent).await;
                }
            }
            if !more {
                return Step::Continue;
            }
        }
    }

    /// Sends `run.step` for each of a flow's step rows that changed since the watch last saw
    /// them. Any other run's watch sends none.
    async fn send_steps(&mut self) -> Step {
        let Some(StepWatch { mut rows, file }) = self.steps.take() else {
            return Step::Continue;
        };
        let (now, file) = rows_now(&self.shared, &self.run_id, file).await;
        let changed = now.map_or_else(Vec::new, |now| changed_rows(&mut rows, now));
        self.steps = Some(StepWatch { rows, file });
        for row in changed {
            let event = RunStepEvent {
                run_id: self.run_id.clone(),
                row,
            };
            if let Err(unsent) = self.emitter.emit(EventName::RunStep, &event).await {
                return self.unsent(unsent).await;
            }
        }
        Step::Continue
    }

    async fn state_change(
        &mut self,
        command_id: &str,
        state: &str,
        at: Option<i64>,
        rejection_json: Option<&str>,
    ) -> Step {
        if rank(state) <= rank(&self.state) {
            return Step::Continue;
        }
        // A flow's rows settle before its run ends, so the last `run.step` precedes its end.
        if is_terminal(state)
            && let Step::Ended = self.send_steps().await
        {
            return Step::Ended;
        }
        state.clone_into(&mut self.state);
        let event = RunStateEvent {
            run_id: self.run_id.clone(),
            command_id: command_id.to_owned(),
            state: run_state(state),
            at: to_time(at.unwrap_or_else(|| self.shared.now_ms())),
            rejection: rejection_json
                .and_then(|json| serde_json::from_str::<ProtocolError>(json).ok()),
        };
        if let Err(unsent) = self.emitter.emit(EventName::RunState, &event).await {
            return self.unsent(unsent).await;
        }
        if is_terminal(state) {
            if let Step::Ended = self.drain_output().await {
                return Step::Ended;
            }
            self.finish().await;
            return Step::Ended;
        }
        Step::Continue
    }

    /// Reads the run again after this watch fell behind the broadcast, reporting the state it
    /// finds when it moved on.
    async fn resync(&mut self) -> Step {
        let Some(row) = self.read_run().await else {
            return Step::Continue;
        };
        if let Step::Ended = self.drain_output().await {
            return Step::Ended;
        }
        if let Step::Ended = self.send_steps().await {
            return Step::Ended;
        }
        let at = row.ended_at.or(row.started_at);
        self.state_change(
            &row.command_id,
            &row.state,
            at,
            row.rejection_json.as_deref(),
        )
        .await
    }

    async fn read_run(&self) -> Option<RunRow> {
        let run_id = self.run_id.clone();
        match self
            .shared
            .with_store(move |store| store.run(&run_id))
            .await
        {
            Ok(Ok(row)) => row,
            _ => None,
        }
    }

    /// Sends `run.ended` and ends the subscription as completed.
    async fn finish(&mut self) {
        if let Some(row) = self.read_run().await {
            let event = RunEndedEvent {
                run_id: row.run_id.clone(),
                state: run_state(&row.state),
                process_outcome: process_outcome(&row),
                task_outcome: task_outcome(&row),
            };
            if let Err(unsent) = self.emitter.emit(EventName::RunEnded, &event).await {
                self.unsent(unsent).await;
                return;
            }
        }
        self.emitter.end(EndedReason::Completed).await;
    }
}

/// Waits for the next withdrawal of a capability granted apart: true when one was made, false
/// when nothing can announce one any more. A watch that reads its run without a grant never
/// wakes here.
async fn withdrawal(through: Option<&mut Through>) -> bool {
    match through {
        Some(through) => through.withdrawals.changed().await.is_ok(),
        None => std::future::pending().await,
    }
}

/// What a `schedule.changed` compares: a schedule's state, revision and next due instant.
pub type Seen = BTreeMap<String, (String, u64, Option<String>)>;

/// The facts of every listed schedule a `schedule.changed` reports a change of.
pub fn seen(cores: &[ScheduleCore]) -> Seen {
    cores
        .iter()
        .map(|core| {
            (
                core.schedule_id.clone(),
                (
                    core.state.as_str().to_owned(),
                    core.revision,
                    core.next_due_at.clone(),
                ),
            )
        })
        .collect()
}

/// The schedules whose state, revision or next due instant differs from what was seen, or that
/// were not listed before, in listing order. A schedule no longer listed has no event: it was
/// removed, and no state names that.
pub fn changed(before: &Seen, now: &[ScheduleCore]) -> Vec<ScheduleChangedEvent> {
    let after = seen(now);
    now.iter()
        .filter(|core| before.get(&core.schedule_id) != after.get(&core.schedule_id))
        .map(|core| ScheduleChangedEvent {
            schedule_id: core.schedule_id.clone(),
            command_id: core.command_id.clone(),
            state: core.state,
            next_due_at: core.next_due_at.clone(),
        })
        .collect()
}

/// Everything the `schedules` topic of an `events.watch` needs.
pub struct ScheduleWatch {
    pub shared: Arc<Shared>,
    pub emitter: Emitter,
    /// What the schedules were when the response was built; only later changes are events.
    pub seen: Seen,
    /// Subscribed before the schedules were read, so no change after the read is missed.
    pub changes: watch::Receiver<u64>,
    pub start: oneshot::Receiver<()>,
    pub stop: oneshot::Receiver<(EndedReason, oneshot::Sender<()>)>,
    pub closed: watch::Receiver<bool>,
    pub on_end: Box<dyn FnOnce() + Send + Sync>,
}

impl ScheduleWatch {
    /// Serves the subscription until the client cancels it, the session closes or the session
    /// falls too far behind.
    pub async fn serve(mut self) {
        let started = tokio::select! {
            started = &mut self.start => started.is_ok(),
            stop = &mut self.stop => {
                if let Ok((_, ack)) = stop {
                    let _ = ack.send(());
                }
                false
            }
            _ = self.closed.changed() => false,
        };
        if started {
            self.watch().await;
        }
        (self.on_end)();
    }

    async fn watch(&mut self) {
        loop {
            tokio::select! {
                stop = &mut self.stop => {
                    if let Ok((reason, ack)) = stop {
                        self.emitter.end(reason).await;
                        let _ = ack.send(());
                    }
                    return;
                }
                _ = self.closed.changed() => return,
                moved = self.changes.changed() => {
                    if moved.is_err() {
                        return;
                    }
                    // A read that fails is tried again at the next change.
                    let Ok(cores) = crate::schedules::cores(&self.shared).await else {
                        continue;
                    };
                    for event in changed(&self.seen, &cores) {
                        if let Err(unsent) =
                            self.emitter.emit(EventName::ScheduleChanged, &event).await
                        {
                            self.emitter.end_unsent(unsent).await;
                            return;
                        }
                    }
                    self.seen = seen(&cores);
                }
            }
        }
    }
}

/// Everything the `attention` topic of an `events.watch` needs.
pub struct AttentionWatch {
    pub shared: Arc<Shared>,
    pub emitter: Emitter,
    /// The count when the response was built; only a different count is an event.
    pub seen: u64,
    /// Subscribed before the count was read, so no change after the read is missed: the open
    /// items and the notification settings move `notified`, and a run that begins or stops
    /// waiting moves `runs` with its state change.
    pub notified: watch::Receiver<u64>,
    pub runs: broadcast::Receiver<RunChange>,
    pub start: oneshot::Receiver<()>,
    pub stop: oneshot::Receiver<(EndedReason, oneshot::Sender<()>)>,
    pub closed: watch::Receiver<bool>,
    pub on_end: Box<dyn FnOnce() + Send + Sync>,
}

impl AttentionWatch {
    /// Serves the subscription until the client cancels it, the session closes or the session
    /// falls too far behind.
    pub async fn serve(mut self) {
        let started = tokio::select! {
            started = &mut self.start => started.is_ok(),
            stop = &mut self.stop => {
                if let Ok((_, ack)) = stop {
                    let _ = ack.send(());
                }
                false
            }
            _ = self.closed.changed() => false,
        };
        if started {
            self.watch().await;
        }
        (self.on_end)();
    }

    async fn watch(&mut self) {
        loop {
            tokio::select! {
                stop = &mut self.stop => {
                    if let Ok((reason, ack)) = stop {
                        self.emitter.end(reason).await;
                        let _ = ack.send(());
                    }
                    return;
                }
                _ = self.closed.changed() => return,
                moved = self.notified.changed() => {
                    if moved.is_err() {
                        return;
                    }
                }
                change = self.runs.recv() => match counts_again(&change) {
                    None => return,
                    Some(false) => continue,
                    Some(true) => {
                        #[cfg(debug_assertions)]
                        self.shared.attention_recounts.fetch_add(1, Ordering::Relaxed);
                    }
                },
            }
            // A count that can't be read is read again at the next change.
            let Ok(open_items) = self.shared.attention_items().await else {
                continue;
            };
            if open_items == self.seen {
                continue;
            }
            let event = AttentionChangedEvent { open_items };
            if let Err(unsent) = self.emitter.emit(EventName::AttentionChanged, &event).await {
                self.emitter.end_unsent(unsent).await;
                return;
            }
            self.seen = open_items;
        }
    }
}

/// Whether an `attention` watch counts its items again after `change`, or none once the
/// broadcast closed. Only a run's state moves its waiting, so output and step changes leave the
/// count; a receiver that fell behind may have missed a run that began or stopped waiting.
fn counts_again(change: &Result<RunChange, RecvError>) -> Option<bool> {
    match change {
        Err(RecvError::Closed) => None,
        Err(RecvError::Lagged(_)) | Ok(RunChange::State { .. }) => Some(true),
        Ok(RunChange::Output { .. } | RunChange::Steps { .. }) => Some(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `attention` watch counts again after a state change or a fall behind the broadcast,
    /// never after output or step changes, and ends with the broadcast.
    #[test]
    fn an_attention_watch_counts_again_only_when_a_run_state_may_have_moved() {
        let state = RunChange::State {
            run_id: "run_a".to_owned(),
            command_id: "cmd_a".to_owned(),
            state: "awaiting_confirmation".to_owned(),
            at: None,
            rejection_json: None,
        };
        let output = RunChange::Output {
            run_id: "run_a".to_owned(),
            last_seq: 3,
        };
        let steps = RunChange::Steps {
            flow_run_id: "run_a".to_owned(),
        };
        assert_eq!(counts_again(&Ok(state)), Some(true));
        assert_eq!(counts_again(&Err(RecvError::Lagged(2))), Some(true));
        assert_eq!(counts_again(&Ok(output)), Some(false));
        assert_eq!(counts_again(&Ok(steps)), Some(false));
        assert_eq!(counts_again(&Err(RecvError::Closed)), None);
    }

    /// A pending row of `step` at `items`, or the same row settled `ran`.
    fn row(step: &str, items: &[u16], settled: bool) -> StepRow {
        serde_json::from_value(serde_json::json!({
            "step": step, "kind": "call", "items": items, "fans_out": false,
            "lane": if settled { "settled" } else { "pending" },
            "waiting": null, "settled": if settled { Some("ran") } else { None },
            "reason": null, "failed": settled.then_some(false), "run_id": null,
            "run_state": null, "task_status": null, "attempts": [], "offer_id": null,
            "offer_state": null, "handed_off_run_id": null, "duplicate_of": null,
            "began_at": null, "settled_at": null
        }))
        .unwrap()
    }

    /// A watch sends a row only when it differs from the one it holds for the same instance,
    /// a new instance included, in the order the rows are read, and then holds what it sent.
    #[test]
    fn a_watch_sends_only_the_rows_that_changed() {
        let mut seen = step_rows(vec![row("a", &[], false), row("b", &[], false)]);
        assert_eq!(
            changed_rows(&mut seen, vec![row("a", &[], false), row("b", &[], false)]),
            [],
            "nothing changed"
        );
        let now = vec![
            row("a", &[], true),
            row("b", &[], false),
            row("b", &[0], false),
            row("b", &[1], false),
        ];
        assert_eq!(
            changed_rows(&mut seen, now.clone()),
            [now[0].clone(), now[2].clone(), now[3].clone()],
            "a settled, and b's items appeared"
        );
        assert_eq!(changed_rows(&mut seen, now), [], "held once sent");
    }

    /// A state change reaches a flow's watch as a read of its rows only when it can change one:
    /// a held row names the run, as its run, an attempt, its hand-off, the run it duplicates or a
    /// run it waits on, or a held row's run is queued, waiting behind runs outside the flow.
    #[test]
    fn a_flows_watch_reads_its_rows_again_only_for_a_state_that_can_change_one() {
        let mut named = row("a", &[], false);
        named.run_id = Some("run_a".to_owned());
        named.handed_off_run_id = Some("run_handed".to_owned());
        named.attempts = serde_json::from_value(serde_json::json!([{
            "attempt": 1, "claim": 1, "run_id": "run_attempt", "state": "failed",
            "started_at": null, "ended_at": null, "until_held": null
        }]))
        .unwrap();
        let mut waits = row("b", &[], false);
        waits.duplicate_of = serde_json::from_value(
            serde_json::json!({"run_id": "run_duplicated", "offer_id": null}),
        )
        .unwrap();
        waits.waiting = serde_json::from_value(serde_json::json!({
            "on": "readiness", "until": null, "run_ids": ["run_service"]
        }))
        .unwrap();
        let mut watch = StepWatch {
            rows: step_rows(vec![named, waits]),
            file: ParsedFile::default(),
        };
        for run_id in [
            "run_a",
            "run_handed",
            "run_attempt",
            "run_duplicated",
            "run_service",
        ] {
            assert!(watch.reads_state_of(run_id), "{run_id}");
        }
        assert!(!watch.reads_state_of("run_elsewhere"));

        let mut queued = row("c", &[], false);
        queued.run_id = Some("run_c".to_owned());
        queued.run_state = Some(RunState::Queued);
        watch.rows.extend(step_rows(vec![queued]));
        assert!(
            watch.reads_state_of("run_elsewhere"),
            "a queued step waits behind any run"
        );
    }

    fn decoded(bytes: &[u8]) -> serde_json::Value {
        let found = frame::decode(bytes).unwrap().unwrap();
        serde_json::from_slice(found.payload).unwrap()
    }

    #[tokio::test]
    async fn an_event_past_the_budget_ends_the_subscription_as_too_slow() {
        let (out, mut frames) = mpsc::channel(8);
        let pending = Arc::new(AtomicU64::new(0));
        let mut emitter = Emitter::new("sub_x".to_owned(), 1, out, Arc::clone(&pending));
        let data = SubscriptionEnded {
            reason: EndedReason::Completed,
        };
        assert!(emitter.emit(EventName::RunState, &data).await.is_ok());
        let (bytes, counted) = frames.recv().await.unwrap();
        assert_eq!(counted, bytes.len() as u64, "an event's bytes count");
        assert_eq!(pending.load(Ordering::SeqCst), counted);

        // Whatever is still undelivered, the next event would pass the budget.
        pending.store(MAX_EVENT_BYTES - 8, Ordering::SeqCst);
        assert!(matches!(
            emitter.emit(EventName::RunState, &data).await,
            Err(Unsent::TooSlow)
        ));
        emitter.end(EndedReason::ClientTooSlow).await;
        let (bytes, counted) = frames.recv().await.unwrap();
        assert_eq!(
            counted, 0,
            "the last event is sent whatever the budget holds"
        );
        let event = decoded(&bytes);
        assert_eq!(event["seq"], 2, "the refused event took no sequence number");
        assert_eq!(event["event"], "subscription.ended");
        assert_eq!(event["data"]["reason"], "client_too_slow");
        assert_eq!(event["subscription"], "sub_x");
    }

    /// An event whose frame alone is longer than the session's whole budget, or than any frame,
    /// is never queued, whatever the client has read: it ends the subscription with
    /// `event_too_large` and takes no sequence number. One exactly as long as the budget is sent.
    #[tokio::test]
    async fn an_event_no_budget_holds_ends_the_subscription_as_too_large() {
        let (out, mut frames) = mpsc::channel(8);
        let pending = Arc::new(AtomicU64::new(0));
        let mut emitter = Emitter::new("sub_x".to_owned(), 1, out, Arc::clone(&pending));
        let text = |length: usize| serde_json::json!({"text": "x".repeat(length)});
        let around = emitter.frame(EventName::RunState, &text(0)).unwrap().len();
        let fits = MAX_EVENT_BYTES as usize - around;

        assert!(emitter.emit(EventName::RunState, &text(fits)).await.is_ok());
        let (bytes, counted) = frames.recv().await.unwrap();
        assert_eq!(counted, MAX_EVENT_BYTES, "the whole budget holds it");
        assert_eq!(decoded(&bytes)["seq"], 1);
        pending.store(0, Ordering::SeqCst);

        let past_the_frame = frame::MAX_FRAME_BYTES as usize;
        for length in [fits + 1, past_the_frame] {
            assert!(
                matches!(
                    emitter.emit(EventName::RunState, &text(length)).await,
                    Err(Unsent::TooLarge)
                ),
                "{length}"
            );
            assert!(frames.try_recv().is_err(), "nothing queued for {length}");
        }
        assert_eq!(pending.load(Ordering::SeqCst), 0, "nothing held");
        emitter.end_unsent(Unsent::TooLarge).await;
        let event = decoded(&frames.recv().await.unwrap().0);
        assert_eq!(
            event["seq"], 2,
            "the refused events took no sequence number"
        );
        assert_eq!(event["event"], "subscription.ended");
        assert_eq!(event["data"]["reason"], "event_too_large");
    }

    #[test]
    fn a_state_is_reported_only_when_it_moves_the_run_on() {
        let order = [
            "requested",
            "awaiting_confirmation",
            "queued",
            "starting",
            "running",
            "succeeded",
        ];
        for pair in order.windows(2) {
            assert!(rank(pair[0]) < rank(pair[1]), "{pair:?}");
        }
        for terminal in overcoil_store::runs::TERMINAL_STATES {
            assert_eq!(rank(terminal), rank("succeeded"), "{terminal}");
        }
    }
}

//! The notices for what joins Needs you besides runs and flows (`ARCHITECTURE.md` §9.5;
//! `spec/design/core-screens.md`, Notifications): a command waiting for approval, a client's
//! request and a client asking to connect, each its own item, posted once while
//! `notifications.when_something_needs_you` is on and withdrawn once it is answered, declined or
//! expires.
//!
//! The items are read again from the store and the catalogue after anything that may change them
//! ([`Shared::needs_you_changed`]): a decision, a catalogue change, a request or an enrollment
//! begun. The requests and enrollments are also read each second, so an expiry withdraws its
//! notice on the runtime's clock, and the approvals each half minute, for a change no wake
//! reported.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use overcoil_store::chain::StoreError;
use tokio::sync::watch;

use crate::notifications::{self, Notice};
use crate::runtime_log::{BackgroundRead, Failure};
use crate::server::Shared;

/// How often the requests and enrollments are read again, for their expiry.
const INTERVAL: Duration = crate::confirmations::SETTLE_INTERVAL;

/// How often the approvals are read again with no wake.
const APPROVALS_INTERVAL: Duration = Duration::from_secs(30);

/// Reads what waits again at each wake and each [`INTERVAL`], until the runtime stops.
pub async fn run_loop(shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    let mut approvals_read = tokio::time::Instant::now();
    loop {
        let woken = tokio::select! {
            () = shared.needs_you.notified() => true,
            () = tokio::time::sleep(INTERVAL) => false,
            _ = stop.changed() => return,
        };
        let approvals = woken || approvals_read.elapsed() >= APPROVALS_INTERVAL;
        if approvals {
            approvals_read = tokio::time::Instant::now();
        }
        reconcile(&shared, approvals).await;
    }
}

/// Opens the item of each request and enrollment that waits, and with `approvals` of each command
/// that waits for approval, posting each notice once, and clears, withdrawing its notice, the
/// item of each that no longer waits. In lockdown the approvals are left as they are: nothing
/// can be approved before a recovery, and the chain the approvals are read from isn't trusted.
pub async fn reconcile(shared: &Arc<Shared>, approvals: bool) {
    let now = shared.now_ms();
    let read = shared
        .with_store(move |store| {
            Ok::<_, StoreError>((
                store.pending_requests(now)?,
                store.pending_enrollments(now)?,
            ))
        })
        .await;
    match read {
        Ok(Ok((requests, enrollments))) => {
            settle(
                shared,
                "req_",
                requests
                    .iter()
                    .map(|request| notifications::client_request(&request.request_id))
                    .collect(),
            );
            settle(
                shared,
                "enr_",
                enrollments
                    .iter()
                    .map(|(enrollment, _)| notifications::enrollment(&enrollment.enrollment_id))
                    .collect(),
            );
        }
        Ok(Err(error)) => read_failed(
            shared,
            BackgroundRead::WaitingRequests,
            &format!("reading the requests that wait failed: {error}"),
        ),
        Err(error) => read_failed(
            shared,
            BackgroundRead::WaitingRequests,
            &format!("reading the requests that wait failed: {error}"),
        ),
    }
    if approvals && shared.lockdown().is_none() {
        match crate::ops::awaiting_approval(shared).await {
            Ok(awaiting) => settle(
                shared,
                notifications::APPROVAL_PREFIX,
                awaiting
                    .iter()
                    .map(|command| {
                        notifications::awaiting_approval(
                            &command.command_id,
                            &command.name,
                            command.changed,
                        )
                    })
                    .collect(),
            ),
            Err(error) => read_failed(
                shared,
                BackgroundRead::AwaitingApproval,
                &format!(
                    "reading the commands that wait for approval failed: {}",
                    error.message
                ),
            ),
        }
    }
}

/// A background read that failed: its line on standard error, and its entry in the log, which
/// keeps only which read it was.
pub(crate) fn read_failed(shared: &Shared, read: BackgroundRead, line: &str) {
    eprintln!("overcoil-runtime: {line}");
    shared.log.failed(Failure::StoreRead(read));
}

/// At start, opens the item of each command whose schedule is still blocked for review, posting
/// its notice once: the newest settled occurrence of one of its schedules was blocked because the
/// command needs review, and the command still waits for approval. A restart forgets which items
/// were open, so without this a blocked schedule would say nothing until its next occurrence.
pub async fn reopen_blocked(shared: &Arc<Shared>) {
    if shared.lockdown().is_some() {
        return;
    }
    let awaiting = match crate::ops::awaiting_approval(shared).await {
        Ok(awaiting) => awaiting,
        Err(error) => {
            read_failed(
                shared,
                BackgroundRead::AwaitingApproval,
                &format!(
                    "reading the commands that wait for approval failed: {}",
                    error.message
                ),
            );
            return;
        }
    };
    let read = shared
        .with_store(|store| {
            let mut blocked = BTreeSet::new();
            for schedule in store.schedules()? {
                if schedule.state == overcoil_store::schedules::row_state::REMOVED {
                    continue;
                }
                let newest = store
                    .schedule_occurrences(&schedule.schedule_id, SETTLED_READ)?
                    .into_iter()
                    .find(|occurrence| occurrence.outcome != "skipped");
                if newest.is_some_and(|occurrence| {
                    occurrence.outcome == "blocked"
                        && occurrence.reason.as_deref() == Some("needs_review")
                }) {
                    blocked.insert(schedule.command_id);
                }
            }
            Ok::<_, StoreError>(blocked)
        })
        .await;
    let blocked = match read {
        Ok(Ok(blocked)) => blocked,
        Ok(Err(error)) => {
            read_failed(
                shared,
                BackgroundRead::BlockedSchedules,
                &format!("reading the blocked schedules failed: {error}"),
            );
            return;
        }
        Err(error) => {
            read_failed(
                shared,
                BackgroundRead::BlockedSchedules,
                &format!("reading the blocked schedules failed: {error}"),
            );
            return;
        }
    };
    for command in awaiting
        .iter()
        .filter(|command| blocked.contains(&command.command_id))
    {
        shared.notified.open_once(
            shared.notifier.as_ref(),
            &notifications::blocked_schedule(&command.command_id, &command.name),
            shared.settings.when_something_needs_you(),
        );
    }
}

/// How many of a schedule's newest occurrence records are read to find its newest settled one
/// past the skipped ones a long stop leaves.
const SETTLED_READ: usize = 32;

/// Opens the item of each notice, posting it once, and clears every open item of the kind
/// `prefix` names that none of them is.
fn settle(shared: &Shared, prefix: &str, notices: Vec<Notice>) {
    let waiting: BTreeSet<&str> = notices.iter().map(|notice| notice.item.as_str()).collect();
    for item in shared.notified.open_with_prefix(prefix) {
        if !waiting.contains(item.as_str()) {
            shared.notified.clear(shared.notifier.as_ref(), &item);
        }
    }
    for notice in &notices {
        shared.notified.open_once(
            shared.notifier.as_ref(),
            notice,
            shared.settings.when_something_needs_you(),
        );
    }
}

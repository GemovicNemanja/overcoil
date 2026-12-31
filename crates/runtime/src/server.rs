//! Singleton startup, both endpoints and shutdown: `spec/protocol/transport.md`.
//!
//! The protocol endpoint accepts any connection from the runtime's user. The approval endpoint
//! accepts a connection only after the peer verifier behind `platform` has identified the
//! process from the kernel's record of the connection and verified its code signature; a peer
//! it refuses gets one `approval_channel_rejected` frame and nothing of its own is read.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use serde_json::json;
use tokio::net::UnixListener;
use tokio::sync::{Notify, broadcast, mpsc, watch};
use tokio::task::JoinHandle;

use overcoil_engine::bind::Bound;
use overcoil_engine::environment::LoginUser;
use overcoil_protocol::ops::ClosingReason;
use overcoil_store::chain::Lockdown;
use overcoil_store::migrations::Migrations;
use overcoil_store::open::{OpenError, OpenOptions, Opened, Refusal, Store};
use overcoil_store::runs::{PrincipalRow, RunChange};

use overcoil_catalogue::{Catalogue, Root};

use crate::catalogue::{self, RegisteredRoot};
use crate::clock::Clock;
#[cfg(debug_assertions)]
use crate::debug_only;
use crate::doctor::StartedBy;
use crate::executor;
use crate::negotiation::RUNTIME_VERSIONS;
use crate::notifications::Notifier;
use crate::platform::{self, PeerVerifier};
use crate::presence::RuleVerifier;
use crate::restart::{self, Pause};
use crate::runtime_log::{BackgroundRead, Failure, Housekeeping};
use crate::scheduler;
use crate::serve::{Config, StartError, StartReason};
use crate::session::{self, Endpoint};
use crate::support::{MAX_SOCKET_PATH_BYTES, Paths};
use crate::writes;

/// The bound endpoints.
pub struct Endpoints {
    pub protocol: UnixListener,
    pub approval: UnixListener,
}

/// What every session and the executor share.
pub struct Shared {
    pub paths: Paths,
    pub store: Mutex<Store>,
    /// The catalogue served now. A managed write replaces it with one that holds the written
    /// file; a reader keeps the snapshot it took for the rest of its operation.
    pub catalogue: RwLock<Arc<Catalogue>>,
    /// Held for the whole of every managed write, so writes are serialized through the runtime
    /// (`ARCHITECTURE.md` §8.2) while other transactions keep the store's lock only for their commit.
    pub writer: tokio::sync::Mutex<()>,
    /// The chain's current root registrations. A recovery replaces them with the new chain's.
    pub roots: RwLock<Vec<RegisteredRoot>>,
    /// Watches the registered roots for file-system events (`crate::watching`).
    pub watcher: Arc<dyn crate::watching::RootWatcher>,
    /// The watch held now and the changes waiting to be reconciled.
    pub watching: crate::watching::Watching,
    pub clock: Arc<dyn Clock>,
    pub user: LoginUser,
    pub bash_dir: Option<PathBuf>,
    /// What starts runs without approval; none when this runtime can't, and then every command
    /// needs approval (`spec/policy/approval.md`, commands that need no approval).
    pub unapproved: Option<Arc<crate::unapproved::Starter>>,
    /// The login-session snapshot a profile's `pass` copies from: the runtime's own environment,
    /// taken once at startup (`spec/environment/baseline.md`). Only a name a granted profile
    /// passes ever leaves it.
    pub session: BTreeMap<String, String>,
    /// How the runtime was started, which decides what the session snapshot holds.
    pub started_by: StartedBy,
    pub product_version: String,
    pub started_at: i64,
    /// Keys sensitive-value commitments: the chain key, or one drawn for this runtime's life
    /// while the store is in lockdown. A recovery replaces it with the new chain's key.
    pub commitment_key: RwLock<[u8; 32]>,
    /// The lockdown the store is in, with when the runtime observed it in Unix milliseconds;
    /// none while the chain verifies. Kept in step with the store after every store operation,
    /// so a session can refuse an operation without taking the store.
    pub lockdown: Mutex<Option<(Lockdown, i64)>>,
    /// Judges every peer of the approval endpoint.
    pub peer_verifier: Arc<dyn PeerVerifier>,
    /// Posts the notifications of `ARCHITECTURE.md` section 9.5.
    pub notifier: Arc<dyn Notifier>,
    /// The attention items already notified, so a repeat updates one item.
    pub notified: crate::notifications::Notified,
    /// Where the helper's notification settings stood when last read.
    pub notification_state: Mutex<crate::notifications::NotificationState>,
    /// Whether the helper lost macOS's notification service, and its relaunch.
    pub relaunch: crate::relaunch::Relaunch,
    /// The Full Disk Access probe and its latest check.
    pub access: crate::access::Access,
    /// Judges every presence assertion.
    pub presence: RuleVerifier,
    /// True from the moment the endpoints are bound until restart recovery has finished
    /// (`spec/protocol/transport.md`, step 7): sessions answer `runtime_starting` to every
    /// operation but `runtime.status`, and the executor has not started.
    pub starting: AtomicBool,
    pub shutting_down: AtomicBool,
    /// When a person drained the runtime for an uninstall or update (`decision.drain`), on the
    /// runtime's clock; none until then. Once set it holds until the process ends: nothing is
    /// dispatched, no schedule is evaluated, and a new run is refused with `shutting_down`.
    pub draining_since: Mutex<Option<i64>>,
    /// The values typed into the command line that wait for the person, by request ID; only
    /// this memory holds them (`spec/protocol/operations.md`, `secret.add`).
    pub(crate) typed_secrets: crate::typed::Held,
    /// When each principal last authenticated a session or sent a request on one, on the
    /// runtime's clock, since this runtime started; never durable (`client.list`'s
    /// `last_seen_at`).
    pub last_seen: Mutex<HashMap<String, i64>>,
    /// Wakes the executor when a run is queued or a slot frees.
    pub executor: Notify,
    /// Pending preparations: the bound inputs of runs between request and dispatch. They are
    /// never durable, so a restart drops them (`spec/policy/dispatch.md`).
    pub preparations: Mutex<HashMap<String, Bound>>,
    /// The inputs each flow's request bound, held for the flow's life and never durable, so a
    /// restart drops them, a sensitive one with them (`spec/format/flows.md`, when an input isn't
    /// available).
    pub flow_inputs: crate::flows::HeldInputs,
    /// What each run waiting for its boundary was requested on: its approval, or none
    /// (`spec/policy/eligibility.md`, never switch the basis of a queued request). Held like the
    /// preparations, since a restart cancels what was queued (`executor::hold_basis`).
    pub queued_on: Mutex<HashMap<String, overcoil_store::invocation::EligibilityBasis>>,
    /// The plan of each running flow's captured source, parsed once and handed out again only for
    /// the bytes it was parsed from (`flows::parsed`). It holds nothing the rows don't, so a
    /// restart parses the same plans again.
    pub(crate) flow_plans: crate::flows::parsed::FlowPlans,
    /// The verifications in progress: the cases each requested, and the lock their sweeps take.
    pub verifications: crate::verification::Verifications,
    /// The cancellation request of every run past the dispatch boundary whose job has not ended.
    /// A run's entry is added inside the hold on the store in which its dispatch commits, so a
    /// cancellation recorded after that commit always finds it.
    pub stops: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// `true` once the runtime stops: every run's supervision then stops its process group,
    /// forced at the same bound whatever the run is, and the run's end is left to the next start
    /// (`spec/environment/baseline.md`, Stopping a run). Set with the store held, after
    /// [`Shared::shutting_down`], so a run dispatched before it is stopped and none is dispatched
    /// after it.
    pub shutdown: watch::Sender<bool>,
    /// How many checks of its readiness file each service's run has had, which a test reads to
    /// know that a check came after what it wrote. Only a debug build counts them.
    #[cfg(debug_assertions)]
    pub readiness_checks: Mutex<HashMap<String, u64>>,
    /// How many records every `history.list` read from the store, which a test reads to know
    /// that a page reads only its own rows. Only a debug build counts them.
    #[cfg(debug_assertions)]
    pub history_rows: std::sync::atomic::AtomicU64,
    /// How many run changes made an `attention` watch count its items again, which a test reads
    /// to know which changes did. Only a debug build counts them.
    #[cfg(debug_assertions)]
    pub attention_recounts: std::sync::atomic::AtomicU64,
    /// Every open session: a stopping runtime waits until none is left, and a revocation sends
    /// `session.closing` to the principal's sessions and closes them.
    pub sessions: Mutex<Vec<SessionHandle>>,
    /// Wakes every `client.enroll.status` that waits, when an enrollment is decided.
    pub enrollments: Notify,
    /// Wakes the reading of what waits in Needs you (`needs_you::run_loop`).
    pub needs_you: Notify,
    /// Every run change the store committed, in commit order, for the subscriptions that
    /// watch runs. A receiver that falls behind reads the store again.
    pub run_changes: broadcast::Sender<RunChange>,
    /// Called at each crash point a run passes outside a store transaction; none unless a test
    /// started the runtime to stop there.
    pub pause: Option<crate::restart::Pause>,
    /// How many runs run at once and how many wait: the settings file's running cap, or the
    /// configured one while the file gives none, and the queue's bound.
    pub limits: crate::gates::HeldLimits,
    /// The updater: its setup, what it keeps and whether a check holds a place
    /// (`spec/scheduling/auto-update.md`).
    pub updater: crate::updater::Updater,
    /// The settings file's "Keep this Mac awake while something runs" and the assertion it
    /// holds, settled after every store operation that changed a run's state.
    pub keep_awake: crate::awake::KeepAwake,
    /// Whether the screen is locked now (`serve::Config::screen_lock`).
    pub screen_lock: Arc<dyn crate::presence_settings::ScreenLock>,
    /// The settings file's latest read, and the watch on its folder.
    pub settings: crate::settings_file::Held,
    /// What the scheduler waits on; a schedule decision nudges it.
    pub waiter: Arc<dyn crate::clock::Waiter>,
    /// Held for each evaluation and each schedule decision, so two never interleave.
    pub scheduler: tokio::sync::Mutex<()>,
    /// The clock reading of the scheduler's last evaluation in this process, which labels why an
    /// occurrence was late; none before the first.
    pub scheduler_readings: Mutex<Option<crate::clock::Readings>>,
    /// Since when, in awake time, every evaluation in a row has read the system as asleep; none
    /// once another state is read (decision 0042, the bound).
    pub asleep_since: Mutex<Option<crate::scheduler::AsleepRun>>,
    /// When the retention job last ran, on the runtime's clock; the executor runs it again once
    /// [`crate::retention::INTERVAL_MS`] has passed.
    pub retention_ran_at: std::sync::atomic::AtomicI64,
    /// Moves on whenever something may have changed a schedule's state, revision or next due
    /// instant: an evaluation, a proposal or a human decision. The `schedules` topic of
    /// `events.watch` reads the schedules again when it moves.
    pub schedule_changes: watch::Sender<u64>,
    /// Moves on whenever a capability granted apart may have stopped being in force: a
    /// withdrawal, the store entering lockdown, where no grant verifies, and a recovery, after
    /// which none is carried. Each `run.watch` that reads its run only through such a grant then
    /// reads its principal's capabilities again and ends with `access_lost` once the grant is
    /// gone.
    pub grant_withdrawals: watch::Sender<u64>,
    /// The runtime log (`spec/storage/runtime-log.md`).
    pub log: crate::runtime_log::RuntimeLog,
    /// The position of the last problem the runtime log recorded (`Store::problems_after`).
    pub log_position: std::sync::atomic::AtomicI64,
}

/// How long a stopping runtime waits for its sessions to close.
pub const SESSION_CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// How long a stopping runtime waits for the jobs of the runs it stops to end: two stop grace
/// periods, by when every group was asked to end, forced and given its grace period to empty.
/// It keeps the whole stop inside the 5 seconds loginwindow waits for the helper to quit at
/// logout before it goes on (`overcoil_platform_macos::termination`); a stream a process that left
/// its group still holds is not waited for.
pub const RUNS_STOP_WAIT: std::time::Duration =
    std::time::Duration::from_secs(2 * overcoil_engine::process::STOP_GRACE.as_secs());

/// How many run changes a slow subscription may fall behind before it reads the store again.
pub const RUN_CHANGE_BACKLOG: usize = 1024;

/// What the runtime keeps of an open session to close it from outside: its outbound channel,
/// its close signal, and the principal it authenticated as, once it has.
#[derive(Clone)]
pub struct SessionHandle {
    pub out: mpsc::Sender<session::Outbound>,
    pub close: watch::Sender<bool>,
    pub principal: Arc<Mutex<Option<String>>>,
}

impl Shared {
    /// Checks Full Disk Access now, and gives where the runtime itself may read beside a run after
    /// that check: everywhere with the grant, and outside every location of the registry
    /// otherwise. No consent dialog guards a folder the settings add, so the runtime's own reads
    /// leave those to a run's evaluation, which [`crate::access::protection`] gives them.
    pub fn reach(&self) -> overcoil_engine::locations::Reach {
        crate::access::reach(
            self.access.check(),
            overcoil_engine::locations::Protection::builtin(&self.user.home),
        )
    }

    /// The protected locations in force for an evaluation that reads `records`, the chain as a
    /// store operation read it: [`crate::access::protection`] under the lockdown the store last
    /// observed, so a chain in lockdown leaves them unknown. Read without holding the store.
    pub fn protection(
        &self,
        records: &[overcoil_store::chain::ChainRecord],
    ) -> overcoil_engine::locations::Protection {
        let integrity = match *self.lockdown.lock().unwrap_or_else(PoisonError::into_inner) {
            Some((lockdown, _)) => overcoil_store::chain::Integrity::Lockdown(lockdown),
            None => overcoil_store::chain::Integrity::Verified,
        };
        crate::access::protection(records, integrity, &self.user.home)
    }

    /// Tells every `schedules` subscription to read the schedules again.
    pub fn schedules_changed(&self) {
        self.schedule_changes
            .send_modify(|version| *version = version.wrapping_add(1));
    }

    /// Runs a store operation on a blocking thread, holding the one writer.
    pub async fn with_store<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&mut Store) -> T + Send + 'static,
    ) -> Result<T, String> {
        let shared = Arc::clone(self);
        // The human decision this task serves, whose own commit resolves the refused decisions
        // it makes again (`crate::problems::DECIDING`).
        let deciding = crate::problems::DECIDING.try_with(Clone::clone).ok();
        tokio::task::spawn_blocking(move || {
            let mut store = shared.store.lock().unwrap_or_else(PoisonError::into_inner);
            store.set_deciding(deciding);
            let value = f(&mut store);
            store.set_deciding(None);
            shared.observe_integrity(&store);
            // Each problem a commit recorded is logged once, after it (`runtime-log.md`).
            crate::problems::log_recorded(&shared, &store);
            // Sent with the store held, so the changes of two operations never interleave.
            let mut moved = false;
            for change in store.take_run_changes() {
                if let RunChange::State { run_id, state, .. } = &change {
                    moved = true;
                    // A run that stops waiting takes its waiting notice back, whatever ended
                    // the wait (`ARCHITECTURE.md` §9.5).
                    shared
                        .notified
                        .run_moved(shared.notifier.as_ref(), run_id, state);
                }
                let _ = shared.run_changes.send(change);
            }
            // A run that passed its boundary or ended moves the assertion in the same hold, so
            // it is held from the commit that starts the first process to the one that ends the
            // last. A poll's attempt starts and ends inside a run that stays `running`, so while
            // any scope asks for power every operation settles it.
            if moved || shared.settings.awake_requested() {
                shared.settle_keep_awake(&store);
            }
            value
        })
        .await
        .map_err(|e| format!("store task: {e}"))
    }

    /// Posts the notice of the run `run_id` of `command` waiting for its confirmation, naming the
    /// item it was made for too, when the settings file's
    /// `notifications.when_something_needs_you` is on; the app shows what waits either way. The
    /// notice is posted with the store held and only while the run still waits, so an answer
    /// that came first posts nothing and one that comes later withdraws it.
    pub async fn post_waiting_run(self: &Arc<Self>, run_id: &str, command: &str) {
        if !self.settings.when_something_needs_you() {
            return;
        }
        let shared = Arc::clone(self);
        let (run_id, command) = (run_id.to_owned(), command.to_owned());
        let posted = self
            .with_store(move |store| {
                let waiting = store
                    .run(&run_id)?
                    .filter(|run| run.state == "awaiting_confirmation");
                if let Some(run) = waiting {
                    let label = crate::flows::person::run_label(store, &run)?;
                    let notice =
                        crate::notifications::waiting_run(&run_id, &command, label.as_deref());
                    shared
                        .notified
                        .post_waiting_run(shared.notifier.as_ref(), &notice);
                }
                Ok::<_, overcoil_store::chain::StoreError>(())
            })
            .await;
        let failed = match posted {
            Ok(Ok(())) => return,
            Ok(Err(error)) => error.to_string(),
            Err(error) => error,
        };
        eprintln!("overcoil-runtime: reading whether a run still waits failed: {failed}");
        self.log
            .failed(Failure::StoreRead(BackgroundRead::RunWaiting));
    }

    /// Withdraws the notices an earlier runtime left in Notification Center about something
    /// that no longer waits: a run its restart ended, an item that cleared while no runtime ran.
    /// What was delivered is read off the async threads; a list that can't be read in time
    /// withdraws nothing.
    pub async fn withdraw_stale_notices(self: &Arc<Self>) {
        let notifier = Arc::clone(&self.notifier);
        let Ok(Some(delivered)) = tokio::task::spawn_blocking(move || notifier.delivered()).await
        else {
            return;
        };
        let stale = self.notified.stale(&delivered);
        if !stale.is_empty() {
            self.notifier.withdraw(&stale);
        }
    }

    /// Reads which runs are past their dispatch boundary and moves the assertion with whether any
    /// of them keeps the Mac awake by `runs.keep_mac_awake` in force for its command and
    /// schedule. Called with the store held; a read that fails leaves the assertion as it was.
    pub fn settle_keep_awake(&self, store: &Store) {
        match store.held_runs() {
            Ok(runs) => self.keep_awake.settle(
                self.settings.current().keep_mac_awake(),
                self.settings.keeps_awake(&runs),
            ),
            Err(error) => {
                eprintln!("overcoil-runtime: reading whether runs are held failed: {error}");
                self.log
                    .failed(Failure::StoreRead(BackgroundRead::HeldRuns));
            }
        }
    }

    /// Records the lockdown the store observed and when it was first observed, and forgets it
    /// once a recovery ended it. Called with the store held, after every store operation.
    pub fn observe_integrity(&self, store: &Store) {
        let mut held = self.lockdown.lock().unwrap_or_else(PoisonError::into_inner);
        let was_locked = held.is_some();
        *held = store.integrity().lockdown().map(|lockdown| {
            let since = held.map_or_else(|| self.clock.now_ms(), |(_, since)| since);
            (lockdown, since)
        });
        // No grant verifies in lockdown, and a recovery carries none, so entering or leaving
        // it ends every watch that reads its run only through one
        // (`spec/policy/decisions.md`, capabilities granted apart).
        if was_locked != held.is_some() {
            self.grant_withdrawals
                .send_modify(|version| *version = version.wrapping_add(1));
        }
        if let (false, Some((lockdown, _))) = (was_locked, *held) {
            self.log.record(&crate::runtime_log::Event::Lockdown {
                cause: lockdown.cause.as_str(),
            });
        }
        // Entering lockdown is notified once; a recovery clears the item (`ARCHITECTURE.md` §9.5).
        match *held {
            Some(_) => {
                self.notified
                    .post_once(self.notifier.as_ref(), &crate::notifications::lockdown());
            }
            None => self
                .notified
                .clear(self.notifier.as_ref(), crate::notifications::LOCKDOWN_ITEM),
        }
    }

    /// Reads the helper's notification settings again, off the async threads, and keeps what
    /// was read; settings that can't be read in time keep the last state.
    pub async fn refresh_notification_state(self: &Arc<Self>) {
        let notifier = Arc::clone(&self.notifier);
        if let Ok(Some(state)) = tokio::task::spawn_blocking(move || notifier.state()).await {
            self.keep_notification_state(state);
        }
    }

    /// Keeps `state` as where the helper's notification settings stand, the state a status that
    /// reads nothing reports, and moves the attention count when it changed.
    pub fn keep_notification_state(&self, state: crate::notifications::NotificationState) {
        let previous = std::mem::replace(
            &mut *self
                .notification_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
            state,
        );
        if previous != state {
            self.notified.touch();
        }
        self.relaunch.read(state, self.clock.as_ref());
    }

    /// The attention items open now (`spec/protocol/operations.md`, `runtime.status`): every
    /// run waiting for a person's confirmation, every item this runtime notified since it
    /// started that has not cleared, and one for notifications the helper can't post while the
    /// settings file asks for any.
    pub async fn attention_items(self: &Arc<Self>) -> Result<u64, String> {
        let waiting = self
            .with_store(|store| store.awaiting_confirmation_count())
            .await?
            .map_err(|e| e.to_string())?;
        let off = u64::from(
            matches!(
                self.notification_state(),
                crate::notifications::NotificationState::Off
                    | crate::notifications::NotificationState::NotAsked
                    | crate::notifications::NotificationState::Asking
                    | crate::notifications::NotificationState::Refused
            ) && !self.settings.notifications_both_off(),
        );
        Ok(waiting
            .saturating_add(self.notified.open())
            .saturating_add(off))
    }

    /// Where the helper's notification settings stood when last read.
    pub fn notification_state(&self) -> crate::notifications::NotificationState {
        *self
            .notification_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The lockdown the store was in after its last operation, with when the runtime observed
    /// it, or none.
    pub fn lockdown(&self) -> Option<(Lockdown, i64)> {
        *self.lockdown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The key sensitive-value commitments are computed under now.
    pub fn commitment_key(&self) -> [u8; 32] {
        *self
            .commitment_key
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The chain's current root registrations.
    pub fn roots(&self) -> Vec<RegisteredRoot> {
        self.roots
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether restart recovery is still running (`Shared::starting`).
    pub fn is_starting(&self) -> bool {
        self.starting.load(Ordering::SeqCst)
    }

    /// Whether a person drained the runtime, so it takes no runs.
    pub fn is_draining(&self) -> bool {
        self.draining_since
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Drains the runtime from `now` unless it already drains, and answers since when it does.
    pub fn drain(&self, now: i64) -> i64 {
        let mut since = self
            .draining_since
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if since.is_none() {
            self.log.record(&crate::runtime_log::Event::Draining);
        }
        self.updater.drain();
        *since.get_or_insert(now)
    }

    /// Ends a drain, so the runtime takes runs again, and answers whether it was draining
    /// (`decision.undrain`).
    pub fn undrain(&self) -> bool {
        let was = self
            .draining_since
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .is_some();
        if was {
            self.keep_awake.resume();
            self.updater.undrain();
            self.executor.notify_one();
            self.waiter.nudge();
        }
        was
    }

    /// How many runs may take a place under the running cap now: the cap, less the place an
    /// updater check holds (`spec/scheduling/auto-update.md`, a check).
    pub fn run_places(&self) -> u64 {
        self.limits.running().saturating_sub(self.updater.places())
    }

    /// The state `session.hello` reports.
    pub fn hello_state(&self) -> overcoil_protocol::ops::HelloState {
        if self.is_starting() {
            overcoil_protocol::ops::HelloState::Starting
        } else {
            overcoil_protocol::ops::HelloState::Ready
        }
    }

    /// Records that `principal_id` was seen now (`client.list`'s `last_seen_at`).
    pub(crate) fn saw(&self, principal_id: &str) {
        let now = self.now_ms();
        self.last_seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(principal_id.to_owned(), now);
    }

    /// When `principal_id` was last seen since this runtime started, or none.
    pub(crate) fn last_seen(&self, principal_id: &str) -> Option<i64> {
        self.last_seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(principal_id)
            .copied()
    }

    pub fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    /// Sends `session.closing` with reason `client_revoked` to every session authenticated as
    /// the principal, then closes each one (`spec/protocol/principals.md`). Returns how many.
    pub async fn close_principal_sessions(&self, principal_id: &str) -> usize {
        let sessions: Vec<SessionHandle> = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|handle| {
                handle
                    .principal
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .as_deref()
                    == Some(principal_id)
            })
            .cloned()
            .collect();
        for handle in &sessions {
            let _ = handle
                .out
                .send((session::closing_frame_for(ClosingReason::ClientRevoked), 0))
                .await;
            let _ = handle.close.send(true);
        }
        sessions.len()
    }

    /// Replaces the catalogue, and has what waits in Needs you read again, since a file that
    /// appeared or changed may wait for approval now.
    pub fn set_catalogue(&self, catalogue: Catalogue) {
        *self
            .catalogue
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Arc::new(catalogue);
        self.needs_you_changed();
    }

    /// Has what waits in Needs you read again: a command's approval, a client's request or an
    /// enrollment may have joined or left it. The same changes may let a command run without
    /// approval or stop it, so the scheduler reads the schedules of the present files again.
    pub fn needs_you_changed(&self) {
        self.needs_you.notify_one();
        if self.unapproved.is_some() {
            self.waiter.nudge();
        }
    }

    /// The catalogue as it is now.
    pub fn catalogue(&self) -> Arc<Catalogue> {
        Arc::clone(
            &self
                .catalogue
                .read()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}

/// The runtime's own environment as the login-session snapshot. A variable whose name or value
/// isn't UTF-8 can't be a profile's to pass, so it is left out.
fn session_snapshot() -> BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

/// The app principal's `principals` row, which the runs it requests and their request IDs name.
/// Writing it again changes nothing. Its key is drawn at random and never proven: the app has no
/// enrollment record, so the protocol endpoint never authenticates it, and the approval endpoint
/// identifies it by its code signature. The name `app` is reserved, so no enrolled client holds
/// it (`spec/protocol/principals.md`). A row that can't be written stops the start rather than
/// leaving the app's runs unrecordable.
fn ensure_app_principal(
    store: &mut Store,
    product_version: &str,
    now_ms: i64,
) -> Result<(), StartError> {
    let store_error = |e: overcoil_store::chain::StoreError| StartError::Store(e.to_string());
    let app = session::app_principal();
    if store
        .principal(&app.principal_id)
        .map_err(store_error)?
        .is_some()
    {
        return Ok(());
    }
    let mut key = [0u8; 32];
    platform::random_bytes(&mut key).map_err(|source| StartError::Io {
        path: PathBuf::from("/dev/urandom"),
        source,
    })?;
    store
        .ensure_principal(&PrincipalRow {
            principal_id: app.principal_id.clone(),
            name: app.name,
            kind: app.kind,
            display_name: app.display_name,
            client_version: product_version.to_owned(),
            claimed_info_json: "{}".to_owned(),
            key,
            created_at: now_ms,
        })
        .map_err(store_error)?;
    match store.principal(&app.principal_id).map_err(store_error)? {
        Some(_) => Ok(()),
        None => Err(StartError::Store(
            "the app principal\u{2019}s row could not be written".to_owned(),
        )),
    }
}

/// The roots the runtime serves: in a debug build, the configured ones registered when the chain
/// lacks them and the built-in principal enrolled over them (`debug_only`), unless the chain is
/// in lockdown; otherwise the chain's registrations as they are.
fn startup_roots(
    store: &mut Store,
    config: &Config,
    paths: &Paths,
    now_ms: i64,
) -> Result<Vec<RegisteredRoot>, StartError> {
    #[cfg(debug_assertions)]
    if store.integrity().lockdown().is_none() {
        let roots = debug_only::ensure_roots(store, &config.roots, now_ms)?;
        debug_only::ensure_local_principal(store, paths, &roots, now_ms)?;
        return Ok(roots);
    }
    if !config.roots.is_empty() {
        eprintln!("overcoil-runtime: the roots named on the command line were not registered");
    }
    let _ = (paths, now_ms);
    catalogue::registered_roots(store).map_err(|e| StartError::Store(e.to_string()))
}

/// A serving runtime.
pub struct Server {
    pub paths: Paths,
    shared: Arc<Shared>,
    stop: watch::Sender<bool>,
    accept: JoinHandle<()>,
    accept_approval: JoinHandle<()>,
    executor: JoinHandle<()>,
    scheduler: JoinHandle<()>,
    watching: JoinHandle<()>,
    settings: JoinHandle<()>,
    needs_you: JoinHandle<()>,
    updater: JoinHandle<()>,
    relaunch: JoinHandle<()>,
    lock: RuntimeLock,
}

/// The lock files this process holds. A record lock never conflicts with another description in
/// the same process, so a second start inside one process is refused here.
static HELD: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// The singleton lock: the open lock file, released by closing it, and the process-local
/// registration released right after, so a start that follows a stop never sees either.
struct RuntimeLock {
    file: Option<File>,
    path: PathBuf,
}

impl Drop for RuntimeLock {
    fn drop(&mut self) {
        // The descriptor closes first, which is what releases the kernel's lock.
        drop(self.file.take());
        HELD.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.path);
    }
}

fn io_error(path: &Path) -> impl Fn(io::Error) -> StartError + '_ {
    move |source| StartError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn failed(reason: StartReason, detail: impl Into<String>) -> StartError {
    StartError::Failed {
        reason,
        detail: detail.into(),
    }
}

/// Step 1: the socket directory is a directory the runtime's user owns, not a symbolic link,
/// with mode 0700.
fn check_run_dir(paths: &Paths) -> Result<(), StartError> {
    match fs::DirBuilder::new().mode(0o700).create(&paths.support) {
        Ok(()) => {}
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
        Err(source) => return Err(io_error(&paths.support)(source)),
    }
    match fs::DirBuilder::new().mode(0o700).create(&paths.run_dir) {
        Ok(()) => {}
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
        Err(source) => return Err(io_error(&paths.run_dir)(source)),
    }
    let meta = fs::symlink_metadata(&paths.run_dir).map_err(io_error(&paths.run_dir))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(failed(
            StartReason::SocketDirectoryUntrusted,
            "the socket directory is not a directory",
        ));
    }
    if meta.uid() != platform::current_uid() {
        return Err(failed(
            StartReason::SocketDirectoryUntrusted,
            "the socket directory is owned by another user",
        ));
    }
    if meta.mode() & 0o077 != 0 {
        fs::set_permissions(&paths.run_dir, fs::Permissions::from_mode(0o700))
            .map_err(io_error(&paths.run_dir))?;
    }
    for endpoint in [&paths.protocol_socket, &paths.approval_socket] {
        if endpoint.as_os_str().len() > MAX_SOCKET_PATH_BYTES {
            return Err(failed(
                StartReason::SocketPathTooLong,
                format!(
                    "{} exceeds {MAX_SOCKET_PATH_BYTES} bytes",
                    endpoint.display()
                ),
            ));
        }
    }
    Ok(())
}

/// Steps 2 and 3: the lock, held for the runtime's life. Registered in this process first, then
/// taken from the kernel as a record lock, which no child this process forks ever holds.
fn take_lock(paths: &Paths) -> Result<RuntimeLock, StartError> {
    let path = fs::canonicalize(&paths.run_dir)
        .map_err(io_error(&paths.run_dir))?
        .join("runtime.lock");
    if !HELD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(path.clone())
    {
        return Err(StartError::AlreadyRunning);
    }
    let mut lock = RuntimeLock { file: None, path };
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&paths.lock)
        .map_err(io_error(&paths.lock))?;
    match platform::try_lock_exclusive(&file) {
        Ok(true) => {
            lock.file = Some(file);
            Ok(lock)
        }
        Ok(false) => Err(StartError::AlreadyRunning),
        Err(source) => Err(io_error(&paths.lock)(source)),
    }
}

fn open_error(error: OpenError) -> StartError {
    match error.refusal() {
        Some(Refusal::Untrusted) => failed(StartReason::StoreUntrusted, error.to_string()),
        Some(Refusal::Foreign) => failed(StartReason::StoreForeign, error.to_string()),
        Some(Refusal::Corrupt) => failed(StartReason::StoreCorrupt, error.to_string()),
        Some(Refusal::VersionUnsupported) => {
            failed(StartReason::StoreVersionUnsupported, error.to_string())
        }
        Some(Refusal::MigrationFailed) => {
            failed(StartReason::StoreMigrationFailed, error.to_string())
        }
        None => StartError::Store(error.to_string()),
    }
}

/// Step 5 for one endpoint path: absent binds; a stale socket of ours is removed; anything
/// else blocks the start.
fn recover_endpoint(path: &Path) -> Result<(), StartError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(io_error(path)(source)),
    };
    if meta.file_type().is_symlink()
        || !meta.file_type().is_socket()
        || meta.uid() != platform::current_uid()
    {
        return Err(failed(
            StartReason::EndpointPathBlocked,
            format!("{} is not a socket this user owns", path.display()),
        ));
    }
    match std::os::unix::net::UnixStream::connect(path) {
        Ok(_) => Err(failed(
            StartReason::EndpointInUse,
            format!("{} is being served", path.display()),
        )),
        Err(source) if source.kind() == io::ErrorKind::ConnectionRefused => {
            fs::remove_file(path).map_err(io_error(path))
        }
        Err(source) => Err(failed(
            StartReason::EndpointPathBlocked,
            format!("{}: {source}", path.display()),
        )),
    }
}

fn bind(path: &Path) -> Result<UnixListener, StartError> {
    let listener = UnixListener::bind(path).map_err(io_error(path))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(io_error(path))?;
    Ok(listener)
}

/// Step 6: who serves, for `doctor`. Nothing trusts it.
fn record_who_serves(
    lock: &mut RuntimeLock,
    product_version: &str,
    started_at: i64,
) -> io::Result<()> {
    let record = json!({
        "pid": std::process::id(),
        "product_version": product_version,
        "protocol_versions": RUNTIME_VERSIONS,
        "started_at": overcoil_store::instant::to_time(started_at),
    });
    let Some(file) = lock.file.as_mut() else {
        return Err(io::Error::other("the lock file is not open"));
    };
    file.set_len(0)?;
    file.write_all(record.to_string().as_bytes())?;
    file.flush()
}

impl Server {
    /// Starts in the order of `spec/protocol/transport.md`, singleton startup: the lock and the
    /// store, then both endpoints bound and the lock file written, then restart recovery while
    /// the endpoints serve `starting` (`Shared::starting`). Every operation but `runtime.status`
    /// is refused with `runtime_starting` until recovery has finished, and the executor starts
    /// only after it, so nothing runs on a store recovery has not settled. Returns once the
    /// runtime is ready.
    pub async fn start(config: Config, pause: Option<Pause>) -> Result<Self, StartError> {
        let paths = Paths::under(&config.support);
        let user = match config.login_user.clone() {
            Some(user) => user,
            None => platform::login_user().map_err(io_error(Path::new("/etc/passwd")))?,
        };
        check_run_dir(&paths)?;
        let mut lock = take_lock(&paths)?;
        let started_at = config.clock.now_ms();
        let store = Store::open(
            &paths.support,
            &Migrations::builtin(),
            &OpenOptions {
                product_version: &config.product_version,
                now_ms: started_at,
            },
            Arc::clone(&config.keys),
        )
        .map_err(open_error)?;
        let schema = store.schema_version().ok();
        match store.opened() {
            Opened::Created => config
                .log
                .record(&crate::runtime_log::Event::StoreCreated { schema }),
            Opened::Migrated { from } => config
                .log
                .record(&crate::runtime_log::Event::StoreMigrated { from, to: schema }),
            Opened::Current => {}
        }
        let log_position = store.last_problem_position().unwrap_or(0);
        recover_endpoint(&paths.protocol_socket)?;
        recover_endpoint(&paths.approval_socket)?;
        let endpoints = Endpoints {
            protocol: bind(&paths.protocol_socket)?,
            approval: bind(&paths.approval_socket)?,
        };
        let unbind = |error: StartError| {
            let _ = fs::remove_file(&paths.protocol_socket);
            let _ = fs::remove_file(&paths.approval_socket);
            error
        };
        record_who_serves(&mut lock, &config.product_version, started_at)
            .map_err(io_error(&paths.lock))
            .map_err(unbind)?;
        // Until recovery has read the chain, commitments have no key it trusts; none is computed
        // while starting, since every operation that would is refused.
        let mut provisional_key = [0u8; 32];
        platform::random_bytes(&mut provisional_key)
            .map_err(io_error(Path::new("/dev/urandom")))
            .map_err(unbind)?;
        let lockdown = store
            .integrity()
            .lockdown()
            .map(|lockdown| (lockdown, started_at));
        // The running cap and keeping the Mac awake are the settings file's, read when the
        // runtime starts (`spec/storage/settings-file.md`).
        let known = crate::settings_file::known(
            &store,
            &catalogue::registered_roots(&store).unwrap_or_default(),
            config
                .settings_file
                .as_deref()
                .and_then(crate::settings_file::home_of)
                .as_deref(),
        );
        let settings = crate::settings_file::Held::new(
            config.settings_file.clone(),
            config.limits,
            Arc::clone(&config.settings_watcher),
            &known,
            started_at,
        )
        .logging(config.log.clone())
        .updating(config.update_settings_file);
        config.log.set_rotation(settings.log_rotation());
        let limits = crate::gates::HeldLimits::new(settings.limits());
        let keep_awake = crate::awake::KeepAwake::new(
            Arc::clone(&config.power),
            settings.current().keep_mac_awake(),
        )
        .logging(config.log.clone());
        let shared = Arc::new(Shared {
            paths: paths.clone(),
            store: Mutex::new(store),
            catalogue: RwLock::new(Arc::new(Catalogue::default())),
            writer: tokio::sync::Mutex::new(()),
            roots: RwLock::new(Vec::new()),
            watcher: Arc::clone(&config.watcher),
            watching: crate::watching::Watching::default(),
            clock: Arc::clone(&config.clock),
            user,
            bash_dir: config.bash_dir.clone(),
            unapproved: config.unapproved.as_ref().map(|platform| {
                Arc::new(crate::unapproved::Starter::logging(
                    Arc::clone(platform),
                    &paths.support,
                    config.bash_dir.as_deref(),
                    config.log.clone(),
                ))
            }),
            session: session_snapshot(),
            started_by: StartedBy::of_this_process(),
            product_version: config.product_version.clone(),
            started_at,
            commitment_key: RwLock::new(provisional_key),
            lockdown: Mutex::new(lockdown),
            peer_verifier: Arc::clone(&config.peer_verifier),
            notifier: Arc::clone(&config.notifier),
            notified: crate::notifications::Notified::default(),
            notification_state: Mutex::new(crate::notifications::NotificationState::Unavailable),
            relaunch: crate::relaunch::Relaunch::new(
                config.relaunch,
                config.clock.readings().continuous_ms,
            ),
            access: crate::access::Access::new(
                Arc::clone(&config.access),
                Arc::clone(&config.clock),
            ),
            presence: RuleVerifier,
            starting: AtomicBool::new(true),
            shutting_down: AtomicBool::new(false),
            draining_since: Mutex::new(None),
            typed_secrets: crate::typed::Held::default(),
            last_seen: Mutex::new(HashMap::new()),
            executor: Notify::new(),
            preparations: Mutex::new(HashMap::new()),
            flow_inputs: Mutex::new(HashMap::new()),
            queued_on: Mutex::new(HashMap::new()),
            flow_plans: crate::flows::parsed::FlowPlans::default(),
            verifications: crate::verification::Verifications::default(),
            stops: Mutex::new(HashMap::new()),
            shutdown: watch::channel(false).0,
            #[cfg(debug_assertions)]
            readiness_checks: Mutex::new(HashMap::new()),
            #[cfg(debug_assertions)]
            history_rows: std::sync::atomic::AtomicU64::new(0),
            #[cfg(debug_assertions)]
            attention_recounts: std::sync::atomic::AtomicU64::new(0),
            sessions: Mutex::new(Vec::new()),
            enrollments: Notify::new(),
            needs_you: Notify::new(),
            run_changes: broadcast::channel(RUN_CHANGE_BACKLOG).0,
            pause,
            limits,
            updater: crate::updater::Updater::new(config.updater.clone(), &paths.support),
            keep_awake,
            screen_lock: Arc::clone(&config.screen_lock),
            settings,
            waiter: Arc::clone(&config.waiter),
            scheduler: tokio::sync::Mutex::new(()),
            scheduler_readings: Mutex::new(None),
            asleep_since: Mutex::new(None),
            retention_ran_at: std::sync::atomic::AtomicI64::new(started_at),
            schedule_changes: watch::channel(0).0,
            grant_withdrawals: watch::channel(0).0,
            log: config.log.clone(),
            log_position: std::sync::atomic::AtomicI64::new(log_position),
        });
        // The startup check, which also lists Overcoil in the Full Disk Access pane, and a check
        // again each time the privacy daemon says a record changed (decision 0008).
        shared.access.check();
        let watched = Arc::downgrade(&shared);
        let watching = shared.access.watch(Box::new(move || {
            if let Some(shared) = watched.upgrade() {
                shared.access.check();
            }
        }));
        if let Err(error) = watching {
            // Without the notification the grant is still checked before every run, and again
            // when `runtime.status` is read once the latest check has stood `Recheck::STATUS`.
            eprintln!("overcoil-runtime: Full Disk Access changes are not watched: {error}");
            shared
                .log
                .failed(Failure::Watch(crate::runtime_log::Watched::FullDiskAccess));
        }
        let (stop, stop_rx) = watch::channel(false);
        let Endpoints { protocol, approval } = endpoints;
        let accept = tokio::spawn(accept_loop(Arc::clone(&shared), protocol, stop_rx.clone()));
        let accept_approval = tokio::spawn(accept_approval_loop(
            Arc::clone(&shared),
            approval,
            stop_rx.clone(),
        ));
        let mut server = Self {
            paths,
            shared,
            stop,
            accept,
            accept_approval,
            executor: tokio::spawn(async {}),
            scheduler: tokio::spawn(async {}),
            watching: tokio::spawn(async {}),
            settings: tokio::spawn(async {}),
            needs_you: tokio::spawn(async {}),
            updater: tokio::spawn(async {}),
            relaunch: tokio::spawn(async {}),
            lock,
        };
        match finish_starting(&server.shared, &config, started_at).await {
            Ok(()) => {
                // A root in a protected location follows the grant: a check that finds it
                // changed watches and scans the roots again (`spec/environment/baseline.md`).
                let watched = Arc::downgrade(&server.shared);
                let handle = tokio::runtime::Handle::current();
                server.shared.access.on_change(Box::new(move |found| {
                    if let Some(shared) = watched.upgrade() {
                        notify_full_disk_access(&shared, found);
                        handle.spawn(async move {
                            crate::watching::rearm_and_refresh(&shared).await;
                        });
                    }
                }));
                // The startup check's own finding, and the settings the helper posts under.
                notify_full_disk_access(&server.shared, server.shared.access.latest());
                let watched = Arc::downgrade(&server.shared);
                server.shared.notifier.on_read(Box::new(move |state| {
                    if let Some(shared) = watched.upgrade() {
                        shared.keep_notification_state(state);
                    }
                }));
                server.shared.refresh_notification_state().await;
                // Runs this start found interrupted ended there: a scheduled one is a failure of
                // its routine, and any one posts its command's finish notification when the
                // person turned it on, notified like any other end (`ARCHITECTURE.md` §9.5).
                let held = Arc::clone(&server.shared);
                let _ = server
                    .shared
                    .with_store(move |store| {
                        for run_id in store.interrupted_at(started_at).unwrap_or_default() {
                            executor::notify_ended(&held, store, &run_id);
                        }
                    })
                    .await;
                // A verification whose runs recovery settled gets its record before anything is
                // served (`spec/storage/transactions.md`, recover).
                crate::verification::sweep(&server.shared).await;
                // Every stricter value the settings file states is on the chain before any
                // command is evaluated (`spec/storage/settings-file.md`, eligibility upgrade).
                crate::settings_file::upgrade::at_start(&server.shared).await;
                // The schedules stored apart from the files move into them once, before the
                // scheduler reads them (`spec/storage/transactions.md`, schedule move).
                crate::schedule_moves::at_start(&server.shared, started_at).await;
                // The exports move into their files once, and the export follows the files, before
                // anything is served (`spec/export/manifest.md`, following the files).
                crate::exports::at_start(&server.shared, started_at).await;
                // Once this start has opened what still waits, what an earlier runtime posted
                // about anything that no longer does is taken back (`ARCHITECTURE.md` §9.5).
                // What waits in Needs you, a schedule still blocked for review included, posts
                // once again, as everything else a start finds waiting does.
                crate::needs_you::reconcile(&server.shared, true).await;
                crate::needs_you::reopen_blocked(&server.shared).await;
                server.shared.withdraw_stale_notices().await;
                // A parked flow recovery left running keeps the Mac awake from the start.
                let held = Arc::clone(&server.shared);
                let _ = server
                    .shared
                    .with_store(move |store| held.settle_keep_awake(store))
                    .await;
                server.executor = tokio::spawn(executor::run_loop(
                    Arc::clone(&server.shared),
                    stop_rx.clone(),
                ));
                server.scheduler = tokio::spawn(scheduler::run_loop(
                    Arc::clone(&server.shared),
                    stop_rx.clone(),
                ));
                server.watching = tokio::spawn(crate::watching::run_loop(
                    Arc::clone(&server.shared),
                    stop_rx.clone(),
                ));
                server.settings = tokio::spawn(crate::settings_file::run_loop(
                    Arc::clone(&server.shared),
                    stop_rx.clone(),
                ));
                server.needs_you = tokio::spawn(crate::needs_you::run_loop(
                    Arc::clone(&server.shared),
                    stop_rx.clone(),
                ));
                // What an update the app started left is read before anything is served.
                crate::updater::after_install(&server.shared);
                server.updater = tokio::spawn(crate::updater::run_loop(
                    Arc::clone(&server.shared),
                    stop_rx.clone(),
                ));
                server.relaunch = tokio::spawn(crate::relaunch::run_loop(
                    Arc::clone(&server.shared),
                    stop_rx,
                ));
                server.shared.starting.store(false, Ordering::SeqCst);
                server
                    .shared
                    .log
                    .record(&crate::runtime_log::Event::Started {
                        version: config.product_version.clone(),
                        schema,
                        started_by: server.shared.started_by,
                    });
                Ok(server)
            }
            Err(error) => {
                // A start that fails after binding shuts down like a stop, so a session that
                // connected while starting is told and both endpoints are removed.
                server.stop().await;
                Err(error)
            }
        }
    }

    /// Subscribes to the run changes the runtime sends its watches.
    pub fn run_changes(&self) -> broadcast::Receiver<RunChange> {
        self.shared.run_changes.subscribe()
    }

    /// The state the runtime's parts share.
    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// What the store observed of the chain, without reading the keychain.
    pub fn integrity(&self) -> overcoil_store::chain::Integrity {
        self.shared
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .integrity()
    }

    /// Stops every run's process group, stops accepting, tells every session, removes both
    /// endpoints and releases the lock last.
    pub async fn stop(self) {
        self.shared.log.record(&crate::runtime_log::Event::Stopping);
        self.shared.shutting_down.store(true, Ordering::SeqCst);
        // Every run's group is asked to end first, so the stop's bound counts from here. The
        // store is held, as a dispatch holds it to commit, so a run either committed its
        // dispatch before this and is stopped, or reads `shutting_down` and isn't dispatched.
        let stopping = tokio::time::Instant::now();
        let shared = Arc::clone(&self.shared);
        let _ = self
            .shared
            .with_store(move |_| {
                shared.shutdown.send_replace(true);
            })
            .await;
        // A stopping runtime holds nothing awake, whatever still runs.
        self.shared.keep_awake.end();
        let _ = self.stop.send(true);
        // No file-system event reaches the runtime once it stops.
        self.shared.watching.stop();
        let _ = self.accept.await;
        let _ = self.accept_approval.await;
        // Each session ends its subscriptions, sends `session.closing` and closes on the stop
        // signal; this waits, boundedly, until every one has.
        let deadline = tokio::time::Instant::now() + SESSION_CLOSE_WAIT;
        while tokio::time::Instant::now() < deadline
            && !self
                .shared
                .sessions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let _ = self.executor.await;
        self.shared.waiter.nudge();
        let _ = self.scheduler.await;
        let _ = self.watching.await;
        let _ = self.settings.await;
        let _ = self.needs_you.await;
        let _ = self.updater.await;
        let _ = self.relaunch.await;
        // Each run's job forgets its stop request once its process group has emptied and its
        // streams have ended; this waits, boundedly, until every one has.
        let deadline = stopping + RUNS_STOP_WAIT;
        while tokio::time::Instant::now() < deadline
            && !self
                .shared
                .stops
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let _ = fs::remove_file(&self.paths.protocol_socket);
        let _ = fs::remove_file(&self.paths.approval_socket);
        self.shared.log.record(&crate::runtime_log::Event::Stopped);
        drop(self.lock);
    }
}

/// Missing Full Disk Access is notified once; a grant clears the item. A check that can't be
/// made says nothing (`ARCHITECTURE.md` §9.5).
fn notify_full_disk_access(shared: &Shared, found: overcoil_protocol::ops::FullDiskAccess) {
    use overcoil_protocol::ops::FullDiskAccess;
    match found {
        FullDiskAccess::Missing => {
            shared.notified.post_once(
                shared.notifier.as_ref(),
                &crate::notifications::full_disk_access(),
            );
        }
        FullDiskAccess::Granted => shared.notified.clear(
            shared.notifier.as_ref(),
            crate::notifications::FULL_DISK_ACCESS_ITEM,
        ),
        FullDiskAccess::Unknown => {}
    }
}

/// Step 7 of singleton startup, restart recovery, with the endpoints already serving `starting`:
/// the recover transaction, the roots, the catalogue, the stop of the processes an earlier
/// runtime left and the reconciliation of the run directories. The store is held for each
/// part that reads or writes it, so a session's read waits for that part to end.
async fn finish_starting(
    shared: &Arc<Shared>,
    config: &Config,
    started_at: i64,
) -> Result<(), StartError> {
    let (left, roots, catalogue) = {
        let mut store = shared.store.lock().unwrap_or_else(PoisonError::into_inner);
        crate::flows::recover(
            &mut store,
            &shared.paths.support,
            started_at,
            shared.clock.flow_clock(),
        )
        .map_err(|e| StartError::Store(e.to_string()))?;
        // The processes an earlier runtime left are read now and stopped before the executor
        // starts, so none of them writes into a run directory being reconciled.
        let left = store
            .left_processes()
            .map_err(|e| StartError::Store(e.to_string()))?;
        if let Some(lockdown) = store.integrity().lockdown() {
            eprintln!(
                "overcoil-runtime: integrity lockdown ({lockdown}): nothing dispatches until a person recovers"
            );
            shared.log.record(&crate::runtime_log::Event::Lockdown {
                cause: lockdown.cause.as_str(),
            });
        }
        let roots = startup_roots(&mut store, config, &shared.paths, started_at)?;
        ensure_app_principal(&mut store, &config.product_version, started_at)?;
        // A typed value lived only in the memory of the runtime that took it.
        store
            .expire_pending_of_kind(
                overcoil_protocol::ops::ClientRequestKind::SecretAdd,
                started_at,
            )
            .map_err(|e| StartError::Store(e.to_string()))?;
        let registered: Vec<Root> = roots.iter().map(|root| root.root.clone()).collect();
        let reach = shared.reach();
        writes::remove_leftovers(&registered, &reach);
        crate::examples::remove_leftover_staging(&registered, &reach);
        // Watched before the scan, so a change made while it reads is reconciled after it.
        crate::watching::arm_starting(shared, &roots, &reach);
        let catalogue = catalogue::load(&mut store, &roots, started_at, &reach)
            .map_err(|e| StartError::Store(e.to_string()))?;
        shared.observe_integrity(&store);
        (left, roots, catalogue)
    };
    for dir in [&shared.paths.runs, &shared.paths.state] {
        match fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
            Err(source) => return Err(io_error(dir)(source)),
        }
    }
    restart::stop_left_processes(
        left,
        Arc::new(platform::ProcessGroups),
        overcoil_engine::process::STOP_GRACE,
        &shared.log,
    )
    .await;
    let mut store = shared.store.lock().unwrap_or_else(PoisonError::into_inner);
    if let Err(error) =
        restart::reconcile_run_directories(&mut store, &shared.paths.runs, started_at)
    {
        // The store stays the authority; what is left is reconciled at the next start.
        eprintln!("overcoil-runtime: reconciling the run directories failed: {error}");
        shared
            .log
            .failed(Failure::Housekeeping(Housekeeping::RunDirectories));
    }
    // Once nothing an earlier runtime started can still write, the retention job runs
    // (`spec/storage/transactions.md`, recover).
    crate::retention::sweep_now(
        &mut store,
        &shared.paths,
        started_at,
        shared.settings.problems_keep_days(),
        &shared.log,
    );
    // Commitments are keyed by the chain key (`spec/policy/dispatch.md`). A store in lockdown
    // has none it trusts and dispatches nothing, so the key drawn for this runtime's life keys
    // the commitments it computes then.
    if let Some(key) = store.commitment_key() {
        *shared
            .commitment_key
            .write()
            .unwrap_or_else(PoisonError::into_inner) = *key.as_bytes();
    }
    shared.observe_integrity(&store);
    *shared.roots.write().unwrap_or_else(PoisonError::into_inner) = roots;
    *shared
        .catalogue
        .write()
        .unwrap_or_else(PoisonError::into_inner) = Arc::new(catalogue);
    Ok(())
}

async fn accept_loop(shared: Arc<Shared>, listener: UnixListener, mut stop: watch::Receiver<bool>) {
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { continue };
                // The peer's user ID comes from the kernel's record of the connection; another
                // user's connection is closed without reading a frame.
                match platform::peer_uid(&stream) {
                    Ok(uid) if uid == platform::current_uid() => {}
                    _ => continue,
                }
                tokio::spawn(session::serve_connection(
                    Arc::clone(&shared),
                    stream,
                    Endpoint::Protocol,
                    stop.clone(),
                ));
            }
            _ = stop.changed() => return,
        }
    }
}

/// The approval endpoint: the peer's user, then its identity and code signature through the
/// verifier, before any frame of its is read. A refused peer is answered with one frame whose
/// `id` is null, the rejection is recorded on standard error, and the connection closes.
///
/// The verification reads the peer's code on disk, which takes as long as its bundle is large,
/// so each connection is judged on a blocking thread of its own: a slow or stalled check holds
/// up neither the accept loop nor any other connection.
async fn accept_approval_loop(
    shared: Arc<Shared>,
    listener: UnixListener,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { continue };
                match platform::peer_uid(&stream) {
                    Ok(uid) if uid == platform::current_uid() => {}
                    _ => continue,
                }
                tokio::spawn(judge_approval_peer(Arc::clone(&shared), stream, stop.clone()));
            }
            _ = stop.changed() => return,
        }
    }
}

/// Verifies one approval-endpoint peer and serves it, or refuses it. The descriptor the verifier
/// judges is the duplicate the session keeps for re-verification, so both name the same
/// connection. A check that can't be completed is a refusal.
async fn judge_approval_peer(
    shared: Arc<Shared>,
    stream: tokio::net::UnixStream,
    stop: watch::Receiver<bool>,
) {
    let Ok(socket) = stream.as_fd().try_clone_to_owned() else {
        let rejection = platform::PeerRejection::IdentityUnavailable(
            "the connection could not be duplicated".to_owned(),
        );
        eprintln!("overcoil-runtime: approval endpoint refused a peer: {rejection}");
        shared.log.record(&rejection.log_event());
        session::reject_peer(stream).await;
        return;
    };
    let verifier = Arc::clone(&shared.peer_verifier);
    let judged = tokio::task::spawn_blocking(move || {
        let verdict = verifier.verify(socket.as_fd());
        (verdict, socket)
    })
    .await;
    match judged {
        Ok((Ok(identity), socket)) => {
            session::serve_connection(
                shared,
                stream,
                Endpoint::Approval { identity, socket },
                stop,
            )
            .await;
        }
        Ok((Err(rejection), _)) => {
            eprintln!("overcoil-runtime: approval endpoint refused a peer: {rejection}");
            shared.log.record(&rejection.log_event());
            session::reject_peer(stream).await;
        }
        Err(error) => {
            let rejection = platform::PeerRejection::IdentityUnavailable(error.to_string());
            eprintln!("overcoil-runtime: approval endpoint refused a peer: {rejection}");
            shared.log.record(&rejection.log_event());
            session::reject_peer(stream).await;
        }
    }
}

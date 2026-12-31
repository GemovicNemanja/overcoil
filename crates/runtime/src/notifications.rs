//! The notifications the runtime helper posts (`ARCHITECTURE.md` §9.5, decision 0009): the helper is the
//! notification client, and a click opens the app at the item through its URL scheme.
//!
//! The runtime decides what to say and about which item, and takes back a notice about
//! something that waits once it no longer does; a [`Notifier`] behind the platform seam delivers
//! and withdraws it. The binary takes the platform's from [`crate::platform::notifier`]; a test
//! substitutes one that records, so no test posts a notification.

use overcoil_protocol::escapes::escaped;

/// One notification: the item it is about, which is also its identity, so a repeat for the same
/// item replaces the delivered one, what a click on it opens, and what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// The item's identifier.
    pub item: String,
    /// What a click opens, as [`item_url`] of it: the item itself, except that a notice about one
    /// run posted under its command's item opens that run, never a later run of the command.
    pub opens: String,
    pub title: String,
    pub body: String,
}

impl Notice {
    /// A notice whose click opens its own item.
    fn opening_itself(item: String, title: String, body: String) -> Self {
        Self {
            opens: item.clone(),
            item,
            title,
            body,
        }
    }
}

/// Where the person's notification settings for the helper stand, as `runtime.status` reports
/// them (`spec/protocol/operations.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationState {
    /// The person allowed them, so notices are posted.
    Authorized,
    /// Nobody has answered the one request and none was sent; nothing is posted.
    NotAsked,
    /// The one request was sent and waits for the person's answer; nothing is posted.
    Asking,
    /// The system answered the latest request with an error and nobody has been asked, so another
    /// can be sent; nothing is posted.
    Refused,
    /// The person turned them off, or allowed them only in a way that shows nothing; nothing is
    /// posted.
    Off,
    /// This process is not the helper, or the platform has no notifications.
    Unavailable,
}

impl NotificationState {
    /// The `notifications` value of `runtime.status`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Authorized => "authorized",
            Self::NotAsked => "not_asked",
            Self::Asking => "asking",
            Self::Refused => "refused",
            Self::Off => "off",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Delivers a notice. Posting never blocks the caller and reports nothing: whether the person
/// saw it is unknowable (decision 0009), so the caller never waits for or relies on it. The
/// runtime posts with the store held, in the hold that ends a run or observes a lockdown, so a
/// post that waited would hold up every operation that reads the store.
pub trait Notifier: Send + Sync {
    fn post(&self, notice: &Notice);

    /// Takes back the notifications posted under `items`: removes each one delivered from
    /// Notification Center, and keeps a post of one not delivered yet from showing. Never blocks
    /// and reports nothing, as a post doesn't; an item with nothing delivered is no error.
    fn withdraw(&self, _items: &[String]) {}

    /// The items of the notifications this process's client has delivered and the person has
    /// not dismissed; none when they could not be read in time. May wait briefly, so the
    /// runtime calls it off its async threads.
    fn delivered(&self) -> Option<Vec<String>> {
        None
    }

    /// Reads where the settings stand, without a dialog; none when they could not be read in
    /// time. May wait briefly, so the runtime calls it off its async threads.
    fn state(&self) -> Option<NotificationState> {
        Some(NotificationState::Unavailable)
    }

    /// Starts the one request for the person's permission when nobody has answered it, without
    /// waiting for the answer, and reads where the settings stand now; none when they could not
    /// be read in time. In every other state it asks nothing.
    fn request(&self) -> Option<NotificationState> {
        self.state()
    }

    /// Hands every later read of the settings a post makes to `observer`, where the platform reads
    /// them before it posts, so a change shows without a read of its own. Called once.
    fn on_read(&self, _observer: ReadObserver) {}

    /// Opens the app at an item as a click on its notice does, through [`item_url`], launching
    /// the app when it isn't running (`app.open`). True when the system took the request; what
    /// the app shows is the app's. It needs no permission for notifications, and may wait
    /// while the system answers, so the runtime calls it off its async threads.
    fn open(&self, _item: &str) -> bool {
        false
    }
}

/// What a post's read of the settings is handed to; it never blocks.
pub type ReadObserver = Box<dyn Fn(NotificationState) + Send + Sync>;

/// How the system answered a request for the person's permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Without an error; the settings say what the answer was.
    Given,
    /// With an error, as when it refuses the request without showing its prompt.
    Error,
}

/// What runs once the system answered a request.
pub type Answered = Box<dyn FnOnce(Answer) + Send>;

/// The platform's notification permission, as the one request needs it: a read of the settings
/// and the system's request. The platform's notifier implements it; a test substitutes a fake.
pub trait Permission: Send + Sync {
    /// Reads where the settings stand, without a dialog; none when they could not be read in
    /// time.
    fn read(&self) -> Option<NotificationState>;

    /// Sends the system's request for the person's answer and returns without waiting for it.
    /// `answered` runs once, on any thread, with how the system answered. False when no request
    /// was sent, and then `answered` never runs.
    fn ask(&self, answered: Answered) -> bool;
}

/// The one request for the helper's notifications (`decision.request_notifications`, decision
/// 0009): it asks only while nobody has answered, never twice at once, and reports `Asking`
/// while the request waits for the person.
///
/// The system's own read can't be trusted for that wait: the moment the request is sent, the
/// notification daemon records the helper's settings as changed, and a read made while its
/// prompt is on the screen can report them off before the person has chosen anything. Only an
/// authorization the read reports is taken before the answer arrives.
///
/// The system can also answer with an error and ask nobody, which leaves its settings unanswered:
/// that is `Refused` until another request is answered without an error or the settings read
/// anything but unanswered.
pub struct OneRequest<P> {
    permission: P,
    latest: std::sync::Arc<std::sync::Mutex<Latest>>,
}

/// Where the latest request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Latest {
    /// None was sent, or its answer is in the settings.
    Settled,
    /// It waits for its answer.
    Waiting,
    /// The system answered it with an error.
    Refused,
}

impl<P: Permission> OneRequest<P> {
    pub fn new(permission: P) -> Self {
        Self {
            permission,
            latest: std::sync::Arc::new(std::sync::Mutex::new(Latest::Settled)),
        }
    }

    fn latest(&self) -> std::sync::MutexGuard<'_, Latest> {
        self.latest
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether a request was sent and its answer has not arrived.
    pub fn waiting(&self) -> bool {
        *self.latest() == Latest::Waiting
    }

    /// Where the settings stand: the read, except that while the request waits for the person
    /// anything short of `Authorized` is `Asking`, and that unanswered settings are `Refused`
    /// once the system answered the latest request with an error. None when the settings could
    /// not be read.
    pub fn state(&self) -> Option<NotificationState> {
        let before = *self.latest();
        Some(settle(&mut self.latest(), before, self.permission.read()?))
    }

    /// Judges a read someone else made of the settings as [`OneRequest::state`] judges its own.
    pub fn judge(&self) -> impl Fn(NotificationState) -> NotificationState + Send + 'static
    where
        P: 'static,
    {
        let latest = std::sync::Arc::clone(&self.latest);
        // Taken before the read, as `state` takes it.
        let before = *self.latest();
        move |read| {
            settle(
                &mut latest
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                before,
                read,
            )
        }
    }

    /// Sends the request when nobody has answered and none waits, one the system refused before
    /// included, without waiting for the person, and answers where the settings stand then:
    /// `Asking` until the system answers it. In every other state it asks nothing.
    pub fn request(&self) -> Option<NotificationState> {
        let state = self.state()?;
        if !matches!(
            state,
            NotificationState::NotAsked | NotificationState::Refused
        ) {
            return Some(state);
        }
        let earlier = {
            let mut latest = self.latest();
            if *latest == Latest::Waiting {
                return Some(NotificationState::Asking);
            }
            std::mem::replace(&mut *latest, Latest::Waiting)
        };
        let answers = std::sync::Arc::clone(&self.latest);
        let sent = self.permission.ask(Box::new(move |answer| {
            *answers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = match answer {
                Answer::Given => Latest::Settled,
                Answer::Error => Latest::Refused,
            };
        }));
        if !sent {
            *self.latest() = earlier;
        }
        self.state()
    }
}

/// Where the settings stand once they read `read`, with the latest request at `before` when the
/// read began.
fn settle(latest: &mut Latest, before: Latest, read: NotificationState) -> NotificationState {
    // Settings that read answered settle an earlier refusal for good. One that arrived during
    // the read stays, since the read may be older than it.
    if before == Latest::Refused
        && *latest == Latest::Refused
        && read != NotificationState::NotAsked
    {
        *latest = Latest::Settled;
    }
    match (*latest, read) {
        (Latest::Waiting, read) if read != NotificationState::Authorized => {
            NotificationState::Asking
        }
        (Latest::Refused, NotificationState::NotAsked) => NotificationState::Refused,
        (_, read) => read,
    }
}

/// The notifier of a process that is not the bundled helper, and of every platform without an
/// adapter: it posts nothing and opens nothing.
#[derive(Debug, Default, Clone, Copy)]
pub struct SilentNotifier;

impl Notifier for SilentNotifier {
    fn post(&self, _notice: &Notice) {}
}

/// The attention items the runtime holds open, by identity (`spec/design/core-screens.md`,
/// Notifications). A notice for an item already open is not posted again until the item
/// clears, so repeated failures update one item instead of posting every time (`ARCHITECTURE.md` §9.5).
/// Every change moves [`Notified::changes`], which the `attention` topic watches.
///
/// It also keeps the waiting runs whose notice was posted, which are no attention items of its
/// own (the store counts waiting runs), so the notice is withdrawn once its run stops waiting.
#[derive(Debug)]
pub struct Notified {
    open: std::sync::Mutex<std::collections::BTreeSet<String>>,
    waiting_runs: std::sync::Mutex<std::collections::BTreeSet<String>>,
    changes: tokio::sync::watch::Sender<u64>,
}

impl Default for Notified {
    fn default() -> Self {
        Self {
            open: std::sync::Mutex::new(std::collections::BTreeSet::new()),
            waiting_runs: std::sync::Mutex::new(std::collections::BTreeSet::new()),
            changes: tokio::sync::watch::channel(0).0,
        }
    }
}

impl Notified {
    /// Opens `notice`'s item and posts it, unless the item is already open. True when it
    /// posted.
    pub fn post_once(&self, notifier: &dyn Notifier, notice: &Notice) -> bool {
        self.open_once(notifier, notice, true)
    }

    /// Opens `notice`'s item unless it is already open, and posts it then only when `post`: the
    /// settings file can keep a notification from posting, never an item from opening
    /// (`spec/storage/settings-file.md`). True when it posted.
    pub fn open_once(&self, notifier: &dyn Notifier, notice: &Notice, post: bool) -> bool {
        let fresh = self
            .open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(notice.item.clone());
        if fresh {
            self.touch();
            if post {
                notifier.post(notice);
            }
        }
        fresh && post
    }

    /// The item cleared: the next notice for it is posted. A notice about something that
    /// waited for the person is withdrawn with it, since what it asked for no longer waits; one
    /// that reports what happened stays ([`waits_for_person`]).
    pub fn clear(&self, notifier: &dyn Notifier, item: &str) {
        let removed = self
            .open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(item);
        if removed {
            self.touch();
            if waits_for_person(item) {
                notifier.withdraw(&[item.to_owned()]);
            }
        }
    }

    /// Posts the notice of a run that waits for the person's confirmation, and keeps the run so
    /// its notice is withdrawn once it stops waiting. Called with the store held, after reading
    /// that the run still waits, so no answer can come between that read and the post.
    pub fn post_waiting_run(&self, notifier: &dyn Notifier, notice: &Notice) {
        self.waiting_runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(notice.item.clone());
        notifier.post(notice);
    }

    /// A run moved to `state`. A run whose waiting notice was posted and that no longer waits,
    /// whether it was confirmed, declined, cancelled, expired or refused, has its notice
    /// withdrawn. Called with the store held, for every state change the store reports.
    pub fn run_moved(&self, notifier: &dyn Notifier, run_id: &str, state: &str) {
        if state == "awaiting_confirmation" {
            return;
        }
        let removed = self
            .waiting_runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(run_id);
        if removed {
            notifier.withdraw(&[run_id.to_owned()]);
        }
    }

    /// Of the items `delivered`, the notices about something that waited for the person that
    /// nothing open holds: what an earlier runtime posted about a run its restart ended, or an
    /// item that cleared while no runtime ran. Each item is named once.
    pub fn stale(&self, delivered: &[String]) -> Vec<String> {
        let open = self
            .open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let runs = self
            .waiting_runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        delivered
            .iter()
            .filter(|item| waits_for_person(item) && !open.contains(*item) && !runs.contains(*item))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .cloned()
            .collect()
    }

    /// The open items whose identity starts with `prefix`, in order.
    pub fn open_with_prefix(&self, prefix: &str) -> Vec<String> {
        self.open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|item| item.starts_with(prefix))
            .cloned()
            .collect()
    }

    /// How many items are open.
    pub fn open(&self) -> u64 {
        u64::try_from(
            self.open
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
        )
        .unwrap_or(u64::MAX)
    }

    /// Says the attention count may have changed for a reason outside the open items, such as
    /// the notification settings.
    pub fn touch(&self) {
        self.changes
            .send_modify(|version| *version = version.wrapping_add(1));
    }

    /// Moves whenever the open items, or anything [`Notified::touch`] reports, change.
    pub fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }
}

/// Whether a notice under `item` asks the person for something that waits: a run waiting for
/// its confirmation, a flow waiting for or offering a step, a command waiting for approval, a
/// client's request, a client asking to connect, a schedule blocked for review, the integrity
/// lockdown, missing Full Disk Access, and the schedules and Raycast commands a move couldn't
/// write. Such a notice is withdrawn once its item stops waiting. A notice that reports what
/// happened, a run that finished, failed or flagged findings, is history and stays.
pub fn waits_for_person(item: &str) -> bool {
    item.starts_with("run_")
        || item.starts_with("req_")
        || item.starts_with("enr_")
        || item.starts_with(APPROVAL_PREFIX)
        || item.starts_with("flow.")
        || item.starts_with("blocked.")
        || [
            LOCKDOWN_ITEM,
            FULL_DISK_ACCESS_ITEM,
            SCHEDULE_MOVE_ITEM,
            RAYCAST_MOVE_ITEM,
        ]
        .contains(&item)
}

/// What the item of a command waiting for approval starts with; the command's ID follows.
pub const APPROVAL_PREFIX: &str = "approval.";

/// The item of a command whose version waits for the person's approval.
pub fn approval_item(command_id: &str) -> String {
    format!("{APPROVAL_PREFIX}{command_id}")
}

/// The title of the notice for a command waiting for approval.
pub const APPROVAL_TITLE: &str = "A command waits for your approval";

/// The notice for a command whose version waits for the person's approval: a new one, or one
/// that changed since its last approval. It names the command and nothing its file says.
pub fn awaiting_approval(command_id: &str, command: &str, changed: bool) -> Notice {
    let body = if changed {
        format!("{command} changed and waits for your approval in Overcoil.")
    } else {
        format!("{command} is new and waits for your approval in Overcoil.")
    };
    Notice::opening_itself(approval_item(command_id), APPROVAL_TITLE.to_owned(), body)
}

/// The title of the notice for a client's request.
pub const REQUEST_TITLE: &str = "A client asks for your decision";

/// The notice for a client's request for a decision only the person makes, under its request
/// ID. It says nothing of what the request asks or who sent it, which the page shows.
pub fn client_request(request_id: &str) -> Notice {
    Notice::opening_itself(
        request_id.to_owned(),
        REQUEST_TITLE.to_owned(),
        "A connected client is waiting for your answer in Overcoil.".to_owned(),
    )
}

/// The title of the notice for a client asking to connect.
pub const ENROLLMENT_TITLE: &str = "A client asks to connect";

/// The notice for a client asking to connect, under its enrollment ID. It names no client: the
/// name is the client's own claim, which the page shows beside its pairing code.
pub fn enrollment(enrollment_id: &str) -> Notice {
    Notice::opening_itself(
        enrollment_id.to_owned(),
        ENROLLMENT_TITLE.to_owned(),
        "A client is waiting for you to let it connect in Overcoil.".to_owned(),
    )
}

/// The item of a command's failed scheduled runs.
pub fn failures_item(command_id: &str) -> String {
    format!("failures.{command_id}")
}

/// The item of a command whose schedule waits for review.
pub fn blocked_item(command_id: &str) -> String {
    format!("blocked.{command_id}")
}

/// The item of a command whose latest run flagged findings.
pub fn findings_item(command_id: &str) -> String {
    format!("findings.{command_id}")
}

/// The notice for the run `run_id` whose routine flagged findings, under its command's item; a
/// click opens that run. It names the command, after the item the run was made for by its
/// `label`, and never what the findings say, which is the routine's claim.
pub fn findings(command_id: &str, run_id: &str, command: &str, label: Option<&str>) -> Notice {
    Notice {
        item: findings_item(command_id),
        opens: run_id.to_owned(),
        title: match label {
            Some(label) => format!("{} has findings", escaped(label)),
            None => format!("{command} has findings"),
        },
        body: format!("A run of {command} reported findings. Open Overcoil to read them."),
    }
}

/// The identifier of a command's finish notification, which is no attention item: each one
/// replaces the last one delivered for its command, and a click opens the run it reports.
pub fn finished_item(command_id: &str) -> String {
    format!("finished.{command_id}")
}

/// How a run ended, in the fixed words of `spec/design/core-screens.md` (Run outcomes): the row
/// word of its state, and beside it the task word when the run has a task outcome. None for a
/// state that is no end a finish notification reports: a run still waiting or running, and a
/// rejected run, which never started.
pub fn finish_words(
    state: &str,
    result_file: Option<&str>,
    result_status: Option<&str>,
) -> Option<String> {
    let row = match state {
        "succeeded" => "Finished",
        "failed" => "Failed",
        "cancelled" => "Cancelled",
        "timed_out" => "Timed out",
        "interrupted_unknown" => "Interrupted",
        _ => return None,
    };
    let task = match (result_file, result_status) {
        (Some("valid"), Some("complete")) => Some("reports done"),
        (Some("valid"), Some("incomplete")) => Some("reports incomplete"),
        (Some("valid"), Some("failed")) => Some("reports failed"),
        (Some("missing" | "valid"), _) => Some("no report"),
        (Some("invalid"), _) => Some("report unreadable"),
        _ => None,
    };
    Some(match task {
        Some(task) => format!("{row} \u{b7} {task}"),
        None => row.to_owned(),
    })
}

/// The most characters of the routine's summary a finish notification carries; the whole summary
/// is the result's.
pub const FINISH_SUMMARY_CHARACTERS: usize = 200;

/// The finish notification of the run `run_id`: the command and how its run ended, in `words`
/// from [`finish_words`], then on a line of its own the routine's `summary` of a run that ended
/// well, when it reported one (`spec/design/core-screens.md`, Notifications), and a click opens
/// that run. The row and task words come first and always, so a process that finished never
/// reads as a task done unless the routine reported one. A run made for one item is titled by
/// the item's `label`, with the command before the words. The summary is the routine's one line
/// for a person, kept to one line and cut short past [`FINISH_SUMMARY_CHARACTERS`] with an
/// ellipsis; the notification carries no other input and none of the run's output.
pub fn finished(
    command_id: &str,
    run_id: &str,
    command: &str,
    label: Option<&str>,
    words: &str,
    summary: Option<&str>,
) -> Notice {
    let words = match label {
        Some(_) => format!("{command} \u{b7} {words}"),
        None => words.to_owned(),
    };
    let summary = summary
        .map(|summary| {
            summary
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>()
        })
        .map(|summary| summary.trim().to_owned())
        .filter(|summary| !summary.is_empty())
        .map(|summary| {
            if summary.chars().count() > FINISH_SUMMARY_CHARACTERS {
                let cut: String = summary
                    .chars()
                    .take(FINISH_SUMMARY_CHARACTERS - 1)
                    .collect();
                format!("{}\u{2026}", cut.trim_end())
            } else {
                summary
            }
        });
    Notice {
        item: finished_item(command_id),
        opens: run_id.to_owned(),
        title: label.map_or_else(|| command.to_owned(), escaped),
        body: match summary {
            Some(summary) => format!("{words}\n{summary}"),
            None => words,
        },
    }
}

/// The item of the integrity lockdown.
pub const LOCKDOWN_ITEM: &str = "lockdown";

/// The item of missing Full Disk Access.
pub const FULL_DISK_ACCESS_ITEM: &str = "full-disk-access";

/// The item of the schedules the one-time move into the command files removed instead of
/// writing (`spec/scheduling/schedules.md`, moving existing schedules into the files).
pub const SCHEDULE_MOVE_ITEM: &str = "schedule-move";

/// The notice for the schedules the move couldn't write into their files. It names each with its
/// command and timing, so the person can ask their agent to add it to the file.
pub fn schedule_move(lines: &[String]) -> Notice {
    Notice::opening_itself(
        SCHEDULE_MOVE_ITEM.to_owned(),
        "Some schedules didn\u{2019}t move".to_owned(),
        format!(
            "Overcoil couldn\u{2019}t add these schedules to their command files, so they no longer run: {}. Ask your agent to add them to the files.",
            lines.join("; ")
        ),
    )
}

/// The item of the commands the one-time move of the Raycast exports couldn't write
/// (`spec/policy/approval.md`, buttons).
pub const RAYCAST_MOVE_ITEM: &str = "raycast-move";

/// The notice for the commands whose files the move of the Raycast exports couldn't write. It
/// names each command, so the person can add `raycast` to its `buttons`.
pub fn raycast_move(names: &[String]) -> Notice {
    Notice::opening_itself(
        RAYCAST_MOVE_ITEM.to_owned(),
        "Some Raycast commands didn\u{2019}t move".to_owned(),
        format!(
            "Overcoil couldn\u{2019}t add raycast to the buttons of {}, so Raycast no longer runs them.",
            names.join(", ")
        ),
    )
}

/// The notice for the scheduled run `run_id` that failed, timed out, ended unknown, was refused,
/// or whose routine reported it failed or did not finish, under its command's item; a click
/// opens that run. It names the command and the reason, never an input or anything the output
/// said.
pub fn scheduled_failure(command_id: &str, run_id: &str, command: &str, reason: &str) -> Notice {
    Notice {
        item: failures_item(command_id),
        opens: run_id.to_owned(),
        title: format!("{command} failed"),
        body: format!("A scheduled run of {command} {reason}. Open Overcoil to see the run."),
    }
}

/// How a scheduled run ended, as its failure notice says it: none for a run that succeeded and
/// whose routine reported no failure, for a cancelled run, and for a refusal that has its own
/// notice (integrity lockdown, missing Full Disk Access).
pub fn failure_reason(
    state: &str,
    result_status: Option<&str>,
    rejection_code: Option<&str>,
) -> Option<String> {
    match (state, result_status, rejection_code) {
        ("rejected", _, Some("integrity_lockdown" | "full_disk_access_missing")) => None,
        ("rejected", _, Some(code)) => Some(format!("was refused with {code}")),
        ("rejected", _, None) => Some("was refused".to_owned()),
        ("failed", _, _) => Some("failed".to_owned()),
        ("timed_out", _, _) => Some("timed out".to_owned()),
        ("interrupted_unknown", _, _) => Some("stopped without a known outcome".to_owned()),
        ("succeeded", Some("failed"), _) => Some("reported that its task failed".to_owned()),
        ("succeeded", Some("incomplete"), _) => {
            Some("reported that its task did not finish".to_owned())
        }
        _ => None,
    }
}

/// The notice for a schedule an occurrence found waiting for the person's review.
pub fn blocked_schedule(command_id: &str, command: &str) -> Notice {
    Notice::opening_itself(
        blocked_item(command_id),
        "A schedule is blocked".to_owned(),
        format!("{command}\u{2019}s schedule waits for your review in Overcoil."),
    )
}

/// The notice for the integrity lockdown.
pub fn lockdown() -> Notice {
    Notice::opening_itself(
        LOCKDOWN_ITEM.to_owned(),
        "Overcoil is in integrity lockdown".to_owned(),
        "Nothing runs until you recover in Overcoil.".to_owned(),
    )
}

/// The notice for missing Full Disk Access.
pub fn full_disk_access() -> Notice {
    Notice::opening_itself(
        FULL_DISK_ACCESS_ITEM.to_owned(),
        "Full Disk Access is off".to_owned(),
        "Runs that use Documents, Desktop, Downloads, iCloud Drive, other apps\u{2019} data or another drive are refused until you switch on Overcoil in System Settings.".to_owned(),
    )
}

/// The scheme and host the app claims for items; the item's identifier follows.
pub const ITEM_URL_PREFIX: &str = "overcoil://item/";

/// The URL that opens the app at an item.
pub fn item_url(item: &str) -> String {
    format!("{ITEM_URL_PREFIX}{item}")
}

/// The title of the notice for a run that waits for the person's confirmation.
pub const WAITING_TITLE: &str = "A run is waiting for you";

/// The notice for a run that entered `awaiting_confirmation`: it names the command, and the item
/// the run was made for by its `label`, which no sensitive input gives; never another input.
pub fn waiting_run(run_id: &str, command: &str, label: Option<&str>) -> Notice {
    let run = match label {
        Some(label) => format!("\u{201c}{}\u{201d} \u{b7} {command}", escaped(label)),
        None => command.to_owned(),
    };
    Notice::opening_itself(
        run_id.to_owned(),
        WAITING_TITLE.to_owned(),
        format!("{run} is waiting for your confirmation in Overcoil."),
    )
}

/// The title of the notice for a flow that waits for the person.
pub const WAITING_FLOW_TITLE: &str = "A flow is waiting for you";

/// The item a flow run's waits for the person post under: `flow.` and the ID of its origin, the
/// flow run a principal, a schedule or a verification requested.
pub fn flow_item(origin_run_id: &str) -> String {
    format!("flow.{origin_run_id}")
}

/// The notice for a flow that waits for the person, on a waiting step or a step run's
/// confirmation: it posts under the item of the flow's origin rather than the step run's, and
/// names the flow, never a step's inputs.
pub fn waiting_flow(origin_run_id: &str, flow: &str) -> Notice {
    Notice::opening_itself(
        flow_item(origin_run_id),
        WAITING_FLOW_TITLE.to_owned(),
        format!("{flow} is waiting for you in Overcoil."),
    )
}

/// The title of the notice for a flow that offers the person a step.
pub const OFFERING_FLOW_TITLE: &str = "A flow offers you a step";

/// The notice for a flow that offers the person a step and waits for nothing else: it posts
/// under the item of the flow's origin, and names the flow, never the offer's inputs.
pub fn offering_flow(origin_run_id: &str, flow: &str) -> Notice {
    Notice::opening_itself(
        flow_item(origin_run_id),
        OFFERING_FLOW_TITLE.to_owned(),
        format!("{flow} offers you a step to run in Overcoil."),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scheduled_run_is_a_failure_by_its_state_and_its_routine_verdict() {
        assert_eq!(failure_reason("succeeded", None, None), None);
        assert_eq!(failure_reason("succeeded", Some("complete"), None), None);
        assert_eq!(failure_reason("cancelled", None, None), None);
        assert_eq!(
            failure_reason("failed", None, None).as_deref(),
            Some("failed")
        );
        assert_eq!(
            failure_reason("succeeded", Some("incomplete"), None).as_deref(),
            Some("reported that its task did not finish")
        );
        assert_eq!(
            failure_reason("rejected", None, Some("volume_unavailable")).as_deref(),
            Some("was refused with volume_unavailable")
        );
        // Lockdown and Full Disk Access have notices of their own.
        assert_eq!(
            failure_reason("rejected", None, Some("integrity_lockdown")),
            None
        );
        assert_eq!(
            failure_reason("rejected", None, Some("full_disk_access_missing")),
            None
        );
        let notice = scheduled_failure(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            "run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "Sync",
            "failed",
        );
        assert_eq!(notice.item, "failures.4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d");
        assert_eq!(notice.opens, "run_01j8x4a0b2c4d6e8f0g2h4j6k8");
        assert_eq!(notice.title, "Sync failed");
    }

    /// The notice names apps' data beside the folders, with the curly apostrophe the runtime's
    /// sentences use.
    #[test]
    fn the_full_disk_access_notice_names_apps_data() {
        let notice = full_disk_access();
        assert!(
            notice.body.contains("other apps\u{2019} data"),
            "{}",
            notice.body
        );
        assert_eq!(
            overcoil_fixtures::words::straight_apostrophe(&notice.body),
            None
        );
    }

    /// Records each notice posted and each item withdrawn, and reports `delivered`.
    #[derive(Default)]
    struct Recording(std::sync::Mutex<Vec<Notice>>, std::sync::Mutex<Vec<String>>);

    impl Recording {
        fn withdrawn(&self) -> Vec<String> {
            self.1.lock().unwrap().clone()
        }
    }

    impl Notifier for Recording {
        fn post(&self, notice: &Notice) {
            self.0.lock().unwrap().push(notice.clone());
        }

        fn withdraw(&self, items: &[String]) {
            self.1.lock().unwrap().extend(items.iter().cloned());
        }
    }

    #[test]
    fn an_item_is_notified_once_until_it_clears() {
        let notifier = Recording::default();
        let notified = Notified::default();
        notified.post_once(&notifier, &lockdown());
        notified.post_once(&notifier, &lockdown());
        notified.post_once(&notifier, &full_disk_access());
        assert_eq!(notifier.0.lock().unwrap().len(), 2);
        notified.clear(&notifier, LOCKDOWN_ITEM);
        notified.post_once(&notifier, &lockdown());
        assert_eq!(notifier.0.lock().unwrap().len(), 3);
        assert_eq!(SilentNotifier.state(), Some(NotificationState::Unavailable));
    }

    #[test]
    fn the_open_count_moves_only_when_an_item_opens_or_clears() {
        let notifier = Recording::default();
        let notified = Notified::default();
        let changes = notified.changes();
        let version = || *changes.borrow();
        notified.post_once(&notifier, &lockdown());
        let opened = version();
        assert_eq!(notified.open(), 1);
        notified.post_once(&notifier, &lockdown());
        notified.clear(&notifier, FULL_DISK_ACCESS_ITEM);
        assert_eq!(version(), opened, "nothing opened or cleared");
        notified.clear(&notifier, LOCKDOWN_ITEM);
        assert_eq!(notified.open(), 0);
        assert_ne!(version(), opened);
        let cleared = version();
        notified.touch();
        assert_ne!(version(), cleared, "a touch says the count may have moved");
    }

    /// Settings a test sets, and the requests it holds until it answers them.
    #[derive(Default)]
    struct Settings {
        read: std::sync::Mutex<Option<NotificationState>>,
        asked: std::sync::Mutex<Vec<Answered>>,
        refuses: std::sync::atomic::AtomicBool,
        answers_at_once: std::sync::atomic::AtomicBool,
    }

    impl Settings {
        fn reading(state: NotificationState) -> Self {
            let settings = Self::default();
            settings.set(state);
            settings
        }

        fn set(&self, state: NotificationState) {
            *self.read.lock().unwrap() = Some(state);
        }

        fn asked(&self) -> usize {
            self.asked.lock().unwrap().len()
        }

        /// The person answers every request that waits.
        fn answer(&self) {
            self.answer_with(Answer::Given);
        }

        /// The system answers every request that waits.
        fn answer_with(&self, answer: Answer) {
            let waiting: Vec<_> = self.asked.lock().unwrap().drain(..).collect();
            for answered in waiting {
                answered(answer);
            }
        }
    }

    impl Permission for &Settings {
        fn read(&self) -> Option<NotificationState> {
            *self.read.lock().unwrap()
        }

        fn ask(&self, answered: Answered) -> bool {
            use std::sync::atomic::Ordering;
            if self.refuses.load(Ordering::SeqCst) {
                return false;
            }
            if self.answers_at_once.load(Ordering::SeqCst) {
                answered(Answer::Given);
                return true;
            }
            self.asked.lock().unwrap().push(answered);
            true
        }
    }

    #[test]
    fn the_request_is_asking_until_the_person_answers_and_never_off_before() {
        let settings = Settings::reading(NotificationState::NotAsked);
        let one = OneRequest::new(&settings);
        assert_eq!(one.request(), Some(NotificationState::Asking));
        assert_eq!(settings.asked(), 1);
        assert!(one.waiting());

        // The daemon reports the settings off while its prompt is on the screen.
        settings.set(NotificationState::Off);
        assert_eq!(one.state(), Some(NotificationState::Asking));
        // Asking again while the prompt waits sends nothing.
        assert_eq!(one.request(), Some(NotificationState::Asking));
        assert_eq!(settings.asked(), 1);
        // Settings that can't be read stay unread.
        *settings.read.lock().unwrap() = None;
        assert_eq!(one.state(), None);

        // The person turned them off: the answer shows, and nothing asks again.
        settings.set(NotificationState::Off);
        settings.answer();
        assert!(!one.waiting());
        assert_eq!(one.state(), Some(NotificationState::Off));
        assert_eq!(one.request(), Some(NotificationState::Off));
        assert_eq!(settings.asked(), 0);
    }

    #[test]
    fn an_authorization_shows_before_its_answer_arrives() {
        let settings = Settings::reading(NotificationState::NotAsked);
        let one = OneRequest::new(&settings);
        one.request();
        settings.set(NotificationState::Authorized);
        assert!(one.waiting());
        assert_eq!(one.state(), Some(NotificationState::Authorized));
        settings.answer();
        assert_eq!(one.state(), Some(NotificationState::Authorized));
    }

    /// A request the system answers with an error and no prompt, sent and answered.
    fn refused(settings: &Settings) -> OneRequest<&Settings> {
        let one = OneRequest::new(settings);
        assert_eq!(one.request(), Some(NotificationState::Asking));
        settings.answer_with(Answer::Error);
        assert_eq!(one.state(), Some(NotificationState::Refused));
        assert!(!one.waiting());
        one
    }

    #[test]
    fn a_refused_request_can_be_sent_again_until_one_is_answered() {
        let settings = Settings::reading(NotificationState::NotAsked);
        let one = refused(&settings);
        // Reading again changes nothing, and an unread state says nothing.
        assert_eq!(one.state(), Some(NotificationState::Refused));
        *settings.read.lock().unwrap() = None;
        assert_eq!(one.state(), None);
        assert_eq!(one.request(), None);
        settings.set(NotificationState::NotAsked);

        // Each further request is asked meanwhile, and refused again when the system does.
        assert_eq!(one.request(), Some(NotificationState::Asking));
        assert_eq!(settings.asked(), 1);
        settings.answer_with(Answer::Error);
        assert_eq!(one.state(), Some(NotificationState::Refused));

        // One answered without an error clears it, whatever the settings read.
        one.request();
        settings.answer();
        assert_eq!(one.state(), Some(NotificationState::NotAsked));

        // One the system didn't take leaves the refusal before it.
        let one = refused(&settings);
        settings
            .refuses
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(one.request(), Some(NotificationState::Refused));
        assert!(!one.waiting());
    }

    #[test]
    fn answered_settings_clear_a_refusal_for_good() {
        for answered in [
            NotificationState::Off,
            NotificationState::Authorized,
            NotificationState::Unavailable,
        ] {
            let settings = Settings::reading(NotificationState::NotAsked);
            let one = refused(&settings);
            settings.set(answered);
            assert_eq!(one.request(), Some(answered));
            assert_eq!(settings.asked(), 0, "{answered:?}");
            settings.set(NotificationState::NotAsked);
            assert_eq!(one.state(), Some(NotificationState::NotAsked));
        }
    }

    #[test]
    fn a_no_in_the_prompt_is_off_even_when_an_error_comes_with_it() {
        for answer in [Answer::Given, Answer::Error] {
            let settings = Settings::reading(NotificationState::NotAsked);
            let one = OneRequest::new(&settings);
            one.request();
            settings.set(NotificationState::Off);
            settings.answer_with(answer);
            assert_eq!(one.state(), Some(NotificationState::Off), "{answer:?}");
        }
    }

    #[test]
    fn only_an_unanswered_request_is_sent_and_a_refused_one_leaves_nothing_waiting() {
        use std::sync::atomic::Ordering;
        for answered in [
            NotificationState::Off,
            NotificationState::Authorized,
            NotificationState::Unavailable,
        ] {
            let settings = Settings::reading(answered);
            let one = OneRequest::new(&settings);
            assert_eq!(one.request(), Some(answered));
            assert_eq!(settings.asked(), 0, "{answered:?}");
            assert!(!one.waiting());
        }

        let settings = Settings::default();
        let one = OneRequest::new(&settings);
        assert_eq!(one.request(), None, "an unread state asks nothing");
        assert_eq!(settings.asked(), 0);

        settings.set(NotificationState::NotAsked);
        settings.refuses.store(true, Ordering::SeqCst);
        assert_eq!(one.request(), Some(NotificationState::NotAsked));
        assert!(
            !one.waiting(),
            "a request the system didn't take waits for nothing"
        );
        settings.set(NotificationState::Off);
        assert_eq!(one.state(), Some(NotificationState::Off));

        let settings = Settings::reading(NotificationState::NotAsked);
        settings.answers_at_once.store(true, Ordering::SeqCst);
        let one = OneRequest::new(&settings);
        assert_eq!(one.request(), Some(NotificationState::NotAsked));
        assert!(!one.waiting(), "an answer before the request returned");
    }

    #[test]
    fn a_findings_notice_names_its_command_and_nothing_the_findings_say() {
        let notice = findings(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            "run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "Sweep",
            None,
        );
        assert_eq!(notice.item, "findings.4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d");
        assert_eq!(notice.opens, "run_01j8x4a0b2c4d6e8f0g2h4j6k8");
        assert_eq!(
            notice.item,
            findings_item("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d")
        );
        assert_eq!(notice.title, "Sweep has findings");
        assert_eq!(
            notice.body,
            "A run of Sweep reported findings. Open Overcoil to read them."
        );
    }

    /// The finish notification says a run's end in the words the runs list uses, which have one
    /// home: the design contract's Run outcomes.
    #[test]
    fn a_finish_notice_says_each_end_in_the_contracts_run_outcome_words() {
        let contract = overcoil_fixtures::words::run_outcomes().unwrap();
        for (state, row) in &contract.states {
            if let Some(words) = finish_words(state, None, None) {
                assert_eq!(&words, row, "{state}");
            }
        }
        for (task, row) in &contract.tasks {
            let (file, status) = match task.as_str() {
                "missing" | "invalid" => (task.as_str(), None),
                status => ("valid", Some(status)),
            };
            assert_eq!(
                finish_words("succeeded", Some(file), status),
                Some(format!("{} \u{b7} {row}", contract.states["succeeded"])),
                "{task}"
            );
        }
    }

    #[test]
    fn a_finish_notice_says_the_row_word_and_the_task_word_and_nothing_the_routine_wrote() {
        let words = |state, file, status| finish_words(state, file, status);
        assert_eq!(
            words("succeeded", Some("valid"), Some("complete")).as_deref(),
            Some("Finished \u{b7} reports done")
        );
        assert_eq!(
            words("succeeded", Some("valid"), Some("incomplete")).as_deref(),
            Some("Finished \u{b7} reports incomplete")
        );
        assert_eq!(
            words("failed", Some("valid"), Some("failed")).as_deref(),
            Some("Failed \u{b7} reports failed")
        );
        // A process that finished never reads as a task done without the routine's report.
        assert_eq!(
            words("succeeded", Some("missing"), None).as_deref(),
            Some("Finished \u{b7} no report")
        );
        assert_eq!(
            words("succeeded", Some("valid"), None).as_deref(),
            Some("Finished \u{b7} no report"),
            "a valid record without a status, as the runs list says it"
        );
        assert_eq!(
            words("timed_out", Some("invalid"), None).as_deref(),
            Some("Timed out \u{b7} report unreadable")
        );
        // An end with no task outcome is its row word alone.
        assert_eq!(words("cancelled", None, None).as_deref(), Some("Cancelled"));
        assert_eq!(
            words("interrupted_unknown", None, None).as_deref(),
            Some("Interrupted")
        );
        // A rejected run never started, and a run that hasn't ended has no end to report.
        for state in [
            "rejected",
            "requested",
            "queued",
            "starting",
            "awaiting_confirmation",
            "running",
        ] {
            assert_eq!(words(state, None, None), None, "{state}");
        }

        let notice = finished(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            "run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "Sweep",
            None,
            "Finished \u{b7} reports done",
            None,
        );
        assert_eq!(notice.item, "finished.4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d");
        assert_eq!(
            item_url(&notice.opens),
            "overcoil://item/run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "a click opens the run it reports, never a later run of its command"
        );
        assert_eq!(notice.title, "Sweep");
        assert_eq!(notice.body, "Finished \u{b7} reports done");

        // The routine's summary follows on a line of its own, kept to one line; a blank one adds
        // nothing, and a long one is cut short with an ellipsis.
        let body = |summary: &str| {
            finished(
                "c",
                "r",
                "Sweep",
                None,
                "Finished \u{b7} reports done",
                Some(summary),
            )
            .body
        };
        assert_eq!(
            body("Saved 12 new messages."),
            "Finished \u{b7} reports done\nSaved 12 new messages."
        );
        assert_eq!(
            body(" two\nlines\t "),
            "Finished \u{b7} reports done\ntwo lines"
        );
        assert_eq!(body("  \n "), "Finished \u{b7} reports done");
        let long = body(&"word ".repeat(100));
        let summary = long.split_once('\n').unwrap().1;
        assert_eq!(summary.chars().count(), FINISH_SUMMARY_CHARACTERS);
        assert!(summary.ends_with("word\u{2026}"), "{summary}");
    }

    /// A command waiting for approval is notified under its own item, naming it and whether it
    /// is new or changed; a request and an enrollment under their own IDs, naming nothing a
    /// client claims.
    #[test]
    fn what_joins_needs_you_is_notified_under_its_own_item() {
        let command = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
        let new = awaiting_approval(command, "Sync", false);
        assert_eq!(new.item, format!("approval.{command}"));
        assert_eq!(new.title, APPROVAL_TITLE);
        assert_eq!(
            new.body,
            "Sync is new and waits for your approval in Overcoil."
        );
        let changed = awaiting_approval(command, "Sync", true);
        assert_eq!(changed.item, new.item, "one item whether new or changed");
        assert_eq!(
            changed.body,
            "Sync changed and waits for your approval in Overcoil."
        );
        let request = client_request("req_01j8x4a0b2c4d6e8f0g2h4j6k8");
        assert_eq!(request.item, "req_01j8x4a0b2c4d6e8f0g2h4j6k8");
        assert_eq!(request.title, REQUEST_TITLE);
        let enrolling = enrollment("enr_01j8x4a0b2c4d6e8f0g2h4j6k8");
        assert_eq!(enrolling.item, "enr_01j8x4a0b2c4d6e8f0g2h4j6k8");
        assert_eq!(enrolling.title, ENROLLMENT_TITLE);
        for notice in [new, changed, request, enrolling] {
            assert_eq!(
                overcoil_fixtures::words::straight_apostrophe(&notice.body),
                None
            );
        }
    }

    #[test]
    fn a_waiting_step_posts_under_its_flows_item_and_names_the_flow() {
        let notice = waiting_flow("run_01j8x4a0b2c4d6e8f0g2h4j6k8", "Deploy");
        assert_eq!(notice.item, "flow.run_01j8x4a0b2c4d6e8f0g2h4j6k8");
        assert_eq!(notice.title, WAITING_FLOW_TITLE);
        assert_eq!(notice.body, "Deploy is waiting for you in Overcoil.");
        let offered = offering_flow("run_01j8x4a0b2c4d6e8f0g2h4j6k8", "Deploy");
        assert_eq!(offered.item, notice.item, "one item per origin flow run");
        assert_eq!(offered.title, OFFERING_FLOW_TITLE);
        assert_eq!(offered.body, "Deploy offers you a step to run in Overcoil.");
    }

    #[test]
    fn the_open_items_of_a_kind_are_read_by_prefix() {
        let notified = Notified::default();
        let notifier = SilentNotifier;
        notified.post_once(&notifier, &waiting_flow("run_a", "A"));
        notified.post_once(&notifier, &lockdown());
        notified.post_once(&notifier, &offering_flow("run_b", "B"));
        assert_eq!(
            notified.open_with_prefix("flow."),
            ["flow.run_a", "flow.run_b"]
        );
    }

    /// Every notice of a run made for one item names it, its hidden characters as escapes, and its
    /// command.
    #[test]
    fn a_run_made_for_one_item_is_named_by_it_in_its_notices() {
        let label = Some("Sync\u{202e} stalls");
        let finish = finished(
            "c",
            "run_1",
            "Fix issue",
            label,
            "Finished",
            Some("Merged."),
        );
        assert_eq!(finish.title, "Sync\\u{202e} stalls");
        assert_eq!(finish.body, "Fix issue \u{b7} Finished\nMerged.");
        let found = findings("c", "run_1", "Fix issue", label);
        assert_eq!(found.title, "Sync\\u{202e} stalls has findings");
        assert!(found.body.starts_with("A run of Fix issue reported"));
        let waits = waiting_run("run_1", "Fix issue", label);
        assert_eq!(
            waits.body,
            "\u{201c}Sync\\u{202e} stalls\u{201d} \u{b7} Fix issue is waiting for your confirmation in Overcoil."
        );
    }

    #[test]
    fn a_waiting_run_is_its_own_item_and_names_its_command() {
        let notice = waiting_run("run_01j8x4a0b2c4d6e8f0g2h4j6k8", "Greet", None);
        assert_eq!(notice.item, "run_01j8x4a0b2c4d6e8f0g2h4j6k8");
        assert_eq!(notice.title, WAITING_TITLE);
        assert_eq!(
            notice.body,
            "Greet is waiting for your confirmation in Overcoil."
        );
        assert_eq!(
            item_url(&notice.opens),
            "overcoil://item/run_01j8x4a0b2c4d6e8f0g2h4j6k8"
        );
    }

    /// Every notice about something that waits opens its own item, and only a notice about one
    /// run posted under its command's item opens elsewhere: that run.
    #[test]
    fn a_notice_opens_its_own_item_or_the_run_it_reports() {
        let command = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
        let run = "run_01j8x4a0b2c4d6e8f0g2h4j6k8";
        for notice in [
            waiting_run(run, "Greet", None),
            waiting_flow(run, "Deploy"),
            offering_flow(run, "Deploy"),
            blocked_schedule(command, "Sync"),
            lockdown(),
            full_disk_access(),
            schedule_move(&["Sync (Daily at 9:00)".to_owned()]),
            raycast_move(&["Sync".to_owned()]),
            awaiting_approval(command, "Sync", false),
            client_request("req_01j8x4a0b2c4d6e8f0g2h4j6k8"),
            enrollment("enr_01j8x4a0b2c4d6e8f0g2h4j6k8"),
        ] {
            assert_eq!(notice.opens, notice.item, "{}", notice.item);
            assert!(waits_for_person(&notice.item), "{}", notice.item);
        }
        for notice in [
            finished(command, run, "Sync", None, "Finished", None),
            scheduled_failure(command, run, "Sync", "failed"),
            findings(command, run, "Sync", None),
        ] {
            assert_eq!(notice.opens, run, "{}", notice.item);
            assert!(!waits_for_person(&notice.item), "{}", notice.item);
        }
    }

    /// Clearing an item withdraws its notice when it asked the person for something, and
    /// leaves a notice that reports what happened where it is.
    #[test]
    fn a_cleared_item_withdraws_a_waiting_notice_and_keeps_a_report() {
        let notifier = Recording::default();
        let notified = Notified::default();
        let command = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
        let run = "run_01j8x4a0b2c4d6e8f0g2h4j6k8";
        for notice in [
            lockdown(),
            full_disk_access(),
            waiting_flow(run, "Deploy"),
            blocked_schedule(command, "Sync"),
            scheduled_failure(command, run, "Sync", "failed"),
            findings(command, run, "Sync", None),
        ] {
            notified.post_once(&notifier, &notice);
            notified.clear(&notifier, &notice.item);
        }
        assert_eq!(
            notifier.withdrawn(),
            [
                LOCKDOWN_ITEM.to_owned(),
                FULL_DISK_ACCESS_ITEM.to_owned(),
                flow_item(run),
                blocked_item(command),
            ]
        );
        // An item that wasn't open has nothing of this runtime's to withdraw.
        notified.clear(&notifier, LOCKDOWN_ITEM);
        assert_eq!(notifier.withdrawn().len(), 4);
    }

    /// A waiting run's notice is withdrawn on its first move out of `awaiting_confirmation`,
    /// whatever ended the wait, and once; a run whose notice wasn't posted withdraws nothing.
    #[test]
    fn a_waiting_runs_notice_is_withdrawn_once_it_stops_waiting() {
        let notifier = Recording::default();
        let notified = Notified::default();
        let run = "run_01j8x4a0b2c4d6e8f0g2h4j6k8";
        notified.post_waiting_run(&notifier, &waiting_run(run, "Greet", None));
        assert_eq!(notified.open(), 0, "the store counts waiting runs");
        notified.run_moved(&notifier, run, "awaiting_confirmation");
        assert!(notifier.withdrawn().is_empty(), "it still waits");
        notified.run_moved(&notifier, run, "rejected");
        assert_eq!(notifier.withdrawn(), [run.to_owned()]);
        notified.run_moved(&notifier, run, "cancelled");
        notified.run_moved(&notifier, "run_01j8x4a0b2c4d6e8f0g2h4j6k9", "queued");
        assert_eq!(notifier.withdrawn(), [run.to_owned()]);
        for state in ["queued", "cancelled", "rejected"] {
            let notifier = Recording::default();
            notified.post_waiting_run(&notifier, &waiting_run(run, "Greet", None));
            notified.run_moved(&notifier, run, state);
            assert_eq!(notifier.withdrawn(), [run.to_owned()], "{state}");
        }
    }

    /// Of what an earlier runtime delivered, only notices about something that waits and that
    /// nothing open holds are stale; reports and what still waits stay.
    #[test]
    fn a_delivered_notice_is_stale_when_what_it_asked_for_no_longer_waits() {
        let notifier = Recording::default();
        let notified = Notified::default();
        let command = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
        let waiting = "run_01j8x4a0b2c4d6e8f0g2h4j6k8";
        let ended = "run_01j8x4a0b2c4d6e8f0g2h4j6k9";
        notified.post_once(&notifier, &lockdown());
        notified.post_waiting_run(&notifier, &waiting_run(waiting, "Greet", None));
        let delivered = [
            LOCKDOWN_ITEM.to_owned(),
            waiting.to_owned(),
            ended.to_owned(),
            ended.to_owned(),
            flow_item(ended),
            blocked_item(command),
            FULL_DISK_ACCESS_ITEM.to_owned(),
            finished_item(command),
            failures_item(command),
            findings_item(command),
        ];
        assert_eq!(
            notified.stale(&delivered),
            [
                blocked_item(command),
                flow_item(ended),
                FULL_DISK_ACCESS_ITEM.to_owned(),
                ended.to_owned(),
            ]
        );
    }
}

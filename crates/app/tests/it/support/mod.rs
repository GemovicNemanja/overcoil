//! A fake runtime and a fake approval channel for the core's tests, fed from the protocol's
//! `examples.json` through `overcoil-fixtures`. Both share one [`World`], so a decision the
//! channel records changes what the client answers next, as it would with the real runtime.
#![allow(
    dead_code,
    reason = "an example keeps the request it was recorded with, which no test reads"
)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use overcoil_app::client::{ClientError, Paths, ProtocolClient, TransportError};
use overcoil_app::core::{
    AppCore, ApprovalChannel, ChannelError, Clock, Config, Decision, DecisionOutcome,
    LifecycleDecision, RootChallenge, SecretInput,
};
use overcoil_fixtures::{Manifest, round_trip};
use overcoil_protocol::decisions::{
    AdmissionForecastParams, AdmissionForecastResult, DecisionChallengeResult,
    DecisionConfirmRunParams, DecisionConfirmRunResult, DecisionRegisterRootResult,
    PendingEnrollment, PendingRun, RetentionChoice, RootDecision, RunAnswer, RunPendingResult,
    ScheduleChoice, ScheduleDecision, TargetResponse,
};
use overcoil_protocol::envelope::{Chunk, Event, EventTag, ProtocolError, Response};
use overcoil_protocol::ops::{
    Approval, ArtifactEntry, ArtifactListResult, ArtifactReadResult, CatalogueState,
    ClientEnrollBeginParams, ClientEnrollBeginResult, ClientEntry, ClientKind, CommandEntry,
    CommandListResult, CommandShowResult, CommandSourceResult, EnableRefusal, EndedReason,
    EnrollmentProgress, EnrollmentState, EventName, ExportEntry, ExportState, HistoryEntry,
    Integrity, Listing, Notifications, OperationName, PAGE_LIMIT_DEFAULT, PAGE_LIMIT_MAX,
    ProfileEntry, ProfileShowResult, ResultFileState, ResultGetResult, RetentionPreview,
    RetentionShowResult, RetentionUsage, ReviewState, RootEntry, RootListResult, RootState, Run,
    RunOutputResult, RunPolicy, RunPreviewResult, RunState, RunStatusResult, RuntimeStatusResult,
    ScheduleCore, ScheduleListResult, ScheduleShowResult, SecretEntry, SubjectKind,
    SubscriptionEnded, TaskOutcome, TaskStatus,
};
use overcoil_protocol::presence::{
    PresenceAssertion, PresenceChallenge, PresenceDecision, PresenceSettings,
};
use overcoil_protocol::scheduling::ScheduleState;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

/// One example: the request sent and the response the contract shows for it.
#[derive(Debug, Clone)]
pub struct Example {
    pub request: Value,
    pub response: Response,
}

/// Every example by case name, and the first successful one per operation.
pub struct Examples {
    pub by_name: BTreeMap<String, Example>,
    pub by_op: BTreeMap<String, Example>,
}

impl Examples {
    pub fn load() -> Self {
        let manifest = Manifest::load("protocol", "examples").unwrap();
        let mut by_name = BTreeMap::new();
        let mut by_op = BTreeMap::new();
        for case in &manifest.cases {
            let request = case.input().unwrap().get("json").unwrap().clone();
            let response = case.expected().unwrap().get("response").unwrap();
            let response: Response = round_trip(response).unwrap();
            let example = Example { request, response };
            if response_ok(&example.response) {
                by_op
                    .entry(case.covers.clone())
                    .or_insert_with(|| example.clone());
            }
            by_name.insert(case.name.clone(), example);
        }
        Self { by_name, by_op }
    }

    /// The typed result of the first successful example of `op`.
    pub fn result<R: DeserializeOwned + Serialize>(&self, op: OperationName) -> R {
        let example = self
            .by_op
            .get(op.as_str())
            .unwrap_or_else(|| panic!("no successful example for {op}"));
        let result = example.response.result.clone().unwrap();
        round_trip(&Value::Object(result)).unwrap()
    }

    /// The error of a named refusal example.
    pub fn refusal(&self, name: &str) -> ProtocolError {
        self.by_name[name].response.error.clone().unwrap()
    }
}

fn response_ok(response: &Response) -> bool {
    response.ok && response.result.is_some()
}

/// One recorded call.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub op: String,
    pub params: Map<String, Value>,
    pub request_id: Option<String>,
}

/// How the fake runtime raises the confirmation of a run it was asked for.
#[derive(Clone)]
pub struct Waits {
    pub policy: &'static str,
    pub target: Value,
    pub fingerprint: String,
}

/// What the fake runtime holds and what the fakes recorded.
pub struct World {
    pub examples: Examples,
    pub runtime: RuntimeStatusResult,
    pub roots: Vec<RootEntry>,
    pub commands: Vec<CommandEntry>,
    pub shows: Vec<CommandShowResult>,
    pub schedules: Vec<ScheduleCore>,
    /// What `schedule.show` answers by schedule ID: the example's schedule for each listed one
    /// at the start. A decision about a schedule changes it the way the runtime would.
    pub schedule_details: BTreeMap<String, ScheduleShowResult>,
    /// The events the fake runtime delivers on the core's next look, as a subscription would.
    pub events: Vec<Event>,
    /// Sources by command reference; a reference not here answers with the example.
    pub sources: BTreeMap<String, CommandSourceResult>,
    /// Earlier retained sources by full-file revision, which `command.source` answers when it
    /// is asked for a revision; any other revision is `not_found`.
    pub revision_sources: BTreeMap<String, CommandSourceResult>,
    /// The preview every `run.preview` answers with, when set.
    pub preview: Option<RunPreviewResult>,
    /// What `profile.show` answers by name; any other name is `not_found`. `profile.list`
    /// answers the stored ones, and the profile decisions change them as the runtime would.
    pub profiles: BTreeMap<String, ProfileShowResult>,
    /// Each deleted profile's last revision and the commands whose admissions still name it, so
    /// a profile created under its name takes the next revision and needs presence.
    pub deleted_profiles: BTreeMap<String, (u64, Vec<String>)>,
    pub runs: BTreeMap<String, Run>,
    pub outputs: BTreeMap<String, Vec<Chunk>>,
    pub results: BTreeMap<String, ResultGetResult>,
    pub artifacts: BTreeMap<String, Vec<ArtifactEntry>>,
    /// What each artifact kept with its content holds, by its run and name.
    pub artifact_bytes: BTreeMap<(String, String), Vec<u8>>,
    /// Each `artifact.read` served: the name and the length it asked for.
    pub artifact_reads: Vec<(String, u64)>,
    /// Every history entry, newest first. `history.list` answers the ones of the kinds, the
    /// command and the `since` asked for, `history_page` to a page.
    pub history: Vec<HistoryEntry>,
    /// How many entries one `history.list` page holds: `HISTORY_PAGE`, so a reader pages, or
    /// the limit the menu asks for, as the runtime answers it, for a sample whose Recent holds
    /// more rows than that.
    pub history_page: usize,
    /// Operations this runtime answers with `unknown_operation`.
    pub unserved: BTreeSet<String>,
    /// Operations this runtime refuses with the given error.
    pub refusals: BTreeMap<String, ProtocolError>,
    /// When set, every call fails as a connection refused.
    pub transport_down: bool,
    /// Operations whose calls fail as a connection refused while the others are answered.
    pub dropped: BTreeSet<String>,
    /// Operations answered with an empty object, which hasn't the shape of their result.
    pub garbled: BTreeSet<String>,
    /// When set, the channel refuses every decision with this error.
    pub channel_refusal: Option<ProtocolError>,
    /// When set, the channel refuses every `decision.challenge` with this error.
    pub challenge_refusal: Option<ProtocolError>,
    /// When set, every challenge, decision, forecast and folder registration the channel is
    /// asked for fails with this error, as the real channel's do when it can't use the approval
    /// endpoint.
    pub channel_failure: Option<ChannelError>,
    pub calls: Vec<Call>,
    pub challenges: Vec<Decision>,
    pub decisions: Vec<(Decision, Option<PresenceAssertion>)>,
    /// What `client.list` answers, or the contract's example when none is set.
    pub clients: Option<Vec<ClientEntry>>,
    /// What `client.pending` answers; an enrollment or a rejection takes its request out.
    pub pending_enrollments: Vec<PendingEnrollment>,
    /// The runs waiting for the person, as `run.pending` lists them.
    pub pending: Vec<PendingRun>,
    /// How many times `run.pending` was read.
    pub pending_reads: usize,
    /// Every answer the channel carried, in order.
    pub answers: Vec<DecisionConfirmRunParams>,
    /// What `secret.list` answers; `decision.secret_set` adds a slot and `decision.secret_remove`
    /// takes one out.
    pub secrets: Vec<SecretEntry>,
    /// Each slot's value as the channel received it, standing in for the keychain.
    pub keychain: BTreeMap<String, String>,
    /// What `retention.show` answers: the example's global limits and, for a command named,
    /// its own values from here, or none set. `decision.retention` changes them.
    pub retention: RetentionShowResult,
    pub command_retention: BTreeMap<String, RetentionChoice>,
    /// What `retention.show` answers for `usage`, whatever the scope.
    pub retention_usage: RetentionUsage,
    /// When set, `retention.show` answers no `usage`, as a runtime that measured nothing yet.
    pub usage_unmeasured: bool,
    /// What `retention.show` answers for a `preview`, whatever the limits; it removes nothing.
    pub retention_preview: RetentionPreview,
    /// The `preview` parameters `retention.show` was asked, in order.
    pub previews: Vec<RetentionChoice>,
    /// What `example.list` answers, or the contract's example when none is set.
    pub example_listing: Option<overcoil_protocol::ops::ExampleListResult>,
    /// When set, `example.list` with content is refused with `too_large`.
    pub examples_too_large: bool,
    /// What `verify.status` answers by verification ID; the contract's example otherwise. A
    /// proposal verification the app asks for is [`PROPOSAL_VERIFICATION`].
    pub verifications: BTreeMap<String, overcoil_protocol::ops::VerifyStatusResult>,
    /// What `command.revisions` answers, or the contract's example when none is set.
    pub revisions: Option<overcoil_protocol::ops::CommandRevisionsResult>,
    /// Every folder a registration was challenged for, in order.
    pub root_challenges: Vec<RootDecision>,
    /// Every registration the channel carried, with whether the example was asked for.
    pub registrations: Vec<(String, RootDecision, bool)>,
    /// Every setup decision a challenge was asked for, in order.
    pub setup_challenges: Vec<overcoil_protocol::decisions::SetupDecision>,
    /// Every `decision.setup` the channel carried and committed, with whether the example was
    /// asked for and the assertion.
    pub setups: Vec<(
        overcoil_protocol::decisions::SetupDecision,
        bool,
        Option<PresenceAssertion>,
    )>,
    /// When set, `decision.setup` is refused with this error.
    pub setup_refusal: Option<ProtocolError>,
    /// What `decision.request_notifications` answers; it also becomes the runtime's reading.
    pub notification_answer: Notifications,
    /// How many times notifications were requested.
    pub notification_requests: usize,
    /// The Raycast export folder and the scripts in it, as `export.status` answers;
    /// `export.raycast` makes the folder hold exactly the commands it names, each `current`.
    pub export_folder: String,
    pub exports: Vec<ExportEntry>,
    /// When set, `export.raycast` answers this instead of the folder it would make.
    pub export_answer: Option<Map<String, Value>>,
    /// Every `client.enroll.begin` the channel carried, key included, as the runtime would
    /// receive it; the tests look for the key everywhere else.
    pub begun: Vec<ClientEnrollBeginParams>,
    /// When set, `client.enroll.begin` is refused with this error.
    pub begin_refusal: Option<ProtocolError>,
    /// When set, a begun request is never listed, as one that expired before it was read.
    pub begun_expires: bool,
    /// When set, `run.request` records a new run of the example command in this state, with the
    /// inputs asked for, and answers with it; otherwise it answers with the contract's example.
    pub request_state: Option<RunState>,
    /// When set, a run `run.request` records in `awaiting_confirmation` is also listed by
    /// `run.pending`, as the runtime raises its confirmation: with this policy, target and
    /// fingerprint, and the inputs it was asked for.
    pub request_waits: Option<Waits>,
    /// The package `repair.build` answers with, in the contract example's envelope, when set.
    pub repair_package: Option<Map<String, Value>>,
    /// The problem log `problem.list` reads, newest first, when set: filtered by its kinds,
    /// command ID and state, `HISTORY_PAGE` to a page.
    pub problems: Option<Vec<overcoil_protocol::ops::Problem>>,
    /// What `command.graph` answers by command reference; any other command is no flow.
    pub graphs: BTreeMap<String, overcoil_protocol::ops::CommandGraphResult>,
    /// What `run.steps` answers by run ID, `LIST_PAGE` rows to a page; any other run is no
    /// flow's.
    pub step_rows: BTreeMap<String, Vec<overcoil_protocol::ops::StepRow>>,
    /// The `run.watch` subscriptions the core holds, by subscription ID: the run watched and the
    /// step rows as the watch last delivered them. At each look the fake sends `run.step` for
    /// each row of `step_rows` that changed since, as the runtime would.
    pub watches: BTreeMap<String, (String, Vec<overcoil_protocol::ops::StepRow>)>,
    /// How many `run.watch` subscriptions the core opened.
    pub watches_opened: u64,
    /// How many sessions the fake client opened; a test moves it on, and clears `watches`, to
    /// stand for a new one, which holds none of the earlier one's subscriptions.
    pub sessions: u64,
    /// What `command.dependents` answers by command reference, `LIST_PAGE` flows to a page; a
    /// command not here is one no flow uses.
    pub dependents: BTreeMap<String, Vec<overcoil_protocol::ops::Dependent>>,
    /// What `admission.forecast` answers for the parameters it is asked with; none for a
    /// runtime that doesn't serve it, which answers `unknown_operation`.
    pub admission_forecast: Option<Box<ForecastAnswer>>,
    /// Each forecast asked for, in order.
    pub admission_forecasts: Vec<AdmissionForecastParams>,
    /// The `flow` member of the admission payload a challenge answers with, when a test sets
    /// it: the flow's pins, grants and the verdict the runtime would record.
    pub challenge_flow: Option<Map<String, Value>>,
    /// The schedules a version's file holds, by command ID, which the runtime lists as enabled
    /// once that version is approved (`spec/scheduling/schedules.md`, the version's tap turns
    /// them on). Approving a flow with such schedules is refused with `schedule_refused` and
    /// `flow_not_unattended` while a child whose pin no longer holds isn't approved with it, as
    /// the runtime's unattended verdict refuses it.
    pub file_schedules: BTreeMap<String, Vec<ScheduleCore>>,
    /// What `offer.list` answers: the open offers and the waiting steps parked on the person,
    /// newest first, `LIST_PAGE` to a page. Answering, taking or dismissing one takes it out.
    pub offers: Vec<overcoil_protocol::ops::PendingPerson>,
    /// How each offer the fake closed closed, by offer ID: the `offer_closed` state a later
    /// decision about it is refused with.
    pub closed_offers: BTreeMap<String, String>,
    /// The value each sensitive input of an offer was bound to, by offer ID and input, standing
    /// in for the commitment the runtime compares an entered value with.
    pub offer_values: BTreeMap<(String, String), String>,
    /// When set, a taken offer's run waits for the person: listed by `run.pending` with this
    /// policy, target and fingerprint.
    pub take_waits: Option<Waits>,
    /// Every `decision.answer_wait`, `decision.take_offer` (with the values entered),
    /// `decision.dismiss_offer` and `decision.skip_cleanup` the channel carried, in order.
    pub answered_waits: Vec<overcoil_protocol::decisions::DecisionAnswerWaitParams>,
    pub taken_offers: Vec<(String, BTreeMap<String, String>)>,
    pub dismissed_offers: Vec<String>,
    pub skipped_cleanups: Vec<String>,
    /// Every `run.cancel` the app sent, by run ID, in order.
    pub cancels: Vec<String>,
    /// The refusal `run.cancel` answers with, when set.
    pub cancel_refusal: Option<ProtocolError>,
    /// The assertion each `decision.take_offer`, `decision.skip_cleanup` and
    /// `decision.register_root` carried, by the operation's name, in order.
    pub direct_presence: Vec<(&'static str, Option<PresenceAssertion>)>,
    /// Every `settings.set` the channel carried, in order; each also changes what the fake
    /// runtime's `runtime.status` reports, as a reread of the file would.
    pub settings_sets: Vec<overcoil_protocol::decisions::SettingChange>,
    /// What `update.status` answers; none for a runtime that doesn't serve it.
    pub update: Option<overcoil_protocol::decisions::UpdateStatusResult>,
    /// How many times the app asked for the check its opening makes
    /// (`decision.check_for_update` with `opened`); a runtime that doesn't serve `update.status`
    /// doesn't serve it either, and one whose setting reads off refuses it.
    pub checks_on_open: u32,
    /// Every package `decision.write_repair_file` was asked to write, in order; the file each
    /// is written to is [`fix_file`] of the package.
    pub repair_files: Vec<String>,
    /// The clean-up steps of each flow run, by run ID, which `decision.skip_cleanup` settles
    /// skipped while they are pending.
    pub cleanup_steps: BTreeMap<String, Vec<String>>,
    /// The clients' requests `request.pending` lists; answering or declining one takes it out.
    pub requests: Vec<overcoil_protocol::decisions::PendingRequest>,
    /// What `settings.pending` answers; an approved or declined page leaves it.
    pub settings_pages: Vec<overcoil_protocol::decisions::SettingsPage>,
    /// Whether each secret saved carried an assertion, in order.
    pub secret_assertions: Vec<bool>,
    /// The entries a secret import's answer reports it couldn't save.
    pub import_failures: Vec<overcoil_protocol::decisions::SecretImportFailure>,
}

/// How the fake runtime answers `admission.forecast`.
pub type ForecastAnswer =
    dyn Fn(&AdmissionForecastParams) -> Result<AdmissionForecastResult, Box<ProtocolError>>;

impl World {
    /// The world the examples describe: one approved `print-message` command with one run.
    pub fn from_examples() -> Self {
        let examples = Examples::load();
        let mut runtime: RuntimeStatusResult = examples.result(OperationName::RuntimeStatus);
        // The example shows safety values that change presence; the world starts from what
        // every runtime asked before the settings file could, and a test changes it.
        runtime.settings.presence = PresenceSettings::default();
        // The example holds the default, under which only the person opens the decision window.
        // The world lets something new waiting open it by itself, so the tests that drive a page
        // from the timer's read reach it without a click; the default's own tests in
        // `decision_window` set it back.
        runtime.settings.app.decision_window_opens_itself = true;
        // The example's settings file has a problem, which waits in Needs you as a page of its
        // own; the world starts with none, and the tests of that page give the runtime theirs.
        runtime.settings.problems.clear();
        let roots: RootListResult = examples.result(OperationName::RootList);
        let commands: CommandListResult = examples.result(OperationName::CommandList);
        let show: CommandShowResult = examples.result(OperationName::CommandShow);
        let schedules: ScheduleListResult = examples.result(OperationName::ScheduleList);
        let shown: ScheduleShowResult = examples.result(OperationName::ScheduleShow);
        let schedule_details: BTreeMap<String, ScheduleShowResult> = schedules
            .items
            .iter()
            .map(|core| (core.schedule_id.clone(), shown.clone()))
            .collect();
        let status: RunStatusResult = examples.result(OperationName::RunStatus);
        let output: RunOutputResult = examples.result(OperationName::RunOutput);
        let result: ResultGetResult = examples.result(OperationName::ResultGet);
        let artifacts: ArtifactListResult = examples.result(OperationName::ArtifactList);
        let retention: RetentionShowResult = examples.result(OperationName::RetentionShow);
        let mut command_retention = BTreeMap::new();
        if let Some(own) = &retention.command {
            command_retention.insert(own.command_id.clone().unwrap_or_default(), own.clone());
        }
        let mut profiles = BTreeMap::new();
        for name in ["profile-show", "profile-show-preset"] {
            let result = examples.by_name[name].response.result.clone().unwrap();
            let shown: ProfileShowResult = round_trip(&Value::Object(result)).unwrap();
            profiles.insert(shown.name.clone(), shown);
        }
        let mut runs = BTreeMap::new();
        let mut outputs = BTreeMap::new();
        outputs.insert(status.run.run_id.clone(), output.chunks);
        runs.insert(status.run.run_id.clone(), status.run);
        let mut results = BTreeMap::new();
        let mut artifact_map = BTreeMap::new();
        artifact_map.insert(result.run_id.clone(), artifacts.items);
        results.insert(result.run_id.clone(), result);
        Self {
            examples,
            runtime,
            roots: roots.items,
            commands: commands.items,
            shows: vec![show],
            schedules: schedules.items,
            schedule_details,
            events: Vec::new(),
            sources: BTreeMap::new(),
            revision_sources: BTreeMap::new(),
            preview: None,
            profiles,
            deleted_profiles: BTreeMap::new(),
            runs,
            outputs,
            results,
            artifacts: artifact_map,
            artifact_bytes: BTreeMap::new(),
            artifact_reads: Vec::new(),
            history: Vec::new(),
            unserved: BTreeSet::new(),
            refusals: BTreeMap::new(),
            transport_down: false,
            dropped: BTreeSet::new(),
            garbled: BTreeSet::new(),
            channel_refusal: None,
            challenge_refusal: None,
            channel_failure: None,
            calls: Vec::new(),
            challenges: Vec::new(),
            decisions: Vec::new(),
            clients: None,
            pending_enrollments: Vec::new(),
            pending: Vec::new(),
            pending_reads: 0,
            answers: Vec::new(),
            secrets: Vec::new(),
            keychain: BTreeMap::new(),
            retention,
            command_retention,
            retention_usage: RetentionUsage {
                runs: 161,
                runs_with_payloads: 150,
                output_bytes: 60_817_408,
                artifacts: 12,
                artifact_bytes: 188_743_680,
                state_bytes: 1_610_612_736,
                state_files: 40,
            },
            usage_unmeasured: false,
            retention_preview: RetentionPreview {
                runs: 61,
                output_bytes: 23_068_672,
                repair_packages: 0,
                source_revisions: 0,
                source_bytes: 0,
            },
            previews: Vec::new(),
            example_listing: None,
            examples_too_large: false,
            verifications: BTreeMap::new(),
            revisions: None,
            root_challenges: Vec::new(),
            registrations: Vec::new(),
            setup_challenges: Vec::new(),
            setups: Vec::new(),
            setup_refusal: None,
            notification_answer: Notifications::Authorized,
            notification_requests: 0,
            export_folder: "/Users/example/Library/Application Support/Overcoil/exports/raycast"
                .to_owned(),
            exports: Vec::new(),
            export_answer: None,
            begun: Vec::new(),
            begin_refusal: None,
            begun_expires: false,
            request_state: None,
            history_page: HISTORY_PAGE,
            request_waits: None,
            repair_package: None,
            problems: None,
            graphs: BTreeMap::new(),
            step_rows: BTreeMap::new(),
            watches: BTreeMap::new(),
            watches_opened: 0,
            sessions: 1,
            dependents: BTreeMap::new(),
            admission_forecast: None,
            admission_forecasts: Vec::new(),
            challenge_flow: None,
            file_schedules: BTreeMap::new(),
            offers: Vec::new(),
            closed_offers: BTreeMap::new(),
            offer_values: BTreeMap::new(),
            take_waits: None,
            answered_waits: Vec::new(),
            taken_offers: Vec::new(),
            dismissed_offers: Vec::new(),
            skipped_cleanups: Vec::new(),
            cancels: Vec::new(),
            cancel_refusal: None,
            direct_presence: Vec::new(),
            settings_sets: Vec::new(),
            update: Some(overcoil_protocol::decisions::UpdateStatusResult {
                auto_update: true,
                staged: None,
                last_check: None,
                failure: None,
                next_check_at: None,
            }),
            checks_on_open: 0,
            repair_files: Vec::new(),
            cleanup_steps: BTreeMap::new(),
            requests: Vec::new(),
            settings_pages: Vec::new(),
            import_failures: Vec::new(),
            secret_assertions: Vec::new(),
        }
    }

    /// Stores a profile as the person's own, with the commands whose admissions name it.
    pub fn store_profile(&mut self, name: &str, revision: u64, profile: Value, used_by: &[&str]) {
        let mut profile = match profile {
            Value::Object(profile) => profile,
            other => panic!("{other} is not an object"),
        };
        profile.insert("overcoil_profile".to_owned(), json!(1));
        self.profiles.insert(
            name.to_owned(),
            ProfileShowResult {
                name: name.to_owned(),
                revision,
                preset: None,
                stored: true,
                profile,
                used_by: used_by.iter().map(|id| (*id).to_owned()).collect(),
            },
        );
    }

    /// What `profile.list` answers: the stored profiles by name.
    pub fn profile_entries(&self) -> Vec<ProfileEntry> {
        self.profiles
            .values()
            .filter(|shown| shown.stored)
            .map(|shown| ProfileEntry {
                name: shown.name.clone(),
                revision: shown.revision,
                preset: shown.preset.clone(),
                stored: true,
                used_by: shown.used_by.len() as u64,
            })
            .collect()
    }

    /// The commands whose admissions name the profile, stored or deleted, which decides whether
    /// a decision about it needs presence (`used_by_admitted_command`).
    fn profile_users(&self, name: &str) -> Vec<String> {
        match self.profiles.get(name).filter(|shown| shown.stored) {
            Some(shown) => shown.used_by.clone(),
            None => self
                .deleted_profiles
                .get(name)
                .map(|(_, users)| users.clone())
                .unwrap_or_default(),
        }
    }

    /// Lists a slot in `secret.list`, as a value the person set would, without a value: the
    /// review reads only which slots have one.
    pub fn set_value(&mut self, slot: &str) {
        if self.secrets.iter().any(|entry| entry.slot == slot) {
            return;
        }
        self.secrets.push(SecretEntry {
            slot: slot.to_owned(),
            created_at: "2026-09-14T08:00:00.000Z".to_owned(),
            value_set_at: "2026-09-14T08:00:00.000Z".to_owned(),
            grants: Vec::new(),
            referenced_by: Vec::new(),
        });
        self.secrets.sort_by(|a, b| a.slot.cmp(&b.slot));
    }

    /// A history entry for a run of the example command, in the shape the runtime writes.
    pub fn run_entry(&self, run_id: &str, state: RunState, summary: &str) -> HistoryEntry {
        let command_id = self.commands[0].core.id.clone();
        HistoryEntry {
            entry_id: format!("h_{run_id}"),
            kind: SubjectKind::Run,
            at: "2026-09-15T08:31:02.114Z".to_owned(),
            command_id,
            run_id: Some(run_id.to_owned()),
            verification_id: None,
            schedule_id: None,
            principal_id: None,
            principal_name: None,
            principal_kind: None,
            state: state.as_str().to_owned(),
            summary: summary.to_owned(),
            note: None,
            task_outcome: None,
            rejection_code: None,
        }
    }

    /// A runs list for the shell's offscreen snapshots: `run_id` as the newest entry in `state`,
    /// then earlier runs of the example command that ended each way a row words, on the day
    /// before and the days before that.
    pub fn sample_history(&mut self, run_id: &str, state: RunState) {
        let mut newest = self.run_entry(run_id, state, &format!("{run_id} ended."));
        // The newest row was asked for when the run it opens was, and reports what that run
        // reports, so the list and the run agree.
        if let Some(run) = self.runs.get(run_id) {
            newest.at.clone_from(&run.requested_at);
        }
        newest.task_outcome = self
            .runs
            .get(run_id)
            .and_then(|run| run.task_outcome.clone())
            .filter(|_| state == RunState::Succeeded)
            .or_else(|| {
                (state == RunState::Succeeded).then_some(TaskOutcome {
                    outputs_accepted: None,
                    status: Some(TaskStatus::Incomplete),
                    result_file: ResultFileState::Valid,
                })
            });
        let earlier = [
            ("2026-09-15T07:12:00.000Z", RunState::Failed, None),
            (
                "2026-09-14T08:30:00.000Z",
                RunState::Succeeded,
                Some(TaskStatus::Complete),
            ),
            ("2026-09-12T09:00:00.000Z", RunState::Rejected, None),
            (
                "2026-09-11T08:30:00.000Z",
                RunState::Succeeded,
                Some(TaskStatus::Complete),
            ),
        ];
        let mut history = vec![newest];
        for (index, (at, state, status)) in earlier.into_iter().enumerate() {
            let id = format!("run_01j8x8a0b2c4d6e8f0g2h4j{index:03}");
            let mut entry = self.run_entry(&id, state, &format!("{id} ended."));
            entry.at = at.to_owned();
            entry.task_outcome = status.map(|status| TaskOutcome {
                outputs_accepted: None,
                status: Some(status),
                result_file: ResultFileState::Valid,
            });
            if state == RunState::Rejected {
                entry.rejection_code = Some("confirmation_declined".to_owned());
            }
            if state == RunState::Failed {
                entry.task_outcome = Some(TaskOutcome {
                    outputs_accepted: None,
                    status: None,
                    result_file: ResultFileState::Missing,
                });
            }
            history.push(entry);
        }
        self.history = history;
    }

    /// Puts a run of the example command in `awaiting_confirmation`: listed by `run.pending` with
    /// the given policy, target and inputs, and recorded for `run.status` with its inputs as the
    /// runtime stores them.
    pub fn add_pending(
        &mut self,
        run_id: &str,
        policy: &str,
        target: Value,
        inputs: Value,
        argv: Value,
    ) -> PendingRun {
        let title = self.commands[0]
            .authored
            .as_ref()
            .map(|authored| authored.title.clone());
        let command = self.commands[0].core.clone();
        let run: PendingRun = serde_json::from_value(json!({
            "run_id": run_id,
            "command": {
                "id": command.id.clone().unwrap(),
                "root": command.root,
                "name": command.name.clone().unwrap(),
                "title": title,
            },
            "requested_by": {"principal_id": "prn_01j8x3m0a2b4c6d8e0f2g4h6j8", "name": "claude-code"},
            "requested_at": "2026-09-15T08:00:00.000Z",
            "expires_at": "2026-09-15T08:05:00.000Z",
            "policy": policy,
            "run_setting": "touch_id",
            "inputs": inputs,
            "invocation": {
                "runner": "argv",
                "executable": "/usr/bin/printf",
                "argv": argv,
                "cwd": "/Users/person/work",
                "environment": [
                    {"name": "HOME", "source": "baseline"},
                    {"name": "OC_MESSAGE", "source": "param"},
                    {"name": "SERVICE_TOKEN", "source": "secret", "slot": "service_token"},
                ],
                "profiles": [{"name": "node", "revision": 3}],
                "timeout_seconds": 60,
            },
            "target": target,
            "invocation_fingerprint": FINGERPRINT,
        }))
        .unwrap();
        let mut recorded = self.runs.values().next().unwrap().clone();
        recorded.run_id = run_id.to_owned();
        recorded.state = RunState::AwaitingConfirmation;
        recorded.started_at = None;
        recorded.ended_at = None;
        recorded.process_outcome = None;
        recorded.task_outcome = None;
        recorded.rejection = None;
        recorded.cancellation = None;
        self.runs.insert(run_id.to_owned(), recorded);
        self.pending.push(run.clone());
        run
    }

    /// A run of the flow-run caller waiting for the person: `add_pending`'s run, requested by a
    /// flow's step instead of a principal, or, with `flow`, a flow's own run, which starts no
    /// process.
    pub fn add_flow_pending(&mut self, run_id: &str, flow: bool) -> PendingRun {
        let mut run = self.add_pending(
            run_id,
            "confirm",
            json!(null),
            json!({"message": "Hello"}),
            json!(["/usr/bin/printf", "%s\n", "Hello"]),
        );
        run.requested_by = serde_json::from_value(json!({
            "flow_run_id": "run_01j8x9f0b2c4d6e8f0g2h4j6k8",
            "step": "greet",
            "items": [],
        }))
        .unwrap();
        if flow {
            run.requested_by = serde_json::from_value(
                json!({"principal_id": "prn_01j8x3m0a2b4c6d8e0f2g4h6j8", "name": "claude-code"}),
            )
            .unwrap();
            run.invocation = serde_json::from_value(json!({
                "runner": "flow",
                "children": [{
                    "command_id": run.command.id.clone(),
                    "executable_digest": "0".repeat(64),
                    "generation": 1,
                }],
                "timeout_seconds": 3600,
            }))
            .unwrap();
        }
        if let Some(listed) = self.pending.last_mut() {
            *listed = run.clone();
        }
        run
    }

    /// What the runtime prepares for a run of `command_id` that waits for the person, when the
    /// command is a flow: its own run starts no process, pins each child its graph pins, and
    /// stops at its deadline. None for any other command.
    pub fn flow_dispatch(
        &self,
        command_id: &str,
    ) -> Option<overcoil_protocol::decisions::PendingDispatch> {
        let authored = self
            .show_for(command_id)?
            .authored
            .filter(|authored| authored.runner == overcoil_protocol::ops::CommandRunner::Flow)?;
        let children = self
            .graphs
            .get(command_id)
            .map(|graph| {
                graph
                    .children
                    .iter()
                    .filter_map(|child| {
                        let pin = child.pin.as_ref()?;
                        Some(overcoil_protocol::decisions::PinnedChild {
                            command_id: child.command_id.clone(),
                            executable_digest: pin.executable_digest.clone(),
                            generation: pin.generation,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(overcoil_protocol::decisions::PendingDispatch::Flow(
            overcoil_protocol::decisions::PendingFlowInvocation {
                runner: overcoil_protocol::decisions::FlowRunner::Flow,
                children,
                timeout_seconds: authored.timeout_seconds,
            },
        ))
    }

    /// Ends a waiting run the way the runtime ends one nobody answered in time.
    pub fn expire(&mut self, run_id: &str) {
        self.pending.retain(|run| run.run_id != run_id);
        self.reject(
            run_id,
            "confirmation_expired",
            "The confirmation for this run expired before it was answered.",
        );
    }

    fn reject(&mut self, run_id: &str, code: &str, message: &str) {
        if let Some(run) = self.runs.get_mut(run_id) {
            run.state = RunState::Rejected;
            run.rejection = Some(ProtocolError {
                code: code.to_owned(),
                message: message.to_owned(),
                field: None,
                spans: Vec::new(),
                diagnostics: Vec::new(),
                retryable: false,
                next_step: None,
                details: Map::new(),
            });
        }
    }

    /// The one command the examples describe, mutably, in the listing and in `command.show`.
    pub fn command_mut(&mut self) -> (&mut CommandEntry, &mut CommandShowResult) {
        (&mut self.commands[0], &mut self.shows[0])
    }

    /// The ID of the last run of the command with this ID.
    pub fn command_last_run(&self, command_id: &str) -> String {
        self.commands
            .iter()
            .find(|entry| entry.core.id.as_deref() == Some(command_id))
            .and_then(|entry| entry.core.last_run.as_ref())
            .map(|last| last.run_id.clone())
            .unwrap()
    }

    /// Sets the example command's review state in both places the runtime reports it.
    pub fn set_review_state(&mut self, state: ReviewState) {
        let (entry, show) = self.command_mut();
        entry.core.review_state = Some(state);
        show.core.review_state = Some(state);
        // A proposal has no approval in force, as the runtime reports it.
        if state == ReviewState::Proposed {
            entry.core.approval = None;
            show.core.approval = None;
        }
    }

    /// Sets one listed command's review state, as `command.list` and `command.show` report it.
    pub fn set_review_state_of(&mut self, command_id: &str, state: ReviewState) {
        let held = &mut *self;
        for core in held
            .commands
            .iter_mut()
            .map(|entry| &mut entry.core)
            .chain(held.shows.iter_mut().map(|show| &mut show.core))
            .filter(|core| core.id.as_deref() == Some(command_id))
        {
            core.review_state = Some(state);
        }
    }

    /// The recorded calls of one operation.
    /// A `run.step` for each row of a watched run's `step_rows` that differs from what its watch
    /// last delivered, as the runtime sends them, for the core's next look.
    fn step_events(&mut self) {
        let mut sent = Vec::new();
        for (subscription_id, (run_id, delivered)) in &mut self.watches {
            for row in self.step_rows.get(run_id.as_str()).into_iter().flatten() {
                let held = delivered
                    .iter_mut()
                    .find(|seen| seen.step == row.step && seen.items == row.items);
                match held {
                    Some(seen) if seen == row => continue,
                    Some(seen) => *seen = row.clone(),
                    None => delivered.push(row.clone()),
                }
                sent.push((subscription_id.clone(), run_id.clone(), row.clone()));
            }
        }
        for (subscription_id, run_id, row) in sent {
            let seq = self.events.len() as u64 + 1;
            self.events.push(Event {
                protocol: 1,
                tag: EventTag::Event,
                subscription: Some(subscription_id),
                seq,
                event: "run.step".to_owned(),
                data: to_object(&overcoil_protocol::ops::RunStepEvent { run_id, row }),
            });
        }
    }

    /// The runtime ending the subscription `subscription_id` with `reason`, as it ends a watch
    /// whose client fell too far behind: no event of it follows `subscription.ended`.
    pub fn end_subscription(&mut self, subscription_id: &str, reason: EndedReason) {
        self.watches.remove(subscription_id);
        let seq = self.events.len() as u64 + 1;
        self.events.push(Event {
            protocol: 1,
            tag: EventTag::Event,
            subscription: Some(subscription_id.to_owned()),
            seq,
            event: EventName::SubscriptionEnded.as_str().to_owned(),
            data: to_object(&SubscriptionEnded { reason }),
        });
    }

    /// A `schedule.changed` for a listed schedule as it stands, for the core's next look.
    pub fn schedule_changed(&mut self, schedule_id: &str) {
        let core = self
            .schedules
            .iter()
            .find(|core| core.schedule_id == schedule_id)
            .cloned()
            .unwrap();
        let seq = self.events.len() as u64 + 1;
        self.events.push(Event {
            protocol: 1,
            tag: EventTag::Event,
            subscription: Some("sub_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned()),
            seq,
            event: "schedule.changed".to_owned(),
            data: object(json!({
                "schedule_id": core.schedule_id,
                "command_id": core.command_id,
                "state": core.state,
                "next_due_at": core.next_due_at,
            })),
        });
    }

    /// A schedule's detail as `schedule.show` serves it, with the runtime's forecast of an
    /// enabling decision (`enable_refusal`): no approval in force for a command that needs one,
    /// then a policy in force other than `allow_scoped` for a command the library lists, else what
    /// the detail holds, which a test sets for the scope.
    pub fn forecast(&self, detail: &ScheduleShowResult) -> ScheduleShowResult {
        let mut detail = detail.clone();
        let command = self
            .commands
            .iter()
            .find(|entry| entry.core.id.as_deref() == Some(detail.schedule.command_id.as_str()));
        let policy = command.and_then(|entry| entry.core.effective_policy);
        let needs_none = command.is_some_and(|entry| entry.core.needs_approval == Some(false));
        if detail.admission_generation.is_none() && !needs_none {
            detail.enable_refusal = Some(EnableRefusal::GenerationNotCurrent);
        } else if detail.admission_generation.is_some()
            && policy.is_some_and(|policy| policy != RunPolicy::AllowScoped)
        {
            detail.enable_refusal = Some(EnableRefusal::PolicyNotAllowScoped);
        }
        detail
    }

    /// Sets a listed schedule's state, cause and generation, in the list and its detail.
    pub fn set_schedule(
        &mut self,
        schedule_id: &str,
        state: ScheduleState,
        cause: Option<&str>,
        generation: Option<u64>,
    ) {
        for core in &mut self.schedules {
            if core.schedule_id == schedule_id {
                core.state = state;
                core.enabled = state == ScheduleState::Enabled;
            }
        }
        if let Some(detail) = self.schedule_details.get_mut(schedule_id) {
            detail.core.state = state;
            detail.core.enabled = state == ScheduleState::Enabled;
            detail.schedule.state = state;
            detail.schedule.cause = cause.map(str::to_owned);
            detail.schedule.generation = generation;
        }
    }

    /// The payload the runtime's challenge returns for a decision about a schedule: a resume's
    /// enablement; a pause appends one the core never challenges.
    pub fn schedule_payload(&self, choice: &ScheduleChoice) -> Map<String, Value> {
        let command = self
            .schedule_details
            .get(&choice.schedule_id)
            .map(|detail| detail.schedule.command_id.clone())
            .unwrap_or_default();
        match &choice.decision {
            ScheduleDecision::Resume { generation } => object(json!({
                "kind": "schedule_enablement",
                "command_id": command,
                "enabled": true,
                "generation": generation,
                "schedule_id": choice.schedule_id,
            })),
            ScheduleDecision::Pause { .. } => Map::new(),
        }
    }

    /// What an accepted decision about a schedule leaves, as the runtime reports it.
    pub fn apply_schedule(&mut self, choice: &ScheduleChoice) {
        let id = choice.schedule_id.as_str();
        match &choice.decision {
            ScheduleDecision::Resume { generation } => {
                self.set_schedule(id, ScheduleState::Enabled, None, *generation);
            }
            ScheduleDecision::Pause { .. } => {
                let generation = self
                    .schedule_details
                    .get(id)
                    .and_then(|detail| detail.schedule.generation);
                self.set_schedule(id, ScheduleState::Paused, Some("person"), generation);
            }
        }
    }

    /// The refusal the runtime gives a flow's approval whose file holds a schedule while a
    /// child whose pin no longer holds isn't approved with it: the flow's unattended verdict
    /// then names that child's step with `child_changed`.
    pub fn schedule_refusal(
        &self,
        admission: &overcoil_app::core::Admission,
    ) -> Option<ProtocolError> {
        let flow = admission.flow.as_ref()?;
        if !self.file_schedules.contains_key(&admission.command_id) {
            return None;
        }
        let graph = self.graphs.get(&admission.command_id)?;
        let unheld = graph.children.iter().any(|child| {
            child.pin.as_ref().is_some_and(|pin| !pin.holds)
                && !flow
                    .approve_children
                    .iter()
                    .any(|listed| listed.command_id == child.command_id)
        });
        unheld.then(|| {
            let mut error = refusal(
                "schedule_refused",
                "The schedule decision doesn\u{2019}t satisfy the rules for this schedule.",
            );
            error.details = Map::from_iter([(
                "reason".to_owned(),
                Value::String("flow_not_unattended".to_owned()),
            )]);
            error
        })
    }

    pub fn calls_of(&self, op: OperationName) -> Vec<Call> {
        self.calls
            .iter()
            .filter(|call| call.op == op.as_str())
            .cloned()
            .collect()
    }

    fn show_for(&self, reference: &str) -> Option<CommandShowResult> {
        self.shows
            .iter()
            .find(|show| {
                show.core.id.as_deref() == Some(reference)
                    || show
                        .core
                        .name
                        .as_deref()
                        .is_some_and(|name| format!("{}/{name}", show.core.root) == reference)
                    || format!("{}/{}", show.core.source.root, show.core.source.path) == reference
            })
            .cloned()
    }
}

/// Leaves a socket at `path` whose listener a `perl` child bound and closed as it exited, so no
/// descriptor of it was ever in this process: the path a stopped runtime leaves, which refuses
/// every connection.
///
/// A listener this process binds and drops doesn't: a process another test thread starts while
/// it is open gets a copy of every descriptor, close-on-exec ones included, and holds them until
/// it starts its program. A connection made in that time is taken rather than refused.
pub fn abandoned_socket(path: &std::path::Path) {
    let status = std::process::Command::new("perl")
        .args([
            "-MIO::Socket::UNIX",
            "-e",
            "IO::Socket::UNIX->new(Type => SOCK_STREAM(), Local => $ARGV[0], Listen => 1) or die qq($!\\n)",
        ])
        .arg(path)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "perl left no socket at {}",
        path.display()
    );
}

/// The error object a runtime answers for an operation it doesn't serve.
pub fn unknown_operation(op: &str) -> ProtocolError {
    ProtocolError {
        code: "unknown_operation".to_owned(),
        message: format!("{op} is not served by this runtime."),
        field: Some("/op".to_owned()),
        spans: Vec::new(),
        diagnostics: Vec::new(),
        retryable: false,
        next_step: None,
        details: Map::new(),
    }
}

/// A refusal with `code` and `message` and nothing else.
pub fn refusal(code: &str, message: &str) -> ProtocolError {
    ProtocolError {
        code: code.to_owned(),
        message: message.to_owned(),
        field: None,
        spans: Vec::new(),
        diagnostics: Vec::new(),
        retryable: false,
        next_step: None,
        details: Map::new(),
    }
}

/// The `presence_required` refusal of `spec/policy/errors.json`.
/// Whether an assertion answers the challenge the fake issues.
fn bound(assertion: Option<&PresenceAssertion>) -> bool {
    assertion.is_some_and(|assertion| {
        assertion.challenge == CHALLENGE && assertion.decision_fingerprint == FINGERPRINT
    })
}

pub fn presence_required() -> ProtocolError {
    ProtocolError {
        code: "presence_required".to_owned(),
        message: "This decision needs a human-presence assertion.".to_owned(),
        field: None,
        spans: Vec::new(),
        diagnostics: Vec::new(),
        retryable: false,
        next_step: None,
        details: Map::new(),
    }
}

/// The `presence_required` refusal with the reason `spec/policy/presence.md` gives it in
/// `details.reason`, as the runtime sends it.
pub fn presence_refused(reason: &str) -> ProtocolError {
    let mut refusal = presence_required();
    refusal
        .details
        .insert("reason".to_owned(), Value::String(reason.to_owned()));
    refusal
}

fn to_object<T: Serialize>(value: &T) -> Map<String, Value> {
    match serde_json::to_value(value).unwrap() {
        Value::Object(object) => object,
        other => panic!("{other} is not an object"),
    }
}

fn listing<T: Serialize>(items: Vec<T>) -> Map<String, Value> {
    to_object(&Listing {
        items,
        next_cursor: None,
    })
}

/// One page of `items` from the cursor `params` carries, `LIST_PAGE` long, so a reader that
/// stops after the first page misses the rest.
fn paged<T: Serialize + Clone>(items: &[T], params: &Map<String, Value>) -> Map<String, Value> {
    let start: usize = params
        .get("page")
        .and_then(|page| page.get("cursor"))
        .and_then(Value::as_str)
        .and_then(|cursor| cursor.parse().ok())
        .unwrap_or(0);
    let end = (start + LIST_PAGE).min(items.len());
    to_object(&Listing {
        items: items[start.min(end)..end].to_vec(),
        next_cursor: (end < items.len()).then(|| end.to_string()),
    })
}

/// One page of `items` from the cursor `params` carries, as long as its limit asks, or
/// `PAGE_LIMIT_DEFAULT` when it names none, as the runtime pages a listing.
fn limited<T: Serialize + Clone>(items: &[T], params: &Map<String, Value>) -> Map<String, Value> {
    let page = params.get("page");
    let start: usize = page
        .and_then(|page| page.get("cursor"))
        .and_then(Value::as_str)
        .and_then(|cursor| cursor.parse().ok())
        .unwrap_or(0);
    let limit = page
        .and_then(|page| page.get("limit"))
        .and_then(Value::as_u64)
        .unwrap_or(PAGE_LIMIT_DEFAULT);
    assert!(
        (1..=PAGE_LIMIT_MAX).contains(&limit),
        "a page limit the runtime refuses: {limit}"
    );
    let end = (start + usize::try_from(limit).unwrap()).min(items.len());
    to_object(&Listing {
        items: items[start.min(end)..end].to_vec(),
        next_cursor: (end < items.len()).then(|| end.to_string()),
    })
}

/// How many artifacts or schedules one page of the fake runtime holds.
pub const LIST_PAGE: usize = 1;

/// How many entries one `history.list` page of the fake runtime holds, so a reader pages.
pub const HISTORY_PAGE: usize = 2;

/// The fake runtime.
pub struct FakeClient {
    pub world: Rc<RefCell<World>>,
}

impl ProtocolClient for FakeClient {
    fn call(
        &mut self,
        op: OperationName,
        params: Map<String, Value>,
        request_id: Option<String>,
    ) -> Result<Map<String, Value>, ClientError> {
        let mut world = self.world.borrow_mut();
        world.calls.push(Call {
            op: op.as_str().to_owned(),
            params: params.clone(),
            request_id,
        });
        if world.transport_down || world.dropped.contains(op.as_str()) {
            return Err(ClientError::Transport(TransportError::ConnectionRefused));
        }
        if world.garbled.contains(op.as_str()) {
            return Ok(Map::new());
        }
        if world.unserved.contains(op.as_str()) {
            return Err(ClientError::Refused(Box::new(unknown_operation(
                op.as_str(),
            ))));
        }
        if let Some(refusal) = world.refusals.get(op.as_str()) {
            return Err(ClientError::Refused(Box::new(refusal.clone())));
        }
        let string = |key: &str| {
            params
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let answer = match op {
            OperationName::RuntimeStatus => to_object(&world.runtime),
            OperationName::RootList => listing(world.roots.clone()),
            OperationName::CommandList => limited(&world.commands, &params),
            OperationName::ScheduleList => paged(&world.schedules, &params),
            OperationName::EventsWatch => object(json!({
                "subscription_id": "sub_01j8x3n1b3c5d7e9f1g3h5j7k9"
            })),
            OperationName::ScheduleShow => match world.schedule_details.get(&string("schedule_id"))
            {
                Some(detail) => to_object(&world.forecast(detail)),
                None => {
                    return Err(ClientError::Refused(Box::new(ProtocolError {
                        code: "not_found".to_owned(),
                        message: "No schedule has that ID.".to_owned(),
                        field: Some("/params/schedule_id".to_owned()),
                        spans: Vec::new(),
                        diagnostics: Vec::new(),
                        retryable: false,
                        next_step: None,
                        details: object(json!({"resource": "schedule"})),
                    })));
                }
            },
            OperationName::SecretList => listing(world.secrets.clone()),
            OperationName::ProfileList => paged(&world.profile_entries(), &params),
            OperationName::ExportStatus => object(json!({
                "folder": world.export_folder,
                "items": world.exports,
                "next_cursor": null,
            })),
            OperationName::ExportRaycast if world.export_answer.is_some() => {
                world.export_answer.clone().unwrap_or_default()
            }
            OperationName::ExportRaycast => {
                let named: Vec<String> = params
                    .get("commands")
                    .and_then(Value::as_array)
                    .map(|ids| {
                        ids.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let file = |id: &str| format!("overcoil-{}.sh", &id[..8.min(id.len())]);
                let before: Vec<String> =
                    world.exports.iter().map(|e| e.command_id.clone()).collect();
                let entry = |id: &str| json!({"command_id": id, "path": file(id)});
                let written: Vec<Value> = named
                    .iter()
                    .filter(|id| !before.contains(id))
                    .map(|id| json!({"command_id": id, "path": file(id), "change": "added"}))
                    .collect();
                let unchanged: Vec<Value> = named
                    .iter()
                    .filter(|id| before.contains(id))
                    .map(|id| entry(id))
                    .collect();
                let removed: Vec<Value> = before
                    .iter()
                    .filter(|id| !named.contains(id))
                    .map(|id| entry(id))
                    .collect();
                world.exports = named
                    .iter()
                    .map(|id| ExportEntry {
                        command_id: id.clone(),
                        path: file(id),
                        schema_revision: "a".repeat(64),
                        metadata_revision: "b".repeat(64),
                        generated_file_hash: "c".repeat(64),
                        generated_at: "2026-09-15T09:00:00.000Z".to_owned(),
                        state: ExportState::Current,
                    })
                    .collect();
                object(json!({
                    "folder": world.export_folder,
                    "written": written,
                    "unchanged": unchanged,
                    "removed": removed,
                    "conflicts": [],
                }))
            }
            OperationName::ExampleList
                if world.examples_too_large
                    && params.get("include_content") == Some(&Value::Bool(true)) =>
            {
                return Err(ClientError::Refused(Box::new(ProtocolError {
                    code: "too_large".to_owned(),
                    message: "The content exceeds 1 MiB; list without it.".to_owned(),
                    field: Some("/params/include_content".to_owned()),
                    spans: Vec::new(),
                    diagnostics: Vec::new(),
                    retryable: false,
                    next_step: None,
                    details: object(json!({"limit": 1_048_576, "unit": "bytes"})),
                })));
            }
            OperationName::ExampleList if world.example_listing.is_some() => {
                let mut listing = world.example_listing.clone().unwrap();
                if params.get("include_content") != Some(&Value::Bool(true)) {
                    for case in &mut listing.cases {
                        case.files = None;
                    }
                }
                to_object(&listing)
            }
            OperationName::RepairBuild if world.repair_package.is_some() => {
                let mut answer = world.examples.by_op[op.as_str()]
                    .response
                    .result
                    .clone()
                    .unwrap();
                answer.insert(
                    "package".to_owned(),
                    Value::Object(world.repair_package.clone().unwrap()),
                );
                answer
            }
            OperationName::CommandRevisions if world.revisions.is_some() => {
                to_object(world.revisions.as_ref().unwrap())
            }
            OperationName::VerifyStatus
                if world.verifications.contains_key(&string("verification_id")) =>
            {
                to_object(&world.verifications[&string("verification_id")])
            }
            OperationName::CommandShow => match world.show_for(&string("command")) {
                Some(show) => to_object(&show),
                None => {
                    return Err(ClientError::Refused(Box::new(ProtocolError {
                        code: "command_not_found".to_owned(),
                        message: "No command matches the reference.".to_owned(),
                        field: Some("/command".to_owned()),
                        spans: Vec::new(),
                        diagnostics: Vec::new(),
                        retryable: false,
                        next_step: None,
                        details: Map::new(),
                    })));
                }
            },
            OperationName::RunStatus => match world.runs.get(&string("run_id")) {
                Some(run) => to_object(&RunStatusResult { run: run.clone() }),
                None => return Err(ClientError::Refused(Box::new(run_not_found()))),
            },
            OperationName::RunOutput => {
                let chunks = world
                    .outputs
                    .get(&string("run_id"))
                    .cloned()
                    .unwrap_or_default();
                let next_seq = chunks.iter().map(chunk_seq).max().unwrap_or(0);
                let after = params.get("after_seq").and_then(Value::as_u64).unwrap_or(0);
                let chunks: Vec<Chunk> = chunks
                    .into_iter()
                    .filter(|chunk| chunk_seq(chunk) > after)
                    .collect();
                to_object(&RunOutputResult {
                    chunks,
                    next_seq,
                    complete: true,
                })
            }
            OperationName::ResultGet => {
                let run_id = string("run_id");
                match world.results.get(&run_id) {
                    Some(result) => to_object(result),
                    None => match world.runs.get(&run_id) {
                        Some(run) => to_object(&ResultGetResult {
                            run_id: run.run_id.clone(),
                            state: run.state,
                            process_outcome: run.process_outcome.clone(),
                            task_outcome: run.task_outcome.clone(),
                            result: None,
                            result_diagnostics: Vec::new(),
                            // A flow's run reads null until a case gives it its flow result.
                            flow_result: run.flow.as_ref().map(|_| None),
                        }),
                        None => return Err(ClientError::Refused(Box::new(run_not_found()))),
                    },
                }
            }
            OperationName::RetentionShow => {
                let command = params.get("command").and_then(Value::as_str).map(|id| {
                    world
                        .command_retention
                        .get(id)
                        .cloned()
                        .unwrap_or(RetentionChoice {
                            artifact_budget_bytes: None,
                            artifact_max_age_ms: None,
                            command_id: Some(id.to_owned()),
                            metadata_only: false,
                            run_max_age_ms: None,
                            run_max_count: None,
                            run_max_output_bytes: None,
                        })
                });
                let preview = params
                    .get("preview")
                    .filter(|preview| !preview.is_null())
                    .map(|preview| {
                        serde_json::from_value::<RetentionChoice>(preview.clone())
                            .expect("a preview is a retention choice")
                    });
                let usage = params.get("usage").and_then(Value::as_bool) == Some(true);
                let answer = RetentionShowResult {
                    global: world.retention.global.clone(),
                    command,
                    usage: (usage && !world.usage_unmeasured).then_some(world.retention_usage),
                    preview: preview.as_ref().map(|_| world.retention_preview),
                };
                if let Some(preview) = preview {
                    world.previews.push(preview);
                }
                to_object(&answer)
            }
            OperationName::ArtifactRead => {
                let name = string("name");
                let kept = world
                    .artifacts
                    .get(&string("run_id"))
                    .and_then(|artifacts| artifacts.iter().find(|a| a.name == name))
                    .is_some_and(|artifact| artifact.removed_at.is_none());
                match world
                    .artifact_bytes
                    .get(&(string("run_id"), name.clone()))
                    .filter(|_| kept)
                {
                    Some(bytes) => {
                        let asked = params["length"].as_u64().unwrap();
                        let served = read_artifact(name.clone(), bytes, asked);
                        world.artifact_reads.push((name, asked));
                        to_object(&served)
                    }
                    None => return Err(ClientError::Refused(Box::new(artifact_not_found()))),
                }
            }
            OperationName::ArtifactList => paged(
                &world
                    .artifacts
                    .get(&string("run_id"))
                    .cloned()
                    .unwrap_or_default(),
                &params,
            ),
            OperationName::CommandSource
                if params
                    .get("revision")
                    .is_some_and(|revision| !revision.is_null()) =>
            {
                match world.revision_sources.get(&string("revision")) {
                    Some(source) => to_object(source),
                    None => return Err(ClientError::Refused(Box::new(revision_not_found()))),
                }
            }
            OperationName::CommandSource if world.sources.contains_key(&string("command")) => {
                to_object(&world.sources[&string("command")])
            }
            OperationName::ProfileShow => match world.profiles.get(&string("name")) {
                Some(shown) => to_object(shown),
                None => return Err(ClientError::Refused(Box::new(profile_not_found()))),
            },
            OperationName::HistoryList => {
                let kinds: Vec<String> = params
                    .get("kinds")
                    .and_then(Value::as_array)
                    .map(|kinds| {
                        kinds
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let command = params.get("command").and_then(Value::as_str);
                // Every `at` here has one form, so text order is time order.
                let since = params.get("since").and_then(Value::as_str);
                let start: usize = params
                    .get("page")
                    .and_then(|page| page.get("cursor"))
                    .and_then(Value::as_str)
                    .and_then(|cursor| cursor.parse().ok())
                    .unwrap_or(0);
                let matching: Vec<HistoryEntry> = world
                    .history
                    .iter()
                    .filter(|entry| {
                        kinds.is_empty() || kinds.iter().any(|kind| kind == entry.kind.as_str())
                    })
                    .filter(|entry| {
                        command.is_none_or(|id| entry.command_id.as_deref() == Some(id))
                    })
                    .filter(|entry| since.is_none_or(|since| entry.at.as_str() >= since))
                    .cloned()
                    .collect();
                let end = (start + world.history_page).min(matching.len());
                to_object(&Listing {
                    items: matching[start.min(end)..end].to_vec(),
                    next_cursor: (end < matching.len()).then(|| end.to_string()),
                })
            }
            OperationName::ProblemList if world.problems.is_some() => {
                let kinds: Vec<&str> = params
                    .get("kinds")
                    .and_then(Value::as_array)
                    .map(|kinds| kinds.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let command = params.get("command").and_then(Value::as_str);
                let state = params
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("open");
                let start: usize = params
                    .get("page")
                    .and_then(|page| page.get("cursor"))
                    .and_then(Value::as_str)
                    .and_then(|cursor| cursor.parse().ok())
                    .unwrap_or(0);
                let matching: Vec<overcoil_protocol::ops::Problem> = world
                    .problems
                    .iter()
                    .flatten()
                    .filter(|problem| kinds.is_empty() || kinds.contains(&problem.kind.as_str()))
                    .filter(|problem| {
                        command.is_none_or(|id| {
                            problem.command.as_ref().map(|command| command.id.as_str()) == Some(id)
                        })
                    })
                    .filter(|problem| match state {
                        "all" => true,
                        "resolved" => problem.resolved_at.is_some(),
                        _ => problem.resolved_at.is_none(),
                    })
                    .cloned()
                    .collect();
                let end = (start + world.history_page).min(matching.len());
                to_object(&Listing {
                    items: matching[start.min(end)..end].to_vec(),
                    next_cursor: (end < matching.len()).then(|| end.to_string()),
                })
            }
            OperationName::ClientList if world.clients.is_some() => {
                listing(world.clients.clone().unwrap_or_default())
            }
            OperationName::RunPreview if world.preview.is_some() => {
                to_object(world.preview.as_ref().unwrap())
            }
            OperationName::RunRequest if world.request_state.is_some() => {
                let state = world.request_state.unwrap();
                let mut run = world.runs.values().next().unwrap().clone();
                run.run_id = format!("run_01j8x6a0b2c4d6e8f0g2h4j{:03}", world.runs.len());
                run.state = state;
                run.started_at = None;
                run.ended_at = None;
                run.process_outcome = None;
                run.task_outcome = None;
                // The app's own request, never the schedule's the example run may carry.
                run.requested_by.kind = overcoil_protocol::ops::RequesterKind::Principal;
                run.requested_by.schedule_id = None;
                run.requested_by.principal_name = Some("app".to_owned());
                run.requested_by.principal_kind = Some(ClientKind::App);
                run.inputs = params
                    .get("inputs")
                    .cloned()
                    .map(|inputs| serde_json::from_value(inputs).unwrap())
                    .unwrap_or_default();
                let answer = object(json!({
                    "run_id": run.run_id,
                    "state": state.as_str(),
                    "command": run.command,
                    "requested_at": run.requested_at,
                    "confirmation_expires_at": null,
                }));
                let run_id = run.run_id.clone();
                world.runs.insert(run_id.clone(), run);
                if let Some(waits) = world
                    .request_waits
                    .clone()
                    .filter(|_| state == RunState::AwaitingConfirmation)
                {
                    let inputs = params.get("inputs").cloned().unwrap_or(json!({}));
                    world.add_pending(
                        &run_id,
                        waits.policy,
                        waits.target,
                        inputs,
                        json!(["/usr/bin/printf", "%s\n", "Hi"]),
                    );
                    // The app asked for this run, so the runtime names the app principal; a
                    // flow's own run starts no process.
                    let dispatch = world.flow_dispatch(&string("command"));
                    if let Some(listed) = world.pending.last_mut() {
                        listed.invocation_fingerprint = waits.fingerprint;
                        named(listed, overcoil_app::core::labels::APP_NAME);
                        if let Some(dispatch) = dispatch {
                            listed.invocation = dispatch;
                        }
                    }
                }
                answer
            }
            OperationName::OfferList => {
                let run_id = params.get("run_id").and_then(Value::as_str);
                let items: Vec<overcoil_protocol::ops::PendingPerson> = world
                    .offers
                    .iter()
                    .filter(|item| run_id.is_none_or(|id| item.run_id == id))
                    .cloned()
                    .collect();
                paged(&items, &params)
            }
            // A run past its boundary stays running once its cancellation is recorded, a
            // flow's with its first stop unless another came earlier; a run that ended needs
            // none, and a second request finds the first. The cancellation is the app
            // principal's, the one session the fakes serve.
            OperationName::RunCancel => {
                let run_id = string("run_id");
                world.cancels.push(run_id.clone());
                if let Some(refusal) = &world.cancel_refusal {
                    return Err(ClientError::Refused(Box::new(refusal.clone())));
                }
                let Some(run) = world.runs.get_mut(&run_id) else {
                    return Err(ClientError::Refused(Box::new(run_not_found())));
                };
                // One that still waits for a free place never starts.
                let queued = run.state == RunState::Queued;
                let cancel = if queued {
                    run.state = RunState::Cancelled;
                    run.ended_at = Some(NOW.to_owned());
                    "requested"
                } else if !matches!(run.state, RunState::Starting | RunState::Running) {
                    "not_needed"
                } else if run.cancellation.is_some() {
                    "already_requested"
                } else {
                    cancel_flow(run);
                    if let Some(cancellation) = run.cancellation.as_mut() {
                        cancellation.principal_id = Some(APP_PRINCIPAL.to_owned());
                    }
                    "requested"
                };
                let state = run.state.as_str();
                for entry in world
                    .history
                    .iter_mut()
                    .filter(|entry| queued && entry.run_id.as_deref() == Some(&run_id))
                {
                    entry.state = state.to_owned();
                }
                object(json!({
                    "run_id": run_id,
                    "state": state,
                    "cancel": cancel,
                    "before_dispatch": (cancel == "requested").then_some(queued),
                }))
            }
            OperationName::CommandGraph => match world.graphs.get(&string("command")) {
                Some(graph) => to_object(graph),
                None => {
                    return Err(ClientError::Refused(Box::new(not_a_flow(
                        "/params/command",
                    ))));
                }
            },
            OperationName::CommandDependents => {
                let command = string("command");
                let items = world.dependents.get(&command).cloned().unwrap_or_default();
                let mut page = paged(&items, &params);
                page.insert("command_id".to_owned(), json!(command));
                page
            }
            OperationName::RunWatch => {
                let run_id = string("run_id");
                let state = world
                    .runs
                    .get(&run_id)
                    .map_or(RunState::Running, |run| run.state);
                world.watches_opened += 1;
                let subscription_id = format!("sub_watch_{}", world.watches_opened);
                let rows = world.step_rows.get(&run_id).cloned().unwrap_or_default();
                world
                    .watches
                    .insert(subscription_id.clone(), (run_id, rows));
                object(json!({"subscription_id": subscription_id, "state": state.as_str()}))
            }
            OperationName::SubscriptionCancel => {
                let subscription_id = string("subscription_id");
                if world.watches.remove(&subscription_id).is_none() {
                    return Err(ClientError::Refused(Box::new(ProtocolError {
                        code: "not_found".to_owned(),
                        message: "No subscription has that ID.".to_owned(),
                        field: Some("/params/subscription_id".to_owned()),
                        spans: Vec::new(),
                        diagnostics: Vec::new(),
                        retryable: false,
                        next_step: None,
                        details: object(json!({"resource": "subscription"})),
                    })));
                }
                object(json!({"subscription_id": subscription_id, "ended": true}))
            }
            OperationName::RunSteps => {
                let run_id = string("run_id");
                let Some(rows) = world.step_rows.get(&run_id) else {
                    return Err(ClientError::Refused(Box::new(not_a_flow("/params/run_id"))));
                };
                let mut page = paged(rows, &params);
                let state = world
                    .runs
                    .get(&run_id)
                    .map_or(RunState::Running, |run| run.state);
                page.insert("run_id".to_owned(), json!(run_id));
                page.insert("state".to_owned(), json!(state.as_str()));
                page
            }
            other => {
                let example = world
                    .examples
                    .by_op
                    .get(other.as_str())
                    .unwrap_or_else(|| panic!("the fake runtime has no answer for {other}"));
                example.response.result.clone().unwrap()
            }
        };
        Ok(answer)
    }

    fn take_events(&mut self) -> Vec<Event> {
        let mut world = self.world.borrow_mut();
        world.step_events();
        std::mem::take(&mut world.events)
    }

    fn sessions(&self) -> u64 {
        self.world.borrow().sessions
    }
}

/// When the fakes cancel a flow's run.
pub const CANCELLED_AT: &str = "2026-10-16T05:03:30.000Z";
/// The app principal's ID, which `client.list` never lists and which every cancellation the
/// fakes record names.
pub const APP_PRINCIPAL: &str = "prn_01j8x3p0a2b4c6d8e0f2g4h6d0";

/// Records a flow run's cancellation as the runtime would: the run keeps running, and the
/// cancellation is its first stop unless one came before it.
pub fn cancel_flow(run: &mut Run) {
    if run.cancellation.is_none() {
        run.cancellation = Some(overcoil_protocol::ops::Cancellation {
            requested_at: CANCELLED_AT.to_owned(),
            principal_id: None,
            before_dispatch: false,
        });
    }
    if let Some(facts) = run.flow.as_mut()
        && facts.stop.is_none()
    {
        facts.stop = Some(overcoil_protocol::ops::FlowStop {
            cause: overcoil_protocol::ops::FlowStopCause::Cancellation,
            at: CANCELLED_AT.to_owned(),
            command_id: None,
        });
    }
}

/// The refusal of a command that is no flow, or a run that is no flow's, at `field`.
pub fn not_a_flow(field: &str) -> ProtocolError {
    ProtocolError {
        code: "invalid_params".to_owned(),
        message: "This is not a flow.".to_owned(),
        field: Some(field.to_owned()),
        spans: Vec::new(),
        diagnostics: Vec::new(),
        retryable: false,
        next_step: None,
        details: object(json!({"reason": "not_a_flow"})),
    }
}

fn run_not_found() -> ProtocolError {
    ProtocolError {
        code: "run_not_found".to_owned(),
        message: "No run with that ID is visible.".to_owned(),
        field: Some("/run_id".to_owned()),
        spans: Vec::new(),
        diagnostics: Vec::new(),
        retryable: false,
        next_step: None,
        details: Map::new(),
    }
}

/// The first `length` bytes of an artifact holding `bytes`, as the runtime serves them
/// (`spec/protocol/operations.md`, `artifact.read`): text cut before a sequence the range ends
/// inside, and `base64` for bytes that aren't UTF-8.
fn read_artifact(name: String, bytes: &[u8], length: u64) -> ArtifactReadResult {
    use overcoil_protocol::envelope::Encoding;
    let end = bytes.len().min(usize::try_from(length).unwrap());
    let range = &bytes[..end];
    let (encoding, data, served) = match std::str::from_utf8(range) {
        Ok(text) => (Encoding::Utf8, text.to_owned(), end),
        Err(error) if error.error_len().is_none() && error.valid_up_to() > 0 => {
            let cut = error.valid_up_to();
            let text = String::from_utf8(range[..cut].to_vec()).unwrap();
            (Encoding::Utf8, text, cut)
        }
        // The app reads no word of a file served in base64, so the bytes stand in for it.
        Err(_) => (Encoding::Base64, "/w==".to_owned(), end),
    };
    ArtifactReadResult {
        name,
        size: bytes.len() as u64,
        offset: 0,
        length: served as u64,
        encoding,
        data,
        eof: served == bytes.len(),
    }
}

/// The `not_found` refusal `artifact.read` answers for a file that is no longer the one admitted.
fn artifact_not_found() -> ProtocolError {
    ProtocolError {
        code: "not_found".to_owned(),
        message: "The artifact's file is no longer the one Overcoil admitted.".to_owned(),
        field: Some("/params/name".to_owned()),
        spans: Vec::new(),
        diagnostics: Vec::new(),
        retryable: false,
        next_step: None,
        details: Map::from_iter([("resource".to_owned(), json!("artifact"))]),
    }
}

/// The `not_found` refusal `profile.show` answers for a name neither stored nor shipped.
fn revision_not_found() -> ProtocolError {
    ProtocolError {
        code: "not_found".to_owned(),
        message: "The store keeps no such revision.".to_owned(),
        field: Some("/revision".to_owned()),
        spans: Vec::new(),
        diagnostics: Vec::new(),
        retryable: false,
        next_step: None,
        details: object(json!({"resource": "revision"})),
    }
}

/// The `revision_conflict` refusal a profile decision answers when it names another revision
/// than the stored one, or none while one is stored.
fn revision_conflict(current: Option<u64>) -> ProtocolError {
    ProtocolError {
        code: "revision_conflict".to_owned(),
        message: "The profile changed since that revision.".to_owned(),
        field: Some("/params/decision/base_revision".to_owned()),
        spans: Vec::new(),
        diagnostics: Vec::new(),
        retryable: false,
        next_step: None,
        details: object(json!({"current_revision": current})),
    }
}

fn profile_not_found() -> ProtocolError {
    ProtocolError {
        code: "not_found".to_owned(),
        message: "No stored profile or shipped preset has that name.".to_owned(),
        field: Some("/name".to_owned()),
        spans: Vec::new(),
        diagnostics: Vec::new(),
        retryable: false,
        next_step: None,
        details: object(json!({"resource": "profile"})),
    }
}

fn chunk_seq(chunk: &Chunk) -> u64 {
    match chunk {
        Chunk::Data { seq, .. } | Chunk::Gap { seq, .. } => *seq,
    }
}

/// The payload a challenge returns and the enablements after it.
/// The fake approval channel. It enforces the presence condition of `records.json` for the
/// admission kind and for recovery, which always needs presence, as the runtime would; it admits
/// the command in the world on success, and a recovery ends the world's lockdown.
pub struct FakeChannel {
    pub world: Rc<RefCell<World>>,
}

/// The full-file revision the fake runtime writes a schedule's new timing at.
pub const TIMING_WRITTEN_REVISION: &str =
    "sha256:7e2d1c0b9a8f7e6d5c4b3a2918f7e6d5c4b3a2918f7e6d5c4b3a2918f7e6d5c4";
/// The challenge the fake issues for every decision.
/// The verification the fake channel answers a `decision.verify_proposal` with.
pub const PROPOSAL_VERIFICATION: &str = "ver_01j8x3n1b3c5d7e9f1g3h5j7k0";
pub const CHALLENGE: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";
pub const FINGERPRINT: &str = "0f3b7c2e9a4d6b1c8e5f2a7d4c9b6e3f1a8d5c2b7e4f9a6d3c0b8e5f2a7d4c91";
/// When the fake runtime records a capability granted apart.
pub const GRANTED_AT: &str = "2026-09-15T08:32:00.000Z";

/// The capabilities granted with an enrollment, as `client.list` reports them.
fn granted(
    grants: &[overcoil_protocol::ops::Capability],
) -> Vec<overcoil_protocol::ops::CapabilityGrantEntry> {
    grants
        .iter()
        .map(|capability| overcoil_protocol::ops::CapabilityGrantEntry {
            capability: *capability,
            recorded_at: "2026-09-15T08:31:00.000Z".to_owned(),
        })
        .collect()
}

/// The page on which running low-risk commands without asking waits for the person's Touch ID.
pub fn low_risk_page() -> overcoil_protocol::decisions::SettingsPage {
    use overcoil_protocol::decisions::{
        PendingSetting, SettingDirection, SettingScope, SettingsPage,
    };
    SettingsPage {
        page_id: "set_01j8x7v3e5f7g9h1j3k5m7n9pq".to_owned(),
        read: 2,
        read_at: "2026-09-15T08:30:00.000Z".to_owned(),
        changes: vec![PendingSetting {
            key: "approval.needed_when.access".to_owned(),
            scope: SettingScope::Global,
            in_force: serde_json::json!(true),
            asked: serde_json::json!(false),
            direction: SettingDirection::Looser,
            reaches_new_commands: true,
        }],
    }
}

impl ApprovalChannel for FakeChannel {
    fn challenge(&mut self, decision: &Decision) -> Result<DecisionChallengeResult, ChannelError> {
        let mut world = self.world.borrow_mut();
        if let Some(failure) = &world.channel_failure {
            return Err(failure.clone());
        }
        if let Some(refusal) = &world.challenge_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        if let Decision::Admission(admission) = decision
            && let Some(refusal) = world.schedule_refusal(admission)
        {
            return Err(ChannelError::Refused(Box::new(refusal)));
        }
        world.challenges.push(decision.clone());
        let payload = match decision {
            Decision::Schedule(choice) => world.schedule_payload(choice),
            Decision::Admission(admission) if admission.flow.is_some() => world
                .challenge_flow
                .clone()
                .map(|flow| Map::from_iter([("flow".to_owned(), Value::Object(flow))]))
                .unwrap_or_default(),
            // A folder's registration draws its root ID at the challenge.
            Decision::AnswerRequest(answer)
                if answer.kind == overcoil_protocol::ops::ClientRequestKind::RegisterRoot =>
            {
                Map::from_iter([("root_id".to_owned(), Value::String(ROOT_ID.to_owned()))])
            }
            _ => Map::new(),
        };
        Ok(DecisionChallengeResult {
            challenge: PresenceChallenge {
                presence_assertion: 1,
                challenge: CHALLENGE.to_owned(),
                decision_fingerprint: FINGERPRINT.to_owned(),
                issued_at: "2026-09-15T08:00:00.000Z".to_owned(),
                expires_at: "2026-09-15T08:02:00.000Z".to_owned(),
            },
            payload: Some(payload),
            readmissions: None,
            child_admissions: None,
            reacknowledgments: None,
            setting_changes: None,
        })
    }

    fn send(
        &mut self,
        decision: &Decision,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionOutcome, ChannelError> {
        let mut world = self.world.borrow_mut();
        if let Some(failure) = &world.channel_failure {
            return Err(failure.clone());
        }
        if let Some(refusal) = &world.channel_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        let requires_presence = match decision {
            Decision::Admission(admission) => admission.requires_presence(),
            // The client_enrollment kind always requires presence (`records.json`).
            Decision::EnrollClient(_) => true,
            Decision::Recovery(_) => true,
            // Re-approving several commands together always needs presence.
            Decision::Reapproval(_) => true,
            // A pause and a resume restore only what the version's approval approved, so neither
            // needs presence (`spec/scheduling/schedules.md`, who decides what).
            Decision::Schedule(_) => false,
            Decision::AnswerRequest(answer) => answer.requires_presence(),
            Decision::SecretRemove(_) => true,
            // Approving a settings page always needs presence; declining one needs none.
            Decision::Settings(settings) => {
                settings.answer == overcoil_protocol::decisions::SettingsAnswer::Approve
            }
            // A new timing approves the version it writes (`decision.set_schedule_timing`).
            Decision::SetScheduleTiming(_) => true,
            // Turning a button on over an approval that covers the file (`decision.set_buttons`).
            Decision::SetButtons(change) => world.commands.iter().any(|entry| {
                entry.core.id.as_deref() == Some(change.command_id.as_str())
                    && entry.core.review_state == Some(ReviewState::Approved)
                    && change
                        .buttons
                        .iter()
                        .any(|button| !entry.core.buttons.contains(button))
            }),
            _ => false,
        };
        // The settings file's safety values loosen or tighten the rule above as the runtime's
        // do: a decision they don't ask presence for needs none, and one they add needs it.
        let settings = &world.runtime.settings.presence;
        let asked = decision.asks_presence(settings);
        let by_default = decision.asks_presence(&PresenceSettings::default());
        let requires_presence = (requires_presence && asked) || (asked && !by_default);
        if requires_presence && !bound(assertion) {
            return Err(ChannelError::Refused(Box::new(presence_required())));
        }
        if let Decision::Admission(admission) = decision
            && let Some(refusal) = world.schedule_refusal(admission)
        {
            return Err(ChannelError::Refused(Box::new(refusal)));
        }
        let needs_acknowledgment = Vec::new();
        world.decisions.push((decision.clone(), assertion.cloned()));
        // An answered or declined request leaves `request.pending`, and a declined version is
        // `rejected`.
        match decision {
            Decision::AnswerRequest(answer) => {
                world
                    .requests
                    .retain(|request| request.request_id != answer.request_id);
            }
            Decision::DeclineRequest(decline) => {
                world
                    .requests
                    .retain(|request| request.request_id != decline.request_id);
            }
            Decision::Settings(settings) => {
                world
                    .settings_pages
                    .retain(|page| page.page_id != settings.page_id);
            }
            Decision::Rejection(rejection) => {
                for entry in &mut world.commands {
                    if entry.core.id.as_deref() == Some(rejection.command_id.as_str()) {
                        entry.core.review_state = Some(ReviewState::Rejected);
                    }
                }
            }
            _ => {}
        }
        let decided = match decision {
            Decision::EnrollClient(enroll) => Some(enroll.enrollment_id.clone()),
            Decision::RejectClient(reject) => Some(reject.enrollment_id.clone()),
            _ => None,
        };
        // An enrollment makes the request's principal an enrolled client, and a revocation
        // withdraws it, in what `client.list` answers when a test set it.
        if let Decision::EnrollClient(enroll) = decision {
            let request = world
                .pending_enrollments
                .iter()
                .find(|request| request.enrollment_id == enroll.enrollment_id)
                .cloned();
            if let (Some(request), Some(clients)) = (request, world.clients.as_mut()) {
                clients.push(ClientEntry {
                    principal_id: request.principal_id,
                    name: enroll.name.clone(),
                    kind: request.kind,
                    display_name: request.display_name,
                    state: EnrollmentState::Enrolled,
                    capabilities: enroll.capabilities.clone(),
                    capability_grants: granted(&enroll.grants),
                    writable_roots: enroll.writable_roots.clone(),
                    created_at: "2026-09-15T08:31:00.000Z".to_owned(),
                    last_seen_at: None,
                    claimed_info: Map::new(),
                });
            }
        }
        // A removed root leaves `root.list`, and its commands leave the catalogue.
        if let Decision::RemoveRoot(removed) = decision {
            let name = world
                .roots
                .iter()
                .find(|root| root.root_id == removed.root_id)
                .map(|root| root.name.clone());
            world.roots.retain(|root| root.root_id != removed.root_id);
            if let Some(name) = name {
                world.commands.retain(|entry| {
                    entry.core.root != name
                        || entry.core.review_state == Some(ReviewState::Archived)
                });
            }
        }
        // A withdrawal takes a capability granted apart out of what `client.list` answers.
        if let (Decision::WithdrawCapability(withdrawal), Some(clients)) =
            (decision, world.clients.as_mut())
        {
            for entry in clients.iter_mut() {
                if entry.principal_id == withdrawal.principal_id {
                    entry
                        .capabilities
                        .retain(|capability| *capability != withdrawal.capability);
                    entry
                        .capability_grants
                        .retain(|grant| grant.capability != withdrawal.capability);
                }
            }
        }
        if let (Decision::RevokeClient(revoke), Some(clients)) = (decision, world.clients.as_mut())
        {
            for entry in clients.iter_mut() {
                if entry.principal_id == revoke.principal_id {
                    entry.state = EnrollmentState::Revoked;
                }
            }
        }
        if let Some(decided) = decided {
            world
                .pending_enrollments
                .retain(|request| request.enrollment_id != decided);
        }
        if let Decision::Admission(admission) = decision {
            // Each child approved with the flow is approved by the same tap, and the version's
            // schedules are turned on.
            let with_flow: Vec<String> = admission
                .flow
                .iter()
                .flat_map(|flow| &flow.approve_children)
                .map(|child| child.command_id.clone())
                .collect();
            let held = &mut *world;
            for core in held
                .commands
                .iter_mut()
                .map(|entry| &mut entry.core)
                .chain(held.shows.iter_mut().map(|show| &mut show.core))
            {
                if core.id.as_ref().is_some_and(|id| with_flow.contains(id)) {
                    core.review_state = Some(ReviewState::Approved);
                }
            }
            if let Some(turned_on) = world.file_schedules.remove(&admission.command_id) {
                world.schedules.extend(turned_on);
            }
        }
        if let Decision::Admission(admission) = decision {
            let id = admission.command_id.clone();
            // The approval in force the runtime then reports: this admission, recorded now.
            let approval = Approval {
                generation: 2,
                recorded_at: "2026-09-15T10:12:00.000Z".to_owned(),
                full_file_revision: admission.full_file_revision.clone(),
                executable_digest: admission.executable_digest.clone(),
                scope: None,
                target: None,
                secret_grants: Vec::new(),
                profiles: Vec::new(),
                examples: None,
                flow: None,
            };
            let apply = |core: &mut overcoil_protocol::ops::CommandCore| {
                if core.id.as_deref() == Some(id.as_str()) {
                    core.review_state = Some(ReviewState::Approved);
                    core.effective_policy = Some(admission.policy);
                    core.approval = Some(approval.clone());
                }
            };
            for entry in &mut world.commands {
                apply(&mut entry.core);
            }
            for show in &mut world.shows {
                apply(&mut show.core);
            }
        }
        // An admission approves the command, and the current chain then holds one, so the
        // runtime reports no prior approval for it any more; a re-approval does so for each
        // command it names.
        let admitted: Vec<String> = match decision {
            Decision::Admission(admission) => vec![admission.command_id.clone()],
            Decision::Reapproval(reapproval) => reapproval
                .commands
                .iter()
                .map(|command| command.command_id.clone())
                .collect(),
            _ => Vec::new(),
        };
        for id in admitted {
            let apply = |core: &mut overcoil_protocol::ops::CommandCore| {
                if core.id.as_deref() == Some(id.as_str()) {
                    core.review_state = Some(ReviewState::Approved);
                    core.prior_approval = None;
                }
            };
            for entry in &mut world.commands {
                apply(&mut entry.core);
            }
            for show in &mut world.shows {
                apply(&mut show.core);
            }
        }
        // The schedule's new timing, in the file the runtime wrote at its next revision.
        if let Decision::SetScheduleTiming(change) = decision {
            if let Some(detail) = world.schedule_details.get_mut(&change.schedule_id) {
                detail.schedule.timing = change.timing.clone();
            }
            for entry in &mut world.commands {
                if entry.core.id.as_deref() == Some(change.command_id.as_str()) {
                    entry.core.full_file_revision = Some(TIMING_WRITTEN_REVISION.to_owned());
                }
            }
        }
        // The file's buttons line, as the runtime writes it.
        if let Decision::SetButtons(change) = decision {
            for entry in &mut world.commands {
                if entry.core.id.as_deref() == Some(change.command_id.as_str()) {
                    entry.core.buttons = change.buttons.clone();
                }
            }
        }
        // A lifecycle change reaches the command the way the runtime reports it afterwards.
        if let Decision::Lifecycle(change) = decision {
            let id = change.command_id().to_owned();
            let apply = |core: &mut overcoil_protocol::ops::CommandCore| {
                if core.id.as_deref() != Some(id.as_str()) {
                    return;
                }
                match change {
                    LifecycleDecision::Disable { disabled, .. } => {
                        core.disabled = *disabled;
                        core.disabled_at = disabled.then(|| "2026-09-15T10:20:00.000Z".to_owned());
                    }
                    LifecycleDecision::Settings {
                        allow_parallel_runs,
                        ..
                    } => core.allow_parallel_runs = *allow_parallel_runs,
                    LifecycleDecision::RevokeApproval { .. } => {
                        core.review_state = Some(ReviewState::NeedsReview);
                        core.approval = None;
                    }
                    LifecycleDecision::Archive { .. } => {
                        core.catalogue_state = CatalogueState::Missing;
                        core.review_state = Some(ReviewState::Archived);
                        core.approval = None;
                    }
                    LifecycleDecision::Restore { .. } => {
                        core.catalogue_state = CatalogueState::Valid;
                        core.review_state = Some(ReviewState::NeedsReview);
                    }
                }
            };
            for entry in &mut world.commands {
                apply(&mut entry.core);
            }
            for show in &mut world.shows {
                apply(&mut show.core);
            }
        }
        if let Decision::Schedule(choice) = decision {
            world.apply_schedule(choice);
        }
        let carried = match decision {
            Decision::Recovery(_) => {
                world.runtime.integrity = Integrity::Verified;
                world.runtime.lockdown = None;
                Some(0)
            }
            _ => None,
        };
        Ok(DecisionOutcome {
            seq: Some(7),
            needs_acknowledgment,
            carried,
            verification_id: None,
            failures: match decision {
                Decision::AnswerRequest(answer)
                    if answer.kind == overcoil_protocol::ops::ClientRequestKind::SecretImport =>
                {
                    world.import_failures.clone()
                }
                _ => Vec::new(),
            },
        })
    }

    fn forecast(
        &mut self,
        params: &AdmissionForecastParams,
    ) -> Result<AdmissionForecastResult, ChannelError> {
        let mut world = self.world.borrow_mut();
        world.admission_forecasts.push(params.clone());
        if let Some(failure) = &world.channel_failure {
            return Err(failure.clone());
        }
        match &world.admission_forecast {
            Some(answer) => answer(params).map_err(ChannelError::Refused),
            None => Err(ChannelError::Refused(Box::new(unknown_operation(
                "admission.forecast",
            )))),
        }
    }

    fn pending(&mut self) -> Result<RunPendingResult, ChannelError> {
        let mut world = self.world.borrow_mut();
        world.pending_reads += 1;
        if world.transport_down {
            return Err(ChannelError::Unavailable("connection refused".to_owned()));
        }
        if world.unserved.contains("run.pending") {
            return Err(ChannelError::Refused(Box::new(unknown_operation(
                "run.pending",
            ))));
        }
        Ok(RunPendingResult {
            runs: world.pending.clone(),
        })
    }

    /// Answers as `spec/policy/decisions.md` orders the checks: the run, then the fingerprint,
    /// then the target challenge byte for byte.
    fn answer_run(
        &mut self,
        answer: &DecisionConfirmRunParams,
    ) -> Result<DecisionConfirmRunResult, ChannelError> {
        let mut world = self.world.borrow_mut();
        world.answers.push(answer.clone());
        if let Some(refusal) = &world.channel_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        let refuse = |code: &str, message: &str| {
            Err(ChannelError::Refused(Box::new(ProtocolError {
                code: code.to_owned(),
                message: message.to_owned(),
                field: None,
                spans: Vec::new(),
                diagnostics: Vec::new(),
                retryable: false,
                next_step: None,
                details: Map::new(),
            })))
        };
        let Some(run) = world
            .pending
            .iter()
            .find(|run| run.run_id == answer.run_id)
            .cloned()
        else {
            return refuse(
                "confirmation_expired",
                "This run is no longer waiting for an answer.",
            );
        };
        // A `touch_id` run's confirmation without an assertion is refused, and stays pending, as
        // the runtime refuses it (`spec/policy/decisions.md`, `decision.confirm_run`).
        if answer.answer == RunAnswer::Confirm
            && run.run_setting == overcoil_format::RunSetting::TouchId
            && answer.presence.is_none()
        {
            return Err(ChannelError::Refused(Box::new(ProtocolError {
                code: "presence_required".to_owned(),
                message: "The decision needs a human-presence assertion that binds it.".to_owned(),
                field: None,
                spans: Vec::new(),
                diagnostics: Vec::new(),
                retryable: false,
                next_step: None,
                details: Map::from_iter([("reason".to_owned(), json!("missing"))]),
            })));
        }
        world.pending.retain(|pending| pending.run_id != run.run_id);
        let state = match answer.answer {
            RunAnswer::Decline => {
                world.reject(
                    &run.run_id,
                    "confirmation_declined",
                    "The person declined this run.",
                );
                RunState::Rejected
            }
            RunAnswer::Confirm if answer.invocation_fingerprint != run.invocation_fingerprint => {
                let message = "The invocation changed after it was shown.";
                world.reject(&run.run_id, "confirmation_expired", message);
                return refuse("confirmation_expired", message);
            }
            RunAnswer::Confirm => {
                // A `json` parameter's value compares as its JSON string form, as the runtime's
                // bound value does.
                let json: Vec<String> = world
                    .shows
                    .first()
                    .and_then(|show| show.authored.as_ref())
                    .into_iter()
                    .flat_map(|authored| authored.params.iter())
                    .filter(|param| {
                        param.parameter_type() == overcoil_format::v2::ParameterType::Json
                    })
                    .map(|param| param.name().to_owned())
                    .collect();
                let matches = match (&answer.target, run.target.as_ref()) {
                    (None, None) => true,
                    (Some(TargetResponse::Inputs { values }), Some(_)) => {
                        values.iter().all(|(name, typed)| {
                            run.inputs.get(name).is_some_and(|bound| {
                                let form = if json.contains(name) {
                                    overcoil_protocol::ops::InputValue::Json(
                                        serde_json::to_value(bound).unwrap(),
                                    )
                                    .string_form()
                                } else {
                                    bound.string_form()
                                };
                                form == *typed
                            })
                        })
                    }
                    (Some(TargetResponse::Label { text }), Some(target)) => {
                        target.get("text").and_then(Value::as_str) == Some(text.as_str())
                    }
                    _ => false,
                };
                if !matches {
                    let message = "The target did not match, so the run was declined.";
                    world.reject(&run.run_id, "confirmation_declined", message);
                    return refuse("confirmation_declined", message);
                }
                if let Some(recorded) = world.runs.get_mut(&run.run_id) {
                    recorded.state = RunState::Queued;
                }
                RunState::Queued
            }
        };
        Ok(DecisionConfirmRunResult {
            run_id: run.run_id.clone(),
            answer: answer.answer,
            state,
            answered_at: "2026-09-15T08:01:00.000Z".to_owned(),
        })
    }

    fn set_secret(
        &mut self,
        slot: &str,
        value: &SecretInput,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<(), ChannelError> {
        let mut world = self.world.borrow_mut();
        if let Some(refusal) = &world.channel_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        world.secret_assertions.push(assertion.is_some());
        world
            .keychain
            .insert(slot.to_owned(), value.expose().to_owned());
        let set_at = "2026-09-15T08:00:00.000Z";
        match world.secrets.iter_mut().find(|entry| entry.slot == slot) {
            Some(entry) => entry.value_set_at = set_at.to_owned(),
            None => {
                world.secrets.push(SecretEntry {
                    slot: slot.to_owned(),
                    created_at: set_at.to_owned(),
                    value_set_at: set_at.to_owned(),
                    grants: Vec::new(),
                    referenced_by: Vec::new(),
                });
                world.secrets.sort_by(|a, b| a.slot.cmp(&b.slot));
            }
        }
        Ok(())
    }

    fn pending_requests(
        &mut self,
    ) -> Result<Vec<overcoil_protocol::decisions::PendingRequest>, ChannelError> {
        let world = self.world.borrow();
        if world.transport_down {
            return Err(ChannelError::Unavailable("connection refused".to_owned()));
        }
        if world.unserved.contains("request.pending") {
            return Err(ChannelError::Refused(Box::new(unknown_operation(
                "request.pending",
            ))));
        }
        Ok(world.requests.clone())
    }

    fn update_status(
        &mut self,
    ) -> Result<overcoil_protocol::decisions::UpdateStatusResult, ChannelError> {
        let world = self.world.borrow();
        if world.transport_down {
            return Err(ChannelError::Unavailable("connection refused".to_owned()));
        }
        match &world.update {
            Some(update) => Ok(update.clone()),
            None => Err(ChannelError::Refused(Box::new(unknown_operation(
                "update.status",
            )))),
        }
    }

    fn check_on_open(
        &mut self,
    ) -> Result<overcoil_protocol::decisions::DecisionCheckForUpdateResult, ChannelError> {
        use overcoil_protocol::decisions::{CheckRefusal, DecisionCheckForUpdateResult};
        let mut world = self.world.borrow_mut();
        if world.transport_down {
            return Err(ChannelError::Unavailable("connection refused".to_owned()));
        }
        world.checks_on_open += 1;
        match &world.update {
            Some(update) if update.auto_update => Ok(DecisionCheckForUpdateResult {
                started: true,
                refused: None,
            }),
            Some(_) => Ok(DecisionCheckForUpdateResult {
                started: false,
                refused: Some(CheckRefusal::AutoUpdateOff),
            }),
            None => Err(ChannelError::Refused(Box::new(unknown_operation(
                "decision.check_for_update",
            )))),
        }
    }

    fn pending_settings(
        &mut self,
    ) -> Result<Vec<overcoil_protocol::decisions::SettingsPage>, ChannelError> {
        let world = self.world.borrow();
        if world.transport_down {
            return Err(ChannelError::Unavailable("connection refused".to_owned()));
        }
        if world.unserved.contains("settings.pending") {
            return Err(ChannelError::Refused(Box::new(unknown_operation(
                "settings.pending",
            ))));
        }
        Ok(world.settings_pages.clone())
    }

    fn pending_enrollments(&mut self) -> Result<Vec<PendingEnrollment>, ChannelError> {
        let world = self.world.borrow();
        if world.transport_down {
            return Err(ChannelError::Unavailable("connection refused".to_owned()));
        }
        Ok(world.pending_enrollments.clone())
    }

    /// Begins an enrollment as the runtime would: a name an enrolled or waiting client holds is
    /// `already_exists`, and otherwise the request waits with the kind's proposed set.
    fn begin_enrollment(
        &mut self,
        params: &ClientEnrollBeginParams,
    ) -> Result<ClientEnrollBeginResult, ChannelError> {
        let mut world = self.world.borrow_mut();
        if world.transport_down {
            return Err(ChannelError::Unavailable("connection refused".to_owned()));
        }
        world.begun.push(params.clone());
        if let Some(refusal) = &world.begin_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        let enrolled = world
            .clients
            .iter()
            .flatten()
            .any(|entry| entry.name == params.name && entry.state == EnrollmentState::Enrolled);
        let waiting = world
            .pending_enrollments
            .iter()
            .any(|request| request.name == params.name);
        if enrolled || waiting {
            return Err(ChannelError::Refused(Box::new(refusal(
                "already_exists",
                "An enrolled or pending client already has that name.",
            ))));
        }
        let n = world.begun.len();
        let enrollment_id = format!("enr_01j8x3n1b3c5d7e9f1g3h5j7{n:02}");
        let principal_id = format!("prn_01j8x3n1b3c5d7e9f1g3h5j7{n:02}");
        let proposed = overcoil_protocol::capabilities::proposed(params.kind).unwrap();
        let listed = if world.begun_expires {
            &mut Vec::new()
        } else {
            &mut world.pending_enrollments
        };
        listed.push(PendingEnrollment {
            enrollment_id: enrollment_id.clone(),
            principal_id: principal_id.clone(),
            name: params.name.clone(),
            kind: params.kind,
            display_name: params.display_name.clone(),
            client_version: params.client_version.clone(),
            claimed_info: params.claimed_info.clone(),
            pairing_code: "R4YC-4ST0".to_owned(),
            proposed_capabilities: proposed.clone(),
            begun_at: "2026-09-15T08:30:00.000Z".to_owned(),
            expires_at: "2026-09-15T08:40:00.000Z".to_owned(),
        });
        Ok(ClientEnrollBeginResult {
            enrollment_id,
            principal_id,
            pairing_code: "R4YC-4ST0".to_owned(),
            expires_at: "2026-09-15T08:40:00.000Z".to_owned(),
            state: EnrollmentProgress::AwaitingPerson,
            proposed_capabilities: proposed,
        })
    }

    fn challenge_root(&mut self, root: &RootDecision) -> Result<RootChallenge, ChannelError> {
        let mut world = self.world.borrow_mut();
        if let Some(failure) = &world.channel_failure {
            return Err(failure.clone());
        }
        if let Some(refusal) = &world.challenge_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        world.root_challenges.push(root.clone());
        Ok(RootChallenge {
            challenge: PresenceChallenge {
                presence_assertion: 1,
                challenge: CHALLENGE.to_owned(),
                decision_fingerprint: FINGERPRINT.to_owned(),
                issued_at: "2026-09-15T08:00:00.000Z".to_owned(),
                expires_at: "2026-09-15T08:02:00.000Z".to_owned(),
            },
            root_id: ROOT_ID.to_owned(),
        })
    }

    /// Registers the folder the way the runtime would: presence is required, and the example,
    /// when asked for, becomes a command waiting for review in the new folder.
    fn register_root(
        &mut self,
        root_id: &str,
        root: &RootDecision,
        example: bool,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionRegisterRootResult, ChannelError> {
        let mut world = self.world.borrow_mut();
        world
            .direct_presence
            .push(("decision.register_root", assertion.cloned()));
        if let Some(failure) = &world.channel_failure {
            return Err(failure.clone());
        }
        if let Some(refusal) = &world.channel_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        if world
            .runtime
            .settings
            .presence
            .asks(PresenceDecision::AddFolder)
            && !bound(assertion)
        {
            return Err(ChannelError::Refused(Box::new(presence_required())));
        }
        world
            .registrations
            .push((root_id.to_owned(), root.clone(), example));
        let entry = RootEntry {
            root_id: root_id.to_owned(),
            name: root.name.clone(),
            path: root.path.clone(),
            state: RootState::Available,
            registered_at: "2026-09-15T08:01:00.000Z".to_owned(),
            writable: true,
        };
        world.roots.push(entry.clone());
        Ok(DecisionRegisterRootResult {
            seq: 8,
            recorded_at: "2026-09-15T08:01:00.000Z".to_owned(),
            root: entry,
            created: root.create,
            example: example.then(|| "print-message.command.md".to_owned()),
            settings_file: None,
            decision_fingerprint: FINGERPRINT.to_owned(),
        })
    }

    fn challenge_setup(
        &mut self,
        decision: &overcoil_protocol::decisions::SetupDecision,
    ) -> Result<PresenceChallenge, ChannelError> {
        let mut world = self.world.borrow_mut();
        if let Some(failure) = &world.channel_failure {
            return Err(failure.clone());
        }
        if let Some(refusal) = &world.challenge_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        world.setup_challenges.push(decision.clone());
        Ok(PresenceChallenge {
            presence_assertion: 1,
            challenge: CHALLENGE.to_owned(),
            decision_fingerprint: FINGERPRINT.to_owned(),
            issued_at: "2026-09-15T08:00:00.000Z".to_owned(),
            expires_at: "2026-09-15T08:02:00.000Z".to_owned(),
        })
    }

    /// Sets up the way the runtime would: refused once a folder is registered; presence
    /// required when the values in force ask it of the folder, of a connection or of a grant;
    /// then the folder registered and each enrollment's client listed enrolled.
    fn setup(
        &mut self,
        decision: &overcoil_protocol::decisions::SetupDecision,
        example: bool,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<overcoil_protocol::decisions::DecisionSetupResult, ChannelError> {
        let mut world = self.world.borrow_mut();
        world
            .direct_presence
            .push(("decision.setup", assertion.cloned()));
        if let Some(failure) = &world.channel_failure {
            return Err(failure.clone());
        }
        if let Some(refusal) = world
            .setup_refusal
            .as_ref()
            .or(world.channel_refusal.as_ref())
        {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        if !world.roots.is_empty() {
            return Err(ChannelError::Refused(Box::new(refusal(
                "setup_done",
                "A folder is registered, so setup is over.",
            ))));
        }
        let presence = &world.runtime.settings.presence;
        let asks = presence.asks(PresenceDecision::AddFolder)
            || (!decision.enrollments.is_empty() && presence.asks(PresenceDecision::ConnectClient))
            || decision
                .enrollments
                .iter()
                .any(|enrollment| !enrollment.grants.is_empty());
        if asks && !bound(assertion) {
            return Err(ChannelError::Refused(Box::new(presence_required())));
        }
        world
            .setups
            .push((decision.clone(), example, assertion.cloned()));
        if decision.ask_for_access {
            world.runtime.settings.approval.access = true;
        }
        let root = &decision.register_root;
        let entry = RootEntry {
            root_id: decision.root_id.clone(),
            name: root.name.clone(),
            path: root.path.clone(),
            state: RootState::Available,
            registered_at: "2026-09-15T08:01:00.000Z".to_owned(),
            writable: true,
        };
        world.roots.push(entry.clone());
        for enrollment in &decision.enrollments {
            let request = world
                .pending_enrollments
                .iter()
                .find(|request| request.enrollment_id == enrollment.enrollment_id)
                .cloned();
            if let (Some(request), Some(clients)) = (request, world.clients.as_mut()) {
                clients.push(ClientEntry {
                    principal_id: request.principal_id,
                    name: enrollment.name.clone(),
                    kind: request.kind,
                    display_name: request.display_name,
                    state: EnrollmentState::Enrolled,
                    capabilities: enrollment.capabilities.clone(),
                    capability_grants: granted(&enrollment.grants),
                    writable_roots: enrollment.writable_roots.clone(),
                    created_at: "2026-09-15T08:31:00.000Z".to_owned(),
                    last_seen_at: None,
                    claimed_info: Map::new(),
                });
            }
            world
                .pending_enrollments
                .retain(|request| request.enrollment_id != enrollment.enrollment_id);
        }
        Ok(overcoil_protocol::decisions::DecisionSetupResult {
            seq: 8,
            recorded_at: "2026-09-15T08:01:00.000Z".to_owned(),
            root: entry,
            created: root.create,
            example: example.then(|| "print-message.command.md".to_owned()),
            settings_file: None,
            principals: Vec::new(),
            decision_fingerprint: FINGERPRINT.to_owned(),
        })
    }

    fn request_notifications(&mut self) -> Result<Notifications, ChannelError> {
        let mut world = self.world.borrow_mut();
        if let Some(refusal) = &world.channel_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        world.notification_requests += 1;
        let answer = world.notification_answer;
        world.runtime.notifications = answer;
        Ok(answer)
    }

    /// Answers a waiting step as the runtime would: one parked on the person is opened, which
    /// requests its run and lists it in `run.pending` as a step run of the flow, or skipped; any
    /// other is `not_found`.
    fn answer_wait(
        &mut self,
        answer: &overcoil_protocol::decisions::DecisionAnswerWaitParams,
    ) -> Result<overcoil_protocol::decisions::DecisionAnswerWaitResult, ChannelError> {
        let mut world = self.world.borrow_mut();
        world.answered_waits.push(answer.clone());
        if answer.answer == overcoil_protocol::decisions::WaitAnswer::Open
            && world
                .runtime
                .settings
                .presence
                .asks(PresenceDecision::OpenWaitingStep)
            && !bound(answer.presence.as_ref())
        {
            return Err(ChannelError::Refused(Box::new(presence_required())));
        }
        if let Some(refusal) = &world.channel_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        // The runtime names an instance by its items path: `item` its last index, and
        // `scope_item` the scope's before it when the path holds two.
        let parked = world.offers.iter().position(|item| {
            let named = match item.items.as_slice() {
                [scope_item, own] => (Some(*scope_item), Some(*own)),
                items => (None, items.last().copied()),
            };
            item.kind == overcoil_protocol::ops::PendingPersonKind::WaitingStep
                && item.run_id == answer.run_id
                && item.step == answer.step
                && named == (answer.scope_item, answer.item)
        });
        let Some(index) = parked else {
            let mut error = refusal("not_found", "That step isn't waiting for you.");
            error.details = object(json!({"resource": "waiting_step"}));
            return Err(ChannelError::Refused(Box::new(error)));
        };
        let listed = world.offers.remove(index);
        let step_run_id = match answer.answer {
            overcoil_protocol::decisions::WaitAnswer::Skip => None,
            overcoil_protocol::decisions::WaitAnswer::Open => {
                let run_id = format!("run_01j9w0a0b2c4d6e8f0g2h4j{:03}", world.runs.len());
                let mut run = world.add_pending(
                    &run_id,
                    "confirm",
                    json!(null),
                    json!({"message": "Hello"}),
                    json!(["/usr/bin/printf", "%s\n", "Hello"]),
                );
                run.command.id = listed.child.id.clone();
                run.command.name = listed.child.name.clone();
                // It waits five minutes from when the step was opened.
                run.requested_at = DECIDED_AT.to_owned();
                run.expires_at = "2026-10-16T05:08:40.000Z".to_owned();
                run.requested_by = serde_json::from_value(json!({
                    "flow_run_id": listed.run_id,
                    "step": listed.step,
                    "items": listed.items,
                }))
                .unwrap();
                if let Some(pending) = world.pending.last_mut() {
                    *pending = run;
                }
                if let Some(recorded) = world.runs.get_mut(&run_id) {
                    recorded.command.id = listed.child.id.clone();
                    recorded.command.name = listed.child.name.clone();
                }
                Some(run_id)
            }
        };
        Ok(overcoil_protocol::decisions::DecisionAnswerWaitResult {
            run_id: answer.run_id.clone(),
            step: answer.step.clone(),
            item: answer.item,
            scope_item: answer.scope_item,
            answer: answer.answer,
            step_run_id,
            answered_at: DECIDED_AT.to_owned(),
        })
    }

    /// Takes an offer as the runtime would: a closed one is `offer_closed` with its state;
    /// entered values that aren't exactly the offer's sensitive inputs, or don't match what was
    /// bound, are `invalid_params`; otherwise a run of its command is requested as the app,
    /// waiting for the person when `take_waits` says so.
    fn take_offer(
        &mut self,
        offer_id: &str,
        sensitive_inputs: &BTreeMap<String, SecretInput>,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<overcoil_protocol::decisions::DecisionTakeOfferResult, ChannelError> {
        let mut world = self.world.borrow_mut();
        world
            .direct_presence
            .push(("decision.take_offer", assertion.cloned()));
        if world
            .runtime
            .settings
            .presence
            .asks(PresenceDecision::TakeOffer)
            && !bound(assertion)
        {
            return Err(ChannelError::Refused(Box::new(presence_required())));
        }
        let entered: BTreeMap<String, String> = sensitive_inputs
            .iter()
            .map(|(name, value)| (name.clone(), value.expose().to_owned()))
            .collect();
        world
            .taken_offers
            .push((offer_id.to_owned(), entered.clone()));
        if let Some(refusal) = &world.channel_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        if let Some(state) = world.closed_offers.get(offer_id) {
            let mut error = refusal("offer_closed", "The offer is no longer open.");
            error.details = object(json!({"state": state}));
            return Err(ChannelError::Refused(Box::new(error)));
        }
        let Some(index) = world
            .offers
            .iter()
            .position(|item| item.offer_id.as_deref() == Some(offer_id))
        else {
            let mut error = refusal("not_found", "No offer has that ID.");
            error.details = object(json!({"resource": "offer"}));
            return Err(ChannelError::Refused(Box::new(error)));
        };
        let offer = world.offers[index].clone();
        // A run of the child ahead leaves the offer open and records nothing.
        let active = world
            .runs
            .values()
            .find(|run| {
                run.command.id == offer.child.id
                    && matches!(
                        run.state,
                        RunState::AwaitingConfirmation
                            | RunState::Queued
                            | RunState::Starting
                            | RunState::Running
                    )
            })
            .map(|run| run.run_id.clone());
        let several = world.commands.iter().any(|entry| {
            entry.core.id.as_ref() == Some(&offer.child.id) && entry.core.allow_parallel_runs
        });
        if let Some(active) = active.filter(|_| !several) {
            let mut error = refusal("already_running", "The command already has an active run.");
            error.details = object(json!({"active_run_id": active}));
            return Err(ChannelError::Refused(Box::new(error)));
        }
        let masked: BTreeSet<String> = offer
            .inputs
            .iter()
            .flatten()
            .filter(|(_, value)| matches!(value, overcoil_protocol::ops::BoundValue::Masked(_)))
            .map(|(name, _)| name.clone())
            .collect();
        let matches = entered.keys().cloned().collect::<BTreeSet<_>>() == masked
            && entered.iter().all(|(name, value)| {
                world.offer_values.get(&(offer_id.to_owned(), name.clone())) == Some(value)
            });
        if !matches {
            let mut error = refusal(
                "invalid_params",
                "The sensitive inputs don't match the offer's.",
            );
            error.field = Some("/params/sensitive_inputs".to_owned());
            return Err(ChannelError::Refused(Box::new(error)));
        }
        world.offers.remove(index);
        world
            .closed_offers
            .insert(offer_id.to_owned(), "taken".to_owned());
        let run_id = format!("run_01j9t0a0b2c4d6e8f0g2h4j{:03}", world.runs.len());
        let waits = world.take_waits.clone();
        let state = if waits.is_some() {
            RunState::AwaitingConfirmation
        } else {
            RunState::Queued
        };
        let mut run = world.runs.values().next().unwrap().clone();
        run.run_id = run_id.clone();
        run.state = state;
        run.command.id = offer.child.id.clone();
        run.command.name = offer.child.name.clone();
        run.requested_by.principal_name = Some("app".to_owned());
        run.requested_by.principal_kind = Some(ClientKind::App);
        run.offer = Some(overcoil_protocol::ops::RunOffer {
            offer_id: offer_id.to_owned(),
            run_id: offer.run_id.clone(),
            step: offer.step.clone(),
            items: offer.items.clone(),
        });
        world.runs.insert(run_id.clone(), run);
        if let Some(waits) = waits {
            // It carries the offer's inputs bar the sensitive ones and, when a preview is set,
            // the process that preview prepared.
            let inputs: serde_json::Map<String, Value> = offer
                .inputs
                .iter()
                .flatten()
                .filter(|(_, value)| {
                    !matches!(value, overcoil_protocol::ops::BoundValue::Masked(_))
                })
                .map(|(name, value)| (name.clone(), serde_json::to_value(value).unwrap()))
                .collect();
            let mut pending = world.add_pending(
                &run_id,
                waits.policy,
                waits.target,
                Value::Object(inputs),
                json!(["/usr/bin/printf", "%s\n", "Hello"]),
            );
            // A flow's preview starts no process, so the run keeps the fake's own invocation.
            let process = world.preview.as_ref().and_then(|preview| {
                let runner = preview.resolved.runner.process()?;
                Some((&preview.resolved, runner))
            });
            if let Some((resolved, runner)) = process {
                pending.invocation = overcoil_protocol::decisions::PendingDispatch::Process(
                    overcoil_protocol::decisions::PendingInvocation {
                        runner,
                        executable: resolved.executable.clone().unwrap(),
                        argv: resolved
                            .argv
                            .iter()
                            .filter_map(|item| match item {
                                overcoil_protocol::ops::ArgvItem::Text(text) => Some(text.clone()),
                                overcoil_protocol::ops::ArgvItem::Masked(_) => None,
                            })
                            .collect(),
                        cwd: resolved.cwd.clone().unwrap(),
                        environment: resolved.environment.clone(),
                        profiles: resolved.profiles.clone(),
                        timeout_seconds: resolved.timeout_seconds,
                    },
                );
            }
            pending.invocation_fingerprint = waits.fingerprint;
            // It waits five minutes from when the offer was taken.
            pending.requested_at = DECIDED_AT.to_owned();
            pending.expires_at = "2026-10-16T05:08:40.000Z".to_owned();
            pending.command.id = offer.child.id.clone();
            pending.command.name = offer.child.name.clone();
            if let Some(dispatch) = world.flow_dispatch(&offer.child.id) {
                pending.invocation = dispatch;
            }
            named(&mut pending, overcoil_app::core::labels::APP_NAME);
            if let Some(listed) = world.pending.last_mut() {
                *listed = pending;
            }
            if let Some(recorded) = world.runs.get_mut(&run_id) {
                recorded.command.id = offer.child.id.clone();
                recorded.command.name = offer.child.name.clone();
            }
        }
        Ok(overcoil_protocol::decisions::DecisionTakeOfferResult {
            offer_id: offer_id.to_owned(),
            run_id,
            state,
            taken_at: DECIDED_AT.to_owned(),
        })
    }

    /// Dismisses an offer as the runtime would: a closed one is `offer_closed` with its state.
    fn dismiss_offer(
        &mut self,
        offer_id: &str,
    ) -> Result<overcoil_protocol::decisions::DecisionDismissOfferResult, ChannelError> {
        let mut world = self.world.borrow_mut();
        world.dismissed_offers.push(offer_id.to_owned());
        if let Some(state) = world.closed_offers.get(offer_id) {
            let mut error = refusal("offer_closed", "The offer is no longer open.");
            error.details = object(json!({"state": state}));
            return Err(ChannelError::Refused(Box::new(error)));
        }
        let before = world.offers.len();
        world
            .offers
            .retain(|item| item.offer_id.as_deref() != Some(offer_id));
        if world.offers.len() == before {
            let mut error = refusal("not_found", "No offer has that ID.");
            error.details = object(json!({"resource": "offer"}));
            return Err(ChannelError::Refused(Box::new(error)));
        }
        world
            .closed_offers
            .insert(offer_id.to_owned(), "dismissed".to_owned());
        for rows in world.step_rows.values_mut() {
            for row in rows.iter_mut() {
                if row.offer_id.as_deref() == Some(offer_id) {
                    row.offer_state = Some(overcoil_protocol::ops::OfferState::Dismissed);
                }
            }
        }
        Ok(overcoil_protocol::decisions::DecisionDismissOfferResult {
            offer_id: offer_id.to_owned(),
            dismissed_at: DECIDED_AT.to_owned(),
        })
    }

    /// Skips a flow's clean-up steps as the runtime would: its cancellation is requested unless
    /// it was already, each clean-up row that hasn't settled settles skipped by the person, and
    /// with nothing left to run the flow's run ends cancelled, in the history too. A run that
    /// ended or is no flow's is refused; the channel's refusal, when set, refuses it first.
    fn skip_cleanup(
        &mut self,
        run_id: &str,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<overcoil_protocol::decisions::DecisionSkipCleanupResult, ChannelError> {
        use overcoil_protocol::ops::{CancelOutcome, StepLane, StepSettled};
        let mut world = self.world.borrow_mut();
        world
            .direct_presence
            .push(("decision.skip_cleanup", assertion.cloned()));
        if world
            .runtime
            .settings
            .presence
            .asks(PresenceDecision::SkipCleanup)
            && !bound(assertion)
        {
            return Err(ChannelError::Refused(Box::new(presence_required())));
        }
        world.skipped_cleanups.push(run_id.to_owned());
        if let Some(failure) = &world.channel_failure {
            return Err(failure.clone());
        }
        if let Some(refusal) = &world.channel_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        let Some(run) = world.runs.get_mut(run_id) else {
            return Err(ChannelError::Refused(Box::new(refusal(
                "run_not_found",
                "No run has that ID.",
            ))));
        };
        if run.flow.is_none() || run.state != RunState::Running {
            let mut error = refusal("invalid_params", "The run is no running flow\u{2019}s.");
            error.field = Some("/params/run_id".to_owned());
            return Err(ChannelError::Refused(Box::new(error)));
        }
        let cancel = if run.cancellation.is_some() {
            CancelOutcome::AlreadyRequested
        } else {
            CancelOutcome::Requested
        };
        cancel_flow(run);
        run.state = RunState::Cancelled;
        run.ended_at = Some(DECIDED_AT.to_owned());
        let cleanup = world.cleanup_steps.get(run_id).cloned().unwrap_or_default();
        let mut skipped = Vec::new();
        for row in world.step_rows.get_mut(run_id).into_iter().flatten() {
            if cleanup.contains(&row.step) && row.lane != StepLane::Settled {
                row.lane = StepLane::Settled;
                row.settled = Some(StepSettled::Skipped);
                row.reason = Some("person_skipped".to_owned());
                row.failed = Some(false);
                row.settled_at = Some(DECIDED_AT.to_owned());
                skipped.push(row.step.clone());
            }
        }
        for entry in &mut world.history {
            if entry.run_id.as_deref() == Some(run_id) {
                entry.state = RunState::Cancelled.as_str().to_owned();
            }
        }
        Ok(overcoil_protocol::decisions::DecisionSkipCleanupResult {
            run_id: run_id.to_owned(),
            cancel,
            skipped,
            decided_at: DECIDED_AT.to_owned(),
        })
    }

    /// Changes one line of the settings file as the runtime would, and the status that reads
    /// it: refused as the channel's refusal says, when one is set.
    fn set_setting(
        &mut self,
        change: overcoil_protocol::decisions::SettingChange,
    ) -> Result<overcoil_protocol::decisions::SettingChange, ChannelError> {
        use overcoil_protocol::decisions::SettingChange;
        let mut world = self.world.borrow_mut();
        world.settings_sets.push(change);
        if let Some(failure) = &world.channel_failure {
            return Err(failure.clone());
        }
        if let Some(refusal) = &world.channel_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        if let (SettingChange::AutoUpdate(on), Some(update)) = (change, world.update.as_mut()) {
            update.auto_update = on;
        }
        let settings = &mut world.runtime.settings;
        match change {
            SettingChange::Appearance(value) => settings.appearance = value,
            SettingChange::AgentUse(value) => settings.agent.agent = Some(value),
            SettingChange::AgentOpenIn(value) => settings.agent.open_in = value,
            SettingChange::AskEachTime(value) => settings.fix_failed_runs.ask_each_time = value,
            SettingChange::AutoUpdate(_) => {}
            // A stricter value applies on save; a looser one waits on a page for Touch ID.
            SettingChange::AskForAccess(true) => settings.approval.access = true,
            SettingChange::AskForAccess(false) if settings.approval.access => {
                world.settings_pages = vec![low_risk_page()];
            }
            SettingChange::AskForAccess(false) => {}
        }
        Ok(change)
    }

    /// Writes a repair package's file as the runtime would, answering [`fix_file`] of it:
    /// refused as the channel's refusal says, when one is set.
    fn write_repair_file(
        &mut self,
        repair_package_id: &str,
    ) -> Result<overcoil_protocol::decisions::DecisionWriteRepairFileResult, ChannelError> {
        let mut world = self.world.borrow_mut();
        world.repair_files.push(repair_package_id.to_owned());
        if let Some(failure) = &world.channel_failure {
            return Err(failure.clone());
        }
        if let Some(refusal) = &world.channel_refusal {
            return Err(ChannelError::Refused(Box::new(refusal.clone())));
        }
        Ok(
            overcoil_protocol::decisions::DecisionWriteRepairFileResult {
                repair_package_id: repair_package_id.to_owned(),
                run_id: "run_01j8x5b0c2d4e6f8g0h2j4k6m8".to_owned(),
                path: fix_file(repair_package_id),
                written_at: DECIDED_AT.to_owned(),
            },
        )
    }
}

/// The file the fake channel writes a repair package to.
pub fn fix_file(repair_package_id: &str) -> String {
    format!("/Users/person/Library/Application Support/Overcoil/fixes/{repair_package_id}.json")
}

/// When the fake channel accepts a decision about a flow: answering a waiting step, taking or
/// dismissing an offer, or skipping clean-up steps. A run such a decision requests is requested
/// then.
pub const DECIDED_AT: &str = "2026-10-16T05:03:40.000Z";

/// The root ID the fake channel's registration challenge names.
pub const ROOT_ID: &str = "root_01j8x3n1b3c5d7e9f1g3h5j7k1";

/// The core the tests drive.
pub type Core = AppCore<FakeClient, FakeChannel>;

/// The instant the fakes' clock reads: a minute after the waiting runs `World::add_pending`
/// builds were requested, inside their window.
pub const NOW: &str = "2026-09-15T08:01:00.000Z";

/// A clock that starts at [`NOW`] and moves only as the test moves it.
pub fn hand_moved_clock() -> (std::sync::Arc<std::sync::atomic::AtomicI64>, Clock) {
    let now = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(
        overcoil_protocol::time::parse_time(NOW).unwrap(),
    ));
    let read = std::sync::Arc::clone(&now);
    (
        now,
        Clock::new(move || read.load(std::sync::atomic::Ordering::SeqCst)),
    )
}

/// A clock stopped at [`NOW`].
pub fn stopped_clock() -> Clock {
    let now = overcoil_protocol::time::parse_time(NOW).unwrap();
    Clock::new(move || now)
}

/// A core over the fakes, sharing `world`, with the clock stopped at [`NOW`].
pub fn core(world: &Rc<RefCell<World>>) -> Core {
    core_with_clock(world, stopped_clock())
}

/// A core over the fakes, sharing `world`, reading `clock`.
pub fn core_with_clock(world: &Rc<RefCell<World>>, clock: Clock) -> Core {
    core_at(
        world,
        std::path::Path::new("/tmp/overcoil-fixture-support"),
        clock,
    )
}

/// A core over the fakes whose support directory is `support`, for a test that writes there,
/// with the clock stopped at [`NOW`].
pub fn core_in(world: &Rc<RefCell<World>>, support: &std::path::Path) -> Core {
    core_at(world, support, stopped_clock())
}

/// The Mac's time zone the fakes' core is told, the samples' own.
pub const TIME_ZONE: &str = "Europe/Belgrade";

/// A core over the fakes, sharing `world`, for a copy of the app run from `placement`.
pub fn core_placed(
    world: &Rc<RefCell<World>>,
    placement: overcoil_app::core::placement::Placement,
) -> Core {
    AppCore::new(
        FakeClient {
            world: Rc::clone(world),
        },
        FakeChannel {
            world: Rc::clone(world),
        },
        Config {
            paths: Paths::new("/tmp/overcoil-fixture-support"),
            instance: "instance".to_owned(),
            clock: stopped_clock(),
            placement,
            time_zone: Some(TIME_ZONE.to_owned()),
        },
    )
}

/// A core over the fakes, sharing `world`, told the Mac's zone is `time_zone`.
pub fn core_in_zone(world: &Rc<RefCell<World>>, time_zone: Option<&str>) -> Core {
    AppCore::new(
        FakeClient {
            world: Rc::clone(world),
        },
        FakeChannel {
            world: Rc::clone(world),
        },
        Config {
            paths: Paths::new("/tmp/overcoil-fixture-support"),
            instance: "instance".to_owned(),
            clock: stopped_clock(),
            placement: Default::default(),
            time_zone: time_zone.map(str::to_owned),
        },
    )
}

/// A core over the fakes, sharing `world`, with its support directory and clock.
fn core_at(world: &Rc<RefCell<World>>, support: &std::path::Path, clock: Clock) -> Core {
    AppCore::new(
        FakeClient {
            world: Rc::clone(world),
        },
        FakeChannel {
            world: Rc::clone(world),
        },
        Config {
            paths: Paths::new(support),
            instance: "instance".to_owned(),
            clock,
            placement: Default::default(),
            time_zone: Some(TIME_ZONE.to_owned()),
        },
    )
}

/// Every page the menu's Needs you lists, oldest first.
pub fn waiting(app: &Core) -> Vec<overcoil_app::core::WaitingPageView> {
    app.state()
        .menu
        .as_ref()
        .map(|menu| menu.needs_you.clone())
        .unwrap_or_default()
}

/// A shared world from the examples.
/// The words of a line's parts, quoted data included and its instants left out.
pub fn words_of(parts: &[overcoil_app::core::StatusPart]) -> String {
    use overcoil_app::core::StatusPart;
    parts
        .iter()
        .filter_map(|part| match part {
            StatusPart::Words { text, .. } | StatusPart::Code { text } => Some(text.as_str()),
            StatusPart::Time { .. } => None,
        })
        .collect()
}

/// A sentence's parts as one string, an instant as its timestamp.
pub fn phrases(parts: &[overcoil_app::core::StatusPart]) -> String {
    use overcoil_app::core::StatusPart;
    parts
        .iter()
        .map(|part| match part {
            StatusPart::Words { text, .. } | StatusPart::Code { text } => text.clone(),
            StatusPart::Time { at, .. } => at.0.clone(),
        })
        .collect()
}

/// Every string in `value` with a straight apostrophe where the strings module writes
/// `\u{2019}`: between two letters ("doesn't"), or after a plural's `s` that no letter
/// follows ("runs' results").
pub fn straight_apostrophes(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            let chars: Vec<char> = text.chars().collect();
            let straight = chars.iter().enumerate().any(|(at, &c)| {
                let before = at.checked_sub(1).and_then(|i| chars.get(i)).copied();
                let after = chars.get(at + 1).copied();
                c == '\''
                    && match (before, after) {
                        (Some(before), Some(after)) if after.is_alphabetic() => {
                            before.is_alphabetic()
                        }
                        (Some(before), _) => before == 's',
                        (None, _) => false,
                    }
            });
            if straight {
                found.push(text.clone());
            }
        }
        Value::Array(items) => {
            for item in items {
                straight_apostrophes(item, found);
            }
        }
        Value::Object(fields) => {
            for field in fields.values() {
                straight_apostrophes(field, found);
            }
        }
        _ => {}
    }
}

/// The token of the Touch ID ask the last action made, which the shell carries back with the
/// dialog's answer; 0, which no ask carries, when the last action asked for none.
pub fn ask(app: &Core) -> u64 {
    app.state()
        .effects
        .iter()
        .find_map(|effect| match effect {
            overcoil_app::core::Effect::AuthenticatePresence { token, .. } => Some(*token),
            _ => None,
        })
        .unwrap_or(0)
}

pub fn shared() -> Rc<RefCell<World>> {
    Rc::new(RefCell::new(World::from_examples()))
}

/// A JSON object literal as parameters.
pub fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(object) => object,
        other => panic!("{other} is not an object"),
    }
}

/// An empty parameter object.
pub fn empty() -> Map<String, Value> {
    object(json!({}))
}

/// How many times `words` appear in a view a shell draws, every string it carries counted, so a
/// test can say a heading is drawn once.
pub fn times_said(view: &impl serde::Serialize, words: &str) -> usize {
    serde_json::to_string(view).unwrap().matches(words).count()
}

/// Where [`record_screen`] writes: the directory the macOS shell's offscreen snapshots read
/// their samples from (`make snapshots`).
pub fn screen_states() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("screen-states")
}

/// Records `core`'s snapshot as the sample of the screen `name` for the shell's offscreen
/// snapshots, for a core whose clock is stopped at [`NOW`]; [`record_screen_at`] says the rest.
pub fn record_screen(name: &str, core: &Core) {
    record_screen_at(name, core, NOW);
}

/// Records `core`'s snapshot as the sample of the screen `name`, after reading it back through
/// the binding a shell decodes it with, so a sample the shell could not read fails here. Beside
/// it, in `<name>.now.txt`, it writes `now`, the instant `core`'s stopped clock reads, which the
/// shell's clock is pinned to while it draws that sample, so a timer, an axis and a relative
/// day read as the core read them.
pub fn record_screen_at(name: &str, core: &Core, now: &str) {
    let json = core.state_json().unwrap();
    let read = overcoil_app::bindings::state_from_json(json.clone()).unwrap();
    assert_eq!(&read, core.state(), "{name} reads back as it was written");
    assert_a_sentence_to_a_line(name, &serde_json::from_str(&json).unwrap());
    let directory = screen_states();
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join(format!("{name}.json")), json).unwrap();
    std::fs::write(directory.join(format!("{name}.now.txt")), now).unwrap();
}

/// Asserts that every footer note and notice in the snapshot `state` sets each of its sentences
/// on a line of its own (`spec/design/visual-system.md`, Type): no sentence ends and another
/// starts on one line. A footer's note is a page's `footer`, a footnote, a refusal or a failed
/// stage's `message`; a notice is a window's or a page's `note`, the recovery's `choices_note` and
/// a run's `ended` line.
pub fn assert_a_sentence_to_a_line(name: &str, state: &Value) {
    fn walk(name: &str, value: &Value, path: &mut Vec<String>) {
        match value {
            Value::Object(object) => {
                for (key, inner) in object {
                    path.push(key.clone());
                    walk(name, inner, path);
                    path.pop();
                }
            }
            Value::Array(items) => {
                for inner in items {
                    walk(name, inner, path);
                }
            }
            Value::String(text) if is_note(path) => {
                let chars: Vec<char> = text.chars().collect();
                let two_on_a_line = chars.windows(3).any(|three| {
                    matches!(three[0], '.' | '?' | '!')
                        && three[1] == ' '
                        && (three[2].is_uppercase() || three[2] == '\u{201c}')
                });
                assert!(
                    !two_on_a_line,
                    "{name}: {} sets two sentences on one line: {text:?}",
                    path.join("/")
                );
            }
            _ => {}
        }
    }
    fn is_note(path: &[String]) -> bool {
        let key = path.last().map(String::as_str);
        let parent = path.iter().rev().nth(1).map(String::as_str);
        let window_or_page = |parent: Option<&str>| {
            parent.is_some_and(|parent| {
                parent.ends_with("_window") || matches!(parent, "secret" | "reapproval")
            })
        };
        match key {
            Some(
                "footer" | "footnote" | "presence_footnote" | "refusal" | "choices_note" | "ended",
            ) => true,
            Some("message") => parent == Some("stage"),
            Some("note") => window_or_page(parent),
            _ => false,
        }
    }
    walk(name, state, &mut Vec::new());
}

/// A copy of `template` as another command of the library: its own ID, name, title and folder,
/// with no retention of its own, no measured state and nothing that refuses its export.
pub fn titled(
    template: &CommandEntry,
    id: &str,
    name: &str,
    title: &str,
    root: &str,
) -> CommandEntry {
    let mut entry = template.clone();
    entry.core.id = Some(id.to_owned());
    entry.core.name = Some(name.to_owned());
    entry.core.root = root.to_owned();
    entry.core.source.root = root.to_owned();
    entry.core.source.path = format!("{name}.md");
    entry.core.retention = None;
    entry.core.state = None;
    entry.core.raycast_refusal = None;
    if let Some(authored) = entry.authored.as_mut() {
        authored.title = title.to_owned();
    }
    entry
}

/// The login home the screen samples' support directory lies in, which General and Raycast
/// write as `~`: the one the contract's examples put their folders in.
pub const SAMPLE_HOME: &str = "/Users/example";

/// A core over the fakes whose support directory lies in [`SAMPLE_HOME`], for a screen sample
/// that names folders there. Nothing it does writes to that directory.
pub fn core_at_home(world: &Rc<RefCell<World>>) -> Core {
    core_at(
        world,
        &std::path::Path::new(SAMPLE_HOME)
            .join("Library")
            .join("Application Support")
            .join("Overcoil"),
        stopped_clock(),
    )
}

/// Names the principal that requested a waiting run.
pub fn named(run: &mut PendingRun, name: &str) {
    match &mut run.requested_by {
        overcoil_protocol::decisions::PendingRequester::Principal(requester) => {
            requester.name = name.to_owned();
        }
        overcoil_protocol::decisions::PendingRequester::Step(_) => {
            panic!("a step run names no principal")
        }
    }
}

/// The full-file revision an earlier approval admitted.
pub const APPROVED: &str =
    "sha256:aaaa0000aaaa0000aaaa0000aaaa0000aaaa0000aaaa0000aaaa0000aaaa0000";

/// The example file with its Run block replaced by a Bash block of `lines`.
pub fn file_with(world: &World, lines: &[&str]) -> CommandSourceResult {
    let mut source: CommandSourceResult = world.examples.result(OperationName::CommandSource);
    let start = source.content.find("```argv").unwrap();
    let end = source.content[start + 3..].find("```").unwrap() + start + 6;
    let block = format!("```bash\n{}\n```", lines.join("\n"));
    source.content.replace_range(start..end, &block);
    source.size = source.content.len() as u64;
    source.encoding = overcoil_protocol::envelope::Encoding::Utf8;
    source
}

/// Everything a shell or a log could see: the snapshot's JSON and debug forms, and every call
/// and decision the fakes recorded.
pub fn visible(core: &Core, world: &World) -> String {
    format!(
        "{}\n{:?}\n{:?}\n{:?}",
        core.state_json().unwrap(),
        core.state(),
        world.calls,
        world.decisions
    )
}
/// `tidy-folder`'s run from `spec/protocol/fixtures/flows.json`, with a step of it waiting for
/// the person or an offer it made, for the decision window's flow pages.
pub mod flows {
    use std::cell::RefCell;
    use std::rc::Rc;

    use overcoil_fixtures::Manifest;
    use overcoil_protocol::ops::{
        GateStatus, OperationName, PendingPerson, PendingPersonKind, Run, RunPreviewResult,
    };
    use serde_json::{Value, json};

    use super::{World, shared};

    /// The flow's run whose step and offer the tests answer: `tidy-folder`, running.
    pub const FLOW_RUN: &str = "run_01j9f5a0b2c4d6e8f0g2h4j6k8";
    pub const FLOW_ID: &str = "7f3a2e4c-9d5b-4a1c-8e8f-3b4c5d6e7f80";
    /// `remove-files`, the command `remove` runs.
    pub const REMOVE_ID: &str = "c2d3e4f5-a6b7-4c8d-9e0f-1a2b3c4d5e6f";
    pub const OFFER: &str = "ofr_01j9f1e0f2g4h6j8k0m2n4p6q8";
    pub fn result(name: &str) -> Value {
        let manifest = Manifest::load("protocol", "flows").unwrap();
        let case = manifest
            .cases
            .into_iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("flows.json has no case {name}"));
        case.expected().unwrap()["response"]["result"].clone()
    }

    /// What `offer.list` lists of `tidy-folder`'s run: `remove`'s offer, from the fixture, made
    /// at 05:00:21.
    pub fn offer() -> PendingPerson {
        let mut listed: PendingPerson =
            serde_json::from_value(result("offer-list")["items"][2].clone()).unwrap();
        listed.run_id = FLOW_RUN.to_owned();
        listed.made_at = "2026-10-16T05:00:21.000Z".to_owned();
        listed.expires_at = "2026-10-17T05:00:21.000Z".to_owned();
        listed
    }

    /// `remove` parked on the person instead, until 05:15.
    pub fn waiting_step() -> PendingPerson {
        let mut listed = offer();
        listed.kind = PendingPersonKind::WaitingStep;
        listed.offer_id = None;
        listed.inputs = None;
        listed.reason = None;
        listed.expires_at = "2026-10-16T05:15:00.000Z".to_owned();
        listed
    }

    /// `tidy-folder`'s run from the fixtures, its graph and `remove-files`'s declarations, with
    /// `listed` what `offer.list` lists and [`preview`] what `run.preview` answers.
    pub fn world(listed: Vec<PendingPerson>) -> Rc<RefCell<World>> {
        let world = shared();
        {
            let mut world = world.borrow_mut();
            let mut run: Run = serde_json::from_value(
                result("run-status-flow-stopped-by-a-paused-schedule")["run"].clone(),
            )
            .unwrap();
            let facts = run.flow.as_mut().unwrap();
            facts.stop = None;
            facts.requester_withdrawn_at = None;
            world.runs.insert(FLOW_RUN.to_owned(), run);
            world.graphs.insert(
                FLOW_ID.to_owned(),
                serde_json::from_value(result("command-graph")).unwrap(),
            );
            let mut show = world.shows[0].clone();
            show.core.id = Some(REMOVE_ID.to_owned());
            show.core.name = Some("remove-files".to_owned());
            show.authored.as_mut().unwrap().params = serde_json::from_value(json!([
                {"name": "count", "type": "integer"},
                {"name": "files", "type": "json",
                 "schema": {"type": "array", "maxItems": 8, "items": {"type": "string"}}},
            ]))
            .unwrap();
            world.shows.push(show);
            world.offers = listed;
            let preview = preview(&world, GateStatus::Unknown);
            world.preview = Some(preview);
        }
        world
    }

    /// Lists the flow in the library, so its card and rows name it by its title.
    pub fn list_flow(world: &mut World) {
        let mut flow = world.commands[0].clone();
        flow.core.id = Some(FLOW_ID.to_owned());
        flow.core.name = Some("tidy-folder".to_owned());
        if let Some(authored) = flow.authored.as_mut() {
            authored.title = "tidy-folder".to_owned();
        }
        world.commands.push(flow);
    }

    /// The contract's preview made `remove-files`'s, run with the inputs of the offer `offer.list`
    /// lists first, its invocation gate standing as `status`.
    pub fn preview(world: &World, status: GateStatus) -> RunPreviewResult {
        let mut preview: RunPreviewResult = world.examples.result(OperationName::RunPreview);
        let gate = preview
            .gates
            .iter_mut()
            .find(|gate| gate.gate == "invocation")
            .unwrap();
        gate.status = status;
        preview.command.id = REMOVE_ID.to_owned();
        preview.command.name = "remove-files".to_owned();
        preview.authored.title = "Remove files".to_owned();
        preview.inputs = world
            .offers
            .first()
            .and_then(|listed| listed.inputs.clone())
            .unwrap_or_default();
        let mut environment =
            vec![json!({"name": "HOME", "source": "baseline", "value": "/Users/example"})];
        environment.extend(
            preview.inputs.keys().map(
                |name| json!({"name": format!("OC_{}", name.to_uppercase()), "source": "param"}),
            ),
        );
        preview.resolved = serde_json::from_value(json!({
            "runner": "argv",
            "cwd": "/Users/example",
            "executable": "/bin/rm",
            "argv": ["/bin/rm", "--", "/Users/example/Downloads/a.log"],
            "environment": environment,
            "profiles": [],
            "timeout_seconds": 60,
        }))
        .unwrap();
        preview
    }
}

/// Flow runs and their step rows, built from `spec/protocol/fixtures/flows.json`, for the dialogs
/// that ask about the flows a withdrawn requester started that are running.
pub mod flow_runs {
    use overcoil_protocol::ops::{
        RequesterKind, Run, RunParent, RunState, StepLane, StepRow, StepSettled,
    };

    /// `fix-issue`, the flow a triage hands off.
    pub const FIX: &str = "9e8d7c6b-5a4f-4e3d-8c2b-1a0f9e8d7c6b";

    /// A row of `step` in `lane`, every other member empty.
    pub fn row(step: &str, lane: StepLane) -> StepRow {
        let manifest = overcoil_fixtures::Manifest::load("protocol", "flows").unwrap();
        let case = manifest
            .cases
            .into_iter()
            .find(|case| case.name == "run-steps")
            .unwrap();
        let rows: Vec<StepRow> =
            serde_json::from_value(case.expected().unwrap()["response"]["result"]["items"].clone())
                .unwrap();
        StepRow {
            step: step.to_owned(),
            items: Vec::new(),
            item_label: None,
            fans_out: false,
            lane,
            waiting: None,
            settled: None,
            reason: None,
            failed: None,
            run_id: None,
            run_state: None,
            task_status: None,
            attempts: Vec::new(),
            offer_id: None,
            offer_state: None,
            handed_off_run_id: None,
            duplicate_of: None,
            began_at: None,
            settled_at: None,
            ..rows[0].clone()
        }
    }

    /// `step` running its run `run_id`.
    pub fn running(step: &str, run_id: &str) -> StepRow {
        StepRow {
            run_id: Some(run_id.to_owned()),
            run_state: Some(RunState::Running),
            ..row(step, StepLane::Active)
        }
    }

    /// `archive` settled, having handed off `run_id`.
    pub fn handed_off(run_id: &str) -> StepRow {
        StepRow {
            settled: Some(StepSettled::HandedOff),
            handed_off_run_id: Some(run_id.to_owned()),
            ..row("archive", StepLane::Settled)
        }
    }

    /// The flow run of the fixtures' case `run-status-flow-stopped-by-a-paused-schedule`, which
    /// a schedule requested, under `run_id`, in `state` and with nothing stopping it.
    pub fn flow_run(run_id: &str, state: RunState) -> Run {
        let manifest = overcoil_fixtures::Manifest::load("protocol", "flows").unwrap();
        let case = manifest
            .cases
            .into_iter()
            .find(|case| case.name == "run-status-flow-stopped-by-a-paused-schedule")
            .unwrap();
        let mut run: Run =
            serde_json::from_value(case.expected().unwrap()["response"]["result"]["run"].clone())
                .unwrap();
        run.run_id = run_id.to_owned();
        run.state = state;
        let facts = run.flow.as_mut().unwrap();
        facts.requester_withdrawn_at = None;
        facts.stop = None;
        run
    }

    /// A run `parent` handed off from its `archive` step: a flow of `fix-issue` in `state`, or
    /// with `flow` false a command that is no flow.
    pub fn handed(parent: &Run, run_id: &str, state: RunState, flow: bool) -> Run {
        let mut run = parent.clone();
        run.run_id = run_id.to_owned();
        run.state = state;
        run.command.id = FIX.to_owned();
        run.command.name = "fix-issue".to_owned();
        run.requested_by.kind = RequesterKind::Flow;
        run.requested_by.schedule_id = None;
        run.requested_by.principal_id = None;
        run.requested_by.principal_name = None;
        run.requested_by.principal_kind = None;
        run.parent = Some(RunParent {
            run_id: parent.run_id.clone(),
            step: "archive".to_owned(),
            items: Vec::new(),
            attempt: 1,
            claim: 1,
            detached: true,
            stopped_by: None,
        });
        if !flow {
            run.flow = None;
        }
        run
    }
}

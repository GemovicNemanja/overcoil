-- Store schema, version 11: the step from version 10. It keeps what a flow's run needs to resume
-- from its rows after a restart (decision 0017), and the three values flows add to constraints
-- version 1 wrote (spec/protocol/operations.md, flows).
--
-- Three tables are rebuilt, because SQLite cannot change a constraint in place:
--   * runs: requested_by admits 'flow', for a step run, which the flow-run caller requests and
--     which therefore has no request ID; result_file admits 'composed', for a flow's run.
--   * artifacts: removal_reason admits 'flow_ended', for a step run's artifact that keep does not
--     keep (spec/results/flows.md, artifacts and keep).
--   * dispatch_records: a run may hold more than one, numbered by dispatch, because each attempt
--     of a poll has its own dispatch commit and record under the poll's one run. Every record
--     written before this version is its run's dispatch 1. A poll's step grant is allow_scoped
--     (spec/policy/flows.md, step grants), so a later dispatch never consumes a confirmation.
-- Each is set aside with its rowid, dropped, created again and filled with every value and the
-- same rowid, since the order runs were recorded in decides which waits ahead of which. The
-- tables that reference runs are checked at the commit, as step 3 does for principals.
--
-- The tables after them hold a flow's run past its boundary: its deadline and the sources it
-- captured; one row per instance of a step, service or scope; the parentage of every step run;
-- a poll's attempt records; offers; and the leases live items hold. A deadline, a park's end and
-- an offer's end are each kept as three readings taken together: the boot session, the
-- continuous clock in milliseconds, and the wall-clock instant (decision 0017, point 5).

PRAGMA application_id = 1331053906;
PRAGMA user_version = 11;
PRAGMA defer_foreign_keys = ON;

CREATE TEMP TABLE runs_kept AS SELECT rowid AS kept_rowid, * FROM runs;
DROP TABLE runs;

-- One row per run, written before any effect and never deleted. Process outcome columns are the
-- engine's observations; the two task columns are the routine's statement, kept apart on purpose.
CREATE TABLE runs (
  run_id                   TEXT PRIMARY KEY,
  command_id               TEXT NOT NULL,
  root_id                  TEXT NOT NULL,
  path                     TEXT NOT NULL,
  name                     TEXT NOT NULL,
  requested_by             TEXT NOT NULL CHECK (requested_by IN ('principal', 'schedule', 'verification',
                             'flow')),
  principal_id             TEXT REFERENCES principals (principal_id),
  schedule_id              TEXT REFERENCES schedules (schedule_id),
  verification_id          TEXT REFERENCES verifications (verification_id),
  verification_case        TEXT,
  verification_repetition  INTEGER CHECK (verification_repetition IS NULL OR verification_repetition >= 1),
  request_id               TEXT,
  state                    TEXT NOT NULL CHECK (state IN ('requested', 'awaiting_confirmation', 'queued',
                             'starting', 'running', 'succeeded', 'failed', 'cancelled', 'timed_out',
                             'interrupted_unknown', 'rejected')),
  requested_at             INTEGER NOT NULL,
  started_at               INTEGER,
  ended_at                 INTEGER,
  full_file_revision       TEXT NOT NULL,
  executable_digest        TEXT NOT NULL,
  schema_digest            TEXT NOT NULL,
  inputs_json              TEXT NOT NULL CHECK (json_valid(inputs_json)),
  process_id               INTEGER,
  process_started_at       INTEGER,
  exit_code                INTEGER,
  signal                   TEXT,
  spawn_error              TEXT,
  duration_ms              INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
  stdout_captured_bytes    INTEGER CHECK (stdout_captured_bytes IS NULL OR stdout_captured_bytes >= 0),
  stdout_total_bytes       INTEGER CHECK (stdout_total_bytes IS NULL OR stdout_total_bytes >= 0),
  stdout_truncated         INTEGER CHECK (stdout_truncated IS NULL OR stdout_truncated IN (0, 1)),
  stderr_captured_bytes    INTEGER CHECK (stderr_captured_bytes IS NULL OR stderr_captured_bytes >= 0),
  stderr_total_bytes       INTEGER CHECK (stderr_total_bytes IS NULL OR stderr_total_bytes >= 0),
  stderr_truncated         INTEGER CHECK (stderr_truncated IS NULL OR stderr_truncated IN (0, 1)),
  result_file              TEXT CHECK (result_file IS NULL OR result_file IN ('valid', 'invalid', 'missing',
                             'composed')),
  result_status            TEXT CHECK (result_status IS NULL OR result_status IN ('complete', 'incomplete', 'failed')),
  rejection_json           TEXT CHECK (rejection_json IS NULL OR json_valid(rejection_json)),
  cancel_requested_at      INTEGER,
  cancel_principal_id      TEXT REFERENCES principals (principal_id),
  cancel_before_dispatch   INTEGER CHECK (cancel_before_dispatch IS NULL OR cancel_before_dispatch IN (0, 1)),
  last_output_seq          INTEGER NOT NULL CHECK (last_output_seq >= 0),
  bash_version             TEXT,
  payloads_expired_at      INTEGER,
  state_started_empty      INTEGER CHECK (state_started_empty IS NULL OR state_started_empty IN (0, 1)),
  accepted_exit_codes_json TEXT CHECK (accepted_exit_codes_json IS NULL OR json_valid(accepted_exit_codes_json)),
  CHECK ((requested_by = 'principal') = (principal_id IS NOT NULL)),
  CHECK ((requested_by = 'schedule') = (schedule_id IS NOT NULL)),
  CHECK ((requested_by = 'verification') = (verification_id IS NOT NULL)),
  CHECK ((verification_id IS NULL) = (verification_case IS NULL AND verification_repetition IS NULL)),
  CHECK ((state = 'rejected') = (rejection_json IS NOT NULL)),
  CHECK ((process_id IS NULL) = (process_started_at IS NULL)),
  CHECK ((cancel_requested_at IS NULL) = (cancel_before_dispatch IS NULL)),
  CHECK (requested_by <> 'flow' OR request_id IS NULL)
) STRICT;

INSERT INTO runs (
  rowid, run_id, command_id, root_id, path, name, requested_by, principal_id, schedule_id,
  verification_id, verification_case, verification_repetition, request_id, state, requested_at,
  started_at, ended_at, full_file_revision, executable_digest, schema_digest, inputs_json,
  process_id, process_started_at, exit_code, signal, spawn_error, duration_ms,
  stdout_captured_bytes, stdout_total_bytes, stdout_truncated, stderr_captured_bytes,
  stderr_total_bytes, stderr_truncated, result_file, result_status, rejection_json,
  cancel_requested_at, cancel_principal_id, cancel_before_dispatch, last_output_seq, bash_version,
  payloads_expired_at, state_started_empty, accepted_exit_codes_json
)
SELECT
  kept_rowid, run_id, command_id, root_id, path, name, requested_by, principal_id, schedule_id,
  verification_id, verification_case, verification_repetition, request_id, state, requested_at,
  started_at, ended_at, full_file_revision, executable_digest, schema_digest, inputs_json,
  process_id, process_started_at, exit_code, signal, spawn_error, duration_ms,
  stdout_captured_bytes, stdout_total_bytes, stdout_truncated, stderr_captured_bytes,
  stderr_total_bytes, stderr_truncated, result_file, result_status, rejection_json,
  cancel_requested_at, cancel_principal_id, cancel_before_dispatch, last_output_seq, bash_version,
  payloads_expired_at, state_started_empty, accepted_exit_codes_json
FROM temp.runs_kept;
DROP TABLE temp.runs_kept;

CREATE INDEX runs_by_state ON runs (state);
CREATE INDEX runs_by_command ON runs (command_id, requested_at);
CREATE INDEX runs_by_principal ON runs (principal_id, requested_at);
CREATE INDEX runs_by_end ON runs (ended_at);

CREATE TEMP TABLE dispatch_records_kept AS SELECT rowid AS kept_rowid, * FROM dispatch_records;
DROP TABLE dispatch_records;

-- What each dispatch transaction committed: the policy area's dispatch record, plus the prepared
-- invocation the decision was made on, which holds names and commitments and never a value. A
-- run has dispatch 1 only, except a poll's run, which has one per attempt that reached its
-- dispatch commit, numbered in commit order.
CREATE TABLE dispatch_records (
  run_id          TEXT NOT NULL REFERENCES runs (run_id),
  fingerprint     TEXT NOT NULL CHECK (length(fingerprint) = 64),
  decided_at      INTEGER NOT NULL,
  basis_json      TEXT NOT NULL CHECK (json_valid(basis_json)),
  confirmation_id TEXT REFERENCES confirmations (confirmation_id),
  scope_used      INTEGER NOT NULL CHECK (scope_used IN (0, 1)),
  chain_id        INTEGER NOT NULL,
  chain_head_seq  INTEGER NOT NULL,
  chain_head_hash TEXT NOT NULL CHECK (length(chain_head_hash) = 64),
  invocation_json TEXT NOT NULL CHECK (json_valid(invocation_json)),
  dispatch        INTEGER NOT NULL DEFAULT 1 CHECK (dispatch >= 1),
  PRIMARY KEY (run_id, dispatch),
  CHECK ((scope_used = 1) = (confirmation_id IS NULL)),
  CHECK (dispatch = 1 OR scope_used = 1),
  FOREIGN KEY (chain_id, chain_head_seq) REFERENCES policy_records (chain_id, seq)
) STRICT;

INSERT INTO dispatch_records (
  rowid, run_id, fingerprint, decided_at, basis_json, confirmation_id, scope_used, chain_id,
  chain_head_seq, chain_head_hash, invocation_json, dispatch
)
SELECT
  kept_rowid, run_id, fingerprint, decided_at, basis_json, confirmation_id, scope_used, chain_id,
  chain_head_seq, chain_head_hash, invocation_json, 1
FROM temp.dispatch_records_kept;
DROP TABLE temp.dispatch_records_kept;

CREATE TEMP TABLE artifacts_kept AS SELECT rowid AS kept_rowid, * FROM artifacts;
DROP TABLE artifacts;

-- One row per admitted artifact. The bytes live in the run directory; the row is what a listing
-- shows after the bytes are gone. A NULL expires_at is a protected artifact.
CREATE TABLE artifacts (
  run_id         TEXT NOT NULL REFERENCES runs (run_id),
  path           TEXT NOT NULL,
  size_bytes     INTEGER NOT NULL CHECK (size_bytes >= 0),
  media_type     TEXT,
  admitted_at    INTEGER NOT NULL,
  expires_at     INTEGER,
  removed_at     INTEGER,
  removal_reason TEXT CHECK (removal_reason IS NULL OR removal_reason IN ('expired', 'person', 'missing',
                   'metadata_only', 'flow_ended')),
  PRIMARY KEY (run_id, path),
  CHECK ((removed_at IS NULL) = (removal_reason IS NULL))
) STRICT;

INSERT INTO artifacts (
  rowid, run_id, path, size_bytes, media_type, admitted_at, expires_at, removed_at, removal_reason
)
SELECT
  kept_rowid, run_id, path, size_bytes, media_type, admitted_at, expires_at, removed_at,
  removal_reason
FROM temp.artifacts_kept;
DROP TABLE temp.artifacts_kept;

CREATE INDEX artifacts_by_expiry ON artifacts (expires_at) WHERE removed_at IS NULL;

----------------------------------------------------------------------------------------------
-- Flows: a flow's run past its boundary, its step instances and step runs, offers and leases.
----------------------------------------------------------------------------------------------

-- A flow's run past its boundary, written by the flow's dispatch commit. The deadline is the
-- boundary's instant plus the flow's timeout_seconds. deadline_stopped_at is when the deadline
-- stop committed, and continued_past_failure is written when the run ends (spec/results/flows.md,
-- the flow's state).
CREATE TABLE flow_runs (
  run_id                 TEXT PRIMARY KEY REFERENCES runs (run_id),
  deadline_boot          TEXT NOT NULL,
  deadline_continuous_ms INTEGER NOT NULL,
  deadline_at            INTEGER NOT NULL,
  deadline_stopped_at    INTEGER,
  continued_past_failure INTEGER CHECK (continued_past_failure IS NULL OR continued_past_failure IN (0, 1))
) STRICT;

-- The revision of each pinned child the flow's boundary captured and checked against its pin.
-- Its steps run these bytes. The pins themselves are in the flow's dispatch record.
CREATE TABLE flow_captures (
  flow_run_id        TEXT NOT NULL REFERENCES flow_runs (run_id),
  command_id         TEXT NOT NULL,
  full_file_revision TEXT NOT NULL,
  PRIMARY KEY (flow_run_id, command_id),
  FOREIGN KEY (command_id, full_file_revision) REFERENCES command_revisions (command_id, full_file_revision)
) STRICT;

-- One row per instance of a step, service or scope the coordinator took up once every step it
-- follows had settled: one per item of the fan-out scope around it, and for a step with for_each
-- its row as a whole and one per item of its own. items_json is the instance's items path,
-- outermost first. An instance still waiting on the steps it follows has no row. began_at is set
-- when the instance first leaves pending, as the protocol reports it, and stays. A park's end
-- stays on the row while a waiting step's opened run is in flight, since a confirmation that
-- ends without dispatching parks the step again within its original lifetime.
CREATE TABLE flow_steps (
  flow_run_id           TEXT NOT NULL REFERENCES flow_runs (run_id),
  step                  TEXT NOT NULL,
  items_json            TEXT NOT NULL CHECK (json_valid(items_json) AND json_type(items_json) = 'array'),
  lane                  TEXT NOT NULL CHECK (lane IN ('pending', 'parked', 'active', 'settled')),
  parked_on             TEXT CHECK (parked_on IS NULL OR parked_on IN ('person', 'next_attempt')),
  parked_at             INTEGER,
  until_boot            TEXT,
  until_continuous_ms   INTEGER,
  until_at              INTEGER,
  active_run_id         TEXT UNIQUE REFERENCES runs (run_id),
  lease_wait_at         INTEGER,
  settled               TEXT CHECK (settled IS NULL OR settled IN ('ran', 'skipped', 'offered', 'handed_off',
                          'refused')),
  reason                TEXT,
  failed                INTEGER CHECK (failed IS NULL OR failed IN (0, 1)),
  duplicate_of_run_id   TEXT REFERENCES runs (run_id),
  duplicate_of_offer_id TEXT REFERENCES offers (offer_id),
  began_at              INTEGER,
  settled_at            INTEGER,
  PRIMARY KEY (flow_run_id, step, items_json),
  CHECK (began_at IS NOT NULL OR lane = 'pending'),
  CHECK ((lane = 'parked') = (parked_on IS NOT NULL)),
  CHECK ((parked_at IS NULL) = (until_at IS NULL)),
  CHECK ((until_at IS NULL) = (until_boot IS NULL) AND (until_at IS NULL) = (until_continuous_ms IS NULL)),
  CHECK (lane <> 'parked' OR until_at IS NOT NULL),
  CHECK ((lane = 'active') = (active_run_id IS NOT NULL)),
  CHECK (lease_wait_at IS NULL OR lane = 'pending'),
  CHECK ((lane = 'settled') = (settled IS NOT NULL)),
  CHECK ((settled IS NULL) = (failed IS NULL) AND (settled IS NULL) = (settled_at IS NULL)),
  CHECK (CASE settled
    WHEN 'skipped' THEN coalesce(reason IN ('condition', 'input_unavailable', 'stopped_by_failure',
      'flow_stopped', 'flow_deadline', 'flow_interrupted', 'wait_expired', 'person_skipped',
      'unattended', 'deduplicated', 'service_not_ready'), 0)
    WHEN 'offered' THEN coalesce(reason IN ('person_offer', 'live_cap', 'daily_cap'), 0)
    WHEN 'refused' THEN coalesce(reason IN ('invalid_binding', 'too_many_items'), 0)
    ELSE reason IS NULL
  END),
  CHECK (CASE settled
    WHEN 'refused' THEN failed = 1
    WHEN 'ran' THEN 1
    ELSE failed IS NOT 1
  END),
  CHECK ((reason IS 'deduplicated') = (duplicate_of_run_id IS NOT NULL OR duplicate_of_offer_id IS NOT NULL)),
  CHECK (duplicate_of_run_id IS NULL OR duplicate_of_offer_id IS NULL)
) STRICT;

CREATE INDEX flow_steps_parked ON flow_steps (until_continuous_ms) WHERE lane = 'parked';

-- An instance holds one run in flight: while active_run_id names one, it can only be cleared,
-- never replaced, and no step run of the instance is recorded (flow_step_runs, below).
CREATE TRIGGER flow_steps_one_run_in_flight
BEFORE UPDATE OF active_run_id ON flow_steps
WHEN OLD.active_run_id IS NOT NULL AND NEW.active_run_id IS NOT OLD.active_run_id
  AND NEW.active_run_id IS NOT NULL
BEGIN
  SELECT RAISE(ABORT, 'the instance holds a run in flight');
END;

-- The parentage of every step run, a detached run included: its flow run, its instance, its
-- attempt (1, then one more per retry) and claim (1, then one more each time the instance is
-- claimed again after its run ended before its boundary without settling it: at a restart, or
-- when a waiting step's confirmation ended), and what stopped it. A detached run keeps its
-- hand-off's key, which deduplication reads. A service's run keeps its readiness value, a
-- payload, from the moment it was ready.
CREATE TABLE flow_step_runs (
  run_id      TEXT PRIMARY KEY REFERENCES runs (run_id),
  flow_run_id TEXT NOT NULL,
  step        TEXT NOT NULL,
  items_json  TEXT NOT NULL,
  attempt     INTEGER NOT NULL CHECK (attempt BETWEEN 1 AND 4),
  claim       INTEGER NOT NULL CHECK (claim >= 1),
  detached    INTEGER NOT NULL CHECK (detached IN (0, 1)),
  dedupe_key  TEXT,
  stopped_by  TEXT CHECK (stopped_by IS NULL OR stopped_by IN ('cancellation', 'timeout', 'readiness_timeout',
                'flow_deadline', 'scope_end', 'flow_stopped', 'restart')),
  ready_at    INTEGER,
  ready_json  TEXT CHECK (ready_json IS NULL OR json_valid(ready_json)),
  UNIQUE (flow_run_id, step, items_json, attempt, claim),
  FOREIGN KEY (flow_run_id, step, items_json) REFERENCES flow_steps (flow_run_id, step, items_json),
  CHECK ((detached = 1) = (dedupe_key IS NOT NULL)),
  CHECK (ready_json IS NULL OR ready_at IS NOT NULL)
) STRICT;

CREATE INDEX flow_step_runs_detached ON flow_step_runs (step, dedupe_key) WHERE detached = 1;

CREATE TRIGGER flow_step_runs_one_run_in_flight
BEFORE INSERT ON flow_step_runs
WHEN EXISTS (
  SELECT 1 FROM flow_steps
  WHERE flow_run_id = NEW.flow_run_id AND step = NEW.step AND items_json = NEW.items_json
    AND active_run_id IS NOT NULL
)
BEGIN
  SELECT RAISE(ABORT, 'the instance holds a run in flight');
END;

-- A poll's attempt records under its one run. An attempt's identity is its number and its
-- claim; dispatch names its dispatch record once its dispatch committed. At most one attempt of a
-- run is in flight.
CREATE TABLE poll_attempts (
  run_id         TEXT NOT NULL REFERENCES flow_step_runs (run_id),
  attempt        INTEGER NOT NULL CHECK (attempt BETWEEN 1 AND 8640),
  claim          INTEGER NOT NULL CHECK (claim >= 1),
  dispatch       INTEGER CHECK (dispatch IS NULL OR dispatch >= 1),
  state          TEXT NOT NULL CHECK (state IN ('queued', 'starting', 'running', 'succeeded', 'failed',
                   'cancelled', 'timed_out', 'interrupted_unknown', 'rejected')),
  rejection_json TEXT CHECK (rejection_json IS NULL OR json_valid(rejection_json)),
  claimed_at     INTEGER NOT NULL,
  started_at     INTEGER,
  ended_at       INTEGER,
  until_held     INTEGER CHECK (until_held IS NULL OR until_held IN (0, 1)),
  PRIMARY KEY (run_id, attempt, claim),
  UNIQUE (run_id, dispatch),
  CHECK ((state = 'rejected') = (rejection_json IS NOT NULL)),
  CHECK (dispatch IS NOT NULL OR state IN ('queued', 'cancelled', 'rejected'))
) STRICT;

CREATE UNIQUE INDEX poll_attempts_in_flight ON poll_attempts (run_id)
  WHERE state IN ('queued', 'starting', 'running');

-- An offer a step made in place of a run, kept after its flow ends. It holds the child and the
-- generation the flow pinned, and the bound inputs with each sensitive one as a commitment. A
-- detached hand-off's offer holds its key. taken_run_id is the run the person's taking requested.
CREATE TABLE offers (
  offer_id              TEXT PRIMARY KEY,
  flow_run_id           TEXT NOT NULL,
  step                  TEXT NOT NULL,
  items_json            TEXT NOT NULL,
  command_id            TEXT NOT NULL,
  generation            INTEGER NOT NULL CHECK (generation >= 1),
  inputs_json           TEXT NOT NULL CHECK (json_valid(inputs_json)),
  dedupe_key            TEXT,
  state                 TEXT NOT NULL CHECK (state IN ('open', 'taken', 'dismissed', 'expired',
                          'child_changed')),
  made_at               INTEGER NOT NULL,
  expires_boot          TEXT NOT NULL,
  expires_continuous_ms INTEGER NOT NULL,
  expires_at            INTEGER NOT NULL CHECK (expires_at > made_at),
  closed_at             INTEGER,
  taken_run_id          TEXT UNIQUE REFERENCES runs (run_id),
  UNIQUE (flow_run_id, step, items_json),
  FOREIGN KEY (flow_run_id, step, items_json) REFERENCES flow_steps (flow_run_id, step, items_json),
  CHECK ((state = 'open') = (closed_at IS NULL)),
  CHECK ((state = 'taken') = (taken_run_id IS NOT NULL))
) STRICT;

CREATE INDEX offers_open ON offers (expires_continuous_ms) WHERE state = 'open';
CREATE INDEX offers_by_key ON offers (step, dedupe_key) WHERE dedupe_key IS NOT NULL;

-- The integer each live scope item holds under each of its lease names. An integer is held by
-- one item at a time under one name, across every flow; the row goes when the item releases it.
CREATE TABLE flow_leases (
  name        TEXT NOT NULL,
  value       INTEGER NOT NULL CHECK (value BETWEEN 0 AND 65535),
  flow_run_id TEXT NOT NULL,
  scope       TEXT NOT NULL,
  items_json  TEXT NOT NULL,
  taken_at    INTEGER NOT NULL,
  PRIMARY KEY (name, value),
  UNIQUE (flow_run_id, scope, items_json, name),
  FOREIGN KEY (flow_run_id, scope, items_json) REFERENCES flow_steps (flow_run_id, step, items_json)
) STRICT;

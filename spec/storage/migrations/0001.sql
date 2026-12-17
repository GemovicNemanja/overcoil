-- Store schema, version 1. Applying this file to an empty database produces a version 1 store.
--
-- Conventions, stated once here and relied on everywhere below:
--   * Every table is STRICT, so a value of the wrong type is an error rather than a coercion.
--   * A column ending in _at holds an instant as INTEGER Unix milliseconds in UTC, which converts
--     to and from the protocol's time string without loss. Due instants use the same unit.
--   * A column ending in _json holds one JSON document in the canonical bytes the format area's
--     serialization rule defines. Its shape is owned by the schema tables.json names for it.
--   * A column holding an identifier keeps the text exactly as the protocol writes it.
--   * A column holding a hash keeps 64 lowercase hexadecimal digits.
--   * A flag is INTEGER 0 or 1.
--   * A payload column is NULL once a retention job removed the payload; the row stays.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 1;

-- Every migration that produced this store, in order. PRAGMA user_version is the authority for
-- the current version; this table is the evidence of how it got there.
CREATE TABLE schema_migrations (
  version         INTEGER PRIMARY KEY CHECK (version >= 1),
  from_version    INTEGER NOT NULL CHECK (from_version >= 0 AND from_version < version),
  product_version TEXT NOT NULL,
  applied_at      INTEGER NOT NULL
) STRICT;

----------------------------------------------------------------------------------------------
-- Policy: the signed chain and the challenges its records consume.
----------------------------------------------------------------------------------------------

-- One row per chain. At most one row has replaced_at NULL: the chain the runtime verifies. A
-- replaced chain is kept as evidence and never verified again.
CREATE TABLE policy_chains (
  chain_id       INTEGER PRIMARY KEY,
  started_at     INTEGER NOT NULL,
  replaced_at    INTEGER,
  replaced_cause TEXT,
  CHECK ((replaced_at IS NULL) = (replaced_cause IS NULL))
) STRICT;

CREATE UNIQUE INDEX policy_chains_current ON policy_chains (replaced_at) WHERE replaced_at IS NULL;

-- The record is stored as the canonical bytes it was signed and hashed over, so record_hash is
-- recomputable from record_json alone and a test needs nothing but this row.
CREATE TABLE policy_records (
  chain_id    INTEGER NOT NULL REFERENCES policy_chains (chain_id),
  seq         INTEGER NOT NULL CHECK (seq >= 1),
  record_hash TEXT NOT NULL CHECK (length(record_hash) = 64),
  record_json TEXT NOT NULL CHECK (json_valid(record_json)),
  kind        TEXT NOT NULL GENERATED ALWAYS AS (json_extract(record_json, '$.payload.kind')) STORED,
  PRIMARY KEY (chain_id, seq)
) STRICT;

CREATE INDEX policy_records_by_kind ON policy_records (chain_id, kind, seq);

-- A challenge is consumed by the transaction that appends the record it authorizes, which is why
-- it lives in the same database as the record.
CREATE TABLE presence_challenges (
  challenge            TEXT PRIMARY KEY,
  decision_fingerprint TEXT NOT NULL CHECK (length(decision_fingerprint) = 64),
  issued_at            INTEGER NOT NULL,
  expires_at           INTEGER NOT NULL CHECK (expires_at > issued_at),
  consumed_by_chain_id INTEGER,
  consumed_by_seq      INTEGER,
  CHECK ((consumed_by_chain_id IS NULL) = (consumed_by_seq IS NULL)),
  FOREIGN KEY (consumed_by_chain_id, consumed_by_seq) REFERENCES policy_records (chain_id, seq)
) STRICT;

----------------------------------------------------------------------------------------------
-- Protocol: principals, enrollments and request deduplication.
----------------------------------------------------------------------------------------------

-- What the chain does not carry about a principal: its key, its claims and when it was created.
-- Whether it is enrolled or revoked is read from the chain, never from this table.
CREATE TABLE principals (
  principal_id      TEXT PRIMARY KEY,
  name              TEXT NOT NULL UNIQUE,
  kind              TEXT NOT NULL CHECK (kind IN ('cli', 'mcp', 'raycast')),
  display_name      TEXT NOT NULL,
  client_version    TEXT NOT NULL,
  claimed_info_json TEXT NOT NULL CHECK (json_valid(claimed_info_json)),
  key               BLOB NOT NULL CHECK (length(key) = 32),
  created_at        INTEGER NOT NULL
) STRICT;

CREATE TABLE enrollments (
  enrollment_id     TEXT PRIMARY KEY,
  principal_id      TEXT NOT NULL UNIQUE REFERENCES principals (principal_id),
  pairing_code      TEXT NOT NULL,
  proposed_json     TEXT NOT NULL CHECK (json_valid(proposed_json)),
  state             TEXT NOT NULL CHECK (state IN ('awaiting_person', 'approved', 'rejected', 'expired')),
  begun_at          INTEGER NOT NULL,
  expires_at        INTEGER NOT NULL CHECK (expires_at > begun_at),
  decided_at        INTEGER,
  CHECK ((state = 'awaiting_person') = (decided_at IS NULL))
) STRICT;

-- One row per submission the runtime recorded. The digest stands in for the parameters, so a
-- replay can be recognized without keeping every payload; the replayed response comes from the
-- record the row points at.
CREATE TABLE request_dedup (
  principal_id      TEXT NOT NULL REFERENCES principals (principal_id),
  request_id        TEXT NOT NULL,
  op                TEXT NOT NULL,
  params_digest     TEXT NOT NULL CHECK (length(params_digest) = 64),
  submitted_at      INTEGER NOT NULL,
  run_id            TEXT REFERENCES runs (run_id),
  verification_id   TEXT REFERENCES verifications (verification_id),
  repair_package_id TEXT REFERENCES repair_packages (repair_package_id),
  result_json       TEXT CHECK (result_json IS NULL OR json_valid(result_json)),
  error_json        TEXT CHECK (error_json IS NULL OR json_valid(error_json)),
  PRIMARY KEY (principal_id, request_id),
  CHECK ((run_id IS NOT NULL) + (verification_id IS NOT NULL) + (repair_package_id IS NOT NULL)
         + (result_json IS NOT NULL) + (error_json IS NOT NULL) = 1)
) STRICT;

CREATE INDEX request_dedup_by_age ON request_dedup (submitted_at);

----------------------------------------------------------------------------------------------
-- Catalogue: the rebuildable cache of what the registered roots hold, and the revisions and
-- tombstones that are not rebuildable.
----------------------------------------------------------------------------------------------

-- One row per file a scan found under a root. Rebuilt from the roots at any time; rebuilding
-- changes no approval, because nothing here is read by a gate except through the source itself.
CREATE TABLE catalogue_entries (
  root_id            TEXT NOT NULL,
  path               TEXT NOT NULL,
  command_id         TEXT,
  name               TEXT,
  catalogue_state    TEXT NOT NULL CHECK (catalogue_state IN ('valid', 'invalid', 'missing',
                       'unavailable', 'unsupported_version', 'identity_conflict')),
  full_file_revision TEXT,
  executable_digest  TEXT,
  schema_digest      TEXT,
  title              TEXT,
  risk               TEXT CHECK (risk IS NULL OR risk IN ('low', 'confirm', 'destructive')),
  tags_json          TEXT NOT NULL CHECK (json_valid(tags_json)),
  diagnostics_json   TEXT NOT NULL CHECK (json_valid(diagnostics_json)),
  file_device        INTEGER,
  file_inode         INTEGER,
  file_size          INTEGER,
  observed_at        INTEGER NOT NULL,
  PRIMARY KEY (root_id, path)
) STRICT;

CREATE INDEX catalogue_entries_by_command ON catalogue_entries (command_id);
CREATE INDEX catalogue_entries_by_name ON catalogue_entries (root_id, name);

-- Every revision Overcoil observed or wrote. The bytes are a payload; the row is evidence of
-- when the revision existed and where it came from.
CREATE TABLE command_revisions (
  command_id         TEXT NOT NULL,
  full_file_revision TEXT NOT NULL,
  origin             TEXT NOT NULL CHECK (origin IN ('managed', 'external')),
  written_by         TEXT REFERENCES principals (principal_id),
  first_observed_at  INTEGER NOT NULL,
  source_bytes       INTEGER NOT NULL CHECK (source_bytes >= 0),
  source             BLOB CHECK (source IS NULL OR length(source) = source_bytes),
  source_expired_at  INTEGER,
  PRIMARY KEY (command_id, full_file_revision),
  CHECK ((source IS NULL) = (source_expired_at IS NOT NULL)),
  CHECK (origin = 'managed' OR written_by IS NULL)
) STRICT;

-- An archive or delete. The prior revision it names is never pruned while the row exists.
CREATE TABLE tombstones (
  command_id         TEXT NOT NULL,
  archived_at        INTEGER NOT NULL,
  root_id            TEXT NOT NULL,
  path               TEXT NOT NULL,
  full_file_revision TEXT NOT NULL,
  archived_by        TEXT REFERENCES principals (principal_id),
  restored_at        INTEGER,
  PRIMARY KEY (command_id, archived_at),
  FOREIGN KEY (command_id, full_file_revision) REFERENCES command_revisions (command_id, full_file_revision)
) STRICT;

-- The person's note on a rejected proposal, for the agent to read. Rejection appends no chain
-- record, so this is the note's only home.
CREATE TABLE review_notes (
  command_id         TEXT NOT NULL,
  full_file_revision TEXT NOT NULL,
  note               TEXT NOT NULL,
  recorded_at        INTEGER NOT NULL,
  PRIMARY KEY (command_id, full_file_revision)
) STRICT;

----------------------------------------------------------------------------------------------
-- Human-owned local configuration that the chain does not carry.
----------------------------------------------------------------------------------------------

-- A single row. Every value is a reduction of a default the plan fixes, so the CHECKs are the
-- rule that retention can only be tightened here.
CREATE TABLE settings (
  id                        INTEGER PRIMARY KEY CHECK (id = 1),
  run_max_age_ms            INTEGER NOT NULL CHECK (run_max_age_ms BETWEEN 1 AND 2592000000),
  run_max_count             INTEGER NOT NULL CHECK (run_max_count BETWEEN 1 AND 10000),
  run_max_output_bytes      INTEGER NOT NULL CHECK (run_max_output_bytes BETWEEN 0 AND 268435456),
  artifact_budget_bytes     INTEGER NOT NULL CHECK (artifact_budget_bytes BETWEEN 0 AND 1073741824),
  artifact_max_age_ms       INTEGER NOT NULL CHECK (artifact_max_age_ms BETWEEN 1 AND 2592000000),
  updated_at                INTEGER NOT NULL
) STRICT;

-- Per-command settings. A NULL retention value means the global one applies; a value must be a
-- reduction of it, which the retention job checks because a CHECK cannot read another table.
CREATE TABLE command_settings (
  command_id           TEXT PRIMARY KEY,
  allow_parallel_runs  INTEGER NOT NULL CHECK (allow_parallel_runs IN (0, 1)),
  metadata_only        INTEGER NOT NULL CHECK (metadata_only IN (0, 1)),
  run_max_age_ms       INTEGER CHECK (run_max_age_ms IS NULL OR run_max_age_ms >= 1),
  run_max_count        INTEGER CHECK (run_max_count IS NULL OR run_max_count >= 1),
  run_max_output_bytes INTEGER CHECK (run_max_output_bytes IS NULL OR run_max_output_bytes >= 0),
  artifact_max_age_ms  INTEGER CHECK (artifact_max_age_ms IS NULL OR artifact_max_age_ms >= 1),
  updated_at           INTEGER NOT NULL
) STRICT;

-- Named workspaces a command's cwd may name. The built-in `home` workspace is never stored.
CREATE TABLE workspaces (
  name       TEXT PRIMARY KEY CHECK (name <> 'home'),
  path       TEXT NOT NULL CHECK (path LIKE '/%'),
  revision   INTEGER NOT NULL CHECK (revision >= 1),
  updated_at INTEGER NOT NULL
) STRICT;

-- Folders a deliverable's absolute path may point into.
CREATE TABLE output_folders (
  path          TEXT PRIMARY KEY CHECK (path LIKE '/%'),
  registered_at INTEGER NOT NULL
) STRICT;

-- A profile's identity and current revision. Its content is in profile_revisions, once per
-- revision, so a run can always name the definition it received.
CREATE TABLE profiles (
  name       TEXT PRIMARY KEY,
  revision   INTEGER NOT NULL CHECK (revision >= 1),
  preset     TEXT,
  deleted_at INTEGER,
  FOREIGN KEY (name, revision) REFERENCES profile_revisions (name, revision)
) STRICT;

CREATE TABLE profile_revisions (
  name            TEXT NOT NULL,
  revision        INTEGER NOT NULL CHECK (revision >= 1),
  definition_json TEXT NOT NULL CHECK (json_valid(definition_json)),
  recorded_at     INTEGER NOT NULL,
  PRIMARY KEY (name, revision)
) STRICT;

-- Slot names only. The value is a keychain item this database never holds.
CREATE TABLE secret_slots (
  slot       TEXT PRIMARY KEY,
  created_at INTEGER NOT NULL,
  rotated_at INTEGER NOT NULL
) STRICT;

----------------------------------------------------------------------------------------------
-- Runs: the request, the decision, the process and what it left behind.
----------------------------------------------------------------------------------------------

-- One row per run, written before any effect and never deleted. Process outcome columns are the
-- engine's observations; the two task columns are the routine's statement, kept apart on purpose.
CREATE TABLE runs (
  run_id                   TEXT PRIMARY KEY,
  command_id               TEXT NOT NULL,
  root_id                  TEXT NOT NULL,
  path                     TEXT NOT NULL,
  name                     TEXT NOT NULL,
  requested_by             TEXT NOT NULL CHECK (requested_by IN ('principal', 'schedule', 'verification')),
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
  result_file              TEXT CHECK (result_file IS NULL OR result_file IN ('valid', 'invalid', 'missing')),
  result_status            TEXT CHECK (result_status IS NULL OR result_status IN ('complete', 'incomplete', 'failed')),
  rejection_json           TEXT CHECK (rejection_json IS NULL OR json_valid(rejection_json)),
  cancel_requested_at      INTEGER,
  cancel_principal_id      TEXT REFERENCES principals (principal_id),
  cancel_before_dispatch   INTEGER CHECK (cancel_before_dispatch IS NULL OR cancel_before_dispatch IN (0, 1)),
  last_output_seq          INTEGER NOT NULL CHECK (last_output_seq >= 0),
  bash_version             TEXT,
  payloads_expired_at      INTEGER,
  CHECK ((requested_by = 'principal') = (principal_id IS NOT NULL)),
  CHECK ((requested_by = 'schedule') = (schedule_id IS NOT NULL)),
  CHECK ((requested_by = 'verification') = (verification_id IS NOT NULL)),
  CHECK ((verification_id IS NULL) = (verification_case IS NULL AND verification_repetition IS NULL)),
  CHECK ((state = 'rejected') = (rejection_json IS NOT NULL)),
  CHECK ((process_id IS NULL) = (process_started_at IS NULL)),
  CHECK ((cancel_requested_at IS NULL) = (cancel_before_dispatch IS NULL))
) STRICT;

CREATE INDEX runs_by_state ON runs (state);
CREATE INDEX runs_by_command ON runs (command_id, requested_at);
CREATE INDEX runs_by_principal ON runs (principal_id, requested_at);
CREATE INDEX runs_by_end ON runs (ended_at);

-- The confirmation a run waits for. Its members are the policy area's; only the run may hold one.
CREATE TABLE confirmations (
  confirmation_id TEXT PRIMARY KEY,
  run_id          TEXT NOT NULL UNIQUE REFERENCES runs (run_id),
  fingerprint     TEXT NOT NULL CHECK (length(fingerprint) = 64),
  policy          TEXT NOT NULL CHECK (policy IN ('confirm', 'confirm_target')),
  target_json     TEXT NOT NULL CHECK (json_valid(target_json)),
  created_at      INTEGER NOT NULL,
  expires_at      INTEGER NOT NULL CHECK (expires_at > created_at),
  state           TEXT NOT NULL CHECK (state IN ('pending', 'used', 'declined', 'expired', 'invalidated'))
) STRICT;

-- What the dispatch transaction committed: the policy area's dispatch record, plus the prepared
-- invocation the decision was made on, which holds names and commitments and never a value.
CREATE TABLE dispatch_records (
  run_id          TEXT PRIMARY KEY REFERENCES runs (run_id),
  fingerprint     TEXT NOT NULL CHECK (length(fingerprint) = 64),
  decided_at      INTEGER NOT NULL,
  basis_json      TEXT NOT NULL CHECK (json_valid(basis_json)),
  confirmation_id TEXT REFERENCES confirmations (confirmation_id),
  scope_used      INTEGER NOT NULL CHECK (scope_used IN (0, 1)),
  chain_id        INTEGER NOT NULL,
  chain_head_seq  INTEGER NOT NULL,
  chain_head_hash TEXT NOT NULL CHECK (length(chain_head_hash) = 64),
  invocation_json TEXT NOT NULL CHECK (json_valid(invocation_json)),
  CHECK ((scope_used = 1) = (confirmation_id IS NULL)),
  FOREIGN KEY (chain_id, chain_head_seq) REFERENCES policy_records (chain_id, seq)
) STRICT;

-- Captured output after redaction. A payload: retention deletes rows, and runs.last_output_seq
-- still says how many there were.
CREATE TABLE output_chunks (
  run_id      TEXT NOT NULL REFERENCES runs (run_id),
  seq         INTEGER NOT NULL CHECK (seq >= 1),
  stream      TEXT NOT NULL CHECK (stream IN ('stdout', 'stderr')),
  kind        TEXT NOT NULL CHECK (kind IN ('data', 'gap')),
  offset      INTEGER NOT NULL CHECK (offset >= 0),
  length      INTEGER NOT NULL CHECK (length >= 1),
  data        BLOB,
  redacted    INTEGER,
  captured_at INTEGER NOT NULL,
  PRIMARY KEY (run_id, seq),
  CHECK ((kind = 'data') = (data IS NOT NULL AND redacted IN (0, 1))),
  CHECK (kind = 'gap' OR length(data) = length)
) STRICT;

-- The normalized result document, a payload. The diagnostics are metadata and stay.
CREATE TABLE run_results (
  run_id            TEXT PRIMARY KEY REFERENCES runs (run_id),
  result_json       TEXT CHECK (result_json IS NULL OR json_valid(result_json)),
  diagnostics_json  TEXT NOT NULL CHECK (json_valid(diagnostics_json)),
  read_at           INTEGER NOT NULL,
  result_expired_at INTEGER,
  CHECK ((result_json IS NULL) = (result_expired_at IS NOT NULL))
) STRICT;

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
  removal_reason TEXT CHECK (removal_reason IS NULL OR removal_reason IN ('expired', 'person', 'missing', 'metadata_only')),
  PRIMARY KEY (run_id, path),
  CHECK ((removed_at IS NULL) = (removal_reason IS NULL))
) STRICT;

CREATE INDEX artifacts_by_expiry ON artifacts (expires_at) WHERE removed_at IS NULL;

CREATE TABLE verifications (
  verification_id    TEXT PRIMARY KEY,
  command_id         TEXT NOT NULL,
  principal_id       TEXT NOT NULL REFERENCES principals (principal_id),
  request_id         TEXT NOT NULL,
  state              TEXT NOT NULL CHECK (state IN ('in_progress', 'passed', 'failed', 'incomplete', 'rejected')),
  started_at         INTEGER NOT NULL,
  completed_at       INTEGER,
  full_file_revision TEXT NOT NULL,
  executable_digest  TEXT NOT NULL,
  examples_revision  TEXT NOT NULL,
  record_json        TEXT CHECK (record_json IS NULL OR json_valid(record_json)),
  rejection_json     TEXT CHECK (rejection_json IS NULL OR json_valid(rejection_json)),
  CHECK ((state = 'rejected') = (rejection_json IS NOT NULL)),
  CHECK ((state IN ('passed', 'failed', 'incomplete')) = (record_json IS NOT NULL)),
  CHECK ((state = 'in_progress') = (completed_at IS NULL))
) STRICT;

CREATE INDEX verifications_by_command ON verifications (command_id, executable_digest, examples_revision);

CREATE TABLE repair_packages (
  repair_package_id  TEXT PRIMARY KEY,
  run_id             TEXT REFERENCES runs (run_id),
  command_id         TEXT NOT NULL,
  full_file_revision TEXT NOT NULL,
  principal_id       TEXT NOT NULL REFERENCES principals (principal_id),
  request_id         TEXT NOT NULL,
  created_at         INTEGER NOT NULL,
  shared_json        TEXT NOT NULL CHECK (json_valid(shared_json)),
  package_json       TEXT CHECK (package_json IS NULL OR json_valid(package_json)),
  package_expired_at INTEGER,
  CHECK ((package_json IS NULL) = (package_expired_at IS NOT NULL))
) STRICT;

----------------------------------------------------------------------------------------------
-- Scheduling: schedules, their cursors, and every occurrence accounted for.
----------------------------------------------------------------------------------------------

-- The schedule object is the scheduling area's. The cursor is this area's: every due instant of
-- the current revision at or before it is settled or was never eligible. It only moves forward,
-- moves in the same transaction as the settlement it covers, and no retention job touches it.
CREATE TABLE schedules (
  schedule_id     TEXT PRIMARY KEY,
  command_id      TEXT NOT NULL,
  revision        INTEGER NOT NULL CHECK (revision >= 1),
  definition_json TEXT NOT NULL CHECK (json_valid(definition_json)),
  state           TEXT NOT NULL,
  pause_reason    TEXT,
  proposed_by     TEXT REFERENCES principals (principal_id),
  active_from_at  INTEGER NOT NULL,
  cursor_due_at   INTEGER NOT NULL,
  created_at      INTEGER NOT NULL,
  updated_at      INTEGER NOT NULL
) STRICT;

CREATE INDEX schedules_by_command ON schedules (command_id);

-- The occurrence identity is the primary key, which is what makes a duplicate claim an error.
CREATE TABLE occurrences (
  schedule_id TEXT NOT NULL REFERENCES schedules (schedule_id),
  revision    INTEGER NOT NULL,
  due_at      INTEGER NOT NULL,
  outcome     TEXT NOT NULL CHECK (outcome IN ('queued', 'dispatched', 'blocked')),
  reason      TEXT,
  run_id      TEXT UNIQUE REFERENCES runs (run_id),
  claimed_at  INTEGER NOT NULL,
  PRIMARY KEY (schedule_id, revision, due_at),
  CHECK ((outcome = 'blocked') = (reason IS NOT NULL))
) STRICT;

-- Missed or paused ranges, one row per group, so a long absence is one record and not a backlog.
CREATE TABLE skipped_occurrences (
  schedule_id  TEXT NOT NULL REFERENCES schedules (schedule_id),
  revision     INTEGER NOT NULL,
  first_due_at INTEGER NOT NULL,
  last_due_at  INTEGER NOT NULL CHECK (last_due_at >= first_due_at),
  count        INTEGER NOT NULL CHECK (count >= 1),
  reason       TEXT NOT NULL,
  cause        TEXT,
  recorded_at  INTEGER NOT NULL,
  PRIMARY KEY (schedule_id, revision, first_due_at)
) STRICT;

----------------------------------------------------------------------------------------------
-- Integrations: the Raycast export manifest.
----------------------------------------------------------------------------------------------

CREATE TABLE raycast_exports (
  path              TEXT PRIMARY KEY CHECK (path LIKE '/%'),
  command_id        TEXT NOT NULL,
  target            TEXT NOT NULL,
  schema_digest     TEXT NOT NULL,
  metadata_revision TEXT NOT NULL,
  generated_hash    TEXT NOT NULL CHECK (length(generated_hash) = 64),
  generated_at      INTEGER NOT NULL
) STRICT;

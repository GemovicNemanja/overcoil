-- Store schema, version 28. Only signed records can authorize result links.
-- Keep legacy paths and timestamps for inspection without exposing the former lookup.
-- Rebuild the two closed sets without interpreting stored requests or settings.
PRAGMA application_id = 1331053906;

ALTER TABLE output_folders RENAME TO legacy_output_folders;

CREATE TABLE setting_lines_next (
  key           TEXT NOT NULL CHECK (length(key) BETWEEN 1 AND 128),
  scope_kind    TEXT NOT NULL
    CHECK (scope_kind IN ('global', 'command', 'folder', 'client', 'schedule', 'output_folder')),
  scope_name    TEXT NOT NULL CHECK (length(scope_name) <= 256),
  line_json     TEXT CHECK (line_json IS NULL OR json_valid(line_json)),
  state         TEXT CHECK (state IN ('pending', 'approved', 'declined', 'superseded')),
  page_id       TEXT CHECK (page_id IS NULL OR page_id GLOB 'set_[0-9a-hjkmnp-tv-z]*'),
  asked_json    TEXT CHECK (asked_json IS NULL OR json_valid(asked_json)),
  in_force_json TEXT CHECK (in_force_json IS NULL OR json_valid(in_force_json)),
  read_number   INTEGER CHECK (read_number IS NULL OR read_number >= 1),
  read_at       INTEGER,
  decided_at    INTEGER,
  note          TEXT CHECK (note IS NULL OR length(CAST(note AS BLOB)) BETWEEN 1 AND 16384),
  PRIMARY KEY (key, scope_kind, scope_name),
  CHECK ((scope_kind = 'global') = (scope_name = '')),
  CHECK ((state IS NULL) = (page_id IS NULL)),
  CHECK ((state IS NULL) = (asked_json IS NULL)),
  CHECK ((state IS NULL) = (in_force_json IS NULL)),
  CHECK ((state IS NULL) = (read_number IS NULL)),
  CHECK ((state IS NULL) = (read_at IS NULL)),
  CHECK ((state IN ('approved', 'declined')) = (decided_at IS NOT NULL)),
  CHECK (note IS NULL OR state = 'declined')
) STRICT;

INSERT INTO setting_lines_next
SELECT key, scope_kind, scope_name, line_json, state, page_id, asked_json, in_force_json,
       read_number, read_at, decided_at, note
FROM setting_lines;

DROP TABLE setting_lines;
ALTER TABLE setting_lines_next RENAME TO setting_lines;

CREATE INDEX setting_lines_pending ON setting_lines (page_id) WHERE state = 'pending';

CREATE TABLE client_requests_next (
  request_id    TEXT PRIMARY KEY,
  principal_id  TEXT NOT NULL REFERENCES principals (principal_id),
  kind          TEXT NOT NULL
    CHECK (kind IN ('profile_save', 'profile_delete', 'grant_capability', 'artifact', 'state_reset',
                    'register_root', 'register_output_folder', 'retention', 'secret_import',
                    'secret_add')),
  decision_json TEXT NOT NULL CHECK (json_valid(decision_json)),
  state         TEXT NOT NULL CHECK (state IN ('pending', 'decided', 'declined', 'expired')),
  created_at    INTEGER NOT NULL,
  expires_at    INTEGER NOT NULL CHECK (expires_at > created_at),
  ended_at      INTEGER,
  note          TEXT CHECK (note IS NULL OR state = 'declined'),
  failures_json TEXT CHECK (failures_json IS NULL
                            OR (kind = 'secret_import' AND state = 'decided'
                                AND json_valid(failures_json))),
  CHECK ((state = 'pending') = (ended_at IS NULL))
) STRICT;

INSERT INTO client_requests_next
  (request_id, principal_id, kind, decision_json, state, created_at, expires_at, ended_at, note, failures_json)
SELECT request_id, principal_id, kind, decision_json, state, created_at, expires_at, ended_at, note, failures_json
FROM client_requests;

DROP TABLE client_requests;
ALTER TABLE client_requests_next RENAME TO client_requests;

CREATE INDEX client_requests_pending ON client_requests (state, created_at, request_id);
CREATE INDEX client_requests_by_principal ON client_requests (principal_id, state);

PRAGMA user_version = 28;

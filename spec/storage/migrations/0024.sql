-- Store schema, version 24: the step from version 23. A client may ask the person to import
-- saved secrets from a file (secret_import) or to save a value typed into the command line
-- (secret_add) (spec/policy/decisions.md, requests). An import's request holds the file's path,
-- the keys and the slots, and a typed value's request holds its slot; neither holds a value,
-- which only the runtime's memory keeps for a typed one. Once an import is decided,
-- failures_json names each entry that gave no value, by index, slot and reason.
-- client_requests' kind check names the two kinds, so the table is made again with the wider
-- check and the new column, every row copied as it was with no failures; the indexes are made
-- again under their names.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 24;

CREATE TABLE client_requests_next (
  request_id    TEXT PRIMARY KEY,
  principal_id  TEXT NOT NULL REFERENCES principals (principal_id),
  kind          TEXT NOT NULL
    CHECK (kind IN ('profile_save', 'profile_delete', 'grant_capability', 'artifact', 'state_reset',
                    'register_root', 'retention', 'secret_import', 'secret_add')),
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
  (request_id, principal_id, kind, decision_json, state, created_at, expires_at, ended_at, note)
SELECT request_id, principal_id, kind, decision_json, state, created_at, expires_at, ended_at, note
FROM client_requests;

DROP TABLE client_requests;
ALTER TABLE client_requests_next RENAME TO client_requests;

CREATE INDEX client_requests_pending ON client_requests (state, created_at, request_id);
CREATE INDEX client_requests_by_principal ON client_requests (principal_id, state);

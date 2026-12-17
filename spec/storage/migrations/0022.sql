-- Store schema, version 22: the step from version 21. A client may ask for two more decisions:
-- registering a command folder (register_root) and reducing retention (retention)
-- (spec/policy/decisions.md, requests). client_requests' kind check names them, so the table is
-- made again with the wider check and every row copied as it was; the indexes are made again
-- under their names.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 22;

CREATE TABLE client_requests_next (
  request_id    TEXT PRIMARY KEY,
  principal_id  TEXT NOT NULL REFERENCES principals (principal_id),
  kind          TEXT NOT NULL
    CHECK (kind IN ('profile_save', 'profile_delete', 'grant_capability', 'artifact', 'state_reset',
                    'register_root', 'retention')),
  decision_json TEXT NOT NULL CHECK (json_valid(decision_json)),
  state         TEXT NOT NULL CHECK (state IN ('pending', 'decided', 'declined', 'expired')),
  created_at    INTEGER NOT NULL,
  expires_at    INTEGER NOT NULL CHECK (expires_at > created_at),
  ended_at      INTEGER,
  note          TEXT CHECK (note IS NULL OR state = 'declined'),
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

-- Store schema, version 18: the step from version 17. It keeps the clients' requests for a
-- decision only the person makes (spec/protocol/operations.md, request.create;
-- spec/policy/decisions.md, requests).
--
-- client_requests holds one row per request. decision_json is the decision the request holds,
-- in the canonical bytes of the form the operation that answers its kind takes it, without
-- presence; two pending requests of one principal never hold the same kind and decision, which
-- the runtime keeps by answering the second with the first. A request is pending until the
-- person decides or declines it, it expires, or its requester is revoked: ended_at is null
-- exactly while it is pending, and note is the person's note on a declined one. A request
-- expires at expires_at, 7 days after created_at, and the runtime settles it then as expired,
-- with ended_at its expires_at. A row is never deleted: like an enrollment, it is the record of
-- what a client asked for.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 18;

CREATE TABLE client_requests (
  request_id    TEXT PRIMARY KEY,
  principal_id  TEXT NOT NULL REFERENCES principals (principal_id),
  kind          TEXT NOT NULL
    CHECK (kind IN ('profile_save', 'profile_delete', 'grant_capability', 'artifact', 'state_reset')),
  decision_json TEXT NOT NULL CHECK (json_valid(decision_json)),
  state         TEXT NOT NULL CHECK (state IN ('pending', 'decided', 'declined', 'expired')),
  created_at    INTEGER NOT NULL,
  expires_at    INTEGER NOT NULL CHECK (expires_at > created_at),
  ended_at      INTEGER,
  note          TEXT CHECK (note IS NULL OR state = 'declined'),
  CHECK ((state = 'pending') = (ended_at IS NULL))
) STRICT;

CREATE INDEX client_requests_pending ON client_requests (state, created_at, request_id);
CREATE INDEX client_requests_by_principal ON client_requests (principal_id, state);

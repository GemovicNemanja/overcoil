-- Store schema, version 23: the step from version 22. It admits the Stream Deck plugin as a kind
-- of client and keeps the commands its keys name (spec/export/stream-deck.md).
--
-- principals.kind gains stream_deck. SQLite cannot widen a CHECK in place, so principals is
-- rebuilt under its own name, as step 4 did: its rows are set aside, the table is dropped and
-- created again with its index, and the rows are put back, with the foreign key check of the
-- tables that reference principals deferred to the commit. Every row keeps every value.
--
-- key_records holds one row per command ID a Stream Deck key has named, with the principal that
-- first recorded it and when (key.record, spec/protocol/operations.md). The runtime records an ID
-- without looking it up, a second record of the same ID changes nothing, and nothing removes a
-- row: condition 4 of the no-approval rule reads every one (spec/policy/approval.md), so a row
-- only ever makes a command need approval.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 23;
PRAGMA defer_foreign_keys = ON;

CREATE TEMP TABLE principals_kept AS SELECT * FROM principals;
DROP TABLE principals;

-- What the chain does not carry about a principal: its key, its claims and when it was created.
-- Whether it is enrolled or revoked is read from the chain, never from this table.
CREATE TABLE principals (
  principal_id      TEXT PRIMARY KEY,
  name              TEXT NOT NULL,
  kind              TEXT NOT NULL CHECK (kind IN ('cli', 'mcp', 'raycast', 'stream_deck', 'app')),
  display_name      TEXT NOT NULL,
  client_version    TEXT NOT NULL,
  claimed_info_json TEXT NOT NULL CHECK (json_valid(claimed_info_json)),
  key               BLOB NOT NULL CHECK (length(key) = 32),
  created_at        INTEGER NOT NULL
) STRICT;

CREATE INDEX principals_by_name ON principals (name);

INSERT INTO principals (
  principal_id, name, kind, display_name, client_version, claimed_info_json, key, created_at
)
SELECT
  principal_id, name, kind, display_name, client_version, claimed_info_json, key, created_at
FROM temp.principals_kept;
DROP TABLE temp.principals_kept;

CREATE TABLE key_records (
  command_id   TEXT PRIMARY KEY,
  principal_id TEXT NOT NULL REFERENCES principals (principal_id),
  recorded_at  INTEGER NOT NULL
) STRICT;

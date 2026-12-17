-- Store schema, version 4: the step from version 3. It makes a principal's name reusable and
-- keeps the note a person leaves when rejecting an enrollment.
--
-- A principal's name is unique only among enrolled and pending principals
-- (spec/protocol/principals.md), and whether a principal is enrolled, pending or revoked is read
-- from the chain and the enrollments table, never from this one. A principal whose enrollment was rejected, expired or revoked keeps its row and its name as
-- history, and a new enrollment may take the name again, so principals.name loses its UNIQUE
-- constraint and keeps an index instead; the runtime checks the name against the enrolled and
-- pending principals inside the transaction that begins an enrollment.
--
-- SQLite cannot drop a constraint in place, so principals is rebuilt under its own name, as step 3
-- did: its rows are set aside, the table is dropped and created again, and the rows are put back,
-- with the foreign key check of the tables that reference principals deferred to the commit.
-- Every row keeps every value.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 4;
PRAGMA defer_foreign_keys = ON;

CREATE TEMP TABLE principals_kept AS SELECT * FROM principals;
DROP TABLE principals;

-- What the chain does not carry about a principal: its key, its claims and when it was created.
-- Whether it is enrolled or revoked is read from the chain, never from this table.
CREATE TABLE principals (
  principal_id      TEXT PRIMARY KEY,
  name              TEXT NOT NULL,
  kind              TEXT NOT NULL CHECK (kind IN ('cli', 'mcp', 'raycast', 'app')),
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

-- The person's note on a rejected enrollment, which client.enroll.status returns to the client.
-- Only a rejected request carries one.
ALTER TABLE enrollments ADD COLUMN note TEXT CHECK (note IS NULL OR state = 'rejected');

-- Store schema, version 3: the step from version 2. The app principal has a principals row, kind
-- 'app', so the runs it requests and their request IDs can name it like any principal's. The app
-- is identified by its code signature on the approval endpoint; its row's key is never proven.
--
-- SQLite cannot change a CHECK constraint in place, so principals is rebuilt under its own name:
-- its rows are set aside, the table is dropped and created again with the new constraint, and
-- the rows are put back. Eight tables reference principals, and the writer enforces foreign keys
-- inside the migration transaction, so the check is deferred to the commit: the drop leaves their
-- rows without a parent, putting the rows back gives each one its parent again, and a row that
-- did not come back fails the commit. Every row keeps every value.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 3;
PRAGMA defer_foreign_keys = ON;

CREATE TEMP TABLE principals_kept AS SELECT * FROM principals;
DROP TABLE principals;

-- What the chain does not carry about a principal: its key, its claims and when it was created.
-- Whether it is enrolled or revoked is read from the chain, never from this table.
CREATE TABLE principals (
  principal_id      TEXT PRIMARY KEY,
  name              TEXT NOT NULL UNIQUE,
  kind              TEXT NOT NULL CHECK (kind IN ('cli', 'mcp', 'raycast', 'app')),
  display_name      TEXT NOT NULL,
  client_version    TEXT NOT NULL,
  claimed_info_json TEXT NOT NULL CHECK (json_valid(claimed_info_json)),
  key               BLOB NOT NULL CHECK (length(key) = 32),
  created_at        INTEGER NOT NULL
) STRICT;

INSERT INTO principals (
  principal_id, name, kind, display_name, client_version, claimed_info_json, key, created_at
)
SELECT
  principal_id, name, kind, display_name, client_version, claimed_info_json, key, created_at
FROM temp.principals_kept;
DROP TABLE temp.principals_kept;

-- Store schema, version 2: the step from version 1. A revision a managed write gave its
-- generated ID to (proposal.adopt) is recorded with origin 'adoption', written by its principal.
--
-- SQLite cannot change a CHECK constraint in place, so command_revisions is rebuilt: the new
-- table is filled from the old one, the old one is dropped and the new one takes its name. The
-- writer enforces foreign keys and a pragma cannot turn that off inside the migration
-- transaction, so the tombstones that name a revision are set aside while the old table is
-- dropped and put back once the new one holds every revision they name. Every row keeps every
-- value.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 2;

CREATE TABLE command_revisions_next (
  command_id         TEXT NOT NULL,
  full_file_revision TEXT NOT NULL,
  origin             TEXT NOT NULL CHECK (origin IN ('managed', 'adoption', 'external')),
  written_by         TEXT REFERENCES principals (principal_id),
  first_observed_at  INTEGER NOT NULL,
  source_bytes       INTEGER NOT NULL CHECK (source_bytes >= 0),
  source             BLOB CHECK (source IS NULL OR length(source) = source_bytes),
  source_expired_at  INTEGER,
  PRIMARY KEY (command_id, full_file_revision),
  CHECK ((source IS NULL) = (source_expired_at IS NOT NULL)),
  CHECK (origin IN ('managed', 'adoption') OR written_by IS NULL)
) STRICT;

INSERT INTO command_revisions_next (
  command_id, full_file_revision, origin, written_by, first_observed_at, source_bytes, source,
  source_expired_at
)
SELECT
  command_id, full_file_revision, origin, written_by, first_observed_at, source_bytes, source,
  source_expired_at
FROM command_revisions;

CREATE TEMP TABLE tombstones_kept AS SELECT * FROM tombstones;
DELETE FROM tombstones;
DROP TABLE command_revisions;
ALTER TABLE command_revisions_next RENAME TO command_revisions;
INSERT INTO tombstones SELECT * FROM temp.tombstones_kept;
DROP TABLE temp.tombstones_kept;

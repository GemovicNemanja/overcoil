-- Version 29: the version a schedule runs on without approval. ../migrations.md, independent
-- schedules, states what the column says, and ../schema.md where it stands among the facts.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 29;

-- The executable digest of the file version the schedule last qualified to run without
-- approval. Null for a schedule that rests on an approval, one on hold, and every schedule stored
-- before this version, none of which ran without approval. It grants nothing: only the store's
-- own reading that a schedule kept qualifying, unchanged, lets it keep its cursor.
ALTER TABLE schedules ADD COLUMN eligible_digest TEXT
  CHECK (eligible_digest IS NULL OR length(eligible_digest) = 64);

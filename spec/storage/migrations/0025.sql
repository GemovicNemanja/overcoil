-- Store schema, version 25: the step from version 24. It records with each run the title its
-- command's file declared at the revision the run names, so a run keeps the title it was requested
-- under after the file changes or leaves the catalogue (spec/protocol/operations.md, command
-- summaries).
--
-- runs.title is written when the run's row is inserted, and null where the catalogue knew no
-- title for that revision. A run recorded before this version takes the title of a catalogue
-- entry that still holds the run's command at the run's revision, whose title is that
-- revision's; every other run recorded before this version is null, since no SQL here reads a
-- title from a revision's bytes.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 25;

ALTER TABLE runs ADD COLUMN title TEXT CHECK (title IS NULL OR length(title) > 0);

UPDATE runs SET title = (
  SELECT entry.title FROM catalogue_entries AS entry
  WHERE entry.command_id = runs.command_id
    AND entry.full_file_revision = runs.full_file_revision
    AND entry.title IS NOT NULL
  ORDER BY entry.root_id, entry.path
  LIMIT 1
);

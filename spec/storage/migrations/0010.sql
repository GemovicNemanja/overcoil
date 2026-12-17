-- Store schema, version 10: the step from version 9. It keeps the running cap the person sets in
-- the app (spec/policy/decisions.md, decision.running_limit).
--
-- settings.running_limit is how many runs run at once, from 1 to 8, and null while the person has
-- set none, so the runtime runs at the default ARCHITECTURE.md section 5.6 fixes. Unlike the retention
-- columns beside it, a value may be above that default. The CHECK refuses a value past the range
-- the person may choose; one a write that ignores the CHECK leaves fails the integrity check at
-- opening, and the read takes one written after opening as none (spec/storage/transactions.md,
-- running limit). A row written before this version keeps every value, with no running cap.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 10;

ALTER TABLE settings ADD COLUMN running_limit INTEGER
  CHECK (running_limit IS NULL OR running_limit BETWEEN 1 AND 8);

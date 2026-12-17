-- Store schema, version 9: the step from version 8. It records when the person answered a run's
-- confirmation (spec/protocol/operations.md, run.status).
--
-- confirmations.answered_at is the runtime's clock when the confirm or the decline transaction
-- committed the person's answer, a failed target challenge included, and null while nobody has
-- answered, for a confirmation that ended without an answer, and for every answer recorded before
-- this version.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 9;

ALTER TABLE confirmations ADD COLUMN answered_at INTEGER;

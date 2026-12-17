-- Store schema, version 8: the step from version 7. It records the exit codes a run's command
-- accepts as its process succeeding (spec/protocol/operations.md, run.status).
--
-- runs.accepted_exit_codes_json is the ascending array of those codes, written when the process
-- starts, and null for a run whose process never started, including every run recorded before
-- this version.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 8;

ALTER TABLE runs ADD COLUMN accepted_exit_codes_json TEXT
  CHECK (accepted_exit_codes_json IS NULL OR json_valid(accepted_exit_codes_json));

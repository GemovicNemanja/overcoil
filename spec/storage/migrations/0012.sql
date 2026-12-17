-- Store schema, version 12: the step from version 11. It records, when a run is requested, whether
-- it is a flow's own run (spec/protocol/operations.md, where a run came from), so what run.status
-- reports of a run before its boundary rests on the run and never on the file that holds its
-- command now.
--
-- runs.flow is 1 for a flow's own run and 0 for every other run. No runtime before this version
-- requests a flow's run, and a flow's run that passed its boundary has a flow_runs row, so the
-- runs that row names are marked; every other run recorded before this version is 0.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 12;

ALTER TABLE runs ADD COLUMN flow INTEGER NOT NULL DEFAULT 0 CHECK (flow IN (0, 1));

UPDATE runs SET flow = 1 WHERE run_id IN (SELECT run_id FROM flow_runs);

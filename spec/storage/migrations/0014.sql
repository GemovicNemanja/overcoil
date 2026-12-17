-- Store schema, version 14: the step from version 13. It records whether the engine accepted a
-- run's outputs, and keeps what a step run reported for its flow apart from the run's payloads
-- (spec/results/result-file.md, outputs; spec/results/flows.md, bindings).
--
-- runs.outputs_accepted is 1 or 0 for a run of a command that declares outputs once its result
-- was read, and for a flow's run that declares outputs once it ended: whether they were accepted,
-- or for a flow whether every one is available. It is null for every other run, including every
-- run recorded before this version.
--
-- flow_step_runs.outputs_json and deliverables_json are the accepted outputs and the deliverables
-- a step run that isn't detached reported, written by its finish whatever its command's retention,
-- metadata only included, and set null by the commit that ends its flow. A step run recorded before
-- this version holds null in both, as does one whose result was never read.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 14;

ALTER TABLE runs ADD COLUMN outputs_accepted INTEGER
  CHECK (outputs_accepted IS NULL OR outputs_accepted IN (0, 1));

ALTER TABLE flow_step_runs ADD COLUMN outputs_json TEXT
  CHECK (outputs_json IS NULL OR json_valid(outputs_json));

ALTER TABLE flow_step_runs ADD COLUMN deliverables_json TEXT
  CHECK (deliverables_json IS NULL OR json_valid(deliverables_json));

-- Store schema, version 7: the step from version 6. It records which verifications are
-- proposal verifications (spec/policy/decisions.md, decision.verify_proposal).
--
-- verifications.proposal is 1 for a verification the person requested in the app for content no
-- admission covers, whose case runs rest on that decision instead of an admission, and 0 for
-- every other verification, including each one recorded before this version.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 7;

ALTER TABLE verifications ADD COLUMN proposal INTEGER NOT NULL DEFAULT 0
  CHECK (proposal IN (0, 1));

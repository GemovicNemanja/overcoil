---
overcoil: 1
name: codex-triage-failures
title: Triage test failures
risk: confirm
cwd: /tmp
profiles: [codex]
timeout_seconds: 1200
params:
  - name: report
    type: path
    kind: file
---

# Triage test failures

Asks Codex to triage the failures in a test report, as JSON, without changing any file.

## Run

```bash
set -euo pipefail
codex exec \
  --json \
  --sandbox read-only \
  -c approval_policy=never \
  --ignore-user-config \
  --skip-git-repo-check \
  --ephemeral \
  --cd "$PWD" \
  --output-last-message "$OC_ARTIFACT_DIR/triage.json" \
  > "$OC_ARTIFACT_DIR/agent-events.jsonl" <<PROMPT
Read the test report at $OC_REPORT and reply with only this JSON:
{"failures": [{"test": "...", "cause": "...", "suggested_fix": "..."}]}
PROMPT
```

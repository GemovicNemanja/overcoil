---
overcoil: 1
id: "d1e0f9a8-b7c6-4d5e-9f4a-3b2c1d0e9f8a"
name: log-findings
title: Find new log errors
risk: confirm
cwd: /tmp
profiles: [claude-code]
timeout_seconds: 3600
params:
  - name: logs_dir
    type: path
    kind: directory
---

# Find new log errors

Asks Claude Code for new errors as JSON and keeps the answer as an artifact.

## Run

```bash
set -euo pipefail
cd "$OC_LOGS_DIR"
claude -p --output-format json <<'PROMPT' > "$OC_ARTIFACT_DIR/findings.json"
List new errors in these log files as JSON.
PROMPT
```

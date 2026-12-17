---
overcoil: 1
name: claude-log-errors
title: New log errors
risk: confirm
cwd: /tmp
profiles: [claude-code]
timeout_seconds: 1800
params:
  - name: logs_dir
    type: path
    kind: directory
---

# New log errors

Asks Claude Code for the new errors in a folder of logs, as JSON.

## Run

```bash
set -euo pipefail
cd "$OC_LOGS_DIR"
claude --print \
  --output-format json \
  --permission-mode plan \
  --permission-prompts none \
  --setting-sources '' \
  --strict-mcp-config \
  --max-budget-usd 1 \
  --no-session-persistence \
  > "$OC_ARTIFACT_DIR/errors.json" <<'PROMPT'
Read the log files in the current folder and reply with only this JSON:
{"new_errors": [{"file": "...", "line": 0, "message": "..."}]}
PROMPT
```

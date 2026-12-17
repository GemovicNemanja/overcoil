---
overcoil: 1
name: claude-meeting-notes
title: Summarize notes
risk: confirm
cwd: /tmp
profiles: [claude-code]
timeout_seconds: 1200
params:
  - name: notes_dir
    type: path
    kind: directory
---

# Summarize notes

Asks Claude Code to summarize a folder of Markdown notes, as JSON.

## Run

```bash
set -euo pipefail
cd "$OC_NOTES_DIR"
claude --print \
  --output-format json \
  --permission-mode plan \
  --permission-prompts none \
  --setting-sources '' \
  --strict-mcp-config \
  --max-budget-usd 1 \
  --no-session-persistence \
  > "$OC_ARTIFACT_DIR/summary.json" <<'PROMPT'
Read the Markdown notes in the current folder and reply with only this JSON:
{"summary": "...", "action_items": ["..."]}
PROMPT
```

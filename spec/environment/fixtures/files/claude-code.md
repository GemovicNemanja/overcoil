---
overcoil: 1
id: "3f2a1b0c-9d8e-4f7a-8b6c-5d4e3f2a1b0c"
name: summarize-notes
title: Summarize notes
risk: confirm
cwd: /tmp
profiles: [claude-code]
timeout_seconds: 3600
---

# Summarize notes

Asks Claude Code for a summary as JSON and keeps the answer as an artifact.

## Run

```bash
set -euo pipefail
claude --print --output-format json --permission-prompts none --permission-mode plan --setting-sources '' --strict-mcp-config > "$OC_ARTIFACT_DIR/agent.json" <<'PROMPT'
Summarize the notes as JSON.
PROMPT
```

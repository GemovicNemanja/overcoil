---
overcoil: 1
id: "8c4d2e1f-3a5b-4c6d-9e7f-0a1b2c3d4e5f"
name: fix-spelling
title: Fix spelling
risk: confirm
cwd: /tmp
profiles: [claude-code-repo]
timeout_seconds: 3600
---

# Fix spelling

Has Claude Code fix the spelling in a repository through the repository's own slash command, and keeps its envelope as an artifact.

## Run

```bash
set -euo pipefail
export CLAUDE_CODE_SHELL="$BASH"
claude --print --output-format json --permission-prompts none --permission-mode acceptEdits --setting-sources project --strict-mcp-config > "$OC_ARTIFACT_DIR/agent.json" <<'PROMPT'
/fix-spelling README.md
PROMPT
```

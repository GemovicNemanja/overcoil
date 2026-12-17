---
overcoil: 1
id: "7c6b5a49-3e2d-4c1b-9a8f-7e6d5c4b3a29"
name: review-notes
title: Review notes
risk: confirm
cwd: /tmp
profiles: [codex]
timeout_seconds: 3600
---

# Review notes

Asks Codex for a review as JSON and keeps the answer as an artifact.

## Run

```bash
set -euo pipefail
codex exec --json --sandbox read-only --ignore-user-config -c approval_policy="never" --output-last-message "$OC_ARTIFACT_DIR/agent.json" <<'PROMPT'
Review the notes as JSON.
PROMPT
```

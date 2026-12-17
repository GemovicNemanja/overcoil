---
overcoil: 1
name: codex-changelog
title: Draft a changelog
risk: confirm
cwd: /tmp
profiles: [codex]
timeout_seconds: 1200
params:
  - name: repo
    type: path
    kind: directory
---

# Draft a changelog

Asks Codex to draft a changelog entry from a repository's recent history, as JSON.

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
  --cd "$OC_REPO" \
  --output-last-message "$OC_ARTIFACT_DIR/changelog.json" \
  > "$OC_ARTIFACT_DIR/agent-events.jsonl" <<'PROMPT'
Read the recent git history of the current repository and reply with only this JSON:
{"entries": ["..."]}
PROMPT
```

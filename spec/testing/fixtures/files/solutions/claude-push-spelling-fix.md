---
overcoil: 1
name: claude-push-spelling-fix
title: Push a spelling fix
risk: confirm
cwd: /tmp
profiles: [claude-code-repo]
timeout_seconds: 1800
params:
  - name: remote
    type: text
    max_length: 500
    pattern: "https://[^@ ]+"
env:
  GH_TOKEN: {secret: github_token}
---

# Push a spelling fix

Clones the repository, has Claude Code fix its spelling through the repository's own `/fix-spelling` command, and pushes the commit on a new branch. git takes the token from a credential helper that reads it from the environment, and Claude Code runs without it.

## Run

```bash
set -euo pipefail
: "${GH_TOKEN:?}"
export CLAUDE_CODE_SHELL="$BASH"
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_TERMINAL_PROMPT=0
helper='!f() { test "$1" = get || return 0; printf "username=x-access-token\n"; printf "password=%s\n" "$GH_TOKEN"; }; f'
work="$TMPDIR/work"
git clone -q -c credential.helper= -c "credential.helper=$helper" "$OC_REMOTE" "$work"
cd "$work"
git config user.name "Spelling fixer"
git config user.email spelling-fixer@example.invalid
branch="spelling/$OC_RUN_ID"
git switch -q -c "$branch"
(
  unset GH_TOKEN
  claude --print \
    --output-format json \
    --permission-mode acceptEdits \
    --permission-prompts none \
    --setting-sources project \
    --strict-mcp-config \
    --allowedTools "Read Edit Bash(git add:*) Bash(git commit:*) Bash(git status:*)" \
    --max-budget-usd 1 \
    --no-session-persistence \
    > "$OC_ARTIFACT_DIR/agent.json" <<'PROMPT'
/fix-spelling README.md
PROMPT
)
git push -q origin "$branch"
```

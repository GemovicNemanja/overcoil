---
overcoil: 1
name: count-todos
title: Count TODO lines
risk: low
cwd: /tmp
timeout_seconds: 120
params:
  - name: repo
    type: path
    kind: directory
---

# Count TODO lines

Counts the lines containing TODO under a folder and reports the count in the result file.

## Run

```bash
set -euo pipefail
count=$({ grep -r -I TODO -- "$OC_REPO" || true; } | wc -l | tr -d ' ')
printf '{"overcoil_result": 1, "status": "complete", "summary": "%s lines contain TODO.", "findings": {"todo_count": %s}}\n' "$count" "$count" > "$OC_RESULT"
```

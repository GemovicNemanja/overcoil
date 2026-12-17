---
overcoil: 1
name: diff-stat
title: Diff summary
risk: low
cwd: /tmp
params:
  - name: repo
    type: path
    kind: directory
---

# Diff summary

Saves git diff --stat for a repository's uncommitted changes.

## Run

```bash
set -euo pipefail
git -C "$OC_REPO" diff --stat > "$OC_ARTIFACT_DIR/diffstat.txt"
```

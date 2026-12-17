---
overcoil: 1
name: archive-folder
title: Archive a folder
risk: low
cwd: /tmp
timeout_seconds: 600
params:
  - name: source
    type: path
    kind: directory
---

# Archive a folder

Archives a folder's contents into archive.tar.gz among the run's artifacts.

## Run

```bash
set -euo pipefail
tar -czf "$OC_ARTIFACT_DIR/archive.tar.gz" -C "$OC_SOURCE" .
```

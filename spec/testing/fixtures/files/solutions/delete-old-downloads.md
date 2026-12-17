---
overcoil: 1
name: delete-old-downloads
title: Delete old files
risk: destructive
cwd: /tmp
params:
  - name: folder
    type: path
    kind: directory
  - name: days
    type: integer
    default: 30
    min: 1
    max: 365
---

# Delete old files

Deletes regular files older than a number of days from a folder, and nothing else.

## Run

```bash
set -euo pipefail
find "$OC_FOLDER" -type f -mtime "+$OC_DAYS" -delete
```

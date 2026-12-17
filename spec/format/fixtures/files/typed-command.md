---
overcoil: 2
id: "5d1e0c2a-7b3f-4e9a-8c6d-1f2e3a4b5c6d"
name: list-old-files
title: List old files
description: Lists files of the given kinds under a folder that are older than a number of days. Changes nothing.
risk: low
effects: none
cwd:
  workspace: home
  path: "."
timeout_seconds: 300
exclusive: [disk_scan]
params:
  - name: folder
    type: path
    kind: directory
    within:
      - {workspace: home, path: Downloads}
      - /tmp
  - name: min_age_days
    type: integer
    default: 30
    min: 0
    max: 365
  - name: kinds
    type: json
    default: [log, tmp]
    schema:
      type: array
      maxItems: 8
      items: {type: string, enum: [log, tmp, cache]}
outputs:
  type: object
  required: [files, count]
  properties:
    files:
      type: array
      maxItems: 500
      items: {type: string, maxLength: 1024}
    count: {type: integer, minimum: 0}
---

# List old files

Writes the list to its result file and changes nothing. A list longer than 500 is cut, and
`count` still says how many matched.

## Run

```bash
set -euo pipefail
names=$(jq -r 'join("|")' "$OC_KINDS")
find "$OC_FOLDER" -type f -mtime "+$OC_MIN_AGE_DAYS" -print | grep -E "\.($names)\$" > "$TMPDIR/all.txt" || true
jq -Rn '[inputs]' "$TMPDIR/all.txt" > "$TMPDIR/all.json"
jq -n --slurpfile f "$TMPDIR/all.json" '{overcoil_result: 3, status: "complete",
  summary: "\($f[0] | length) old files", outputs: {files: $f[0][:500], count: ($f[0] | length)}}' > "$OC_RESULT"
```

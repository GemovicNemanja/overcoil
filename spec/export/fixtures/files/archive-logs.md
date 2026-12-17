---
overcoil: 1
id: "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d"
name: archive-logs
title: Archive "old" logs
risk: confirm
cwd: /
timeout_seconds: 60
params:
  - name: note
    type: text
    default: routine
    max_length: 80
  - name: target
    type: path
    kind: directory
  - name: level
    type: enum
    values: [info, "warn \"loud\"", error]
  - name: dry_run
    type: boolean
    default: true
  - name: days
    type: integer
    min: 1
    max: 365
---

# Archive old logs

## Run

```bash
printf '%s %s %s %s %s\n' "$OC_NOTE" "$OC_TARGET" "$OC_LEVEL" "$OC_DRY_RUN" "$OC_DAYS"
```

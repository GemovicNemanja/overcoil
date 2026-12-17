---
overcoil: 1
id: "c2a7e0f4-5b1d-4e8a-9f3c-6d2b1a0e9c87"
name: every-parameter-type
title: Every parameter type
risk: confirm
cwd:
  workspace: home
  path: "."
params:
  - name: label
    type: text
    description: A short label.
    default: weekly
    min_length: 1
    max_length: 32
    pattern: "[a-z][a-z0-9-]*"
  - name: notes
    type: text
    multiline: true
  - name: level
    type: enum
    values: [debug, info, warn]
    default: info
  - name: limit
    type: integer
    min: -10
    max: 100
    default: -1
  - name: dry_run
    type: boolean
    default: true
  - name: input_file
    type: path
    kind: file
  - name: output_dir
    type: path
    must_exist: true
    default: out
---

## Run

```bash
set -euo pipefail
printf 'label=%s level=%s limit=%s dry_run=%s\n' "$OC_LABEL" "$OC_LEVEL" "$OC_LIMIT" "$OC_DRY_RUN"
printf 'input=%s output=%s\n' "$OC_INPUT_FILE" "$OC_OUTPUT_DIR"
printf '%s\n' "$OC_NOTES"
```

---
overcoil: 1
id: "c1d2e3f4-a5b6-4c7d-8e9f-0a1b2c3d4e5f"
name: weekly-report
title: Weekly report
description: Builds the weekly report.
tags: [reports]
risk: confirm
cwd:
  workspace: home
  path: reports
env:
  REPORT_FORMAT: markdown
  SERVICE_TOKEN: {secret: fake_report_token}
profiles: [homebrew, ssh]
timeout_seconds: 120
params:
  - name: week
    type: integer
    description: ISO week number.
    min: 1
    max: 53
  - name: output
    type: path
    kind: directory
---

# Weekly report

Builds the report from the saved inputs.

## Run

```bash
set -euo pipefail
printf 'week %s into %s\n' "$OC_WEEK" "$OC_OUTPUT"
```

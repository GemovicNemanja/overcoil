---
overcoil: 2
name: route-crash-reports
title: Route crash reports
description: Hands each new crash report to the fix flow, within its caps.
risk: low
timeout_seconds: 1800
params:
  - {name: inbox, type: path, kind: directory}
---

# Route crash reports

## Run

```flow
steps:
  - id: pick
    command: {id: "638af745-3fa9-4ff2-9899-3f6d4646e27b", name: pick-crash-reports}
    inputs: {inbox: {input: inbox}}
  - id: fix
    for_each: {over: {from: pick, output: /reports}, as: report, max_items: 10}
    flow: {id: "86024b97-09be-4b79-ae22-77e2e94955fb", name: fix-crash-report}
    inputs: {summary: {each: report, path: /summary}}
    detach: {dedupe_key: {each: report, path: /key}, max_live: 3, max_per_day: 6}
result: pick
```

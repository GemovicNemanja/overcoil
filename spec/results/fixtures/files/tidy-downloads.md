---
overcoil: 2
id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4c50"
name: tidy-downloads
title: Tidy downloads
description: Lists old files, archives them, offers their removal and posts a note.
risk: low
timeout_seconds: 3600
params:
  - name: area
    type: text
    max_length: 64
  - name: min_age_days
    type: integer
    default: 30
    min: 1
    max: 365
---

# Tidy downloads

The archive and the report run on their own; removing the files waits for the person to take the
offer.

## Run

```flow
steps:
  - id: scan
    command: {id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4ca1", name: list-old-files}
    inputs:
      area: {input: area}
      min_age_days: {input: min_age_days}
  - id: archive
    when: {step: scan, assert: {check: count, path: /files, min: 1}}
    command: {id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4ca2", name: archive-files}
    inputs:
      files: {from: scan, output: /files}
      label: {from: scan, output: /label}
  - id: remove
    needs: [archive]
    when: {step: archive, task: [complete]}
    command: {id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4ca3", name: remove-files}
    inputs:
      files: {from: scan, output: /files}
      count: {from: scan, output: /count}
    person: offer
  - id: report
    needs: [archive]
    command: {id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4ca4", name: write-report}
    inputs:
      archived: {from: archive, output: /archived}
  - id: note
    always: true
    command: {id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4ca5", name: post-note}
    inputs: {word: done}
outputs:
  old_files: {from: scan, output: /count}
result: [report, scan]
keep: [report]
```

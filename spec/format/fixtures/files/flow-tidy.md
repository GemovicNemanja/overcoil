---
overcoil: 2
id: "7f3a2e4c-9d5b-4a1c-8e8f-3b4c5d6e7f80"
name: tidy-folder
title: Tidy a folder
description: Lists old files, archives them, and offers their removal to the person.
risk: low
timeout_seconds: 3600
max_parallel: 2
params:
  - name: folder
    type: path
    kind: directory
  - name: min_age_days
    type: integer
    default: 30
    min: 1
    max: 365
---

# Tidy a folder

The archive runs on its own; removing the files always waits for the person to take the offer.

## Run

```flow
steps:
  - id: scan
    command: {id: "5d1e0c2a-7b3f-4e9a-8c6d-1f2e3a4b5c6d", name: list-old-files}
    inputs:
      folder: {input: folder}
      min_age_days: {input: min_age_days}
      kinds: [log, tmp]
  - id: archive
    when: {step: scan, assert: {check: count, path: /files, min: 1}}
    command: {id: "b1c2d3e4-f5a6-4b7c-8d9e-0f1a2b3c4d5e", name: archive-files}
    inputs:
      files: {from: scan, output: /files}
  - id: remove
    needs: [archive]
    when:
      all:
        - {step: archive, task: [complete]}
        - {step: scan, assert: {check: count, path: /files, min: 1}}
    command: {id: "c2d3e4f5-a6b7-4c8d-9e0f-1a2b3c4d5e6f", name: remove-files}
    inputs:
      files: {from: scan, output: /files}
      count: {from: scan, output: /count}
    person: offer
  - id: note
    always: true
    command: {id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", name: base-command}
    inputs: {word: done}
outputs:
  old_files: {from: scan, output: /count}
result: scan
keep: [scan, archive]
```

---
overcoil: 2
name: prune-build-folders
title: Prune old build folders
description: Finds old build folders and offers to remove each one.
risk: low
timeout_seconds: 1800
params:
  - {name: parent, type: path, kind: directory}
  - {name: days, type: integer, default: 14, min: 1, max: 90}
---

# Prune old build folders

## Run

```flow
steps:
  - id: scan
    command: {id: "4b996429-f955-4f40-b217-3aadfa281daa", name: list-build-folders}
    inputs: {parent: {input: parent}, days: {input: days}}
  - id: remove
    for_each: {over: {from: scan, output: /folders}, as: folder, max_items: 20}
    command: {id: "99dea29d-0ae9-4ae7-8991-c4293fca1bcd", name: remove-build-folder}
    inputs: {folder: {each: folder, path: ""}, dry_run: false}
    person: offer
result: scan
```

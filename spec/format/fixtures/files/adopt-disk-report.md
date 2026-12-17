---
overcoil: 1
name: disk-report
title: Report disk use
description: Runs report.py on a folder with the number of entries to list.
risk: low
cwd:
  workspace: home
  path: "."
params:
  - name: folder
    type: path
    kind: directory
    must_exist: true
    description: The folder to report on, the script's first argument.
  - name: top
    type: integer
    min: 1
    max: 50
    default: 10
    description: How many entries to list, the value of the script's --top option.
---

# Report disk use

Calls `/Users/Shared/scripts/report.py`, which stays where it is, unchanged. The command holds the call, not the script: approving it approves running that file with these arguments, and the file can change afterwards without a review.

## Run

```argv
["/usr/bin/python3", "/Users/Shared/scripts/report.py", {"param": "folder"}, "--top", {"param": "top"}]
```

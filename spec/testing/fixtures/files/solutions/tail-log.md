---
overcoil: 1
name: tail-log
title: Tail a log
risk: low
cwd: /tmp
params:
  - name: file
    type: path
    kind: file
  - name: lines
    type: integer
    default: 50
    min: 1
    max: 1000
---

# Tail a log

Shows the last lines of a log file.

## Run

```argv
["tail", "-n", {"param": "lines"}, {"param": "file"}]
```

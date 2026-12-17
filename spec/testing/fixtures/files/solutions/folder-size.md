---
overcoil: 1
name: folder-size
title: Folder size
risk: low
cwd: /tmp
timeout_seconds: 120
params:
  - name: folder
    type: path
    kind: directory
---

# Folder size

Reports how many kilobytes a folder takes.

## Run

```argv
["du", "-sk", {"param": "folder"}]
```

---
overcoil: 1
name: recent-commits
title: Recent commits
risk: low
cwd: /tmp
params:
  - name: repo
    type: path
    kind: directory
  - name: since
    type: text
    default: "1 week ago"
---

# Recent commits

Shows the one-line log of a repository since a given time.

## Run

```argv
["git", "-C", {"param": "repo"}, "log", "--oneline", "--since", {"param": "since"}]
```

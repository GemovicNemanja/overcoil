---
overcoil: 1
name: read-defaults
title: Read preferences
risk: low
cwd: /tmp
params:
  - name: domain
    type: enum
    values: [com.apple.dock, com.apple.finder]
---

# Read preferences

Reads the preferences of the Dock or the Finder.

## Run

```argv
["defaults", "read", {"param": "domain"}]
```

---
overcoil: 1
name: brew-outdated
title: Outdated Homebrew packages
risk: low
cwd: /tmp
profiles: [homebrew]
timeout_seconds: 300
---

# Outdated Homebrew packages

Lists outdated Homebrew packages as JSON.

## Run

```argv
["brew", "outdated", "--json=v2"]
```

---
overcoil: 1
id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d"
name: base-command
title: Base command
risk: low
cwd: /tmp
timeout_seconds: 10
timeout: 10
params:
  - name: word
    type: text
    default: hello
---

# Base command

Prints one word.

## Run

```argv
["/usr/bin/printf", "%s", {"param": "word"}]
```

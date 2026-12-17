---
overcoil: 1
id: "8730cfc7-f70a-4e48-b37f-bff7d321c5e0"
name: print-message
title: Print a message
description: Prints the supplied message to captured output.
tags: [example]
risk: low
cwd:
  workspace: home
  path: "."
timeout_seconds: 10
params:
  - name: message
    type: text
    default: "Hello from Overcoil"
    max_length: 200
---

# Print a message

Prints the supplied text using the system printf program. It reads and changes nothing else and
uses no secret, so it is the command Overcoil offers to try a first run with and read its result.

## Run

```argv
["/usr/bin/printf", "%s\n", {"param": "message"}]
```

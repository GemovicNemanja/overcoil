---
overcoil: 1
name: listening-ports
title: Listening ports
risk: low
cwd: /tmp
---

# Listening ports

Lists the TCP ports processes are listening on.

## Run

```argv
["lsof", "-nP", "-iTCP", "-sTCP:LISTEN"]
```

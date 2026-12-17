---
overcoil: 1
name: ping-host
title: Ping a host
risk: low
cwd: /tmp
timeout_seconds: 30
params:
  - name: host
    type: text
    min_length: 1
    max_length: 253
  - name: count
    type: integer
    default: 3
    min: 1
    max: 10
---

# Ping a host

Pings a host a few times.

## Run

```argv
["ping", "-c", {"param": "count"}, {"param": "host"}]
```

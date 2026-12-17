---
overcoil: 1
name: speak-text
title: Speak text
risk: low
cwd: /tmp
params:
  - name: message
    type: text
    min_length: 1
    max_length: 200
---

# Speak text

Speaks a message aloud.

## Run

```argv
["say", {"param": "message"}]
```

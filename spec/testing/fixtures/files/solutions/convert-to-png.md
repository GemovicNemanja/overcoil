---
overcoil: 1
name: convert-to-png
title: Convert to PNG
risk: confirm
cwd: /tmp
params:
  - name: input
    type: path
    kind: file
  - name: output
    type: path
---

# Convert to PNG

Converts an image to PNG with sips.

## Run

```argv
["sips", "-s", "format", "png", {"param": "input"}, "--out", {"param": "output"}]
```

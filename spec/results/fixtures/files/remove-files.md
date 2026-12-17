---
overcoil: 2
id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4ca3"
name: remove-files
title: Remove files
risk: destructive
cwd: /tmp
params:
  - name: files
    type: json
    schema: {type: array, minItems: 1, maxItems: 500, items: {type: string, maxLength: 1024}}
  - name: count
    type: integer
    min: 1
    max: 500
---

# Remove files

## Run

```argv
["/usr/bin/true"]
```

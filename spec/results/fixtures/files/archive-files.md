---
overcoil: 2
id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4ca2"
name: archive-files
title: Archive files
risk: low
cwd: /tmp
params:
  - name: files
    type: json
    schema: {type: array, maxItems: 500, items: {type: string, maxLength: 1024}}
  - name: label
    type: text
    max_length: 16
  - name: dry_run
    type: boolean
    default: false
outputs:
  type: object
  required: [archived]
  properties:
    archived: {type: integer, minimum: 0}
---

# Archive files

## Run

```argv
["/usr/bin/true"]
```

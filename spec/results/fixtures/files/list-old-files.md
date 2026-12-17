---
overcoil: 2
id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4ca1"
name: list-old-files
title: List old files
risk: low
effects: none
cwd: /tmp
params:
  - name: area
    type: text
    max_length: 64
  - name: min_age_days
    type: integer
    min: 1
    max: 365
outputs:
  type: object
  required: [files, count, label]
  properties:
    files: {type: array, maxItems: 100, items: {type: string, maxLength: 1024}}
    count: {type: integer, minimum: 0}
    label: {type: string, maxLength: 64}
---

# List old files

## Run

```argv
["/usr/bin/true"]
```

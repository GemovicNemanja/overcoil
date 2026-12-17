---
overcoil: 2
id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4cb3"
name: summarize-checks
title: Summarize page checks
risk: low
effects: none
cwd: /tmp
params:
  - name: results
    type: json
    schema:
      type: array
      maxItems: 10
      items:
        type: object
        required: [ok, page]
        properties:
          ok: {type: boolean}
          page: {type: string}
outputs:
  type: object
  required: [failed]
  properties:
    failed: {type: integer, minimum: 0}
---

# Summarize page checks

## Run

```argv
["/usr/bin/true"]
```

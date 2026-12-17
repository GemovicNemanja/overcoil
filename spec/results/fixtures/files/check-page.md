---
overcoil: 2
id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4cb2"
name: check-page
title: Check one page
risk: low
effects: none
cwd: /tmp
params:
  - name: port
    type: integer
    min: 5181
    max: 5190
  - name: page
    type: text
    max_length: 200
outputs:
  type: object
  required: [ok, page]
  properties:
    ok: {type: boolean}
    page: {type: string, maxLength: 200}
---

# Check one page

## Run

```argv
["/usr/bin/true"]
```

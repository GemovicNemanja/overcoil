---
overcoil: 2
id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4cb1"
name: serve-site
title: Serve the site
risk: low
lifetime: service
cwd: /tmp
timeout_seconds: 3600
ready_timeout_seconds: 120
params:
  - name: port
    type: integer
    min: 5181
    max: 5190
ready:
  type: object
  required: [port]
  properties:
    port: {type: integer, minimum: 5181, maximum: 5190}
---

# Serve the site

## Run

```argv
["/usr/bin/true"]
```

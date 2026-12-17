---
overcoil: 2
id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4c60"
name: check-pages
title: Check pages against a local server
description: Serves the site on a leased port, checks each page two at a time, and summarizes what failed.
risk: low
timeout_seconds: 3600
max_parallel: 2
params:
  - name: pages
    type: json
    schema: {type: array, maxItems: 10, items: {type: string, maxLength: 200}}
---

# Check pages against a local server

## Run

```flow
steps:
  - id: site
    on_failure: continue
    leases: {port: {range: [5181, 5190]}}
    services:
      - id: server
        command: {id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4cb1", name: serve-site}
        inputs: {port: {lease: port}}
    steps:
      - id: check
        on_failure: continue
        for_each: {over: {input: pages}, as: page, max_items: 10, max_parallel: 2}
        command: {id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4cb2", name: check-page}
        inputs:
          port: {service: server, ready: /port}
          page: {each: page, path: ""}
      - id: summary
        needs: [check]
        command: {id: "6a0f3c1e-2b4d-4e8a-9c5f-7d1e2a3b4cb3", name: summarize-checks}
        inputs:
          results: {from: check, collect: ""}
outputs:
  failed: {from: summary, output: /failed}
result: summary
```

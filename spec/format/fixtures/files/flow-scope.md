---
overcoil: 2
id: "8a4b3f5d-0e6c-4b2d-9f90-4c5d6e7f8091"
name: preview-pages
title: Check every page of each site preview
description: Builds the sites, serves each one on a leased port, checks its pages, waits for publishing, and hands each failing site to an issue command once.
risk: low
timeout_seconds: 7200
max_parallel: 4
params:
  - name: sites
    type: json
    schema:
      type: array
      maxItems: 4
      items:
        type: object
        required: [folder, pages]
        properties:
          folder: {type: string, maxLength: 1024}
          pages:
            type: array
            maxItems: 20
            items: {type: string, maxLength: 200}
---

# Check every page of each site preview

## Run

```flow
steps:
  - id: build
    command: {id: "d3e4f5a6-b7c8-4d9e-8f1a-2b3c4d5e6f70", name: build-site}
    retry: {attempts: 2, states: [timed_out], delay_seconds: 60}
  - id: per_site
    needs: [build]
    on_failure: continue
    for_each: {over: {input: sites}, as: site, max_items: 4}
    leases: {port: {range: [5181, 5190]}}
    services:
      - id: server
        command: {id: "6e2f1d3b-8c4a-4fab-9d7e-2a3b4c5d6e7f", name: static-preview}
        inputs:
          folder: {each: site, path: /folder}
          port: {lease: port}
    steps:
      - id: check
        for_each: {over: {each: site, path: /pages}, as: page, max_items: 20, max_parallel: 2}
        command: {id: "e4f5a6b7-c8d9-4e0f-9a2b-3c4d5e6f7081", name: check-page}
        inputs:
          port: {service: server, ready: /port}
          page: {each: page, path: ""}
      - id: summarize
        always: true
        command: {id: "f5a6b7c8-d9e0-4f1a-8b3c-4d5e6f708192", name: summarize-checks}
        inputs: {results: {from: check, collect: ""}}
  - id: wait_publish
    needs: [per_site]
    command: {id: "0a6b7c8d-e9f0-4a2b-9c4d-5e6f708192a3", name: publish-status}
    poll: {every_seconds: 30, max_seconds: 1800, until: {check: equals, path: /done, value: true}}
  - id: notify
    needs: [per_site]
    for_each: {over: {from: summarize, collect: /report}, as: report, max_items: 4}
    command: {id: "1b7c8d9e-f0a1-4b3c-8d5e-6f708192a3b4", name: open-issue}
    inputs: {title: {each: report, path: ""}}
    detach: {dedupe_key: {each: report, path: ""}, max_live: 2, max_per_day: 10}
outputs:
  reports: {from: summarize, collect: /report}
result: [wait_publish, build]
keep: [summarize]
```

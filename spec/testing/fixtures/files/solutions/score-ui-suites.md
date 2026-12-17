---
overcoil: 2
name: score-ui-suites
title: Score the UI suites
description: Runs each repository's UI suite against its own desktop build.
risk: low
timeout_seconds: 28800
params:
  - name: repos
    type: json
    schema: {type: array, maxItems: 4, items: {type: string, maxLength: 1024}}
---

# Score the UI suites

## Run

```flow
steps:
  - id: per_repo
    for_each: {over: {input: repos}, as: repo, max_items: 4}
    on_failure: continue
    leases: {port: {range: [9300, 9309]}}
    services:
      - id: app
        command: {id: "95cb030b-abba-4b78-801e-26402d251e9e", name: serve-desktop-build}
        inputs: {repo: {each: repo, path: ""}, port: {lease: port}}
    steps:
      - id: suite
        command: {id: "a8196399-a167-49d7-8def-041366fa01b7", name: run-ui-suite}
        inputs: {repo: {each: repo, path: ""}, port: {service: app, ready: /port}}
```

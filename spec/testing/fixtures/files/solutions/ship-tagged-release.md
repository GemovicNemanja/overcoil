---
overcoil: 2
name: ship-tagged-release
title: Ship a tagged release
description: Publishes a release once the person confirms it, then watches its build.
risk: low
timeout_seconds: 7200
params:
  - {name: version, type: text, max_length: 32, pattern: '[0-9]+\.[0-9]+\.[0-9]+'}
---

# Ship a tagged release

## Run

```flow
steps:
  - id: release
    command: {id: "bf0be2ad-f481-402e-9aa3-e6593e2b9043", name: publish-tagged-release}
    inputs: {version: {input: version}, dry_run: false}
    person: wait
    wait_seconds: 900
  - id: watch
    command: {id: "a323d728-c750-4f1c-88a6-6d793fe54d92", name: release-build-status}
    inputs: {build_id: {from: release, output: /build_id}}
    poll: {every_seconds: 60, max_seconds: 3600, until: {check: equals, path: /done, value: true}}
result: watch
```

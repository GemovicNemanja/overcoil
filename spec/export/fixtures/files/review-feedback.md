---
overcoil: 2
id: "6e5d4c3b-2a19-4f08-9e7d-6c5b4a392817"
name: review-feedback
title: Review feedback
description: Fetches new feedback from the channels named, then waits for the person before replying.
risk: low
timeout_seconds: 7200
params:
  - name: channels
    type: json
    schema:
      type: array
      maxItems: 8
      items: {type: string, maxLength: 80}
  - name: since_hours
    type: integer
    default: 24
    min: 1
    max: 168
---

# Review feedback

Fetching runs on its own; replying waits until the person opens the step in Overcoil.

## Run

```flow
steps:
  - id: fetch
    command: {id: "1b2c3d4e-5f60-4718-9a2b-3c4d5e6f7a8b", name: fetch-feedback}
    inputs:
      channels: {input: channels}
      since_hours: {input: since_hours}
  - id: reply
    command: {id: "9e8d7c6b-5a49-4382-8170-6f5e4d3c2b1a", name: reply-to-feedback}
    inputs:
      items: {from: fetch, output: /items}
    person: wait
    wait_seconds: 3600
result: fetch
```

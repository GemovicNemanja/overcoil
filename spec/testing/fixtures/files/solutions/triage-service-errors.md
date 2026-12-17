---
overcoil: 2
name: triage-service-errors
title: Triage the week's service errors
description: Reads the week's Sentry and PostHog errors, has a read-only agent pick those worth fixing, and offers a fix for each.
risk: low
timeout_seconds: 7200
params:
  - {name: days, type: integer, default: 7, min: 1, max: 14}
---

# Triage the week's service errors

## Run

```flow
steps:
  - id: sentry
    command: {id: "ecb502d4-d392-4f20-bdcb-a18338ace9ad", name: fetch-sentry-errors}
    inputs: {days: {input: days}}
  - id: posthog
    needs: []
    command: {id: "a2f9cbc2-91aa-4247-8e9b-c5242ef5933f", name: fetch-posthog-errors}
    inputs: {days: {input: days}}
  - id: merge
    needs: [sentry, posthog]
    command: {id: "322cf1fd-5ba3-4955-84d5-d88da422ca90", name: merge-error-lists}
    inputs: {sentry: {from: sentry, output: /errors}, posthog: {from: posthog, output: /errors}}
  - id: analyze
    command: {id: "c7ec061e-a4e6-4c0a-91bd-d2a858f81eb3", name: pick-error-fixes}
    inputs: {clusters: {from: merge, output: /clusters}}
  - id: fix
    for_each: {over: {from: analyze, output: /findings}, as: finding, max_items: 10}
    flow: {id: "52291e26-f8eb-449f-9136-628a5f6ce34a", name: fix-error-finding}
    inputs: {service: {each: finding, path: /service}, summary: {each: finding, path: /summary}}
    person: offer
result: analyze
```

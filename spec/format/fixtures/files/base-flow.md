---
overcoil: 2
id: "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2b3"
name: base-flow
title: Base flow
risk: low
timeout_seconds: 600
params:
  - name: word
    type: text
    default: hello
---

# Base flow

Runs the base typed command, then prints the word it reported.

## Run

```flow
steps:
  - id: first
    command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102", name: base-typed}
    inputs: {word: {input: word}}
  - id: second
    command: {id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", name: base-command}
    inputs: {word: {from: first, output: /word}}
```

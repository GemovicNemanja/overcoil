---
overcoil: 2
id: "bd7e6c80-3b9f-4e5a-82c3-7f8091a2b3c4"
name: many-steps
title: Sixty-four steps and services
risk: low
timeout_seconds: 3600
---

# Sixty-four steps and services

A scope with one service and sixty-two inner steps: sixty-four in all, the most a block holds.

## Run

```flow
steps:
  - id: scope
    services:
      - {id: server, command: {id: "6e2f1d3b-8c4a-4fab-9d7e-2a3b4c5d6e7f"}, inputs: {folder: /tmp, port: 5181}}
    steps:
      - {id: s01, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s02, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s03, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s04, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s05, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s06, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s07, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s08, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s09, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s10, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s11, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s12, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s13, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s14, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s15, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s16, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s17, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s18, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s19, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s20, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s21, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s22, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s23, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s24, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s25, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s26, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s27, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s28, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s29, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s30, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s31, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s32, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s33, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s34, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s35, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s36, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s37, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s38, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s39, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s40, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s41, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s42, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s43, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s44, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s45, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s46, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s47, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s48, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s49, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s50, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s51, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s52, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s53, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s54, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s55, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s56, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s57, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s58, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s59, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s60, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s61, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
      - {id: s62, command: {id: "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102"}}
```

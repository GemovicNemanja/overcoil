# 0069 — Approve a low-risk sub-flow with its flow

**Status:** Proposed
**Date:** 2026-12-23
**Supersedes:** 0033 in part: that a sub-flow is always approved on its own page first
**Superseded by:** 0070 in part: that an edit to anything the tap approved sends the outer flow back to review

## Context

[Decision 0033](0033-approve-the-children-that-need-no-approval-with-their-flow.md) approves a flow's children that need no approval with the flow, except a sub-flow, which it sends to its own page. Since [decision 0062](0062-check-eligibility-at-dispatch.md) a low-risk flow needs no approval, so it has no page. A flow that needs approval and runs a low-risk sub-flow could then never be approved.

## Decision

The owner chose on 2026-12-23 that the outer flow's one Touch ID covers a low-risk sub-flow too. The tap approves the sub-flow and each command and flow below it that needs no approval, each as its own admission in the same commit ([flows.md](../policy/flows.md#children-approved-with-the-flow)). A high-risk command below it, or one a stricter setting covers, is approved on its own page first. So is a sub-flow that itself needs approval.

## Alternatives

- **Decide the sub-flow without approval at its own boundary, with no pin.** An approved flow would then hold two kinds of child, and the boundary, the review state, re-acknowledgment and a scheduled flow's verdict would each need a second rule for the one without a pin. With an admission of its own the sub-flow is pinned and checked as every approved one already is, and no dispatch rule changes.
- **Give the sub-flow a page while a flow waits for it.** This asks for one more Touch ID on work that needs none.

## Consequences

An edit to anything the tap approved sends the outer flow back to review, as an edit to any child it pins does, and one tap approves the changed parts again.

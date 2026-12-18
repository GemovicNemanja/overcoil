# 0053 — License Overcoil under Apache 2.0

**Status:** Proposed
**Date:** 2026-12-17
**Supersedes:** —
**Superseded by:** —

## Context

Overcoil's first public release, 0.10.1, and every release before it, were made available under the
Functional Source License, Version 1.1, with Apache 2.0 as its future license (FSL-1.1-ALv2). That
license allows any use except offering a competing commercial product or service, and turns each
release into Apache 2.0 two years after it is made available. The plan recorded the choice in one
sentence, the workspace's `Cargo.toml` declared it as every crate's `license`, and `LICENSE.md`
carried its text. No decision record held it.

On 2026-12-17 the owner, who holds the copyright in all of Overcoil's own code, decided to license
Overcoil under Apache 2.0 from release 0.10.2.

## Decision

- **Apache 2.0 from 0.10.2.** `LICENSE.md` carries the Apache License, Version 2.0, verbatim as
  apache.org publishes it, and every release from 0.10.2 on is under it. The file keeps its name,
  since the public repository's own files link to it.
- **Earlier releases keep their license.** 0.10.1 and every release before it stay under
  FSL-1.1-ALv2, as their tags, their packages and the `LICENSE.md` inside them say, and each still
  becomes Apache 2.0 two years after it was made available, as that license states. Nothing
  published is changed or published again.
- **A `NOTICE` file.** The repository's root holds `NOTICE`, the file section 4(d) of the license
  has a redistributor carry. It names Overcoil and `Copyright 2026 Nemanja Gemovic`, the licensor
  `LICENSE.md` named before, and nothing else.
- **Notices of others stay apart.** The works of others Overcoil carries keep their notices in
  `THIRD_PARTY_NOTICES.md`. None is under Apache 2.0 with a `NOTICE` of its own, so none goes in
  `NOTICE`; one that is adds its text there.
- **Every copy carries them.** The app bundle carries `LICENSE.md` and `NOTICE` in
  `Contents/Resources` beside `THIRD_PARTY_NOTICES.md`, and the release package beside the
  bundle; a build without either is refused.
- **The package metadata says it.** The workspace's `license` is `Apache-2.0`, which every crate
  inherits.
- **"Open source" is a true claim.** Apache 2.0 is an open source license approved by the Open
  Source Initiative, so the rule that kept Overcoil's own words from calling it open source goes.
  Every other honest-claims rule stays: nothing is called safe, verified or sandboxed because it
  validated, previewed or exited 0.

## Consequences

- Anyone may use, copy, modify and redistribute Overcoil from 0.10.2 for any purpose, competing
  products and services included, under the terms of Apache 2.0, which also grants a license to the
  contributors' patents that the code embodies.
- The competing-use restriction and the two-year wait apply only to 0.10.1 and earlier.
- A redistributor of 0.10.2 or later carries `LICENSE.md` and `NOTICE` with it, as section 4 of the
  license asks.
- The public repository's own files that describe the license, its README, contributing guide and
  comparison, change with the release that first ships under Apache 2.0.

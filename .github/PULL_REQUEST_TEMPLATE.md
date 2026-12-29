<!-- Everything here is public for good. No secrets, email addresses, home folder paths, output from
     your own Overcoil, or names of other projects, employers or unannounced plans (AGENTS.md §9). -->

## Summary

<!-- The end state, in a few sentences. Describe what exists now, not the journey. -->

## Why

Issue: <!-- the issue this closes, or none -->

<!-- The problem this solves. Link the ARCHITECTURE.md section, spec or decision record behind it. -->

## Test plan

<!-- The commands you ran and what you observed, including the failing case for a fix.
     "CI is green" is not a test plan. -->

## Sign-off

<!-- Delete this section when no gate applies (AGENTS.md §7). Otherwise list each gate this pull
     request touches and the specific decisions the owner must check, and add the needs-signoff
     label. Never merge before the owner signs off. -->

---

### Checklist

- [ ] Title follows Conventional Commits: `<type>(<scope>): <imperative summary>`, starting lowercase, under 70 characters.
- [ ] Title, commits and branch name use time-stable language: no ticket IDs, phase numbers or plan slugs.
- [ ] Branched off `main`; `origin/main` merged in if it moved.
- [ ] I read the whole diff, every commit message and this description as a stranger would, nothing private is in them, and `scripts/check-private.sh --text` passes on the title and description. The commits carry a GitHub no-reply address.
- [ ] `make check` passes locally: conventions, the private check, the Stream Deck plugin's tests, formatting, clippy and tests.
- [ ] `make test-macos` passes on a Mac when the change touches macOS-only code, `make app` and `make test-shell` when it touches the shell or the bindings, `make snapshots` with the images looked at when it changes what a surface shows, with the owner's test of a `make release` build when it touches signing, the release or the install scripts, and the tests ran after `make bash` when it touches the Bash build or the `bash` runner.
- [ ] Every new code path has tests in this pull request, and no test, assertion, lint, threshold or type was weakened.
- [ ] Behavior matches the merged specs; any contract change is in `spec/` and marked for sign-off.
- [ ] A decision record accompanies any architectural decision.
- [ ] Rule files this change made stale are updated: `AGENTS.md`, crate `CLAUDE.md` files, `.cursor/rules/`, `docs/agent-guide.md`.
- [ ] Nothing in the diff restates a shape, mapping or fact that a schema, the registry or another file already carries.

The rules are in [AGENTS.md](https://github.com/GemovicNemanja/overcoil/blob/main/AGENTS.md); the playbook is [docs/agent-guide.md](https://github.com/GemovicNemanja/overcoil/blob/main/docs/agent-guide.md).

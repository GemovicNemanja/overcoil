# Design

This area holds the approved UI and UX design deliverables and flows for the
surfaces `ARCHITECTURE.md` §9.1 names and the attention behavior in §9.5.

The area defines no versioned format and holds no fixtures
(`spec/README.md`). The deliverables are stated as documents; the working
visual surface behind them is the owner's Wonder canvas, file
`01a062fe-86fe-7bf2-bbea-f346ce1be02e`, whose page **Engine app (Graphite)**
(`9cc04d7c-e924-53cf-ace9-77aa40b657d0`) is the deliverable these documents
describe: the menu bar icon and menu, the decision window, the Secrets window,
the Commands window, the Connections window, the notifications and result view, setup, the Stream Deck keys and the settings
and command files ([decision 0024](../decisions/0024-run-commands-as-an-engine-with-one-tap-per-change.md),
[decision 0034](../decisions/0034-restyle-the-app-to-the-graphite-design-in-inter.md)).
Its page **Engine app (Graphite dark)** (`704314a2-86eb-5a3d-a9c6-e77836da3a86`) holds the dark design of
every app surface ([visual-system.md](visual-system.md#appearance)). The pages
**Engine app** and **Engine app (dark)** hold the earlier design the Graphite
pages replace; nothing follows them.
These documents are the authoritative record of what was approved. Where the
canvas and a merged contract disagree, the contract decides behavior and words,
and these documents say what the surfaces do.

The app has no main window. The library, runs, schedules and flow screens, the
review screen and the Settings sheet are not part of the design.

## Documents

| Document | What it holds |
|---|---|
| [`visual-system.md`](visual-system.md) | The windows, the Graphite color tokens and the roles they fill, the Inter type scale, spacing and radii, and the shared components: badges, buttons, panels and notices, list rows, grouped lists, the paper tint and the outcome pair, the Touch ID mark, toasts, banners, link buttons, the app icon, the menu bar icon and menu, the light and dark appearances, and the accessibility rules every surface keeps |
| [`core-screens.md`](core-screens.md) | Every surface: the menu bar icon and its menu, the decision window and its pages, the Secrets window, the Commands window, the Connections window, the notifications, a run's result with Fix with, setup, the Stream Deck keys and their settings, and the two files; the words each contract value is shown as, the facts each surface reads, and where the canvas and the contracts differ |
| [`flows.md`](flows.md) | The twelve paths through those surfaces, from setup to a failed run, a secret, a schedule, a Stream Deck key, a waiting step, a preference, a button and an agent's request |

## Rules

- **Honest claims bind every screen.** Author statements and routine-reported
  claims are visually separate from engine-resolved facts, process outcome is
  separate from task outcome, and no screen labels a command safe, verified
  or sandboxed (`ARCHITECTURE.md` §4.8, §7.1).
- **Human decisions stay in the app.** Screens that grant, approve, enable or
  enroll exist only in the app, on the approval channel (`ARCHITECTURE.md` §4.5-§4.7).
  The channel keeps them from agents' tools; only Touch ID shows that a person
  was present (`spec/policy/presence.md`), so a screen claims no more than that.
- **Display labels map to identifiers.** Where a screen shows a label for a
  contract identifier, the deliverable states the mapping, and the identifier
  is the contract (`spec/policy/`, `spec/protocol/`).
- **Screens state only what the runtime reports.** A screen shows a fact an
  operation reports, or leaves it out; it never derives a claim it can't back.

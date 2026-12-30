# Visual system

The shared look every surface in [core-screens.md](core-screens.md) is built from: the windows,
the color roles and type scale, spacing and radii, and the components the surfaces share. Values
are in points; colors are sRGB. A component below that a surface no longer draws, such as a
list row's inspector spacing, keeps its rule for any surface that reuses it. The approved design
is the canvas's Graphite pages, **Engine app (Graphite)** and **Engine app (Graphite dark)**
([README.md](README.md)). The canvas names each color by a Graphite token (`graphite-light/surface`,
`graphite/ink`, …), and the app's theme keeps those names; the roles a surface draws with map to
them as [Color roles](#color-roles) says. Where a component below still names an `oc/*` role or
value, it takes the Graphite token that role maps to.

## The windows

- **Small windows, no main window.** The decision window, a run's result and the Secrets window are
  560 wide, the Commands window 640, the Connections window 600, and setup 720; each is as tall as its content, at most 800, and never taller than the screen
  ([long content](#long-content)), with the native window controls over the start of its title bar. The
  windows and the menu draw in the [appearance](#appearance) the settings file gives, the Mac's own
  by default.
- **Only the person closes a window.** A window closes when the person closes it: its Done, its
  close button or Escape, or a decision window's dismissal that leaves nothing to show
  ([core-screens.md](core-screens.md#the-decision-window)), and the stop question once answered.
  No other press, refusal, Touch ID answer, read again, decision or change in what it shows
  closes one, nor closes another: it shows the change in place. The one exception is the decision
  window, which closes itself once nothing waits in it, however its last page went, and never
  shows an empty state ([core-screens.md](core-screens.md#the-decision-window)). The menu is the
  one surface that closes when the keyboard leaves it, which includes a window it opens coming
  forward.
- **A window's frame:** radius 10, a 1 `edge` border, on `canvas`, with the shadow `0 24 48` at
  `rgba(15, 23, 42, 0.12)` in light and `rgba(0, 0, 0, 0.45)` in dark. A small question, the stop
  question, is on `surface`.
- **Its title bar** is 40 high with its 1 `edge` rule at its foot, on `surface`: the window
  controls, 12 point circles 8 apart on `raised` inside a 1 `edge` ring where the canvas draws them,
  the title at 13 medium in `ink` centered, and at its end the decision window's pager, "N of M" at
  12 in `muted` between two 16 point chevrons 6 apart, the one with nowhere to go at 40% opacity.
- **Its body** pads 24 on every side, its blocks 20 apart: the line naming who asked at 12 in
  `muted`, the title at 22 semibold tracked -0.5 on a tight line, its summary at 13 in `muted` at
  1.6, then its panels.
- **Its footer** is on `surface` under a 1 `edge` rule, 24 across and 16 down: its note at 12
  in `muted` at 1.5, at most 240 wide (the decision window's 260, and 270 for [an offer whose command runs](core-screens.md#an-offer-while-its-command-runs)) and [a sentence to a
  line](#type), at its start, and the buttons, 8 apart, at its end.
- **Setup** is 720 wide, with a window's title bar, "Step N of 4" its title and the welcome's
  bar holding none. A step adds a stepper 24 under the bar: four bars 4 high and 6 apart, 32 in,
  the done and current ones on `action` and the rest on `raised`. A step's body pads 32 across and
  24 down, its blocks 20 apart, led by its title at 22 semibold over its line at 13 in `muted`
  at 1.6, 8 apart; its panels pad 16 across and 14 down (a tool card 12 down, at least 64 high),
  their titles at 13 medium in `ink` over lines at 12 in `muted`, and a card's button is 32 high
  and 12 across at 13 medium (a tool card's 28 and 10 at 12). The connect step's tool cards sit
  two to a row, 12 apart both ways, every card as tall as the tallest, its status on one line,
  cut short at its end with an ellipsis when it doesn't fit. Its footer is a window's, 32
  across: Back the ghost at its start and the step's forward button at its end. The welcome pads
  40: its heading on one line, "Welcome to" at 26 semibold at 1.2 tracked -0.6, 8 before the
  [brand's](#the-brand) bare coil at 28 and, 6 after it, the wordmark at the same size and
  tracking; under it, 8 apart, its line at 14 in `muted` at 1.6, at most 540 wide; then, 24
  below, four numbered steps 12 apart, each a 20 point round badge on `raised` with its number at
  11 semibold in `body`, 12 before its words at 14 in `body`, both from the top. Its footer has
  no Back, only Get started at its end, the primary button with an arrow 8 after its label.

### Long content

What an agent or a routine writes can be longer than the canvas's samples: a script line of
hundreds of characters, a path or a secret's name with no space to break at, a long description or
summary, dozens of rows. No surface is ever wider than its width above, and nothing in it is cut
off at an edge.

- **Prose wraps:** titles, descriptions, summaries, sentences and a row's lines take as many lines
  as they need.
- **A token with no space to break at** (a path, a secret's name, a key, a URL, a client's name)
  wraps at any character. A decision window shows every word it decides on in full, so nothing it
  shows is cut short.
- **The decision window's code wraps.** The Run block's code and a diff's lines wrap inside their
  panel, which keeps its width: a line's rows after its first start where its text does, its
  leading spaces kept as an indent every row keeps, so a wrapped line stays to the right of its
  number or its mark, and a line has one number, on its first row. Neither scrolls on its own, and
  the Run block's code shows only when the person asks for it
  ([core-screens.md](core-screens.md#the-run-block)).
- **Output and a file's text wrap.** A line wider than its panel takes as many rows as it needs
  inside the panel, which keeps its width; neither scrolls across.
- **No window is taller than 800 or the screen.** Every window (the decision window and each of
  its pages, recovery and re-approval included, a result, the Secrets, Commands and Connections
  windows, every step of setup and the stop question) is as tall as its content up to 800, and
  never taller than the visible height of the screen it shows on less 20 above and 20 below. A
  longer body is the one thing in the window that scrolls, between its title bar and its footer,
  and the footer and its buttons stay in view; nothing inside the body scrolls up and down on its
  own ([core-screens.md](core-screens.md#the-decision-window)). It scrolls with the same thin
  indicator a list of the menu has, on `glass-indicator`, 4 wide and 3 from the window's edge, over
  the body, and never with the system's scroll bar, also where macOS is set to always show scroll
  bars. A small window, as the stop
  question usually is, stays as small as its content.
- **A window stays on its screen.** It opens on the screen the person is working on, centered
  across it and somewhat above its middle: a window the person opens from another of Overcoil's
  windows or from the menu opens on that window's screen, as Needs you opens on setup's screen from
  its Connect, and the folder panel opens as a sheet on the window whose button asked for it. When
  its height changes, it keeps its top edge where it is when it can, and otherwise moves only as
  far as it must to stay wholly on that screen.
- **A new window never opens over another.** When the centered frame would cover one of
  Overcoil's open windows on that screen, the new window cascades from the frontmost one it
  covers: 40 to the right and 40 down from that window's top-left corner, the title bar's height,
  so the open window's title bar and controls show above it; again past any other open window
  whose top-left corner that lands within 40 of; and 40 to the left and 40 up instead where the
  screen ends first. It still ends wholly on the screen.
- **A tooltip stays inside its window.** A control's help shows in the window's own tooltip card,
  never past the window's edge: 12 in `ink` on `surface` inside a 1 `edge` border at radius 6,
  padded 8 across and 4 down, with a small shadow, 4 above the control and centered on it, moved
  left or right only as far as keeps it 8 inside the window's edges, 4 below the control where
  there is no room above, and wrapped only when its words are wider than the window less 16.
- **No Dock icon.** Overcoil lives in the menu bar: it never shows in the Dock or the app
  switcher, however it was opened and whichever of its windows are open, unless the person keeps
  it in the Dock themselves. Its windows still come to the front and take the keyboard when the
  person opens or asks for them.
- **The menu** keeps its 368, and is never taller than the lowest screen's visible height, under its
  menu bar, less 20 above and 20 below. Its head and its foot's rows (Commands to Quit Overcoil,
  with the rule over them) always show. Between them Running, Needs you and Recent each keep their
  label in place over a list of their own (**Menu Separate Sections**), which shows its first 3, 4
  and 5 rows whole, at the heights those rows have, and scrolls by itself past them. The question
  Stop asks always shows whole, its list taller by it. When the menu would be taller than the
  screen allows, the lists give way a row at a time, only as far as they must: Needs you to 2 rows,
  Recent to 3, Running to 2, then Needs you, Recent and Running each to 1. Where even that doesn't
  fit, the three scroll together as one list. A row the arrow keys reach scrolls into view in its
  list, and a list that is scrolled keeps its place as rows come and go.
- **A list of the menu that scrolls** shows where it is by an indicator of its own at the menu's
  edge, on `glass-indicator`: 4 wide and fully rounded, 3 from the edge and from the list's top and
  bottom, beside the rows, whose width it never takes. The system's scroll bar never shows, also
  where macOS is set to always show scroll bars. An edge of the list with more past it fades out
  over 12, the fade coming in with the first 12 scrolled. A list that fits has neither and doesn't
  bounce. A Recent row's title and its line share the row on one line: each keeps
  its own width while both fit, and otherwise the title is cut short at its end with an ellipsis
  and the line keeps its own width. Only a line so long that the title would keep less than 64,
  such as one naming a flow by a very long title, is cut short at its end too.
- **Fix with's menu and the drag-in panel** are small by what they hold: Fix with lists at most the
  four targets [fix-handoff.md](../policy/fix-handoff.md#targets) names, then two rows, and the
  panel one title and one line.

## Glass

Only the menu bar menu, the panel the menu bar icon opens, is glass (the canvas's **Menu Bar Menu
Glass**, light and dark), so it reads as the system's own menu bar menus do beside it. Every window,
Fix with's menu and the small questions stay solid.

- **The menu** sits in the system's panel, which draws its material (Liquid Glass from macOS 26),
  its corner, its edge and its shadow; Overcoil lays only its `glass-menu` tint over it. The rows,
  tiles, badges and the stop question inside it keep their own fills.
- **Its notifications row's button** is on `glass-control-button`, a fill inside a 1 point border.
- **Its Appearance switch** is glass too: its track on `glass-control-track` and its chosen option
  on `glass-control-thumb` ([the menu](#the-menu-bar-icon-and-menu)).
- **The tokens.** A glass token is a tint over what the glass shows through. A pill's highlight is
  1 point inside its top edge, as an inset shadow `0 1 0` draws it.

| Token | Light | Dark | Its job |
|---|---|---|---|
| `glass-menu` | `rgba(255, 255, 255, 0.58)` | `rgba(26, 30, 38, 0.55)` | The menu's tint |
| `glass-edge` | `rgba(255, 255, 255, 0.7)` | `rgba(255, 255, 255, 0.14)` | The menu's 1 point border, where Overcoil draws its frame |
| `glass-highlight` | `rgba(255, 255, 255, 0.75)` | `rgba(255, 255, 255, 0.12)` | A 1 point light along the menu's top, inside its border |
| `glass-indicator` | `rgba(15, 23, 42, 0.28)` | `rgba(255, 255, 255, 0.3)` | The indicator of a list in the menu, and of a window's body, that scrolls |
| `glass-control-track` | fill `rgba(255, 255, 255, 0.28)`, border `rgba(255, 255, 255, 0.55)`, highlight `rgba(255, 255, 255, 0.6)` | fill `rgba(255, 255, 255, 0.06)`, border `rgba(255, 255, 255, 0.14)`, highlight `rgba(255, 255, 255, 0.1)` | The Appearance switch's track |
| `glass-control-thumb` | fill `rgba(255, 255, 255, 0.75)`, border `rgba(255, 255, 255, 0.9)`, highlight `rgba(255, 255, 255, 1)`, shadow `0 1 3` at `rgba(15, 23, 42, 0.12)` | fill `rgba(255, 255, 255, 0.18)`, border `rgba(255, 255, 255, 0.22)`, highlight `rgba(255, 255, 255, 0.25)`, shadow `0 1 3` at `rgba(0, 0, 0, 0.3)` | The switch's chosen option |
| `glass-control-button` | fill `rgba(255, 255, 255, 0.75)`, border `rgba(255, 255, 255, 0.9)` | fill `rgba(255, 255, 255, 0.12)`, border `rgba(255, 255, 255, 0.2)` | The notifications row's button |

- **Reduce transparency** draws the menu solid on `surface`, the switch as its solid design and the
  notifications row's button as a row's small button.
- **Increase contrast** keeps the menu's glass with its tint at least 85% opaque, draws its border
  in `control-edge` where Overcoil draws it, and draws the switch and the button as with
  Reduce transparency.
- **The offscreen snapshots** have no desktop behind them, so they draw the menu over a fixed
  backdrop, as the canvas's stage does, blurred by 40 and saturated 1.5 times under the tint in
  place of the system's material.

## Motion

Motion says what changed and where it went, and never makes the person wait: a control stays
usable while it moves, and a change that interrupts a motion carries it on from where it is at
the speed it has. Every motion is one of five tokens. A spring is given as its perceptual
duration and bounce; every spring has no bounce but the selection's front edge.

| Token | Motion | With Reduce Motion | For |
|---|---|---|---|
| `select` | Two edges: the one in the direction of travel on a spring of 0.26 s, bounce 0.12; the other on 0.36 s, bounce 0 | No travel: the thumb fades out where it was and in where it lands, 0.15 s ease in and out | The Appearance switch's thumb |
| `state` | A spring of 0.24 s | 0.15 s ease in and out, a switch's knob fading where it is instead of sliding | A switch's knob, a check, a chip, a step's mark and words, a day chip, the stepper and a progress bar, a label's ink and weight, a footer's sentence, a command row's line about its run, and counts, whose changed digits roll |
| `reveal` | In on a spring of 0.3 s, fading in as it moves 4 into place from the side it comes from; out on 0.2 s, fading | Fading only: in 0.15 s ease out, out 0.1 s ease in | A question asked in place, the schedule editor and its kind's controls, the opened output and code, a text shown whole and folded, what a run's end brings into its open result, a step's summary, the runtime's chip, a window's next page, which fades in where the last one was |
| `list` | A spring of 0.35 s: a row fades in as it moves 6 down into place, a row leaving fades, and the rows around them close the gap on the same spring | Fading only, 0.15 s ease in and out, the rows around closing the gap on the same curve | Rows of Needs you, Running, Recent, the menu's sections and the Commands, Secrets, Schedules and Connections windows |
| `press` | In at once to 85% opacity; back in 0.12 s ease out | The same | Every pill, icon button and day chip; a row that is a button keeps the system's press |

- **The Appearance switch** has one thumb under its options, never one per option. Its two
  edges each follow a spring of their own, so the thumb stretches toward the option it moves to,
  by about a quarter of the distance (11 for one option), and settles within 0.45 s as its back
  edge catches up. Each option keeps the width of its label at 12 medium, so the labels stay
  still under it, and the chosen ink and weight crossfade on `state`. It moves once the app says
  which option is chosen, and is placed without motion when the menu first lays out. It keeps
  its [glass](#glass) and its solid look while it moves.
- **A window's frame** grows to the height that fits its content on the system's own animated
  resize, its top edge still, when what the app's next state shows in an open window, such as the
  schedule editor, a note or the output's box, adds a point or more. It takes its height at once
  when it opens, while the person resizes it, under Reduce Motion and when it shrinks. What
  arrives or leaves inside it moves on its own token: a view that adds height takes its room at
  once and fades into it, the window growing to show it, and one that leaves gives its room back
  at once.
- **A day chip** chosen takes the action fill and its ink from its middle out, growing to its
  edge on `state`, and gives them back the same way; the letter is sharp on whichever fill is
  under it, never grey on grey. Under Reduce Motion the chosen look fades.
- **The running loader** is the spinner everywhere something runs: the menu's Running, a run's
  chip, a flow's step under way, a command row's line about its run and its Run just pressed,
  and a clean-up step. It is
  Wonder's loader in its own outline, the glyph's path taken as its eight subpaths, a spoke each,
  and nothing redrawn. The spokes stand still and their strength steps round clockwise: the
  leading spoke whole, then, going back against the direction it travels, 0.82, 0.65, 0.5, 0.38,
  0.32, 0.28 and 0.25 of the ink, in light and dark alike. The lead moves on by one spoke every
  eighth of a second, a round a second, each step at once with nothing between, and every spinner
  on the screen is at the same step, taken from the clock. It steps only while the menu or window
  it is in is on the screen. Under Reduce Motion it is still, the top spoke leading and the fade
  shown.
- **Never animated:** keyboard focus moving between the menu's rows, hover, the elapsed time,
  output lines as they stream, the palette when the appearance changes, windows opening and
  closing, a window's frame shrinking, and the menu panel opening, which are the system's.

## Color roles

### The Graphite tokens

The palette is the canvas's Graphite tokens, `graphite-light/*` in light and `graphite/*` in dark.
A token keeps its job in both appearances; only its value changes. A value with a two-digit alpha
is the tone at that opacity over what it sits on.

| Token | Light | Dark | Its job |
|---|---|---|---|
| `canvas` | `#f1f5f9` | `#12151b` | A window's ground, under its panels |
| `surface` | `#ffffff` | `#1a1e26` | A panel, the title bar, the footer, a secondary button, and the menu where [glass](#glass) is solid |
| `raised` | `#e2e8f0` | `#262b36` | A selected row, a tile, the window controls, an off switch's track, a neutral badge |
| `inset` | `#f8fafc` | `#151820` | Code and output lines, a notice, a segmented switch's track |
| `edge` | `#cbd5e1` | `#313745` | Every hairline: a panel's border, the bar's and footer's rules, a divider |
| `control-edge` | `#94a3b8` | `#6b7389` | A secondary or small button's border, a field's, an off switch's knob |
| `ink` | `#0f172a` | `#eef1f8` | Titles and strong words |
| `body` | `#334155` | `#d2d7e4` | Values, sentences, a button's label, code |
| `muted` | `#475569` | `#99a1b7` | Labels, captions, meta lines, section labels, glyphs that carry no state |
| `action` | `#1e293b` | `#dfe3f0` | The primary button and an on switch's track |
| `action-text` | `#ffffff` | `#161a22` | Text and a knob on `action` |
| `ok`, `ok-bg` | `#047857`, `#ecfdf5` | `#34d399`, `#10b98129` | Done, passed, connected, the runtime running |
| `warn`, `warn-bg` | `#92400e`, `#fffbeb` | `#f59e42`, `#f59e4229` | Needs the person, changed, waiting |
| `danger`, `danger-bg` | `#b91c1c`, `#fef2f2` | `#fb7185`, `#f43f5e24` | Failed, refused, a deletion's words |
| `danger-border` | `#fecaca` | `#f43f5e52` | A danger panel's border |
| `danger-fill`, `on-danger` | `#b91c1c`, `#ffffff` | `#be123c`, `#ffffff` | A destructive button and its text |

The light pages set the text on a destructive fill in `graphite/on-danger`, which has no light
counterpart.

### The roles the surfaces draw with

The theme's roles are each one Graphite token. A role that had no Graphite counterpart takes the
nearest one, named here so a later design can give it its own:

| Role | Token |
|---|---|
| Pane, a window's ground | `canvas` (the stop question sits on `surface`, the menu is [glass](#glass)) |
| Quiet fill: the title bar, the footer, a box | `surface` |
| Sidebar, a quiet fill or a track | `raised` |
| Selected row | `raised` |
| Rule | `edge` |
| Control border | `control-edge` |
| Ink | `ink` |
| Secondary ink | `muted` |
| Accent: the primary fill, a link, an on switch | `action`, with `action-text` on it |
| Attention, success, failure | `warn`, `ok`, `danger` |
| Their soft fills | `warn-bg`, `ok-bg`, `danger-bg` |
| A diff's added and removed lines | `ok-bg`, `danger-bg` |
| A diff's row between two hunks, "⋯" with no mark or fill | `muted` |
| The code and output box, its text, a standard error line | `inset`, `body`, `danger` |
| Control ink, a rule inside the code box | `edge` |

Graphite has no accent hue: what the earlier pages drew in blue (a link, a chosen policy's
outline, a proposed state's words) takes `action` or `ink`, as each surface's artboards draw it.

### States

A state's badge carries its label, so color is never the only signal: its words at 11 medium in
the tone (`ok`, `warn` or `danger`) on the tone's fill (`ok-bg`, `warn-bg` or `danger-bg`), a
neutral one in `muted` on `raised`, at radius 4, 8 across and 4 down, led by a 14 point glyph 6
before the words where the canvas draws one: check for done, close for failed. A list row's
status line takes the text color of its tone. A dot leading a row is the tone's ink at 6 points,
and always sits beside words that say the same thing.

### Code and output

- **Code lines** sit on `inset` inside their panel, 20 across and 12 down, in the monospaced face at
  12 in `body` on lines twice their size, the line numbers in `muted` right-aligned 16 before the
  lines.
- **Output lines** sit on `inset`, 20 across, at 12 on lines twice their size: standard output in
  `body`, a standard error line in `danger` on `danger-bg` across the panel's width, every row of
  a wrapped line included.

### Contrast

Every text role meets 4.5 to 1 against every surface it is drawn on, in both appearances: `ink`,
`body`, `muted`, `ok`, `warn` and `danger` on `canvas`, `surface` and `inset`; `ink` and `muted`
on `raised`; `action-text` on `action`; `on-danger` on `danger-fill`; and each tone on its own
fill laid over `surface`. Rules and dots are decoration beside words and are not held to a ratio.

## Type

Inter (`graphite/font`) sets every word Overcoil writes, in its regular, medium and semibold faces
(400, 500 and 600), and the [wordmark](#the-brand) takes its bold face (700) for its first part,
the only weights the canvas uses. The app bundle carries the four faces from the Inter release
with their SIL Open Font License, in `Contents/Resources/Fonts`, and registers
them for itself at launch; nothing is installed in the system's fonts. Quoted data (a path, a
name, a key, code and output) is set in the system's monospaced face (`oc/mono`: ui-monospace,
SFMono-Regular, Menlo).

| Tier | Size, weight, line height | Used for |
|---|---|---|
| Title | 22 semibold, tracking -0.5, 1.25 | A window's page title |
| Dialog title | 15 semibold, 1.4 | The stop question's title |
| Wordmark | 15, "Over" bold and "coil" regular, tracking -0.3, 1.45 | The [wordmark](#the-brand) at the menu's head |
| Body | 13, 1.45; 13 medium for a strong line, a button's label and the bar's title; 13 semibold for a panel's title | Values, sentences, rows |
| Summary | 13, 1.6 | A page's summary and a panel's sentence |
| Small | 12, 1.45 | Meta lines, captions, counts, a small button's label in medium |
| Notice | 12, 1.67 | A notice's words |
| Footer note | 12, 1.5 | A footer's sentence |
| Badge and section label | 11 medium, 1.45 | A state's badge, "Needs you · 2" |
| Mono | 12, 1.45; code and output lines at 2 | Field values, identifiers, paths, code, output |

Monospaced text quotes data as it exists; proportional text is Overcoil's own voice. A line height
is a box: what it adds over the face's own line, its ascent and descent each rounded to a point, is
split above and below the text, as the canvas's line boxes center it, and a paragraph's lines
stand their line height apart. A rule on a box's edge sits outside its padding and adds a point to
the box, as the design's borders do; a bar of fixed height, the title bar, holds its rule inside.
A paragraph breaks greedily: each line takes every word that fits, and a last line may hold one
word alone.

A footer's note and a notice's words that run to more than one sentence set each sentence on a
line of its own, as "Approves this exact version." over "Changing the file asks again."; a
sentence too long for its width breaks within its own lines. The core's words carry the line feed
between the sentences, and the shell draws them as they come.

## Spacing and radii

- **Spacing** uses the shared scale: 2, 4, 6, 8, 10, 12, 16, 20 and 24. A window's body pads 24
  and its blocks sit 20 apart; a footer pads 24 across and 16 down; a panel's list pads 20 across
  and 16 down with its rows 12 apart, and its heading 20 across and 12 down.
- **Radii** are the canvas's three, `graphite/radius-sm`, `-md` and `-lg`: 4 a badge and a small
  mark; 6 a button, a field, a row's selection, a tile and a line inside a table's row; 8 every
  box a window's body holds, a panel, a table, a notice, a refused approval's box and a warning
  note alike. A window is 10, and the menu takes the system panel's corner ([Glass](#glass)).
  Dots and switches keep their circular ends.

## Components

### Icons

The glyphs are Wonder's icons ([aquila-lab/wonder-icons](https://github.com/aquila-lab/wonder-icons),
MIT, its notice in the repository's `THIRD_PARTY_NOTICES.md`): filled outlines with 1 point lines
on a 16 point grid, drawn in the ink their place gives them. Above 16 a glyph takes Wonder's 20
point drawing where the canvas uses one (list, key, link, recent, contrast, settings, log-out,
pencil, file, folder and folder-plus); any other is its 16 point drawing scaled, as Pause all's
and Run again's are at 18. Two marks are not Wonder's: the Touch ID fingerprint, Lucide's (ISC,
its notice beside Wonder's), stroked 2 on the 24 point grid at the sizes it has always had, and
the [spring](#the-brand).

Where the set has no icon, a stand-in is built from its shapes:

- **Enable** is the circled check, `wonder/circle-check` on the canvas: minus-circle's ring with a
  check stroked 1, `M 5.4 8.2 L 7.25 10.05 L 10.6 5.8`, in place of its bar.
- **Hiding a revealed value** is the eye struck through with unlink's slash.
- **A link a routine reports** leads with external-link, the set having no arrow up and right.

| Place | Icon | Size |
|---|---|---|
| The menu's foot rows: Commands, Secrets, Connections, Schedules, Appearance, Settings, Quit | list, key, link, recent, contrast, settings, log-out | 18, the 20 point drawing |
| A Needs you tile: a secret, a changed version, a new one, a client, a request, an offer | key, pencil, file, link, circled check, play | 18, the 20 point drawing where there is one; Touch ID's fingerprint stays 14 |
| A Needs you row's chevron; a Running row's spinner | chevron-right; loader | 16; 18 |
| A command row's line about its run: under way, finished, failed or cancelled | loader, check, close | 12 |
| A Recent row's mark | check, close | 14 |
| A Commands folder's header; setup's folder tile | folder | 16; 20; both the 20 point drawing |
| The Commands window's switch heads: Raycast, Deck | command, grid | 14 |
| A row's icon buttons: Run or Resume, a Run just pressed, Stop, Allow several runs at once, Disable, Enable, Archive, Replace value or Edit timing, Delete, Disconnect, Pause | play, loader, square, copy, minus-circle, circled check, archive, pencil, delete, unlink, pause | 16 |
| A secondary button: Add folder…, Pause all or Resume all, Run again, a result's Stop | folder-plus, pause or play, retry, square | 18 |
| A ghost button, Fix with's split button and its menu's Copy fix prompt, Get started | copy, terminal and chevron-down, copy, arrow-right | 16 |
| A notice: Secrets and Save a secret, Connections, Schedules | key, info-circle, recent | 16; the Commands window's is the fingerprint at 16 |
| A refused approval's box | warning | 16 |
| A badge's mark; a flow step's done or failed mark | check, close | 14 |
| A stopped flow step; a clean-up step that runs | square; loader | 12; 16 |
| A list of what a grant can and can't do, a result's checks, an import's rows | check, close | 16 |
| A panel heading's Open file and the code's toggle; a link a routine reports | external-link, chevron-down or chevron-up; external-link | 14 |
| The pager; a folded output; a select's chevron | chevron-left and chevron-right; chevron-right; chevron-down | 16 |
| A card's button: Try it, Open System Settings; setup's checkbox; a connected card | play, external-link; check; check | 16; 14; 16 |
| Setup's next steps: an agent, Raycast, Stream Deck; a revealed value's Show or Hide | terminal, command, grid; eye or the eye struck through | 16 |
| The Full Disk Access drag-in panel's close | close | 16 |

### Chips and badges

A state is a badge ([States](#states)); a count is small text in `muted`. Flow risk, grant and
agent-fed markers retain their distinct provenance treatments and labels.

### Buttons

Every button's whole frame is its hit target, and a button never stretches to fill a row's width.
A window's buttons are 36 high at radius 6, 12 across inside their 1 point border, their labels at
13 medium, a glyph 8 before the label: the fingerprint at 15, a secondary's [icon](#icons) at 18
and a ghost's at 16:

| Style | Look | Used for |
|---|---|---|
| Primary | `action` with its border in `action`, the label in `action-text` | The one decision of a page or window |
| Secondary | `surface` inside a `control-edge` border, the label in `body` | Decline, Cancel, Back, the second choice |
| Destructive | `danger-fill`, the label in `on-danger` | Confirming a deletion |
| Ghost | No frame, 8 across, the label in `body` and its glyph in `muted`, hanging 8 into the footer's padding | Copy details, a question's Cancel |
| Small | 28 high (32 on a card, 24 compact), 10 across (8 compact), on `surface` inside a `control-edge` border, the label at 12 medium in `body`, or `danger` for a deletion, the 14 point fingerprint 6 before it; a question's decision in place takes `action` with `action-text`, or `danger-fill` with `on-danger` for a deletion, and no border | A row's Replace, Delete, Allow; Replace's Save, a deletion's Delete; a waiting Commands row's Review on `action` |
| Icon | 28 square, on `surface` inside a 1 `control-edge` border at radius 6, a 16 point [icon](#icons) centred in `body`, Enable's in `ink` and Delete's in `danger`; a setting that is on filled `action` with no edge, its icon in `action-text`; 6 apart at the end of their row; off at 40 percent opacity; its name its tooltip and what a screen reader says | A row's own actions: a Commands row's Run (play, the loader at full opacity from its press until the runtime answers, and Stop's square while a run is under way), Allow several runs at once (copy, filled while on), Disable (minus-circle), Enable (the circled check) and Archive (archive); a Secrets row's Replace value (pencil) and Delete (delete); a Connections row's Disconnect (unlink); a Schedules row's Edit timing (pencil), Pause (pause) and Resume (play); and a menu's running row's Stop (square), with neither fill nor edge until the pointer is on it, then on `raised`, its icon in `muted`. What confirms or completes a step stays a text button: Save, Cancel, Done, Approve, Decline, a deletion's Delete or Remove, Allow, Connect, Restore, Pause all, a folder header's Show in Finder and Remove, and the small ghost links |
| Small ghost | 24 high, 8 across, radius 4, no frame, the label at 12 medium in `body`, underlined | A line's Withdraw, Install plugin, Update plugin |

A button that is off keeps its frame and takes `muted`; a primary that is off is `raised` with its
label in `muted`, so a person can still read what is unavailable.

A primary button that asks for Touch ID carries the fingerprint glyph before its label, except the
review's Approve this version and the recovery's Recover, which the design draws plain, the line
near them saying why Touch ID is asked. No label holds an ellipsis. A button that opens a panel,
a menu, a question or a sheet names what it does ("Add folder", "Change", "Remove", "Fix with"),
as the decision's own button names the decision ("Approve this version", "Approve and widen",
"Approve and re-acknowledge 3 flows", "Allow and turn on"), and a word for something under way
ends plainly ("Connecting", "Installing Codex", "Asking"). An ellipsis marks only content cut
short.

A copy control shows confirmation for 2 seconds after the system accepts the write, then reads
as before. A later press ends the previous confirmation at once. A rejected write or an answer
to an earlier press shows no confirmation. A pinned confirmation takes priority over hover help. A text button and a menu row (Copy details,
Copy fix prompt, Copy link) read "Copied", with the check in place of the copy glyph where they
draw one, the change crossfading in place. An icon button (Copy path) draws the check in place of
its copy glyph and shows "Copied" as its tooltip at once, without waiting for the pointer, on
`raised` in place of the tooltip card's `surface`. A link's card, whose menu closes with the
press, shows "Copied" as its tooltip the same way. The canvas draws them as **Result Copied Light**,
**Result Copied Dark** and **Icon Button Copied Light**.

### Panels and notices

- **A panel** is on `surface` inside a 1 `edge` border at radius 8. A heading, when it has one,
  sits 20 across and 12 down over a 1 `edge` rule: its title at 13 semibold in `ink` and, at its
  end, a caption at 12 in `muted` or a link. Its property list pads 20 across and 16 down, its rows
  12 apart with no rule between them: the label at 13 in `muted` at the start, the value at the
  end in `body`, at 13, or 12 in the monospaced face for quoted data, a state as its badge.
- **A notice** sits at the top of what it speaks for, directly under the summary and above the
  list or the field, and keeps to one short sentence or two, [each on its own line](#type). It is
  on `inset` inside a 1 `edge` border at radius 8, 16 across and 10 down: a 16 point glyph in
  `muted` and its words at 12 in `muted` at 1.67, 12 apart, centred on each other. The Secrets
  window's glyph is the key, the Commands window's the fingerprint, the Connections window's
  info-circle, the Schedules window's recent and Save a secret's the key.
- **A table** (the Secrets, Commands and Connections windows) is a panel with a 1 `edge` rule
  under each row, the last row's beside the panel's own edge; a row is at least 57 high, 20
  across. A command's line about its run leads with a 12 point mark, 6 before its words at 12 in
  `body`: the loader in `body`, a check in `ok`, close in `danger`, or in `muted` for a cancelled
  run. The Commands window's header and "Archived · N" are bars 36 high on `raised`, their
  rule inside, 20 across, at 12 medium in `body`, and its archived rows have no rule. Its header's
  columns sit 12 apart over the rows' own: "Command" filling the row, then a head 76 wide over
  each switch, its 14 point mark (Raycast's command, Deck's grid) and its name at 12 semibold in
  `ink`, 6 apart and centred, then the actions' 144. A folder's header recedes behind the rows:
  on the table's `surface` over its rule, 20 across and 8 down, its parts 6 apart, each on a 16
  point line: the folder at 16 (its 20 point drawing) in `control-edge` in light and `muted` in
  dark, then at 11 in `muted` the name in medium, the path in the monospaced face and the count,
  and at its end Show in Finder and Remove, bare words at 11 medium in `muted` with neither fill,
  edge nor padding, 16 apart, Remove ending where the rows' actions end.
  The Secrets window's add row sits on `inset` over its rule at the top of its table, 20 across
  and 12 down: the name field 150 wide, the secure field filling the rest and Save, 8 apart on one
  line, and the hint at 12 8 under them.
- **A field** is inside a 1 `control-edge` border at radius 6, 12 across, its words and its
  placeholder at 13, the placeholder in `muted`: Replace's secure field and the add row's two
  fields 32 high, on `surface` in light and `canvas` in dark, the add row's name and its
  placeholder in the monospaced face at 12; Fix with's note 64 high, 10 down, on `surface` in light and `inset`
  in dark.
- **A danger panel**, a question asked in place before a deletion, is on `danger-bg` inside a 1
  `danger-border` border at radius 8, 16 in: its title at 13 medium in `ink` over its sentence at
  12 in `body`, 4 apart, then its small buttons at its end, 12 under them, the deletion on
  `danger-fill` in `on-danger`. The Commands window asks whether to remove a folder in a band
  across its table instead, under the folder's header, and whether to stop a run in the same band
  under its command's row: on `danger-bg` with a 1 `danger-border`
  rule under it, 20 across and 12 down, with the same words and buttons. Stopping a run asks in
  the same words' style ([core-screens.md](core-screens.md#stopping-a-run)): in the menu a box
  under the run's row, on `danger-bg` inside a 1 `danger-border` border at radius 6, 12 across and
  10 down, its title and sentence 2 apart and its buttons 10 under them, 8 apart at its end; in a
  result a strip across the window between its body and its footer, on `danger-bg` with a 1
  `danger-border` rule over it, 24 across and 12 down, its title and sentence 4 apart and its
  buttons 12 under them. Its Cancel is a small button and its Stop a small one on `danger-fill`
  in `on-danger`.

### List rows and section labels

- **Section labels** use the uppercase section tier, with their count and generous separation
  from the previous group. A section in a pane or a sheet opens with a hairline across its top,
  20 above its label, and 12 from the label to its content.
- **Command rows** pad 12 across and down, with no minimum height. The title sits above a status
  sentence 4 below it, and the action sits at the trailing edge. Selected rows use the
  selected-row fill, radius 6; hovered rows use the hover fill. Unselected rows have a bottom
  hairline. The text and action remain separate controls, with the existing accessible selection
  and state words.
- **Rows of a list of items** (Needs you, runs, schedules, a sheet's choices) set their title in
  the row-title tier over their detail, 4 below at 12 in the secondary ink and line height 1.625,
  with the action at the row's top end. They pad 16 down and none across, with a hairline under
  each; a selected one takes the selected-row fill, radius 6, 12 in on every side and no rule.
- Command rows lead with their title. Needs you's rows are item rows with no glyph; a detail may
  wrap to two lines. Exceptional states keep their words and tones.
- **Can't-run rows** keep their title in strong ink and their status at full contrast. A disabled
  action keeps its reason; selection never changes what an action permits.

### Grouped lists

Facts are label and value rows 12 apart with no rules and no enclosing card: the label at the
start in the secondary ink, the value at the end, right-aligned, taking at most 65 percent of the
row; 13 with 16 between them in a pane or a sheet, 12 with 12 between them in the inspector.
Grouped rows that hold a control keep a label column at 13 in the secondary ink, their value and
optional native control, 12 above and below, with a hairline between rows; Settings rows pad 16
and keep a title over supporting text. Whole rows remain clickable where they were controls. No
field or action is hidden to simplify the presentation. Author and routine claims retain their
labelled provenance treatment.

### Toggles, steppers and radio lists

- **Toggle:** 32 by 18 with 2 inside: on, an `action` track with a 14 point knob in `action-text` at its end; off, a `raised` track inside an `edge` border with a 12 point knob at its start, `surface` inside a `control-edge` ring.
- **Stepper:** one control border, radius 5: the value 36 wide in the monospaced face, then − and +
  each 28 wide on the quiet fill with a hairline between them. A step past a bound is off.
- **Radio list:** one option per row, a title over a one-line explanation. The title starts with
  its mark as text in the title's own face, size and ink, a space before the words: "●" chosen,
  "○" not, as in "● Ask me first" and "○ Start over". An option that isn't offered sets its title
  in the secondary ink, with the reason it isn't offered as its explanation. A chosen policy row
  also has the selected fill and an accent outline. A checklist row marks its title the same way
  with the ballot box with check, U+2611, checked and the empty ballot box, U+2610, not, as the
  reapproval's rows do. The flow sheets' clean-up and running
  flows choices keep a drawn ring.

### Claim provenance

The rule the design rests on: what Overcoil observed or resolved is visually apart from what an
author or a routine says (`ARCHITECTURE.md` §4.8, §7.1).

- **Overcoil's facts** sit directly on the pane in labelled, ruled sections, code blocks and
  logs: paths, digests, resolved invocations, grants, run records and captured output.
- **The file's or the routine's words** take the surface's own type and color, and are set apart
  by what names them: a quoted sentence in curly quotes, "Routine reports" over a reported
  outcome beside the observed one, a check in the Checks panel, a file or a link in a card or a
  panel of its own, headed by the name the routine gave it.
- **Nothing crosses.** Overcoil never restates a routine's or author's claim in its own voice, in a
  headline, a status line or a toast; it says who said it and quotes it.

### The outcome pair

Two equal ledger columns side by side, never merged into one verdict and without enclosing cards.
The compact form sets them 16 apart, each label at 11 in the secondary ink over its outcome at
13, 4 below; the run's larger form separates them by space:

- **Overcoil saw**: its label and the process outcome in ink.
- **Routine reports**: its source label and task outcome in the core's tone. The run's larger
  form uses the 22 point screen tier and retains diagnostic or tally text. Missing or invalid
  reports keep their explicit reason.

Process facts remain under the observed outcome. On a completed run the routine's words and
its separately labelled checks follow the ledger. Checks retain their pass/fail words, evidence
and source. Output occupies the document width; files and run metadata follow it. A process
that never started has no invented routine report. Flow results use the same ledger and checks.

### File cards

A file a routine names, in a panel 16 across and 14 down:

- a 32 tile on `raised` at radius 6 with the file glyph at 16 in `body`;
- 12 after it, the file's name at 13 medium in `ink` over its folder at 12 in the monospaced face
  in `muted`. With no folder to name there is no second line, and the name is centered beside the
  tile;
- Open at the end, 32 high on `surface` inside a `control-edge` border at radius 6, 12 across, its
  label at 13 medium in `body`.

### A file's text

The text of a file a result shows in full ([core-screens.md](core-screens.md#run-result)), in a
panel, drawn in **Result Message**:

- **The heading:** the routine's label for the file, or the file's name, at 13 semibold in `ink`, 20 from the start, and the card's Open
  16 from the end, 10 above it and 10 below, over a 1 `edge` rule.
- **The text** at 13 in `body`, in Inter, line height 1.6, 20 across and 16 down. It wraps, keeps
  the file's line breaks, can be selected, and never scrolls on its own: a long one is
  [folded](#folded-text), and the window's body scrolls when what shows is tall.

### Folded text

A long text shows its first lines, or long output its last ones, over a row that shows it whole,
drawn in **Result Flow**. [core-screens.md](core-screens.md#run-result) says how many lines each
shows.

- **The fade:** the last 48 points of a folded text fade to nothing, by a mask on the text, so what
  is behind it shows in both appearances. Output, whose lines are cut at the top, has no fade.
- **The row,** inside the panel at its end, over a 1 `edge` rule: 40 high across the whole panel, 20
  across inside, its label at 12 medium in `body` and at its end chevron-down at 16 in `muted`, or
  chevron-up once the text shows whole. All of it takes the press, on `raised` under the pointer.
  A screen reader hears a button with its label and "Collapsed" or "Expanded".
- A text that shows whole anyway has neither.
- Showing and folding move on `reveal`, the text's top where it is. Folding brings the panel's
  heading back to the top of the body when it had scrolled away.

### A flow's steps

A flow's steps in its result ([core-screens.md](core-screens.md#run-result)), drawn in **Result
Flow**: a panel headed "Steps", its rows 12 apart, each a check's row. The mark is 16: check in
`ok`, close in `danger`, or minus-circle in `muted` for a step that didn't run. 10 after it, the
step's title at 13 in `body` with how it settled at the end at 13 in `muted`, and 2 below them its
routine's summary at 13 in `muted`, wrapped. A row that opens a result ends in a 16 chevron in
`muted`, whose room the others keep.

While the flow runs, drawn in **Result Flow Running**, the heading's end says how many are done, at
12 in `muted`. A step under way has the loader at 16 in `body`, turning, its title in `ink` and how
it stands at 12 in `body`, its digits monospaced. One that hasn't started has a 12 ring in
`control-edge` in the mark's 16, its title in `muted` and "Not started" at 12 in `muted`, and so has
a poll between two checks, whose work is elsewhere. Under a running step its latest line is at 12
in `muted`, 2 below the title, on one line, and a new one crossfades with it, drawn in **Result
Long Step**. Every row is as high whatever its step does, so none moves but for a latest line or a
summary that arrives.

A step's result opened from there starts with the back row, 8 over the chip: chevron-left at 14 in
`muted`, 6, then the flow's title at 12 medium in `muted`, in `ink` under the pointer. A screen
reader hears "Back to" and the title.

### Link buttons

How a link a routine reports is drawn on its result: as a [file's card](#file-cards), with

- external-link, 16 square, on the tile;
- the routine's label in the name's place, as plain text with no quotes;
- the link's host in the folder's place, which Overcoil reads from the address: the one part that
  says where the link really goes;
- "Open", which a screen reader hears as the label and the host it opens.

The card's tooltip is the whole address, and its context menu has Copy link. Open opens the
address through the operating system and never inside Overcoil; nothing else in the app opens a
routine's address.

### The Touch ID area

A decision that needs presence (`spec/policy/presence.md`) says where it stands in its page's
[footer](#the-windows), in place of the footer's own sentence, and macOS draws the Touch ID dialog
itself, with its own password fallback and its own cancel. The decision window's pages, the
recovery and the re-approval among them, and the windows' decisions all do this.

| State | The footer shows |
|---|---|
| Ready | The page's sentence, its dismissal and its primary button, which names the decision ("Approve", "Allow", "Recover"), with the fingerprint glyph as the buttons above say |
| Waiting | "Waiting for Touch ID" in `warn`, every choice drawn and off |
| Sending | No sentence, a small spinner before the choices, every choice off |
| Cancelled | The ready state again, with no message. Nothing was sent |
| Failed | The ready state again, with the core's sentence in `danger`: "Overcoil couldn't confirm it was you, so nothing was sent." The platform's own error text never appears |
| Refused | The ready state with the refusal's sentence, as [core-screens.md](core-screens.md#refused-decisions) words it, in `danger`. Nothing changed |

A decision that needs no presence uses the same footer with no glyph on its primary button.

### Toasts

A transient confirmation of something the person just did: `#1d1d22`, radius 10, 400 wide,
padding 12 by 16, the shadow `0 8 24` at `rgba(10, 10, 30, 0.25)`, centered at the bottom of the
pane it concerns, 18 above its edge. A 14 check in `#7fd69a`, one sentence of white 13, and at most
one action in `#9ab8f0` 12.5 medium. It stays until the person's next action and is announced by
the screen reader once. A toast only confirms; it never carries a claim, an error or the only way
to do something.

### Banners

The setup reminder is a ruled row across the list pane under the toolbar, 28 across and 12 down:
its plain progress count, its title and its next step in one line at 12 in the secondary ink, then
Continue and dismiss in the accent at 12 at its end. The lockdown banner is the removed fill
`#fcebe8` with a 2 point `#a32a18` rule at its left edge and no radius, 20 in: a lock and its title
at 18 medium in `#a32a18`, its cause and when it was observed at 12 in the secondary ink, and its
action as a secondary button at its end. Recovery keeps its explicit state words and action on
its success surface. A banner never claims that an absent runtime is running.

## A flow's steps

A flow's steps show as a list in a panel, 8 in, the way the Waiting step page draws them: each
row 40 high at radius 6, 12 across, its 20 point mark, the step's child title at 13 and, at the
row's end, its duration, its routine's summary or its state at 12 in `muted`. A step done is a
14 point check in `ok` on `ok-bg` and its title in `body`; one that failed, close at 14 in `danger` on
`danger-bg` with "Failed" in `danger`; one a stop kept from finishing, a 12 point square in
`danger` on `danger-bg`; the one waiting, its number at 11 semibold in `action-text` on `action`,
with "Waiting" at 12 medium in `warn`; a clean-up step that runs, the loader at 16 in `ink`; and
one not reached, its number at 11 medium in `muted` inside a 1 `edge` ring, its title in `muted`.
The step the page is about, the one waiting or the clean-up step that runs, sits on `raised` with
its title at 13 medium in `ink`. A stopped flow's clean-up steps follow under their label at 11
medium in `muted`, 12 across, 12 above and 6 below. A state is never shown by its mark's color
alone.

## The brand

Overcoil's mark is a coil spring on the 24 point grid, stroked with round ends and no fill. Drawn
in two tones, its back segments go first in the dim color and its front ones cross over them in
the bright one:

- **Back:** `M 5 5.5 C 5 3.8 19 3.8 19 5.5`, `M 5 9.3 C 5 11 19 11 19 12.7` and
  `M 5 16.5 C 5 18.2 19 18.2 19 19.9`.
- **Front:** `M 19 5.5 C 19 7.2 5 7.6 5 9.3` and `M 19 12.7 C 19 14.4 5 14.8 5 16.5`.

In one color, as the [menu bar icon](#the-menu-bar-icon-and-menu) and Stream Deck's category icon
draw it, the segments join into one line in the order they run.

In the [app icon](#the-app-icon), and nowhere else, the spring stands on a tile in one of two
styles, by the appearance it is drawn in:

- **Light,** in the light appearance: a 160 degree linear gradient from `#ffffff` to `#e2e8f0`
  inside a 1 `graphite-light/edge` border, its back segments `#94a3b8` and its front ones
  `#1e293b`.
- **Slate,** in the dark appearance: `graphite-light/action`, `#1e293b`, inside a 1
  `graphite/edge` border, its back segments `#64748b` and its front ones `#ffffff`.

At the menu's head the spring stands bare, with no tile, border or radius: 20 across, stroked 2.6
with round ends, its front segments in the wordmark's ink, `ink`, and its back ones in the same
ink at 40% opacity.

In setup's welcome heading it stands bare the same way, 28 across, stroked 2.6, between
"Welcome to" and the wordmark.

At the head of Stream Deck's key settings it stands bare too, with no tile, border or radius: 16
across, 6 before the title, stroked 2.6 with round ends, its front segments in `graphite/ink` and
its back ones in the same ink at 40% opacity.

The wordmark is "Over" in Inter bold directly followed by "coil" in Inter regular, in one ink with
no space between them; at the menu's head it is 15, tracked -0.3, 8 after the spring, and in
setup's welcome heading 26, tracked -0.6, 6 after it.

## The app icon

The icon macOS shows for `Overcoil.app` in Finder, Login Items, Activity Monitor, the Full Disk
Access list and the Dock when the person keeps it there, and the one the [drag-in panel](core-screens.md#step-3-of-4-permissions) draws
from the bundle: the spring on the brand's tile, the canvas's "App Icon Light" and "App Icon Dark",
the light style in the light appearance and the slate style, with no border, in the dark. On the
canvas the tile is 208 square at radius 46 with the spring 150 across, stroked 1.9.

Its source is `apps/macos/Overcoil/AppIcon.icon`, the Icon Composer document macOS's
appearance-aware icons take: the tile is the shape macOS gives every icon on its grid, the light
style's gradient a layer of its own over the slate fill, hidden in the dark appearance, and the
spring a layer drawn from `spring-light.svg` or `spring-slate.svg` by appearance, 150/208 of the
tile across, with no glass, specular highlight, translucency or shadow of the document's own.
Where macOS shows no icon by appearance, it shows the light one, which the build also compiles
into `AppIcon.icns`; the runtime helper carries that file.

`apps/macos/Overcoil/AppIcon.svg` and `AppIconSlate.svg` draw the two styles flat on the macOS icon
grid of a 512 canvas, for the places that take an image rather than the icon: the tile 412 square,
50 in from every edge, at radius 92, the light one inside a border 1/208 of the tile, the spring
150/208 of it across, and under it the canvas's shadow, `0 8 20` at `rgba(15, 23, 42, 0.18)` for
the light one and `0 6 16` at `rgba(15, 23, 42, 0.25)` for the slate one, scaled with the tile.
The offscreen snapshot of the drag-in panel draws the light one; the Stream Deck plugin's icon is
the slate one.

## The menu bar icon and menu

The icon and the menu ([core-screens.md](core-screens.md#the-menu)).

- **The icon:** the Overcoil glyph, the [spring](#the-brand) as one line on the 24 point grid,
  drawn as a 16 square template image stroked 2.4, in a slot the menu bar sizes. Running makes
  the coil flow: the line at 30% opacity, with a solid segment a third of its length (a dash of 34
  on a path of 100) over it, moving along the line from its start to its end and on from its start
  again, one loop in 1.8 seconds, linear, at 30 frames a second; the canvas's three frames are the
  dash offsets 0, -33 and -66. Where nothing moves (Reduce Motion, and the canvas's tile) it is the
  frame at -33. Idle, the coil is solid and nothing moves or is redrawn. Needs you adds a badge 8
  across at its upper right, reaching 1 past its end and 2 above its top, ringed 1 in the menu
  bar's own color so it reads apart from the glyph, on every frame. Every state is the same size,
  18 by 20, the 16 square with the badge's reach kept on both sides so the coil sits at the
  image's middle, with no number. All of it is one template image, the 30% its alpha, so macOS
  tints it with the glyph.
- **The menu:** 368 wide, [glass](#glass) throughout on `glass-menu` in the system's panel, which
  gives its corner, its edge and its shadow; where Overcoil draws its frame, over the snapshots'
  backdrop, radius 16 inside a 1 `glass-edge` border with the `glass-highlight`, and the shadow
  `0 18 40` at `rgba(15, 23, 42, 0.14)` in light and `rgba(0, 0, 0, 0.5)` in dark. Its head pads
  16 across, 14 above and 12 below over a 1 `edge` rule: the [brand's](#the-brand) bare spring, 20
  across, then 8 after it the wordmark at 15 in `ink`, heard as "Overcoil", on a row at least 24
  high, the badge's height. Only while the runtime doesn't answer does the row end in its state,
  `danger`'s badge with a 6 point dot before its word, so the head's height never changes. Each
  section after the head opens under a rule. A section label is 11 medium in `muted`, with its
  count after a middle dot, "Needs you · 2".
- **Rows** are 8 in from the menu's edges, radius 6, 8 round a Needs you row's parts and 8 across
  and 6 down for the others, 12 between a row's parts, on `raised` while the keyboard is on one.
  A Needs you row leads with a 28 square tile at radius 6 holding an 18 point glyph of what waits
  (a secret's key on `warn-bg` in `warn`, a changed version's pencil on `raised` in `body`), its
  title at 13 medium in `ink` over its line at 12 in `muted`, and a 16 point chevron in `muted` at
  its end. The notifications row has the warning glyph on `warn-bg` in `warn` and, in the chevron's
  place, a button 28 high at radius 6, 10 across, its label at 12 medium in `ink`, or "Asking" at 12
  in `muted`. A Running row takes the same layout with no tile: [the spinner](#motion) at 18 in `ink`,
  with no fill behind it, centred in the 28 square a tile takes, the command at 13 medium in `ink` over its line at 12 in `muted`, its digits all of one
  width, and Stop's 28 square centred on the row's height, its square ending where the chevrons
  do. The question Stop asks sits under it, 16 in from the menu's edges. A Recent row leads with a 20 point mark at radius 4, a 14 point check on `ok-bg`
  in `ok`, close on `danger-bg` in `danger`, or, for a run a stop cancelled, close on `raised` in
  `muted`; the command at 13 in `body`, and its line, when it ended and who started it, at 12
  in `muted` at its end, in `danger` for a run that failed or didn't start. The foot's rows are 32 high,
  8 across, each an 18 point glyph in `muted` 10 before its label at 13 in `body`, and its count at
  12 in `muted` at its end: Commands led by list, Secrets by the key, Connections by link,
  Schedules by recent, Appearance by contrast with its switch (36 high, [glass](#glass) as the menu
  is: a full pill on `glass-control-track`, 2 in, its options 2 apart, each a full pill at 12, 10
  across and 2 down, the chosen one on `glass-control-thumb` at 12 medium in `ink`, the others with
  no fill in `body`; where the glass is solid, an `inset` track inside an `edge` border at radius
  6, 2 in, its options at 12, 8 across and 2 down at radius 4, the chosen one at 12 medium in `ink`
  on `surface` inside an `edge` border, the others in `muted`; its thumb moves as
  [Motion](#motion) says),
  Settings led by settings with "⌘,", and Quit Overcoil led by log-out with "⌘Q", the two shortcuts at 12 in
  `muted` aligned to the right of a column 24 wide.

The icon's tile on the canvas, behind the glyph, is `surface`; in the menu bar macOS draws it.

## Appearance

Overcoil draws in the Mac's light or dark appearance and changes with it, unless the settings
file's `appearance` is `light` or `dark` ([settings-file.md](../storage/settings-file.md#what-a-key-means)),
which the menu's Appearance switch sets. It is a preference: it takes no Touch ID and changes
nothing a command can reach.

- **Every app surface has a dark design.** The menu bar icon and menu, each page of the decision
  window, the Secrets window, the Commands window, the Connections window, the result view with Fix with, and setup are drawn in dark on the
  canvas page **Engine app (Graphite dark)**, beside their
  light designs on **Engine app (Graphite)**.
- **The dark palette is the `graphite/*` tokens,** one for each `graphite-light/*` token, so a token
  keeps its job and its name and only its value changes ([Color roles](#color-roles)). Every text
  role meets the 4.5 to 1 of [Contrast](#contrast) on its dark surface, as in light.
- **`action-text` is the text on an `action` fill** in each appearance: white in light and near
  black in dark, on a primary button, an on switch's knob and anything else set on `action`.
- **No dark variant for what other apps draw.** The Stream Deck keys and key settings are drawn by
  the Stream Deck app, always in the `graphite/*` tokens, and the Settings File and Command File
  previews show the person's own editor, so neither has a dark design of Overcoil's. The notifications are drawn by macOS in its
  own appearance.

## Withheld values

Where the engine won't repeat a claim from a file it can't trust (an invalid or conflicted
command's `risk`, a policy that doesn't exist yet), the place shows an em dash, never a guess or a
cached value.

## Accessibility

- Text meets 4.5 to 1 as [Contrast](#contrast) states; a dimmed row keeps its chip and status line
  at full contrast.
- No state is conveyed by color alone: chips carry labels, dots sit beside words.
- Each window's page is read title first, then the line naming who asked, before its content, and
  focus starts on the decline action, so a stray Return decides nothing.
- What the routine reports is announced after its label, so provenance comes before content.
- Every control is reachable from the keyboard, and every shortcut shown is a real one.
- A toast is announced once, politely; a countdown is announced at one minute left, not every
  second.

# 0034 — Restyle the app to the Graphite design, set in Inter

**Status:** Proposed
**Date:** 2026-12-07
**Supersedes:** 0024 in part: that the canvas pages "Engine app" and "Engine app (dark)" are the design deliverable
**Superseded by:** —

## Context

Decision 0024 made the canvas page "Engine app" the app's design deliverable, with every surface's
dark design on "Engine app (dark)". Those pages set the app in the system font on a white pane,
with a blue accent, pill buttons, radius 14 boxes and a dark output box.

The canvas now holds a second design of every surface, the Graphite pages "Engine app (Graphite)"
and "Engine app (Graphite dark)": a slate ground with white panels, one near-black action color
and no accent hue, square-cornered controls at radius 4, 6 and 8, 1 point edges, a 40 point title
bar, badges in each tone on its own fill, and code and output on a light inset. Their type is
Inter (`graphite/font`), in three weights, with quoted data in the system's monospaced face
(`oc/mono`). On 2026-12-07 the owner chose the Graphite pages for the whole app, to match them
pixel for pixel, words and wordmark included, in both appearances.

The canvas draws in a browser, where Inter is a web font. The app draws with AppKit and SwiftUI,
where the system font is SF and Inter is installed nowhere by default.

## Decision

- **The Graphite pages are the design deliverable.** "Engine app (Graphite)" holds every surface in
  light and "Engine app (Graphite dark)" in dark. "Engine app" and "Engine app (dark)" stay on the
  canvas as the earlier design; nothing follows them. `spec/design/` describes the Graphite pages.
- **The palette is the Graphite tokens.** The theme stores `graphite-light/*` and `graphite/*` under
  their token names, and each role a surface draws with is one of them, as
  `spec/design/visual-system.md` maps it. A role with no Graphite token takes the nearest one, named
  in that table; the paper tint keeps its values, since Graphite gives it none.
- **Every word is set in Inter.** The app bundle carries Inter's regular, medium and semibold faces
  (400, 500 and 600, the only weights the canvas uses) from the official Inter release, version
  4.1, with its SIL Open Font License beside them, in `Contents/Resources/Fonts`. The app's
  property list names that folder as `ATSApplicationFontsPath`, so macOS registers the faces for
  the app's own process at launch; nothing is installed in the system's or the person's font
  folders. The static faces are the ones the canvas renders: the variable font's optical sizes set
  a 22 point title narrower than the canvas does.
- **Quoted data keeps the system's monospaced face.** Paths, names, keys, code and output stay in
  SF Mono, as `oc/mono` names it.
- **The restyle ships whole.** It lands as a foundation (fonts, palette, type, shared parts and the
  specification) and then one group of surfaces at a time, and ships as its own release once every
  surface is signed off.

## Consequences

- The shell's offscreen tests and snapshots run with no app bundle, so they register the
  repository's copies of the faces for their own process before drawing; a test fails if the
  faces are missing, so no snapshot silently falls back to SF.
- Line boxes follow from the face itself: with the same face in the canvas and the app, a line's
  box is its own line plus the design's leading split evenly above and below, and the earlier
  per-size lifts that matched SF to the system font of the canvas's browser go away.
- The bundle grows by about 1.8 MB. Inter is licensed under the SIL Open Font License 1.1, which
  allows bundling it with software; the license travels beside the faces.
- Graphite has no accent hue. What the earlier design drew in blue takes the action color or the
  ink, surface by surface, as the Graphite artboards draw it.

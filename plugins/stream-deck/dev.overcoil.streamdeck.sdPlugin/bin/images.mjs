// The key's images, one per state, drawn as the design's Stream Deck artboards draw them
// (spec/design/core-screens.md, Stream Deck): a dark key inside its edge with a round tile, and
// under it a label: the state's words, or on an idle key its command's title. Stream Deck draws
// the person's own title over the image, so an idle key with one draws no label. Each image is SVG,
// sent to setImage as base64 data with its MIME type.

import { fit } from "./measure.mjs";
import { KEY, elapsed } from "./words.mjs";

// The design's colors, the Graphite pages' `graphite/*` tokens. The keys have no light variant:
// the Stream Deck app draws them.
export const COLOR = {
  key: "#12151b",
  edge: "#313745",
  action: "#dfe3f0",
  onTile: "#161a22",
  ink: "#eef1f8",
  muted: "#99a1b7",
  raised: "#262b36",
  ok: "#34d399",
  warn: "#f59e42",
  danger: "#fb7185",
};

// Inter, the design's face, when Stream Deck can draw it, and the system's face otherwise: an image
// can't load a face from the plugin's folder.
const FONT = "Inter, -apple-system, BlinkMacSystemFont, 'Helvetica Neue', Helvetica, Arial, sans-serif";

// The key's glyphs, as the design's Stream Deck artboards draw them: Wonder's icons
// (aquila-lab/wonder-icons, MIT; their notice is in the repository's THIRD_PARTY_NOTICES.md), filled outlines on a
// 16-point grid, and the Touch ID fingerprint, Lucide's (ISC, its notice beside Wonder's), stroked
// on a 24-point grid. Each takes its grid,
// which `glyph` scales to the size it draws at. Every uppercase path command is followed by a
// space, which keeps a coordinate such as "L 1" apart from the repository's identifier check.
const STROKED = `fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"`;
export const GLYPH = {
  chat: {
    grid: 16,
    svg: `<path fill="currentColor" d="M 12 5.5 C 12 4.948 11.552 4.5 11 4.5 H 5 C 4.448 4.5 4 4.948 4 5.5 L 4 9.5 C 4 10.052 4.448 10.5 5 10.5 H 6 C 6.276 10.5 6.5 10.724 6.5 11 V 11.959 L 8.188 10.609 C 8.276 10.538 8.387 10.5 8.5 10.5 H 11 C 11.553 10.5 12 10.052 12 9.5 L 12 5.5ZM 13 9.5 C 13 10.605 12.105 11.5 11 11.5 H 8.676 L 6.313 13.391 C 6.163 13.511 5.957 13.534 5.783 13.45 C 5.61 13.367 5.5 13.192 5.5 13 V 11.5 H 5 C 3.896 11.5 3 10.605 3 9.5 L 3 5.5 C 3 4.395 3.895 3.5 5 3.5 H 11 C 12.105 3.5 13 4.395 13 5.5 L 13 9.5Z"/>`,
  },
  check: {
    grid: 16,
    svg: `<path fill="currentColor" d="M 12.079 3.23 C 12.228 2.998 12.537 2.93 12.77 3.079 C 13.002 3.228 13.07 3.537 12.921 3.77 L 7.221 12.67 C 7.135 12.803 6.991 12.888 6.833 12.898 C 6.675 12.909 6.521 12.844 6.418 12.723 L 3.118 8.823 C 2.94 8.612 2.966 8.297 3.177 8.118 C 3.388 7.94 3.704 7.966 3.882 8.177 L 6.743 11.56 L 12.079 3.23Z"/>`,
  },
  close: {
    grid: 16,
    svg: `<path fill="currentColor" d="M 10.829 4.465 C 11.024 4.269 11.341 4.269 11.536 4.465 C 11.731 4.66 11.731 4.976 11.536 5.172 L 8.707 8 L 11.536 10.829 C 11.731 11.024 11.731 11.341 11.536 11.536 C 11.341 11.731 11.024 11.731 10.829 11.536 L 8 8.707 L 5.172 11.536 C 4.977 11.731 4.66 11.731 4.465 11.536 C 4.27 11.341 4.27 11.024 4.465 10.829 L 7.293 8 L 4.465 5.172 C 4.27 4.976 4.27 4.66 4.465 4.465 C 4.66 4.269 4.977 4.269 5.172 4.465 L 8 7.293 L 10.829 4.465Z"/>`,
  },
  unlink: {
    grid: 16,
    svg: `<path fill="currentColor" d="M 11.414 4.586 C 10.633 3.805 9.367 3.805 8.586 4.586 L 8.318 4.854 C 8.123 5.049 7.806 5.049 7.611 4.854 C 7.416 4.658 7.416 4.342 7.611 4.146 L 7.879 3.879 C 9.05 2.707 10.95 2.707 12.121 3.879 C 13.293 5.05 13.293 6.95 12.121 8.121 L 11.889 8.354 C 11.693 8.549 11.377 8.549 11.182 8.354 C 10.986 8.159 10.987 7.842 11.182 7.647 L 11.414 7.414 C 12.195 6.633 12.195 5.367 11.414 4.586ZM 3.879 12.121 C 2.707 10.95 2.707 9.05 3.879 7.879 L 4.147 7.611 C 4.342 7.416 4.659 7.416 4.854 7.611 C 5.049 7.806 5.049 8.123 4.854 8.318 L 4.586 8.586 C 3.805 9.367 3.805 10.633 4.586 11.414 C 5.367 12.195 6.633 12.195 7.414 11.414 L 7.682 11.146 C 7.877 10.951 8.194 10.951 8.389 11.146 C 8.584 11.341 8.584 11.658 8.389 11.853 L 8.121 12.121 C 6.95 13.293 5.05 13.293 3.879 12.121ZM 3.146 3.146 C 3.342 2.951 3.658 2.951 3.854 3.146 L 12.854 12.146 C 13.049 12.342 13.049 12.658 12.854 12.854 C 12.658 13.049 12.342 13.049 12.146 12.854 L 3.146 3.853 C 2.951 3.658 2.951 3.342 3.146 3.146Z"/>`,
  },
  minusCircle: {
    grid: 16,
    svg: `<path fill="currentColor" d="M 13 8 C 13 5.239 10.761 3 8 3 C 5.239 3 3 5.239 3 8 C 3 10.761 5.239 13 8 13 C 10.761 13 13 10.761 13 8ZM 14 8 C 14 11.314 11.314 14 8 14 C 4.686 14 2 11.314 2 8 C 2 4.686 4.686 2 8 2 C 11.314 2 14 4.686 14 8ZM 10.5 7.5 C 10.776 7.5 11 7.724 11 8 C 11 8.276 10.776 8.5 10.5 8.5 H 5.5 C 5.224 8.5 5 8.276 5 8 C 5 7.724 5.224 7.5 5.5 7.5 H 10.5Z"/>`,
  },
  fingerprint: {
    grid: 24,
    svg:
      `<path ${STROKED} d="M 12 10a2 2 0 0 0-2 2c0 1.02-.1 2.51-.26 4"/>` +
      `<path ${STROKED} d="M 14 13.12c0 2.38 0 6.38-1 8.88"/>` +
      `<path ${STROKED} d="M 17.29 21.02c.12-.6.43-2.3.5-3.02"/>` +
      `<path ${STROKED} d="M 2 12a10 10 0 0 1 18-6"/>` +
      `<path ${STROKED} d="M 2 16h.01"/>` +
      `<path ${STROKED} d="M 21.8 16c.2-2 .131-5.354 0-6"/>` +
      `<path ${STROKED} d="M 5 19.5C 5.5 18 6 15 6 12a6 6 0 0 1 .34-2"/>` +
      `<path ${STROKED} d="M 8.65 22c.21-.66.45-1.32.57-2"/>` +
      `<path ${STROKED} d="M 9 6.8a6 6 0 0 1 9 5.2v2"/>`,
  },
};

// Overcoil's mark, the coil spring on the 24-point grid (spec/design/visual-system.md, the brand): its
// back segments and its front ones, which cross over them, and the spring as one line for a
// one-color icon. The plugin's category icon and key settings' brand mark draw it.
export const SPRING = {
  back: ["M 5 5.5 C 5 3.8 19 3.8 19 5.5", "M 5 9.3 C 5 11 19 11 19 12.7", "M 5 16.5 C 5 18.2 19 18.2 19 19.9"],
  front: ["M 19 5.5 C 19 7.2 5 7.6 5 9.3", "M 19 12.7 C 19 14.4 5 14.8 5 16.5"],
  line:
    "M 5 5.5 C 5 3.8 19 3.8 19 5.5 C 19 7.2 5 7.6 5 9.3 C 5 11 19 11 19 12.7 " +
    "C 19 14.4 5 14.8 5 16.5 C 5 18.2 19 18.2 19 19.9",
};

const SIZE = 144;
const MIDDLE = SIZE / 2;
const TILE = 56;
// The tile and its label sit together in the middle of the key, 10 points apart, as each
// artboard's column does; the 13-point label's line is 1.3 times its size, its baseline 13.2
// down, as Inter's ascent sets it in that line.
const GAP = 10;
const LABEL_LINE = 13 * 1.3;
const LABELLED_TOP = (SIZE - (TILE + GAP + LABEL_LINE)) / 2;
const TILE_MIDDLE = LABELLED_TOP + TILE / 2;
const BASELINE = LABELLED_TOP + TILE + GAP + 13.2;
// How wide a label may run: the key less 12 on each side, clear of its rounded corners.
export const LABEL_WIDTH = SIZE - 24;

const round = (value) => Math.round(value * 100) / 100;

export function glyph(name, color, size, cx, cy) {
  return (
    `<g color="${color}" transform="translate(${round(cx - size / 2)} ${round(cy - size / 2)}) scale(${size / GLYPH[name].grid})">` +
    `${GLYPH[name].svg}</g>`
  );
}

// A title is the author's text, so it is escaped before it joins the SVG.
export function escape(text) {
  return text.replace(/[&<>"']/g, (character) => `&#${character.codePointAt(0)};`);
}

function key(body, label = null, labelColor = COLOR.ink) {
  const text =
    label === null
      ? ""
      : `<text x="${MIDDLE}" y="${round(BASELINE)}" text-anchor="middle" fill="${labelColor}" ` +
        `font-family="${FONT}" font-size="13" font-weight="600">${escape(label)}</text>`;
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${SIZE}" height="${SIZE}" viewBox="0 0 ${SIZE} ${SIZE}">` +
    `<rect x="0.5" y="0.5" width="${SIZE - 1}" height="${SIZE - 1}" rx="19.5" fill="${COLOR.key}" stroke="${COLOR.edge}"/>` +
    `${body}${text}</svg>`
  );
}

function tile(fill, cy, inner) {
  return `<circle cx="${MIDDLE}" cy="${round(cy)}" r="${TILE / 2}" fill="${fill}"/>${inner}`;
}

// Each state's SVG. Running takes the time since the press, in milliseconds; idle takes the title
// it shows under its tile, cut to fit, and draws its tile alone in the middle without one.
export const SVG = {
  idle: (title = null) => {
    const label = typeof title === "string" ? fit(title, 13, LABEL_WIDTH) : "";
    if (label === "") return key(tile(COLOR.action, MIDDLE, glyph("chat", COLOR.onTile, 32, MIDDLE, MIDDLE)));
    return key(tile(COLOR.action, TILE_MIDDLE, glyph("chat", COLOR.onTile, 32, MIDDLE, TILE_MIDDLE)), label);
  },
  running: (sincePress = 0) =>
    key(
      `<circle cx="${MIDDLE}" cy="${round(TILE_MIDDLE)}" r="25" fill="none" stroke="${COLOR.ink}" stroke-opacity="0.2" stroke-width="4"/>` +
        `<path d="M ${MIDDLE} ${round(TILE_MIDDLE - 25)} A 25 25 0 0 1 ${MIDDLE + 25} ${round(TILE_MIDDLE)}" fill="none" ` +
        `stroke="${COLOR.ink}" stroke-width="4" stroke-linecap="round"/>` +
        glyph("chat", COLOR.ink, 28, MIDDLE, TILE_MIDDLE),
      elapsed(sincePress),
    ),
  done: () => key(tile(COLOR.ok, TILE_MIDDLE, glyph("check", COLOR.onTile, 32, MIDDLE, TILE_MIDDLE)), KEY.done),
  failed: () => key(tile(COLOR.danger, TILE_MIDDLE, glyph("close", COLOR.onTile, 32, MIDDLE, TILE_MIDDLE)), KEY.failed),
  touch_id: () =>
    key(tile(COLOR.warn, TILE_MIDDLE, glyph("fingerprint", COLOR.onTile, 32, MIDDLE, TILE_MIDDLE)), KEY.touchId),
  disconnected: () =>
    key(tile(COLOR.raised, TILE_MIDDLE, glyph("unlink", COLOR.muted, 28, MIDDLE, TILE_MIDDLE)), KEY.notConnected, COLOR.muted),
  // Drawn as not connected is, with its own glyph and words: the key is set, but to a command the
  // plugin's principal no longer reaches.
  removed: () =>
    key(tile(COLOR.raised, TILE_MIDDLE, glyph("minusCircle", COLOR.muted, 28, MIDDLE, TILE_MIDDLE)), KEY.removed, COLOR.muted),
};

export const STATES = Object.keys(SVG);

// The image setImage sends: running takes the time since the press, idle the command's title or
// null, and every other state neither.
export function image(state, { sincePress = 0, title = null } = {}) {
  const draw = SVG[state];
  if (draw === undefined) throw new Error(`no image for the key state ${state}`);
  const svg = state === "idle" ? draw(title) : draw(sincePress);
  return `data:image/svg+xml;base64,${Buffer.from(svg, "utf8").toString("base64")}`;
}

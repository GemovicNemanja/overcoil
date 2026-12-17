// How wide a line of the key's label is, from the advance widths of the Inter face the plugin
// carries in its `fonts` folder, so a command's title can be cut to fit the key. An image can't
// measure its own text, and Stream Deck draws it without telling the plugin how wide it came out.

import { readFileSync } from "node:fs";

const FACE = new URL("../fonts/Inter-SemiBold.otf", import.meta.url);

// What a character the face has no glyph for, or every character when the face can't be read, is
// taken to advance: a whole em, as wide as the widest scripts the system's face draws for Inter,
// so a cut errs towards fitting.
const FALLBACK_EM = 1;

// The cut's mark. A title is content, so it keeps its truncation mark.
export const ELLIPSIS = "…";

// Reads the advance widths of the face's glyphs (hmtx) and which glyph each character in the
// Basic Multilingual Plane maps to (cmap, format 4, the Windows Unicode subtable), in em units.
// Answers null when the bytes aren't such a face.
export function readFace(bytes) {
  try {
    const tables = new Map();
    const count = bytes.readUInt16BE(4);
    for (let i = 0; i < count; i++) {
      const at = 12 + 16 * i;
      tables.set(bytes.toString("latin1", at, at + 4), bytes.readUInt32BE(at + 8));
    }
    const [head, hhea, hmtx, cmap] = ["head", "hhea", "hmtx", "cmap"].map((tag) => tables.get(tag));
    if ([head, hhea, hmtx, cmap].includes(undefined)) return null;
    const unitsPerEm = bytes.readUInt16BE(head + 18);
    const metrics = bytes.readUInt16BE(hhea + 34);
    const advance = (glyph) => bytes.readUInt16BE(hmtx + 4 * Math.min(glyph, metrics - 1)) / unitsPerEm;

    let subtable = null;
    const subtables = bytes.readUInt16BE(cmap + 2);
    for (let i = 0; i < subtables; i++) {
      const record = cmap + 4 + 8 * i;
      const platform = bytes.readUInt16BE(record);
      const encoding = bytes.readUInt16BE(record + 2);
      const at = cmap + bytes.readUInt32BE(record + 4);
      if (platform === 3 && encoding === 1 && bytes.readUInt16BE(at) === 4) subtable = at;
    }
    if (subtable === null) return null;
    const segments = bytes.readUInt16BE(subtable + 6) / 2;
    const ends = subtable + 14;
    const starts = ends + 2 * segments + 2;
    const deltas = starts + 2 * segments;
    const ranges = deltas + 2 * segments;
    const glyphOf = (code) => {
      for (let s = 0; s < segments; s++) {
        if (code > bytes.readUInt16BE(ends + 2 * s)) continue;
        const start = bytes.readUInt16BE(starts + 2 * s);
        if (code < start) return 0;
        const delta = bytes.readInt16BE(deltas + 2 * s);
        const range = bytes.readUInt16BE(ranges + 2 * s);
        if (range === 0) return (code + delta) & 0xffff;
        const glyph = bytes.readUInt16BE(ranges + 2 * s + range + 2 * (code - start));
        return glyph === 0 ? 0 : (glyph + delta) & 0xffff;
      }
      return 0;
    };
    return (code) => {
      if (code > 0xffff) return FALLBACK_EM;
      const glyph = glyphOf(code);
      return glyph === 0 ? FALLBACK_EM : advance(glyph);
    };
  } catch {
    return null;
  }
}

function loadFace() {
  try {
    return readFace(readFileSync(FACE));
  } catch {
    return null;
  }
}

const face = loadFace() ?? (() => FALLBACK_EM);

// The width of `text` set at `size` points, without kerning.
export function width(text, size) {
  let ems = 0;
  for (const character of text) ems += face(character.codePointAt(0));
  return ems * size;
}

// `text` on one line no wider than `max` at `size`: whole when it fits, otherwise cut at a
// character with the ellipsis after it, trailing spaces dropped. Runs of white space, line breaks
// among them, read as one space.
export function fit(text, size, max) {
  const line = text.replace(/\s+/g, " ").trim();
  if (width(line, size) <= max) return line;
  const characters = Array.from(line);
  const room = max - width(ELLIPSIS, size);
  let used = 0;
  let kept = 0;
  for (const character of characters) {
    const next = used + width(character, size);
    if (next > room) break;
    used = next;
    kept += 1;
  }
  return `${characters.slice(0, kept).join("").trimEnd()}${ELLIPSIS}`;
}

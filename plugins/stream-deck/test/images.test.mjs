import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { COLOR, GLYPH, LABEL_WIDTH, SPRING, STATES, SVG, image } from "../dev.overcoil.streamdeck.sdPlugin/bin/images.mjs";
import { ELLIPSIS, width } from "../dev.overcoil.streamdeck.sdPlugin/bin/measure.mjs";
import { SOURCE } from "../scripts/assemble.mjs";
import { elapsed } from "../dev.overcoil.streamdeck.sdPlugin/bin/words.mjs";

const texts = (svg) => [...svg.matchAll(/<text[^>]*>([^<]*)<\/text>/g)].map((match) => match[1]);

test("each key state is the design's: its tile color and its label, and no title", () => {
  const expected = {
    idle: [COLOR.action, []],
    running: [null, ["0:12"]],
    done: [COLOR.ok, ["Done"]],
    failed: [COLOR.danger, ["Failed"]],
    touch_id: [COLOR.warn, ["Touch ID on Mac"]],
    disconnected: [COLOR.raised, ["Not connected"]],
    removed: [COLOR.raised, ["Removed"]],
  };
  assert.deepEqual(STATES.sort(), Object.keys(expected).sort());
  for (const [state, [tile, labels]] of Object.entries(expected)) {
    const svg = SVG[state](12_000);
    assert.ok(svg.includes(`rx="19.5" fill="${COLOR.key}" stroke="${COLOR.edge}"`), state);
    if (tile !== null) assert.ok(svg.includes(`r="28" fill="${tile}"`), state);
    assert.deepEqual(texts(svg), labels, state);
  }
});

test("an outcome never rests on color alone: done draws a check, failed a cross", () => {
  assert.ok(SVG.done().includes(GLYPH.check.svg));
  assert.ok(SVG.failed().includes(GLYPH.close.svg));
  assert.notEqual(GLYPH.check.svg, GLYPH.close.svg);
});

// The glyph each key state draws and its size, as the design's Stream Deck artboards draw them.
const KEY_GLYPHS = {
  idle: ["chat", 32],
  running: ["chat", 28],
  done: ["check", 32],
  failed: ["close", 32],
  touch_id: ["fingerprint", 32],
  disconnected: ["unlink", 28],
  removed: ["minusCircle", 28],
};

test("each key state draws its glyph at the design's size, scaled from the glyph's own grid", () => {
  assert.deepEqual(Object.keys(KEY_GLYPHS).sort(), [...STATES].sort());
  for (const [state, [name, size]] of Object.entries(KEY_GLYPHS)) {
    const svg = SVG[state](0);
    const group = svg.match(/<g color="[^"]+" transform="translate\(([\d.]+) ([\d.]+)\) scale\(([\d.]+)\)">(.*?)<\/g>/);
    assert.ok(group !== null, state);
    assert.equal(Number(group[3]), size / GLYPH[name].grid, state);
    assert.equal(group[4], GLYPH[name].svg, state);
  }
});

test("Wonder's glyphs are filled outlines on their 16-point grid, the fingerprint stroked on 24", () => {
  for (const [name, { grid, svg }] of Object.entries(GLYPH)) {
    const paths = [...svg.matchAll(/<path ([^>]*)\/>/g)].map((match) => match[1]);
    assert.ok(paths.length > 0, name);
    if (name === "fingerprint") {
      assert.equal(grid, 24);
      for (const path of paths) assert.ok(path.includes('fill="none" stroke="currentColor" stroke-width="2"'), name);
    } else {
      assert.equal(grid, 16, name);
      for (const path of paths) {
        assert.ok(path.startsWith('fill="currentColor" d="'), name);
        assert.ok(!path.includes("stroke"), name);
        // Every coordinate sits on the grid.
        for (const value of path.match(/-?\d*\.?\d+/g).map(Number)) assert.ok(value >= -0.5 && value <= grid + 0.5, name);
      }
    }
  }
});

test("only the fingerprint and Overcoil's own spring aren't Wonder's", () => {
  // The key's glyphs are Wonder's chat, check, close, minus-circle and unlink beside the Touch ID
  // fingerprint, which is Lucide's: the one glyph left on the 24-point grid.
  assert.deepEqual(Object.keys(GLYPH).sort(), ["chat", "check", "close", "fingerprint", "minusCircle", "unlink"]);
  assert.deepEqual(
    Object.entries(GLYPH)
      .filter(([, { grid }]) => grid !== 16)
      .map(([name]) => name),
    ["fingerprint"],
  );
  // Every other path the plugin ships is a Wonder outline, filled with no stroke, or the spring.
  const spring = new Set([...SPRING.back, ...SPRING.front, SPRING.line]);
  for (const file of [join("imgs", "action.svg"), join("imgs", "category.svg"), join("ui", "key.html")]) {
    const text = readFileSync(join(SOURCE, file), "utf8");
    for (const match of text.matchAll(/<path ([^>]*)\/?>/g)) {
      const d = match[1].match(/\bd=["']([^"']+)["']/)[1];
      const filled = !match[1].includes("stroke") && /fill=["'](currentColor|#ffffff|%23[0-9a-f]{6})["']/.test(match[1]);
      assert.ok(filled || spring.has(d), `${file}: ${d.slice(0, 40)}`);
    }
  }
});

test("the action's icon and key settings' preview draw Wonder's chat, as the idle key does", () => {
  const action = readFileSync(join(SOURCE, "imgs", "action.svg"), "utf8");
  const chat = GLYPH.chat.svg.match(/ d="([^"]+)"/)[1];
  assert.ok(action.includes('viewBox="0 0 16 16"'));
  assert.ok(action.includes(`d="${chat}" fill="#ffffff"`));
  const page = readFileSync(join(SOURCE, "ui", "key.html"), "utf8");
  assert.ok(page.includes(`<svg viewBox="0 0 16 16" fill="none"><path fill="currentColor" d="${chat}" /></svg>`));
  assert.match(page, /\.preview svg \{ width: 24px; height: 24px; \}/);
  // The command menu's chevron is Wonder's chevron-down at 16 in the muted ink.
  assert.match(page, /width='16' height='16' viewBox='0 0 16 16'><path fill='%2399a1b7' d='M 10\.646 6\.646 /);
});

test("the notices name the plugin's files that carry Wonder's icons and Lucide's fingerprint", () => {
  const notices = readFileSync(join(SOURCE, "..", "..", "..", "THIRD_PARTY_NOTICES.md"), "utf8");
  const section = notices.split("## Wonder Icons (aquila-lab/wonder-icons)")[1];
  assert.ok(section !== undefined);
  for (const file of ["dev.overcoil.streamdeck.sdPlugin/bin/images.mjs", "imgs/action.svg", "ui/key.html"]) {
    assert.ok(section.includes(file), file);
  }
  assert.ok(section.includes("MIT License"));
  assert.ok(section.includes("Copyright (c) 2026 Aquila Labs, Inc. (Wonder)"));
  // The fingerprint is Lucide's, under its ISC notice, scoped to it alone.
  const lucide = notices.split("## Lucide (lucide-icons/lucide)")[1];
  assert.ok(lucide !== undefined);
  assert.ok(lucide.includes("`GLYPH.fingerprint` in `plugins/stream-deck/dev.overcoil.streamdeck.sdPlugin/bin/images.mjs`"));
  assert.ok(lucide.includes("ISC License"));
});

test("a label is set in Inter, the design's face, before the system's", () => {
  for (const state of STATES) {
    for (const match of SVG[state](0).matchAll(/<text[^>]*font-family="([^"]*)"/g)) {
      assert.ok(match[1].startsWith("Inter, "), state);
    }
  }
});

test("a running key counts the time since its press", () => {
  assert.equal(elapsed(0), "0:00");
  assert.equal(elapsed(12_999), "0:12");
  assert.equal(elapsed(65_000), "1:05");
  assert.equal(elapsed(3_909_000), "1:05:09");
  assert.deepEqual(texts(SVG.running(3_909_000)), ["1:05:09"]);
});

test("setImage gets each image as base64 SVG with its MIME type", () => {
  const prefix = "data:image/svg+xml;base64,";
  const decoded = (data) => {
    assert.ok(data.startsWith(prefix));
    return Buffer.from(data.slice(prefix.length), "base64").toString("utf8");
  };
  for (const state of STATES) assert.equal(decoded(image(state)), SVG[state](0), state);
  assert.equal(decoded(image("running", { sincePress: 12_000 })), SVG.running(12_000));
  assert.equal(decoded(image("idle", { title: "Deploy" })), SVG.idle("Deploy"));
  // Only an idle key takes a title.
  assert.equal(decoded(image("done", { title: "Deploy" })), SVG.done());
  assert.throws(() => image("unknown"));
});

// The tile's middle, from its circle.
const tileY = (svg) => Number(svg.match(/<circle cx="72" cy="([\d.]+)" r="28"/)[1]);

test("an idle key with its command's title sets it under the tile, as the labelled states do", () => {
  const titled = SVG.idle("Deploy the site");
  assert.deepEqual(texts(titled), ["Deploy the site"]);
  assert.equal(tileY(titled), tileY(SVG.done()));
  assert.ok(titled.includes(`r="28" fill="${COLOR.action}"`));
  // With no title, or one of only spaces, the tile sits alone in the middle.
  for (const bare of [SVG.idle(), SVG.idle(null), SVG.idle("   ")]) {
    assert.deepEqual(texts(bare), []);
    assert.equal(tileY(bare), 72);
  }
});

test("a title too wide for the key is cut with an ellipsis, and every title is escaped", () => {
  const long = "Fetch the Slack feedback, sort it and summarise it for the week";
  const [cut] = texts(SVG.idle(long));
  assert.ok(cut.endsWith(ELLIPSIS), cut);
  assert.ok(long.startsWith(cut.slice(0, -1)), cut);
  assert.ok(width(cut, 13) <= LABEL_WIDTH, cut);
  // A title that fits is whole, and markup in one stays text.
  assert.deepEqual(texts(SVG.idle("Backup")), ["Backup"]);
  const marked = SVG.idle(`<i>"A" & 'B'</i>`);
  assert.ok(!marked.includes("<i>"));
  assert.deepEqual(texts(marked), ["&#60;i&#62;&#34;A&#34; &#38; &#39;B&#39;&#60;/i&#62;"]);
});

test("the category icon is Overcoil's spring as one white line on no tile, as Stream Deck's icons are", () => {
  const svg = readFileSync(join(SOURCE, "imgs", "category.svg"), "utf8");
  const paths = [...svg.matchAll(/<path ([^>]*)\/>/g)].map((match) => match[1]);
  assert.equal(paths.length, 1);
  assert.ok(paths[0].includes(`d="${SPRING.line}"`));
  assert.ok(paths[0].includes('fill="none" stroke="#ffffff" stroke-width="2.4" stroke-linecap="round"'));
  assert.ok(!svg.includes("<rect") && !svg.includes("<circle"));
});

test("the spring as one line runs through every segment, back and front, in the order they join", () => {
  const ends = (path) => path.match(/-?\d+(\.\d+)?/g).map(Number);
  const segments = [0, 1, 2]
    .flatMap((index) => [SPRING.back[index], SPRING.front[index]])
    .filter((segment) => segment !== undefined);
  // Each segment starts where the last one ended, so joined they are the one line.
  for (let index = 1; index < segments.length; index += 1) {
    assert.deepEqual(ends(segments[index]).slice(0, 2), ends(segments[index - 1]).slice(-2));
  }
  const joined = segments.map((segment, index) => (index === 0 ? segment : segment.replace(/^M \S+ \S+ /, ""))).join(" ");
  assert.equal(joined, SPRING.line);
});

test("a removed key is the not connected key with Wonder's minus-circle and its own words", () => {
  const removed = SVG.removed();
  const disconnected = SVG.disconnected();
  // The same key, tile, glyph size, place and muted label: only the glyph and the words differ.
  assert.equal(
    removed.replace(GLYPH.minusCircle.svg, "GLYPH").replace(">Removed<", ">LABEL<"),
    disconnected.replace(GLYPH.unlink.svg, "GLYPH").replace(">Not connected<", ">LABEL<"),
  );
  assert.ok(removed.includes(`r="28" fill="${COLOR.raised}"`));
  assert.ok(removed.includes(`<g color="${COLOR.muted}"`));
  assert.ok(removed.includes(`fill="${COLOR.muted}" font-family="Inter, `) && removed.includes('font-size="13" font-weight="600">Removed<'));
  // The minus-circle is a ring with a bar across its middle, the app's Disable glyph.
  assert.match(GLYPH.minusCircle.svg, /^<path fill="currentColor" d="M 13 8 C .* H 10\.5Z"\/>$/);
});

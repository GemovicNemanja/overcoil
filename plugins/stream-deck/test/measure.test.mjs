import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { ELLIPSIS, fit, readFace, width } from "../dev.overcoil.streamdeck.sdPlugin/bin/measure.mjs";
import { SOURCE } from "../scripts/assemble.mjs";

const face = readFace(readFileSync(join(SOURCE, "fonts", "Inter-SemiBold.otf")));

test("the label's widths come from the semibold Inter the plugin carries", () => {
  assert.notEqual(face, null);
  const em = (character) => face(character.codePointAt(0));
  // Inter's proportions: a narrow i, a wider n, a wider M.
  assert.ok(em("i") < em("n") && em("n") < em("M"), `${em("i")} ${em("n")} ${em("M")}`);
  assert.ok(em("n") > 0.5 && em("n") < 0.7, `${em("n")}`);
  // A character the face has no glyph for counts as a whole em.
  assert.equal(face(0x6f22), 1);
  assert.equal(width("nn", 13), 2 * em("n") * 13);
});

test("bytes that aren't a face read as none", () => {
  assert.equal(readFace(Buffer.from("not a font at all")), null);
  assert.equal(readFace(Buffer.alloc(0)), null);
});

test("a line is cut to fit with an ellipsis, white space read as one space", () => {
  assert.equal(fit("  Deploy\n the   site ", 13, 120), "Deploy the site");
  const cut = fit("Fetch Slack feedback and summarise it", 13, 120);
  assert.ok(cut.endsWith(ELLIPSIS) && width(cut, 13) <= 120, cut);
  // The cut drops the spaces it would leave before the ellipsis.
  assert.ok(!cut.slice(0, -1).endsWith(" "), cut);
  assert.equal(fit("Wide", 13, 1), ELLIPSIS);
  assert.equal(fit("", 13, 120), "");
});

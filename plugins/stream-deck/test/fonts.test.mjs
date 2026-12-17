import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const PLUGIN = join(dirname(fileURLToPath(import.meta.url)), "..", "dev.overcoil.streamdeck.sdPlugin");
const UI = join(PLUGIN, "ui");

test("key settings load Inter from the plugin's own folder, its license beside the faces", () => {
  const page = readFileSync(join(UI, "key.html"), "utf8");
  const faces = [...page.matchAll(/@font-face \{[^}]*font-weight: (\d+);[^}]*url\("([^"]+)"\)/g)].map((match) => [
    match[1],
    match[2],
  ]);
  // The three weights the design sets, each a file inside the plugin, never one installed elsewhere.
  assert.deepEqual(faces.map(([weight]) => weight).sort(), ["400", "500", "600"]);
  for (const [, url] of faces) {
    const file = resolve(UI, url);
    assert.ok(file.startsWith(PLUGIN + "/"), url);
    assert.ok(existsSync(file), url);
  }
  assert.ok(existsSync(join(PLUGIN, "fonts", "LICENSE.txt")));
  assert.match(readFileSync(join(PLUGIN, "fonts", "LICENSE.txt"), "utf8"), /SIL OPEN FONT LICENSE/i);
  assert.match(page, /font: 13px\/1\.45 var\(--font\)/);
  assert.match(page, /--font: Inter,/);
});

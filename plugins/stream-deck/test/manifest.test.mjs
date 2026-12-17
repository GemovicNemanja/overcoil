import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { ADDED, SOURCE, productVersion } from "../scripts/assemble.mjs";

const manifest = JSON.parse(readFileSync(join(SOURCE, "manifest.json"), "utf8"));

test("the manifest asks for Stream Deck's Node.js 24 and the Stream Deck that has it", () => {
  assert.deepEqual(manifest.Nodejs, { Version: "24" });
  assert.deepEqual(manifest.Software, { MinimumVersion: "7.1" });
  assert.equal(manifest.SDKVersion, 3);
  assert.deepEqual(manifest.OS, [{ Platform: "mac", MinimumVersion: "15.0" }]);
});

test("the manifest's entry point and key settings page exist", () => {
  assert.ok(existsSync(join(SOURCE, manifest.CodePath)));
  for (const action of manifest.Actions) assert.ok(existsSync(join(SOURCE, action.PropertyInspectorPath)));
});

test("one key action named Run command, prefixed by the plugin's UUID, not offered in multi-actions", () => {
  assert.equal(manifest.UUID, "dev.overcoil.streamdeck");
  assert.deepEqual(
    manifest.Actions.map((action) => [action.UUID, action.Name, action.Controllers, action.SupportedInMultiActions]),
    [["dev.overcoil.streamdeck.run", "Run command", ["Keypad"], false]],
  );
});

test("the version is the product version followed by .0", () => {
  assert.equal(manifest.Version, `${productVersion()}.0`);
});

test("every image the manifest names is in the plugin folder or added when it is assembled", () => {
  const named = [manifest.Icon, manifest.CategoryIcon, ...manifest.Actions.flatMap((a) => [a.Icon, ...a.States.map((s) => s.Image)])];
  for (const path of new Set(named)) {
    const kept = ["svg", "png"].some((extension) => existsSync(join(SOURCE, `${path}.${extension}`)));
    const added = Object.keys(ADDED).some((file) => file.startsWith(`${path}.`));
    assert.ok(kept !== added, `${path} is in the folder or added, never both or neither`);
  }
});

// A PNG's width and height, from its header chunk.
function pngSize(file) {
  const bytes = readFileSync(file);
  assert.equal(bytes.toString("latin1", 1, 4), "PNG", file);
  return [bytes.readUInt32BE(16), bytes.readUInt32BE(20)];
}

test("the plugin's icon is kept as PNGs, the one format Stream Deck takes for it, at 256 and its 2x", () => {
  assert.deepEqual(pngSize(join(SOURCE, `${manifest.Icon}.png`)), [256, 256]);
  assert.deepEqual(pngSize(join(SOURCE, `${manifest.Icon}@2x.png`)), [512, 512]);
  assert.ok(!existsSync(join(SOURCE, `${manifest.Icon}.svg`)));
});

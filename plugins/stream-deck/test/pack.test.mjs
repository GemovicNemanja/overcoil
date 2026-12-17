import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { ADDED, COPIED, SOURCE, assemble } from "../scripts/assemble.mjs";
import { SVG } from "../dev.overcoil.streamdeck.sdPlugin/bin/images.mjs";

const REPOSITORY = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const SCRATCH = join(REPOSITORY, "target", "tmp");

function walk(dir, prefix = "") {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) =>
    entry.isDirectory() ? walk(join(dir, entry.name), `${prefix}${entry.name}/`) : [`${prefix}${entry.name}`],
  );
}

test("the installer is the assembled plugin folder, zipped with the folder at its root", () => {
  mkdirSync(SCRATCH, { recursive: true });
  const out = mkdtempSync(join(SCRATCH, "stream-deck-plugin-pack-"));
  try {
    const printed = execFileSync(join(REPOSITORY, "scripts", "pack-stream-deck.sh"), [out], { encoding: "utf8" });
    assert.equal(printed.trim(), join(out, "Overcoil.streamDeckPlugin"));
    const plugin = join(out, "dev.overcoil.streamdeck.sdPlugin");
    const expected = [...walk(SOURCE), ...Object.keys(ADDED), ...Object.keys(COPIED)].sort();
    assert.deepEqual(walk(plugin).sort(), expected);
    assert.equal(readFileSync(join(plugin, "imgs", "key.svg"), "utf8"), SVG.idle());
    assert.equal(
      readFileSync(join(plugin, "THIRD_PARTY_NOTICES.md"), "utf8"),
      readFileSync(join(REPOSITORY, "THIRD_PARTY_NOTICES.md"), "utf8"),
    );
    const listed = execFileSync("unzip", ["-Z1", printed.trim()], { encoding: "utf8" })
      .split("\n")
      .filter((line) => line !== "" && !line.endsWith("/"))
      .sort();
    assert.deepEqual(listed, expected.map((path) => `dev.overcoil.streamdeck.sdPlugin/${path}`));
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
});

test("the plugin carries the repository's third-party notices, and assembling refuses without them", () => {
  assert.equal(COPIED["THIRD_PARTY_NOTICES.md"], join(REPOSITORY, "THIRD_PARTY_NOTICES.md"));
  mkdirSync(SCRATCH, { recursive: true });
  const out = mkdtempSync(join(SCRATCH, "stream-deck-plugin-notices-"));
  try {
    const folder = join(out, "dev.overcoil.streamdeck.sdPlugin");
    const missing = join(out, "THIRD_PARTY_NOTICES.md");
    assert.throws(() => assemble(folder, { "THIRD_PARTY_NOTICES.md": missing }), /THIRD_PARTY_NOTICES\.md is missing/);
    assert.equal(existsSync(folder), false);
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
});

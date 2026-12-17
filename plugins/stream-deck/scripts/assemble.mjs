// Assembles the plugin folder Stream Deck installs: a copy of dev.overcoil.streamdeck.sdPlugin
// with the images the manifest names that the plugin draws: the key's default image, the idle
// key. The plugin's icon, Overcoil's icon in its slate style, is kept in the folder as the PNGs
// Stream Deck takes, rendered from the app's AppIconSlate.svg. It copies in the repository's
// THIRD_PARTY_NOTICES.md, the one home of the notices the licenses of the plugin's glyphs ask for
// in every copy, and refuses to assemble without it. It refuses a manifest whose version isn't the product version followed by ".0"
// (spec/export/stream-deck.md, the plugin). scripts/pack-stream-deck.sh zips the result.
//
//   node plugins/stream-deck/scripts/assemble.mjs <folder>

import { cpSync, existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { SVG } from "../dev.overcoil.streamdeck.sdPlugin/bin/images.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
export const SOURCE = resolve(HERE, "..", "dev.overcoil.streamdeck.sdPlugin");
const REPOSITORY = resolve(HERE, "..", "..", "..");

// The images the manifest names that assembling adds, each by the path the manifest gives it and
// what draws it.
export const ADDED = {
  "imgs/key.svg": () => SVG.idle(),
};

// The files assembling copies in from the repository, each by its path in the folder and its
// source.
export const COPIED = {
  "THIRD_PARTY_NOTICES.md": join(REPOSITORY, "THIRD_PARTY_NOTICES.md"),
};

// The product version, from the workspace manifest (AGENTS.md, one product version).
export function productVersion() {
  const cargo = readFileSync(join(REPOSITORY, "Cargo.toml"), "utf8");
  const workspace = cargo.slice(cargo.indexOf("[workspace.package]"));
  const version = workspace.match(/^version = "([^"]+)"$/m);
  if (version === null) throw new Error("Cargo.toml's [workspace.package] has no version");
  return version[1];
}

export function assemble(folder, copied = COPIED) {
  const manifest = JSON.parse(readFileSync(join(SOURCE, "manifest.json"), "utf8"));
  const expected = `${productVersion()}.0`;
  if (manifest.Version !== expected) {
    throw new Error(`manifest.json's Version is ${manifest.Version}; the product version makes it ${expected}`);
  }
  for (const source of Object.values(copied)) {
    if (!existsSync(source)) throw new Error(`${source} is missing; the plugin carries it`);
  }
  rmSync(folder, { recursive: true, force: true });
  cpSync(SOURCE, folder, { recursive: true });
  for (const [path, draw] of Object.entries(ADDED)) writeFileSync(join(folder, path), draw());
  for (const [path, source] of Object.entries(copied)) cpSync(source, join(folder, path));
  return folder;
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const folder = process.argv[2];
  if (folder === undefined) {
    process.stderr.write("usage: assemble.mjs <folder>\n");
    process.exit(2);
  }
  assemble(resolve(folder));
}

#!/bin/sh
# Packs the Stream Deck plugin into its installer, Overcoil.streamDeckPlugin: the assembled plugin
# folder (plugins/stream-deck/scripts/assemble.mjs) zipped with the folder at its root, which is
# what Stream Deck opens to install a plugin (spec/export/stream-deck.md, installing). It writes
# only under the output folder, target/stream-deck unless one is given, and prints the
# installer's path. It installs nothing and opens nothing.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-"$root/target/stream-deck"}
mkdir -p "$out"
out=$(cd "$out" && pwd)
plugin=dev.overcoil.streamdeck.sdPlugin
rm -rf "${out:?}/$plugin" "$out/Overcoil.streamDeckPlugin"
node "$root/plugins/stream-deck/scripts/assemble.mjs" "$out/$plugin"
(cd "$out" && zip -q -X -r Overcoil.streamDeckPlugin "$plugin")
echo "$out/Overcoil.streamDeckPlugin"

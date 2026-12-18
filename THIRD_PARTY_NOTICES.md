# Third-party notices

Overcoil's own code is under the Apache License 2.0 ([`LICENSE.md`](LICENSE.md)) from release 0.10.2, and was under the Functional Source License, FSL-1.1-ALv2, up to 0.10.1. The works below are someone else's and keep their own licenses, which this file or the files it names carry in full, except the Rust crates, whose licenses their own manifests name.

## Inter

The Inter typeface, regular, medium, semibold and bold, by The Inter Project Authors (https://github.com/rsms/inter), under the SIL Open Font License 1.1. The faces and their license are in [`apps/macos/Overcoil/Fonts/`](apps/macos/Overcoil/Fonts/LICENSE.txt), and the Stream Deck plugin carries the regular, medium and semibold faces with the same license in [`plugins/stream-deck/dev.overcoil.streamdeck.sdPlugin/fonts/`](plugins/stream-deck/dev.overcoil.streamdeck.sdPlugin/fonts/LICENSE.txt).

## GNU Bash

A release bundles GNU Bash, built from the pinned upstream release and its official patches, as a separate program at `Overcoil.app/Contents/Resources/bash`. Bash is Copyright (C) the Free Software Foundation, Inc., and is licensed under the GNU General Public License, version 3 or later. The bundle carries Bash's own `COPYING` beside the executable and its complete corresponding source, with the patches, their signatures and the build script, in `Contents/Resources/bash/source/`. [`scripts/build-bash.sh`](scripts/build-bash.sh) builds it, from sources checked against [`scripts/bash-sources.sha256`](scripts/bash-sources.sha256), and decision [0006](spec/decisions/0006-bundle-a-pinned-bash-built-from-source.md) records why it is bundled. Overcoil runs Bash as a separate program and does not link it.

## Wonder Icons (aquila-lab/wonder-icons)

Applies to every glyph the app and the Stream Deck plugin draw, all but the Touch ID fingerprint, which is Lucide's (below), and Overcoil's own coil: the icon path data in `apps/macos/OvercoilShell/Sources/OvercoilShell/EngineGlyphs.swift` and, for the plugin, `plugins/stream-deck/dev.overcoil.streamdeck.sdPlugin/bin/images.mjs`, `imgs/action.svg` and `ui/key.html`. The icons in the README's images are Wonder Icons too (https://wonder.design/icons).

```text
MIT License

Copyright (c) 2026 Aquila Labs, Inc. (Wonder)

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Lucide (lucide-icons/lucide)

Applies to the `fingerprint` icon alone, the Touch ID mark: `EngineGlyph.touchID` in `apps/macos/OvercoilShell/Sources/OvercoilShell/EngineGlyphs.swift` and `GLYPH.fingerprint` in `plugins/stream-deck/dev.overcoil.streamdeck.sdPlugin/bin/images.mjs`.

```text
ISC License

Copyright (c) 2026 Lucide Icons and Contributors

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
```

## Rust crates

The executables link the crates [`Cargo.lock`](Cargo.lock) pins, each under the license its own manifest declares, most of them MIT or Apache 2.0 and a few under the Mozilla Public License 2.0, whose source is published on crates.io. The store compiles in SQLite, which is in the public domain, through `rusqlite`'s bundled build.

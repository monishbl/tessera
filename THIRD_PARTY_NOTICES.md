# Third-party notices

Tessera is licensed under the GNU General Public License, version 3 or (at your option) any later version (`GPL-3.0-or-later`; see [LICENSE](LICENSE)). The parts below come from others and keep their own licences. The licence texts they require are in [LICENSES/](LICENSES) or next to the files.

| Part | Licence | Licence text |
|---|---|---|
| Phosphor Icons | MIT | `shell/assets/fonts/LICENSE-phosphor` |
| Tessera Sans Flex (Google Sans Flex, renamed) | OFL-1.1 | `material/assets/fonts/LICENSE-google-sans-flex`, [LICENSES/OFL-1.1.txt](LICENSES/OFL-1.1.txt) |
| Tessera Symbols (Material Symbols Rounded, subset and renamed) | Apache-2.0 | `material/assets/fonts/LICENSE-material-symbols`, [LICENSES/Apache-2.0.txt](LICENSES/Apache-2.0.txt) |
| material-color-utilities 0.4.0 | Apache-2.0 | [LICENSES/Apache-2.0.txt](LICENSES/Apache-2.0.txt) |
| femtovg 0.27.0 (vendored in `native/tessera-ui/vendor/femtovg`, changed: a screen clip in `src/renderer/opengl.rs`) | MIT or Apache-2.0 | `native/tessera-ui/vendor/femtovg/LICENSE-MIT`, `LICENSE-APACHE` |
| Google Nearby and UKEY2 protocol definitions | Apache-2.0 | [LICENSES/Apache-2.0.txt](LICENSES/Apache-2.0.txt) |
| Unicode emoji data and CLDR annotations | Unicode License v3 | [LICENSES/Unicode-3.0.txt](LICENSES/Unicode-3.0.txt) |
| emojibase-data shortcodes | MIT | below |
| Geist and Geist Mono (website film only) | OFL-1.1 | `site/film/engine/fonts/OFL-Geist.txt` |
| Film engine (website only) | MIT | `site/film/engine/LICENSE` |

## Fonts and icons

**Phosphor Icons.** Copyright (c) 2020-2021 Phosphor Icons. MIT License.
Files: `shell/assets/fonts/Phosphor.ttf`, `Phosphor-Bold.ttf`, `Phosphor-Fill.ttf`, and the same fonts in `site/film/hero/assets/`. The licence and copyright notice are in `LICENSE-phosphor` next to each copy. Upstream: https://github.com/phosphor-icons/homepage

**Tessera Sans Flex (Google Sans Flex).** Copyright 2015 The Google Sans Flex Authors (https://github.com/googlefonts/googlesans-flex). SIL Open Font License 1.1.
File: `material/assets/fonts/GoogleSansFlex.ttf`.
- **Changed by Tessera:** the family is renamed "Tessera Sans Flex" in the font's name table (`tools/gen-material.sh`), so another installed copy can't take its place. The outlines are unchanged.
- **Reserved Font Name:** Google Sans Flex declares none, so OFL section 3 doesn't require the rename. The rename also keeps "Google Sans" from naming a product, as Google's trademark note (in the licence file) asks.
- The font, renamed, is still under the OFL 1.1 and is not relicensed under the GPL. The copyright and licence are kept in the name table and in `LICENSE-google-sans-flex`, which also holds Google's TRADEMARKS.md.
- "Google", "Google Sans" and "Google Sans Flex" are trademarks of Google LLC. They are named here only to credit the source.

**Tessera Symbols (Material Symbols Rounded).** Copyright Google LLC. Apache License 2.0.
File: `material/assets/fonts/MaterialSymbolsRounded.ttf`. Upstream: https://github.com/google/material-design-icons
- **Changed by Tessera** (Apache-2.0 section 4(b)): subset to the icons listed in `tools/material-symbols-map.txt` (about 400), and renamed "Tessera Symbols" in the name table. The glyphs themselves are unchanged.
- This notice and `material/assets/fonts/NOTICE` record the change. The upstream licence is in `LICENSE-material-symbols`. Material Symbols ships no NOTICE file.

**Geist and Geist Mono** (used only by the website's film engine). Copyright (c) 2023 Vercel, in collaboration with basement.studio. SIL Open Font License 1.1.
Files: `site/film/engine/fonts/*.woff2`. Licence: `site/film/engine/fonts/OFL-Geist.txt`.

**Website fonts.** Inter and JetBrains Mono (SIL Open Font License 1.1) are loaded from Google Fonts by the website. They are not in this repository.

## Code

**material-color-utilities 0.4.0.** Copyright Google LLC. Apache License 2.0. Upstream: https://github.com/material-foundation/material-color-utilities
- File: `shell/common/MaterialColor.js`.
- **Changed by Tessera:** bundled and minified from the npm package `@material/material-color-utilities@0.4.0` by `tools/gen-material.sh`, with a small entry point, `scheme()`, that Tessera wrote. The file's header says so. Upstream's code is otherwise unchanged.

**Film engine** (website only). Copyright (c) 2026 the product-film-kit contributors. MIT License.
- Files: `site/film/engine/`.
- Licence: `site/film/engine/LICENSE`.

## Protocol definitions

**Google Nearby and UKEY2 `.proto` files.** Copyright Google LLC (each file's header gives the year). Apache License 2.0.
- Unchanged copies:
  - `shell/assets/quickshare/proto/nearby/`, from https://github.com/google/nearby
  - `shell/assets/quickshare/proto/ukey2/`, from https://github.com/google/ukey2
- Generated code: `shell/assets/scripts/quickshare/nearby/pb/`, generated from these files by `tools/gen-quickshare-protos.sh`.
- Each `.proto` file keeps its licence header. `shell/assets/quickshare/proto/NOTICE` explains their use.
- Tessera uses them to speak the Quick Share protocol with Android phones. It contains no Google SDK.

**wlr-protocols' virtual pointer** (https://gitlab.freedesktop.org/wlroots/wlr-protocols). `sandbox/tools/wlr-virtual-pointer-unstable-v1.xml`, an unchanged copy (as in wayland-protocols-wlr 0.3.12 and Hyprland 0.57.1), copyright © 2019 Josef Gajdusek, MIT licence (in the file). Only the sandbox's test tool `vptr` is built from it, where the wlr-protocols package is missing; it isn't installed.

**The virtual keyboard protocol** (virtual-keyboard-unstable-v1, as in wayland-protocols-misc 0.3.12). `sandbox/tools/virtual-keyboard-unstable-v1.xml`, an unchanged copy, copyright © 2008-2011 Kristian Høgsberg, © 2010-2013 Intel Corporation, © 2012-2013 Collabora, Ltd., © 2018 Purism SPC, MIT licence (in the file). Only the sandbox's test tool `vkbd` is built from it; it isn't installed.

**RQuickShare** (https://github.com/Martichou/rquickshare, GPL-3.0). One 24-byte constant, `WAKE_DATA` in `shell/assets/scripts/quickshare/nearby/bluez.py`, is the fixed Bluetooth advertisement RQuickShare sends (`core_lib/src/hdl/blea.rs`). It is used for interoperability and credited here. GPL-3.0 is compatible with Tessera's licence.

**end4's illogical-impulse** (https://github.com/end-4/dots-hyprland, GPL-3.0). Tessera's default keys and gestures follow end4's layout wherever both have the same action (`tools/gen-keymap.py`, `hypr/tessera/keybinds.lua`). The layout is followed; no code is copied.

## Data

**Unicode emoji data and CLDR annotations.** Copyright © Unicode, Inc. Unicode License v3.
- Files: `shell/assets/data/emoji.json` (built by `tools/gen-emoji-data.py`) and `shell/common/emoji.js`.
- Sources: Unicode's `emoji-test.txt` (the emoji, their names, order, groups and skin tones) and CLDR 49 annotations (search keywords).
- The licence's copyright and permission notice is in [LICENSES/Unicode-3.0.txt](LICENSES/Unicode-3.0.txt), as the licence requires.

**emojibase-data 18** (https://github.com/milesj/emojibase). Copyright (c) Miles Johnson. MIT License. Its GitHub and CLDR shortcode lists supply the `:shortcode:` names in `shell/assets/data/emoji.json`. The notice:

> Copyright (c) Miles Johnson
>
> Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## Pictures and sounds

| Files | Source | Licence |
|---|---|---|
| `shell/assets/wallpapers/*.jpg` (Glass's built-in set; the `tahoe-` file names are kept so existing settings still find them) | made by Tessera, `tools/gen-wallpapers.sh` | Tessera's (GPL-3.0-or-later) |
| `material/assets/wallpapers/*.jpg` | made by Tessera, `tools/make-material-wallpapers.py` | Tessera's |
| `shell/assets/sounds/` | made by Tessera, `tools/make-sounds.py` and `tools/make-directional-sounds.sh` | Tessera's |
| `shell/assets/devices/*.svg` | made by Tessera, `tools/device-pictures.py` | Tessera's |
| `material/assets/sounds/material/*.ogg` | made by Tessera, `tools/make-sounds.py material` and `tools/make-directional-sounds.sh` | Tessera's |
| `site/film/hero/assets/*.jpg` (website backgrounds) | photos from Unsplash (per-photo sources not recorded) | Unsplash License |

## Not shipped with Tessera

The installer can fetch these if you choose them. They are not part of Tessera and Tessera's licence doesn't cover them:

- **Apple's macOS wallpapers**: no longer fetched (an installer before 3 November downloaded them from a community mirror into `~/Pictures/Wallpapers/macOS`; `shell/assets/scripts/apple-wallpapers.py` removes exactly those files from an older install). © Apple Inc., all rights reserved.
- **Google Sans Flex**, the apps' font in Tessera's desktop look: Tessera's own copy (Tessera Sans Flex, above) is installed for apps in `~/.local/share/fonts/tessera` by `shell/assets/scripts/desktop-look.py`; only when that copy is missing is the original downloaded there unmodified with its licence from Google Fonts' repository (google/fonts, `ofl/googlesansflex`, a pinned commit and SHA-256). © 2015 The Google Sans Flex Authors, SIL Open Font License 1.1 (no Reserved Font Names). "Google", "Google Sans" and "Google Sans Flex" are trademarks of Google LLC; Tessera uses the name only to name the original font and isn't affiliated with Google.
- **Darkly** and **Breeze Plus** (AUR: darkly-bin, breeze-plus), the Qt apps' style and icons in Tessera's desktop look, when you choose the app style. Each under its own licence.
- **ttf-apple-emoji** (AUR), the Apple emoji style. Apple's font, repackaged by the AUR package; check its terms before you install it.
- Hyprland, Quickshell, the Bibata pointer, icon themes and other packages, each under its own licence. The glass plugin (`hypr/plugin/tessera-glass`) is built on your computer against Hyprland's headers (BSD-3-Clause).
- **The Rust crates Tessera's programs are built from** (`native/tessera-ui` and `native/tessera-events`): Slint, smithay-client-toolkit, wayland-rs, zbus, AccessKit, image, resvg, serde and what they use, at the versions in each `Cargo.lock`. They're downloaded from crates.io when the programs are built (on your computer, or by Tessera's release builder for the ready-made programs, which carry them compiled in); none are in this repository. Most are under the MIT licence, the Apache License 2.0, or either; some under BSD, Zlib, MPL-2.0 or the Unicode License v3. `tools/rust-licences.py` lists every crate with its licence and copyright lines, from the `Cargo.lock` files and the crates' own sources.
- **Slint** (the toolkit tessera-ui is drawn with) is `GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0`. Tessera uses it under **GPL-3.0-only**, so the tessera-ui program as distributed is GPL-3.0-only; Tessera's own code stays GPL-3.0-or-later.

## Trademarks

macOS, AirPlay, iCloud and iPhone are trademarks of Apple Inc.; Android, Quick Share, Fast Pair, Chromecast, Google Lens and Material You are trademarks of Google LLC; other names belong to their owners. Tessera names them only to say what it works with or resembles. Tessera is not affiliated with or endorsed by any of them.

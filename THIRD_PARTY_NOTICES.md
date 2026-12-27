# Third-Party Notices

CamBridge source code is licensed under the **MIT License** (see [LICENSE](LICENSE)).

When redistributing compiled `cambridge.exe` binaries, include this `THIRD_PARTY_NOTICES.md` file alongside the executable.

---

## 1. External Runtime Components (Process / IPC Boundary Only — Not Linked)

CamBridge invokes or communicates with the following external tools installed separately on the user's system and does **not** statically or dynamically link them into `cambridge.exe`:

1. **Android Debug Bridge (`adb.exe`)** — Android SDK Platform-Tools (`Apache-2.0`)
2. **scrcpy (`scrcpy-server`)** — Genymobile (`Apache-2.0`, https://github.com/Genymobile/scrcpy)
3. **FFmpeg (`ffmpeg.exe`)** — FFmpeg Developers (`LGPL-2.1+` / `GPL-2.0+` depending on the user's installed build, https://ffmpeg.org) — spawned as an isolated child process over stdin/stdout pipes.
4. **OBS Virtual Camera (`obs-virtualcam-module64.dll` / `32.dll`)** — OBS Project (`GPL-2.0-only`, https://github.com/obsproject/obs-studio) — pre-installed DirectShow filter accessed strictly across the public Windows shared-memory IPC protocol (`OBSVirtualCamVideo`).

---

## 2. Embedded Default UI Fonts (`epaint_default_fonts 0.31.1`)

`cambridge.exe` links `eframe 0.31.1` / `epaint_default_fonts 0.31.1`, which embeds four fallback fonts (`Hack-Regular.ttf`, `NotoEmoji-Regular.ttf`, `Ubuntu-Light.ttf`, `emoji-icon-font.ttf`) under `(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0`. Their copyright notices and full license texts are reproduced below.

### 2.1 Hack (`Hack-Regular.ttf`) — MIT License & Bitstream Vera License

```text
The work in the Hack project is Copyright 2018 Source Foundry Authors and licensed under the MIT License

The work in the DejaVu project was committed to the public domain.

Bitstream Vera Sans Mono Copyright 2003 Bitstream Inc. and licensed under the Bitstream Vera License with Reserved Font Names "Bitstream" and "Vera"

MIT License

Copyright (c) 2018 Source Foundry Authors

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

BITSTREAM VERA LICENSE

Copyright (c) 2003 by Bitstream, Inc. All Rights Reserved. Bitstream Vera is a trademark of Bitstream, Inc.

Permission is hereby granted, free of charge, to any person obtaining a copy of the fonts accompanying this license ("Fonts") and associated documentation files (the "Font Software"), to reproduce and distribute the Font Software, including without limitation the rights to use, copy, merge, publish, distribute, and/or sell copies of the Font Software, and to permit persons to whom the Font Software is furnished to do so, subject to the following conditions:

The above copyright and trademark notices and this permission notice shall be included in all copies of one or more of the Font Software typefaces.

The Font Software may be modified, altered, or added to, and in particular the designs of glyphs or characters in the Fonts may be modified and additional glyphs or characters may be added to the Fonts, only if the fonts are renamed to names not containing either the words "Bitstream" or the word "Vera".

This License becomes null and void to the extent applicable to Fonts or Font Software that has been modified and is distributed under the "Bitstream Vera" names.

The Font Software may be sold as part of a larger software package but no copy of one or more of the Font Software typefaces may be sold by itself.

THE FONT SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO ANY WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF COPYRIGHT, PATENT, TRADEMARK, OR OTHER RIGHT. IN NO EVENT SHALL BITSTREAM OR THE GNOME FOUNDATION BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, INCLUDING ANY GENERAL, SPECIAL, INDIRECT, OR CONSEQUENTIAL DAMAGES, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF THE USE OR INABILITY TO USE THE FONT SOFTWARE OR FROM OTHER DEALINGS IN THE FONT SOFTWARE.

Except as contained in this notice, the names of Gnome, the Gnome Foundation, and Bitstream Inc., shall not be used in advertising or otherwise to promote the sale, use or other dealings in this Font Software without prior written authorization from the Gnome Foundation or Bitstream Inc., respectively. For further information, contact: fonts at gnome dot org.
```

### 2.2 Noto Emoji (`NotoEmoji-Regular.ttf`) — SIL Open Font License 1.1

```text
Copyright 2013 Google Inc. All Rights Reserved.
This Font Software is licensed under the SIL Open Font License, Version 1.1.

-----------------------------------------------------------
SIL OPEN FONT LICENSE Version 1.1 - 26 February 2007
-----------------------------------------------------------

PREAMBLE
The goals of the Open Font License (OFL) are to stimulate worldwide
development of collaborative font projects, to support the font
creation efforts of academic and linguistic communities, and to
provide a free and open framework in which fonts may be shared and
improved in partnership with others.

The OFL allows the licensed fonts to be used, studied, modified and
redistributed freely as long as they are not sold by themselves. The
fonts, including any derivative works, can be bundled, embedded,
redistributed and/or sold with any software provided that any reserved
names are not used by derivative works. The fonts and derivatives,
however, cannot be released under any other type of license. The
requirement for fonts to remain under this license does not apply to
any document created using the fonts or their derivatives.

DEFINITIONS
"Font Software" refers to the set of files released by the Copyright
Holder(s) under this license and clearly marked as such. This may
include source files, build scripts and documentation.

"Reserved Font Name" refers to any names specified as such after the
copyright statement(s).

"Original Version" refers to the collection of Font Software
components as distributed by the Copyright Holder(s).

"Modified Version" refers to any derivative made by adding to,
deleting, or substituting -- in part or in whole -- any of the
components of the Original Version, by changing formats or by porting
the Font Software to a new environment.

"Author" refers to any designer, engineer, programmer, technical
writer or other person who contributed to the Font Software.

PERMISSION & CONDITIONS
Permission is hereby granted, free of charge, to any person obtaining
a copy of the Font Software, to use, study, copy, merge, embed,
modify, redistribute, and sell modified and unmodified copies of the
Font Software, subject to the following conditions:

1) Neither the Font Software nor any of its individual components, in
Original or Modified Versions, may be sold by itself.

2) Original or Modified Versions of the Font Software may be bundled,
redistributed and/or sold with any software, provided that each copy
contains the above copyright notice and this license. These can be
included either as stand-alone text files, human-readable headers or
in the appropriate machine-readable metadata fields within text or
binary files as long as those fields can be easily viewed by the user.

3) No Modified Version of the Font Software may use the Reserved Font
Name(s) unless explicit written permission is granted by the
corresponding Copyright Holder. This restriction only applies to the
primary font name as presented to the users.

4) The name(s) of the Copyright Holder(s) or the Author(s) of the Font
Software shall not be used to promote, endorse or advertise any
Modified Version, except to acknowledge the contribution(s) of the
Copyright Holder(s) and the Author(s) or with their explicit written
permission.

5) The Font Software, modified or unmodified, in part or in whole,
must be distributed entirely under this license, and must not be
distributed under any other license. The requirement for fonts to
remain under this license does not apply to any document created using
the Font Software.

TERMINATION
This license becomes null and void if any of the above conditions are
not met.

DISCLAIMER
THE FONT SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO ANY WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT
OF COPYRIGHT, PATENT, TRADEMARK, OR OTHER RIGHT. IN NO EVENT SHALL THE
COPYRIGHT HOLDER BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
INCLUDING ANY GENERAL, SPECIAL, INDIRECT, OR CONSEQUENTIAL DAMAGES,
INCLUDING ANY LOST PROFITS OR LOST SAVINGS, ARISING FROM THE USE OR
INABILITY TO USE THE FONT SOFTWARE OR FROM OTHER DEALINGS IN THE FONT
SOFTWARE.
```

### 2.3 Ubuntu Light (`Ubuntu-Light.ttf`) — Ubuntu Font Licence 1.0

```text
Copyright 2010, 2011 Canonical Ltd.

-------------------------------
UBUNTU FONT LICENCE Version 1.0
-------------------------------

PREAMBLE
This licence allows the licensed fonts to be used, studied, modified and
redistributed freely. The fonts, including any derivative works, can be
bundled, embedded, and redistributed provided the terms of this licence
are met. The fonts and derivatives, however, cannot be released under
any other licence. The requirement for fonts to remain under this
licence does not require any document created using the fonts or their
derivatives to be published under this licence, as long as the primary
purpose of the document is not to be a vehicle for the distribution of
the fonts.

DEFINITIONS
"Font Software" refers to the set of files released by the Copyright
Holder(s) under this licence and clearly marked as such. This may
include source files, build scripts and documentation.

"Original Version" refers to the collection of Font Software components
as received under this licence.

"Modified Version" refers to any derivative made by adding to,
deleting, or substituting -- in part or in whole -- any of the
components of the Original Version, by changing formats or by porting
the Font Software to a new environment.

"Copyright Holder(s)" refers to all individuals and companies who have a
copyright ownership of the Font Software.

"Substantially Changed" refers to Modified Versions which can be easily
identified as dissimilar to the Font Software by users of the Font
Software comparing the Original Version with the Modified Version.

To "Propagate" a work means to do anything with it that, without
permission, would make you directly or secondarily liable for
infringement under applicable copyright law, except executing it on a
computer or modifying a private copy. Propagation includes copying,
distribution (with or without modification and with or without charging
a redistribution fee), making available to the public, and in some
countries other activities as well.

PERMISSION & CONDITIONS
This licence does not grant any rights under trademark law and all such
rights are reserved.

Permission is hereby granted, free of charge, to any person obtaining a
copy of the Font Software, to propagate the Font Software, subject to
the below conditions:

1) Each copy of the Font Software must contain the above copyright
notice and this licence. These can be included either as stand-alone
text files, human-readable headers or in the appropriate machine-
readable metadata fields within text or binary files as long as those
fields can be easily viewed by the user.

2) The font name complies with the following:
(a) The Original Version must retain its name, unmodified.
(b) Modified Versions which are Substantially Changed must be renamed to
avoid use of the name of the Original Version or similar names entirely.
(c) Modified Versions which are not Substantially Changed must be
renamed to both (i) retain the name of the Original Version and (ii) add
additional naming elements to distinguish the Modified Version from the
Original Version. The name of such Modified Versions must be the name of
the Original Version, with "derivative X" where X represents the name of
the new work, appended to that name.

3) The name(s) of the Copyright Holder(s) and any contributor to the
Font Software shall not be used to promote, endorse or advertise any
Modified Version, except (i) as required by this licence, (ii) to
acknowledge the contribution(s) of the Copyright Holder(s) or (iii) with
their explicit written permission.

4) The Font Software, modified or unmodified, in part or in whole, must
be distributed entirely under this licence, and must not be distributed
under any other licence. The requirement for fonts to remain under this
licence does not affect any document created using the Font Software,
except any version of the Font Software extracted from a document
created using the Font Software may only be distributed under this
licence.

TERMINATION
This license becomes null and void if any of the above conditions are
not met.

DISCLAIMER
THE FONT SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO ANY WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT
OF COPYRIGHT, PATENT, TRADEMARK, OR OTHER RIGHT. IN NO EVENT SHALL THE
COPYRIGHT HOLDER BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
INCLUDING ANY GENERAL, SPECIAL, INDIRECT, OR CONSEQUENTIAL DAMAGES,
ARISING FROM THE USE OR INABILITY TO USE THE FONT SOFTWARE OR FROM
OTHER DEALINGS IN THE FONT SOFTWARE.
```

### 2.4 Emoji Icon Font (`emoji-icon-font.ttf`) — MIT License

```text
MIT License

Copyright (c) 2014 John Slegers

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

---

## 3. Rust Runtime Crate Dependencies (`x86_64-pc-windows-gnullvm`)

Verified via `cargo tree --locked -p cambridge-app --edges normal,no-proc-macro`. Zero GPL / AGPL / LGPL crates are linked.

### Conjunctive (`AND`) and Special License Crates
- `dpi 0.1.2` — `Apache-2.0 AND MIT`
- `epaint_default_fonts 0.31.1` — `(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0` (font notices above)
- `clipboard-win 5.5.1`, `error-code 3.4.0` — `BSL-1.0`
- `libloading 0.8.9` — `ISC`
- `moxcms 0.8.2`, `pxfm 0.2.4` — `BSD-3-Clause OR Apache-2.0`
- `zerocopy 0.8.66` — `BSD-2-Clause OR Apache-2.0 OR MIT`
- `icu_collections 2.4.0`, `icu_locale_core 2.4.0`, `icu_normalizer 2.4.0`, `icu_normalizer_data 2.4.0`, `icu_properties 2.4.0`, `icu_properties_data 2.4.0`, `icu_provider 2.4.0`, `litemap 0.8.3`, `potential_utf 0.1.6`, `tinystr 0.8.5`, `writeable 0.6.4`, `yoke 0.8.4`, `zerofrom 0.1.8`, `zerotrie 0.2.5`, `zerovec 0.11.9` — `Unicode-3.0`

### Permissive (`MIT` / `Apache-2.0` / `Zlib` / `0BSD` / `Unlicense`) Crates
- **Apache-2.0**: `ab_glyph 0.2.33`, `ab_glyph_rasterizer 0.1.10`, `glutin 0.32.3`, `glutin_egl_sys 0.7.1`, `glutin_wgl_sys 0.6.1`, `owned_ttf_parser 0.25.3`, `winit 0.30.13`
- **MIT**: `glutin-winit 0.5.0`, `matchers 0.2.0`, `memoffset 0.9.1`, `nu-ansi-term 0.50.3`, `sharded-slab 0.1.7`, `simd-adler32 0.3.10`, `strsim 0.11.1`, `tracing 0.1.45`, `tracing-core 0.1.37`, `tracing-log 0.2.0`, `tracing-subscriber 0.3.24`, `winnow 0.5.40`, `zmij 1.0.23`
- **MIT OR Apache-2.0** (including `0BSD`/`Zlib`/`Unlicense` alternatives): `adler2 2.0.1`, `ahash 0.8.17`, `anstream 1.0.1`, `anstyle 1.0.15`, `anstyle-parse 1.0.1`, `anstyle-query 1.1.6`, `anstyle-wincon 3.0.12`, `anyhow 1.0.105`, `arboard 3.7.0`, `bitflags 2.13.2`, `bytemuck 1.25.2`, `byteorder-lite 0.1.0`, `cfg-if 1.0.5`, `clap 4.6.10`, `clap_builder 4.6.10`, `clap_lex 1.1.2`, `colorchoice 1.0.6`, `crc32fast 1.5.6`, `crossbeam-channel 0.5.17`, `crossbeam-utils 0.8.23`, `cursor-icon 1.2.0`, `ecolor 0.31.1`, `eframe 0.31.1`, `egui 0.31.1`, `egui-winit 0.31.1`, `egui_glow 0.31.1`, `emath 0.31.1`, `epaint 0.31.1`, `equivalent 1.0.3`, `fdeflate 0.3.7`, `flate2 1.1.11`, `form_urlencoded 1.2.3`, `glow 0.16.0`, `hashbrown 0.17.2`, `idna 1.1.0`, `idna_adapter 1.2.2`, `image 0.25.10`, `indexmap 2.15.0`, `is_terminal_polyfill 1.70.2`, `itoa 1.0.19`, `keyboard-types 0.7.0`, `lazy_static 1.5.1`, `lock_api 0.4.14`, `log 0.4.35`, `memchr 2.8.4`, `miniz_oxide 0.8.9`, `miniz_oxide 0.9.1`, `muda 0.16.1`, `nohash-hasher 0.2.0`, `num-traits 0.2.19`, `once_cell 1.21.4`, `once_cell_polyfill 1.70.2`, `parking_lot 0.12.5`, `parking_lot_core 0.9.12`, `percent-encoding 2.3.2`, `pin-project-lite 0.2.19`, `png 0.18.1`, `profiling 1.0.18`, `raw-window-handle 0.6.2`, `regex-automata 0.4.19`, `regex-syntax 0.8.12`, `scopeguard 1.2.0`, `serde 1.0.230`, `serde_core 1.0.230`, `serde_json 1.0.157`, `serde_spanned 0.6.9`, `smallvec 1.16.7`, `smol_str 0.2.2`, `stable_deref_trait 1.2.1`, `static_assertions 1.1.0`, `thiserror 2.0.24`, `thread_local 1.1.10`, `toml 0.8.2`, `toml_datetime 0.6.3`, `toml_edit 0.20.2`, `tray-icon 0.20.1`, `ttf-parser 0.25.1`, `unicode-segmentation 1.14.0`, `url 2.5.9`, `utf8_iter 1.1.0`, `utf8parse 0.2.2`, `utf_types 1.0.0`, `web-time 1.1.0`, `webbrowser 1.2.9`, `winapi 0.3.9`, `windows-link 0.2.1`, `windows-link 0.101.0`, `windows-sys 0.52.0`, `windows-sys 0.59.0`, `windows-sys 0.61.2`, `windows-sys 0.101.0`, `windows-targets 0.52.6`, `windows_x86_64_gnullvm 0.52.6`.

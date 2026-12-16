# Third-Party Licenses

This file primarily documents third-party binary components included in the distribution.
It is not intended to be a comprehensive license inventory of Rust crate dependencies. Rust crate dependencies are tracked through `Cargo.lock` and, when needed, generated license reports.

## Lucide icons

- Purpose: The GPUI Kit default icons and selected additional icons embedded by the GPUI application
- Source: `gpui-kit-assets 0.12.0`, which bundles Lucide SVG assets
- License: ISC; icons derived from Feather are additionally under MIT. Copyright (c) 2026 Lucide Icons and Contributors; Feather-derived icons copyright (c) 2013-present Cole Bemis.
- Upstream license file: `gpui-kit-assets-0.12.0/LICENSE-LUCIDE`
- Source: [Lucide](https://lucide.dev/)

The Lucide assets are distributed under the following ISC License:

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
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN TORT,
CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN
CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
```

The following Lucide icons are derived from the Feather project and use its MIT License:

```text
airplay, alert-circle, alert-octagon, alert-triangle, aperture, arrow-down-circle,
arrow-down-left, arrow-down-right, arrow-down, arrow-left-circle, arrow-left,
arrow-right-circle, arrow-right, arrow-up-circle, arrow-up-left, arrow-up-right,
arrow-up, at-sign, calendar, cast, check, chevron-down, chevron-left,
chevron-right, chevron-up, chevrons-down, chevrons-left, chevrons-right,
chevrons-up, circle, clipboard, clock, code, columns, command, compass,
corner-down-left, corner-down-right, corner-left-down, corner-left-up,
corner-right-down, corner-right-up, corner-up-left, corner-up-right, crosshair,
database, divide-circle, divide-square, dollar-sign, download, external-link,
feather, frown, hash, headphones, help-circle, info, italic, key, layout,
life-buoy, link-2, link, loader, lock, log-in, log-out, maximize, meh, minimize,
minimize-2, minus-circle, minus-square, minus, monitor, moon, more-horizontal,
more-vertical, move, music, navigation-2, navigation, octagon, pause-circle,
percent, plus-circle, plus-square, plus, power, radio, rss, search, server, share,
shopping-bag, sidebar, smartphone, smile, square, table-2, tablet, target,
terminal, trash-2, trash, triangle, tv, type, upload, x-circle, x-octagon,
x-square, x, zoom-in, zoom-out

MIT License (MIT)

Copyright (c) 2013-present Cole Bemis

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

## GPUI Kit theme palettes

- Purpose: The bundled Catppuccin Mocha, Everforest Dark, Flexoki Light, Gruvbox Dark, Solarized Light, and Tokyo Night palettes
- Source: [cbz-tools-optimizer theme assets](https://github.com/cbz-tools/cbz-tools-optimizer/tree/master/crates/gui/assets/themes), filtered from the upstream GPUI Kit v0.7.3 theme set
- Upstream source: [GPUI Kit v0.7.3 themes](https://github.com/longbridge/gpui-kit/tree/v0.7.3/themes)
- License and copyright: Apache License 2.0; Copyright 2024–2026 Longbridge. The full license text is included at `assets/fonts/Apache-2.0.txt`
- Scope: Each JSON file keeps the upstream theme definition and attribution, with the optimizer's one-theme-per-file filtering. GPUI Kit 0.12.0 is used by the application; the palette source version is intentionally retained as in Optimizer.

## libjpeg-turbo / TurboJPEG

- Purpose: The JPEG page decode backend for full images, thumbnails, and Viewer DCT-scaled images
- Source: `turbojpeg-sys 1.2.0` vendors libjpeg-turbo 3.1.0
- Linking: The bundled library is built from source and statically linked; no TurboJPEG or libjpeg DLL is distributed
- Build policy: `require-simd` is enabled and the Windows CI verifies that NASM is available
- Rust bindings: Pregenerated bindings are used; bindgen/libclang is not required for JPEG
- License: libjpeg-turbo uses compatible BSD-style licenses for the IJG/libjpeg and TurboJPEG components. The bundled source's `LICENSE.md` and `README.ijg` are the authoritative texts.
- Required attribution for binary distributions: “This software is based in part on the work of the Independent JPEG Group.”
- Scope note: The supported TIFF feature remains enabled. Its upstream `tiff` dependency has a separate, transitive `zune-jpeg` path for TIFF-internal ModernJPEG data; this is outside the standalone JPEG page path and is retained to avoid an unrelated TIFF codec refactor.

The TurboJPEG API component is also covered by the following Modified 3-clause BSD notice from libjpeg-turbo:

```text
Copyright (C)2009-2024 D. R. Commander. All Rights Reserved.
Copyright (C)2015 Viktor Szathmáry. All Rights Reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.
2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.
3. Neither the name of the libjpeg-turbo Project nor the names of its
   contributors may be used to endorse or promote products derived from this
   software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE
LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
POSSIBILITY OF SUCH DAMAGE.
```

## rars

- Purpose: RAR/CBR archive listing, reading, Library thumbnails, Page Map SLOW, and CBZ rebuilding
- Package: `rars 0.13.2`, pinned exactly in `Cargo.toml` and `Cargo.lock`
- Source: [bitplane/rars](https://github.com/bitplane/rars), tag `v0.13.2`, commit `c5fafb98ffe7655494f2e278dab0bb8ffba410ce`
- Crates.io archive SHA-256: `1847bb2911a4a532744c10fd7a4eb9c94a287c0e0ae8abb374586993b45cf1e5` (matched the registry API checksum and downloaded crate)
- License: Apache-2.0; upstream license text is `COPYING` at the source tag. The complete Apache-2.0 notice is included in `assets/fonts/Apache-2.0.txt`.
- Build/runtime: pure Rust; no bundled native UnRAR source, C build, UnRAR DLL, or `unrar_sys` FFI. The product keeps its default `rar` feature and enables only `cjk-names` and `encryption` from `rars`; crate default features are disabled.
- Dependency license scan: the locked `rars` dependency closure for the `x86_64-pc-windows-msvc` target with `gpui-ui,rar` selected contains 47 package records. Their Cargo metadata lists MIT/Apache-2.0, MIT-only, Unlicense/MIT, CC0/MIT-0/Apache-2.0, Unicode-3.0, and the combined Apache-2.0/MIT/BSD-3-Clause terms for `encoding_rs`. An unfiltered all-target metadata scan also includes `r-efi` under LGPL-2.1-or-later through a non-Windows target dependency; it is outside this Windows target closure. Cargo metadata is a package-level license inventory, not a substitute for checking the corresponding license texts and notices.
- Source provenance: the upstream author's [development account](https://bitplane.net/log/2026/05/rars/) describes research based on `unar`, `libarchive`, `UNRARLIB`, other public material, reverse engineering of official RAR binaries, and LLM-assisted documentation work. The tag, registry checksum, and license verify package identity and declared terms; they do not establish line-by-line code origin or clean-room provenance. A file-level provenance and legal review has not been completed, so source-origin and redistribution questions remain unresolved.

## dav1d DLL

- Purpose: Runtime dependency for the AVIF decoding backend (`image/avif-native`)
- Version: dav1d 1.5.5
- Upstream tag: `1.5.5` at commit `6c7bee685677fd997a431302be4fea8ea4017606` (VideoLAN mirror tag resolves to this commit)
- Source archive: `https://github.com/videolan/dav1d/archive/1.5.5.tar.gz`; SHA-512 `1bd117c17b6cb0a40278d87c068e76bffef80baa196662b08711b9fa4b10b8ac37fecb2ba00c77cfac9c3d1d94eb3e942663f7bf0fa3e4168723e4d08d937152`
- Build recipe: vcpkg repository commit `114d9fe62faf35856b45cf55cb93b57028a45d63`, `ports/dav1d` with only the source version/checksum overridden; `x64-windows` dynamic/shared Release, MSVC toolset `14.51.36231`, Meson `1.9.0`, NASM `3.01`, `enable_asm=true`, tests/tools disabled
- License: BSD-2-Clause (dav1d) and ISC (x86inc.asm)
- Repository source: `third_party/dav1d/dav1d.dll`
- DLL SHA-256: `b11386a294e8b242ce98a030cb32e00771ca42f7a93b10536f8fc6882f70c72f`
- Copy policy: `build.rs` prepares it next to the core executable; the release launcher embeds it and extracts it into its versioned local runtime directory
- Load policy: The core loads it next to the extracted core executable through the standard Windows DLL search
- `third_party/dav1d/LICENSE` includes the upstream BSD-2-Clause and x86inc.asm ISC license notices

### License notes

- Redistribution of the dav1d DLL is subject to both notices above
- Managed separately from the project’s own license

## FFmpeg runtime DLLs

- Purpose: Representative-frame extraction from VideoFile through `ff-sys` RAII APIs
- Distribution method: `build.rs` prepares the **dynamically linked** FFmpeg runtime DLLs from vcpkg `x64-windows`; the release launcher embeds the allowlisted runtime closure and extracts it next to the core executable
- Build dependency: `ffmpeg:x64-windows` (FFmpeg 9.0.3 `ff-sys` development libraries) and LLVM/libclang for bindgen
- Build policy: GPL and nonfree FFmpeg features are not enabled
- License: FFmpeg is used under an LGPL 2.1-or-later configuration. At distribution time, the applicable LGPL/source notices for the bundled DLLs and the notices for vcpkg dependency components are retained
- Source: https://ffmpeg.org/releases/ffmpeg-9.0.3.tar.xz and https://github.com/microsoft/vcpkg/tree/114d9fe62faf35856b45cf55cb93b57028a45d63/ports/ffmpeg (with `scripts/ffmpeg-9.0.3.patch` applied)
- Placement policy: Only the five families `avcodec-*`, `avformat-*`, `avutil-*`, `swresample-*`, and `swscale-*` are copied to `target/<profile>/` as an allowlist based on the actual binary's PE import closure and included in the release package
- `avfilter-*` is retained in vcpkg as a link-time development dependency of the current `ff-sys`, but it is not part of the runtime dependency closure of `cbz-viewer.exe` and is therefore not distributed
- Linking: vcpkg `x64-windows` dynamic/shared build. Static linking is not used
- Build requirements: MSVC x64, vcpkg FFmpeg development files, and LLVM/libclang for bindgen
- Release package: The `share/ffmpeg/copyright` file from the vcpkg installation used and `vcpkg.spdx.json` are included under `third_party/ffmpeg/`
- FFmpeg source bundle: The FFmpeg source after applying the vcpkg patches corresponding to the distributed runtime DLLs, together with the FFmpeg port/patch information, is provided as a separate GitHub Release asset (`ffmpeg-source-<tag>.zip`)

### License notes

- The configuration and redistribution conditions for FFmpeg follow the license notices for the actual vcpkg port and FFmpeg source used
- DLLs from vcpkg overlays or custom triplets containing GPL/nonfree codecs or libraries must not be mixed into the distribution

## JPEG XL Rust decoder

- Purpose: Static JPEG XL image decoding and Page Map header parsing
- Packages: `jxl 0.8.0`, `jxl_macros 0.8.0`, `jxl_simd 0.8.0`, and `jxl_transforms 0.8.0`
- License: BSD-3-Clause (the four packages declare this license in their Cargo manifests)
- Upstream license file: `jxl 0.8.0/LICENSE`
- Distribution: This file is included in the standard Windows release package by `scripts/package_windows_release.ps1`.

The JPEG XL Rust crates are distributed under the following BSD 3-Clause License:

```text
Copyright (c) the JPEG XL Project Authors.
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its
   contributors may be used to endorse or promote products derived from
   this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE
LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
POSSIBILITY OF SUCH DAMAGE.
```

## 7z / CB7 Rust decoder

- Purpose: Reading 7z / CB7 archives, including Page Map generation and CBZ rebuilds
- Package: `sevenz-turbo 0.31.4` (pinned in `Cargo.toml`)
- License: Apache-2.0
- Selected features: `aes256`, `native-crypto`, and `ppmd`; the crate's default features are disabled
- Decoder dependencies: `lzma-turbo 0.12.2` and `ppmd-turbo 0.2.3` are Apache-2.0; RustCrypto `aes 0.9.4`, `cbc 0.2.1`, and `block-padding 0.4.2` are MIT OR Apache-2.0; `crc-turbo 1.11.2` is MIT OR Apache-2.0 AND Zlib
- Excluded features: `aws-lc-crypto` (and its C/NASM build), `bzip2` / `bzip2-turbo` (LGPL-2.1-or-later), `compress`, and `util`
- Native and unsafe code: `sevenz-turbo`, `lzma-turbo`, and `ppmd-turbo` contain unsafe Rust for decoder windows/allocations and codec SIMD; `lzma-turbo` also enables its `asm` feature with Rust inline/naked assembly. These crates do not add a separate native library or require an external NASM step; the existing CI NASM check remains for TurboJPEG.
- CI: The default application feature set includes `sevenz`; the existing Windows release workflow compiles the core with the locked Rust toolchain and verifies MSVC and NASM for its other native dependencies. The selected 7z dependency features add no C build step.
- Source: [sevenz-turbo](https://github.com/scryer-media/sevenz-turbo), [lzma-turbo](https://github.com/scryer-media/lzma-turbo), and [ppmd-turbo](https://github.com/scryer-media/ppmd-turbo)

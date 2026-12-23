# Third-party notices

This application is licensed under GPL-3.0 (`LICENSE` in the source repository). It includes and bundles the third-party components below under their own licenses. Full texts: `licenses/GPL-2.0.txt`, `licenses/GPL-3.0.txt`. This file ships with the installer next to the executable.

## libmpv (bundled `libmpv-2.dll`)
- Project: mpv (https://mpv.io, source https://github.com/mpv-player/mpv). mpv's client API headers are ISC; the mpv core is GPLv2-or-later unless built with `-Dgpl=false` (LGPLv2.1-or-later).
- Binary used: `libmpv-2.dll` from the shinchiro `mpv-winbuild-cmake` release 20261210 (`mpv-dev-x86_64-20261210-git-afd386480c.7z`, build commit `afd386480c`), DLL SHA-256 `0cdea144d82472c0...`. Project page: https://github.com/shinchiro/mpv-winbuild-cmake, package source: https://github.com/shinchiro/mpv-winbuild-cmake/releases.
- Verified by inspecting the DLL's embedded build options: mpv meson options do NOT include `-Dgpl=false`, and `rubberband`, `libbluray`, `dvdnav`, `libarchive`, `libcurl`, `lcms2`, `openal`, `uchardet`, `spirv-cross`, `vulkan`, `vapoursynth`, `lua`, `javascript`, `sdl2-gamepad`, `sixel`, `subrandr` are enabled, and `libaom`/`dav1d`-family video libraries are linked (`prefer_static=true`, so these are inside the DLL). Treat the DLL as a **GPL-2.0-or-later combined work**. FFmpeg's own configure string (and thus whether it is GPL or LGPL, version 2 or 3) is NOT embedded in this DLL and was not independently verified; the more restrictive reading (GPL) is assumed.
- Redistribution: a GPL binary may be conveyed with the license text and an offer of (or access to) the Corresponding Source. The corresponding source for this exact binary is the build recipe and pinned commits at the repository and release above.
- Rust bindings: `libmpv2` / `libmpv2-sys` (LGPL-2.1), dynamically linked.

## Vendored RustyPipe (`third_party/rustypipe`)
- RustyPipe 0.11.4, GPL-3.0 (https://codeberg.org/ThetaDev/rustypipe). This copy is patched (Android client support, search "Song" artist fix, choice of the account's channel). Patched source is in this repository; license text in `third_party/rustypipe/LICENSE` and `licenses/GPL-3.0.txt`.
- The public YouTube TV OAuth client id/secret constants inside it are upstream's public values, not credentials of this project.

## Rust crates
427 crates (MIT, Apache-2.0, BSD, ISC, Unicode-3.0, MPL-2.0 and similar). See `licenses/rust-dependencies.md`. MPL-2.0 crates: cssparser, cssparser-macros, dtoa-short, option-ext, selectors, uniffi, uniffi_bindgen, uniffi_core, uniffi_internal_macros, uniffi_macros, uniffi_meta, uniffi_parse_rs, uniffi_pipeline, uniffi_udl (unmodified).

## Frontend (bundled into the WebView assets)
Svelte 5 (MIT), `@tauri-apps/api` (MIT/Apache-2.0), built with Vite (MIT, dev only).
- UI libraries bundled into the app: Bits UI (MIT), Hugeicons free icon set `@hugeicons/core-free-icons` and `@hugeicons/svelte` (MIT), Tailwind CSS v4 and `tw-animate-css` (MIT, compiled into the stylesheet), `tailwind-merge`, `tailwind-variants`, `clsx` (MIT), `svelte-toolbelt` (MIT, licence file in the package, no `license` field). shadcn-svelte is a code generator (MIT); the generated components are listed in `docs/limusic-provenance.md`.

- Font: IBM Plex Sans (variable, via `@fontsource-variable/ibm-plex-sans`, headings), SIL Open Font License 1.1, copyright IBM Corp. Licence text: `licenses/OFL-1.1-IBMPlexSans.txt`.
- Font: Oxanium (variable, via `@fontsource-variable/oxanium`, default UI font), SIL Open Font License 1.1, copyright The Oxanium Project Authors. Licence text: `licenses/OFL-1.1-Oxanium.txt`.

## Runtime-downloaded
Microsoft Edge WebView2 Runtime is downloaded by the installer's bootstrapper under Microsoft's own license; it is not redistributed in the installer.

## Android app
Kotlin, Jetpack Compose, Media3, AndroidX and Coil (Apache-2.0), JNA (Apache-2.0 or LGPL-2.1), Guava (Apache-2.0), UniFFI (MPL-2.0), and the font IBM Plex Sans (OFL 1.1, `licenses/OFL-1.1-IBMPlexSans.txt`). The shared Rust parts are the same as on Windows.

## Limusic (UI source, GPL-3.0)
Parts of the Windows UI are derived from Limusic v1.5.0 (https://github.com/SimoHypers/limusic, commit c25453066e3f32cfede4008d76f2443a374dff9c), licensed GPL-3.0 (`licenses/GPL-3.0.txt`), copyright the Limusic authors. Derived files (design tokens and presets, shadcn-style component primitives, utility helpers) are listed with their upstream paths and changes in `docs/limusic-provenance.md`. Limusic's name, logos and artwork are not used. Build-time and UI dependencies added for this: tailwindcss, @tailwindcss/vite, tw-animate-css, shadcn-svelte, bits-ui, tailwind-merge, tailwind-variants, clsx, @hugeicons/svelte and @hugeicons/core-free-icons (all MIT).

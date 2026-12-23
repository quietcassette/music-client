# Limusic provenance inventory

Upstream: https://github.com/SimoHypers/limusic, pinned tag `v1.5.0`, commit `c25453066e3f32cfede4008d76f2443a374dff9c`, licence GPL-3.0 (repo `LICENSE`; no per-file headers upstream). Combined work stays GPL-3.0 (already so via RustyPipe and libmpv).

| Local file | Upstream path (at pin) | Changes |
|---|---|---|
| `apps/windows/src/limusic.css` | `ui/src/routes/layout.css` lines 1-648, 1072-1178 | Tokens, 8 presets, `@theme inline`, base layer. Font imports reduced to Oxanium + IBM Plex Sans; Material You component overrides (649-1071) and all later app-specific rules not ported. |
| `apps/windows/src/lib/components/ui/**` (alert, alert-dialog, avatar, button, card, checkbox, command, dialog, input, input-group, popover, radio-group, scroll-area, select, separator, skeleton, slider, switch, tabs, textarea, tooltip) | `ui/src/lib/components/ui/**` | Verbatim except: dialog-content/dialog-footer `t('common.close')` replaced by the literal "Close"; dialog/alert-dialog overlays no longer call `windowCorners()` (our window has no transparent rounded frame). `chart` not ported (layerchart not adopted). |
| `apps/windows/src/lib/utils.ts` | `ui/src/lib/utils.ts` | Verbatim. |
| `apps/windows/src/lib/theme.svelte.ts` | none (own code) | Preset ids, labels and swatch colours (`PRESETS`) and the `--primary`/`--accent`/`--ring` override convention follow upstream `theme.svelte.ts`. |
| `apps/windows/src/lib/Icon.svelte` | none (own code) | Icon choices follow upstream (Hugeicons names used in its PlayerBar/Sidebar). |

Assets: no upstream images, logos, icons or fonts files copied. Fonts come from npm (`@fontsource-variable/oxanium`, `@fontsource-variable/ibm-plex-sans`, OFL-1.1).

## Phase 2 files (adapted, not verbatim)
`Titlebar.svelte`, `Sidebar.svelte`, `PlayerBar.svelte`, `SettingsModal.svelte`, `SearchBox.svelte` follow the layout and Tailwind classes of upstream v1.5.0 `Titlebar.svelte`, `Sidebar.svelte`, `PlayerBar.svelte`, `SettingsDialog.svelte` (GPL-3.0), rewritten against this app's state and commands.

## Phase 4 files (adapted, not verbatim)
`LyricsView.svelte`, `LyricsPanel.svelte`, `Ambient.svelte`, `MiniPlayer.svelte` and the queue panel in `NowPanel.svelte` follow the layout and behaviour of upstream v1.5.0 `LyricsView.svelte`/`LyricTimeline.svelte`, `Ambient.svelte`, `MiniPlayer.svelte` and `QueuePanel.svelte` (GPL-3.0, this project is GPL-3.0). Code is this app's own, written against its Rust player state; no upstream file was copied verbatim.


## Phase 5 files (adapted, not verbatim)
`views/Stats.svelte`, `ListeningChart.svelte`, `ListeningWhen.svelte`, `RecapModal.svelte`, and `lib/stats.ts` follow the layout and behaviour of upstream v1.5.0 `routes/stats/+page.svelte`, `ListeningChart.svelte`, `ListeningHours.svelte`, `ListeningDayparts.svelte`, `Recap.svelte`, `lib/stats.ts`, and `lib/recap.ts` (GPL-3.0). Charts are pure SVG/CSS (no `layerchart`/`d3` dependency), wired to `music_core::stats` and `stats_recorder.rs`.
## Phase 6 files (own code, upstream behaviour studied)
`audio_fx.rs`, `fx.svelte.ts`, `AudioFx.svelte`, `SpeedPicker.svelte` (Phase 7), `shortcuts.svelte.ts`, `ShortcutsEditor.svelte`, `ShortcutsHelp.svelte` are our own code. From upstream v1.5.0 `crates/player/src/lib.rs` we follow only ideas: labelled mpv `af` filters, rubberband for pitch, validating a filter on a throwaway null-output instance before accepting it, and `audio-device` switching. No upstream source lines were copied. `ShortcutsHelp.svelte` follows the idea of upstream `KeyboardShortcuts.svelte` (grouped reference dialog); its content and bindings are ours. EQ band gain tables are our own. Karaoke, romanisation, video and local-file code were studied and NOT ported (see `docs/phase6-compatibility.md`).

## Phase 7.1 files (own code)
`crates/core/src/discover.rs`, `views/Mood.svelte`, the Home mood chips, Library artist merge and playlist description are our own code written against live provider responses; no upstream Limusic source was copied for them. MIGRATION_3 is our own schema (`docs/migration3-schema.md`). Review 2026-12-11: no new Rust crates since v0.1.0 (Cargo.lock diff = version bumps only); npm additions are the approved Windows UI deps, all MIT/OFL.

## v0.3.0 Phase 3 (video prototype)
* `apps/windows/src-tauri/src/video.rs` `twin_position` and `Segment`: logic adapted from Limusic v1.5.0 `src-tauri/src/state.rs` (`twin_position`) and `crates/innertube/src/models/metadata.rs` (`Segment`); embedding order (`wid`, then `vo=gpu-next,gpu`, then `video-add`) follows `crates/player/src/video.rs`. GPL-3.0, same pin `c254530`.
* Phase 4 prototype (2026-12-22): the layering in `video.rs` (child window at `HWND_BOTTOM` under a WebView whose background turns transparent while a picture is up) is adapted from Limusic v1.5.0 `nativevideo_windows.rs`. GPL-3.0, same pin. `VideoStage.svelte`, `video.svelte.ts` and `Engine::video_align` are our own.
* Signed-in playback (2026-12-22): `player_js.rs` follows Limusic v1.5.0 `src-tauri/src/cipher/extractor.rs` and `cipher/config.rs` for how the two functions are called and how list entries are validated. GPL-3.0, same pin. The engine, caching and `signed_in.rs` are our own. Nothing was taken from its `potoken` module.

## Pre-Phase 4 Windows design review (2026-12-13)
The Home record feature, Browse popover, responsive player styling and dynamic icon fix are original changes to the existing components. Earlier provenance for the underlying controls still applies. No new upstream files, artwork or catalog data were added to the production bundle.

### Windows follow-up

The redesigned library, detail views, navigation, overlays, settings, theater, statistics, recap and mini player modify the existing local components documented above. The responsive layouts, record fallback in `apps/windows/src/record.svg` and interaction fixes are original additions. No further code or media was imported from upstream.

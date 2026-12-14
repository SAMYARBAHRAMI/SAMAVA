# Changelog

## 1.0.0 — 2026-12-14

First public release of **Samava** (ساماوا), the native Rust rebuild of the
original HTML/CSS/JavaScript PocketFX player. Tagline: "Your music. Your
sound. Offline." / «موسیقی تو، صدای تو، آفلاین»

- Native Rust app (egui/eframe + Symphonia + cpal); no browser/Electron/
  WebView runtime, fully offline, no accounts/telemetry/update checks.
  Only online actions: the small GitHub button opens the owner's profile
  and the optional Donate chip opens https://daramet.com/SAMYARBAHRAMI
  (browser only, only when clicked; the app stays fully offline). Samava
  is free/MIT with nothing locked; donating is never required.
- Windows 10/11 x64, Linux x64 and macOS (Apple Silicon + Intel, via CI)
  builds, plus a separate legacy build for Windows 7 SP1 / 8 / 8.1.
- Library with accent/case-insensitive search across title / artist /
  album / file name, multi-select, sort, All / Favorites / Playlists
  tabs, right-click menu, playlist chips (name + track count) in the main
  panel, a Playlists overview and a dedicated playlist view (create,
  rename, delete with confirmation, add/remove/reorder tracks with
  move up/down, play, shuffle, back to library). Playlists store real
  file paths (reconnect after reopening), the open playlist is restored
  on launch, M3U/M3U8 export/import (UTF-8 and UTF-16), drag-and-drop
  files and folders. Durations and tags are probed lazily in the
  background. No Sleep Timer and no Recently Played, by design.
- Playback: seek, volume/mute, repeat-one and shuffle (mutually
  exclusive), previous/next with wrap-around, missing/unplayable-file
  skipping and restart-on-Previous after 3 s, auto-advance, last track +
  position + full queue context remembered between sessions, a Queue /
  Up-next view showing the exact play order (click to jump), and
  keyboard shortcuts (Space/K, N/P, J/L, arrows, Ctrl+arrows, M, Q).
  Next-track preloading for near-gapless transitions (not sample-exact
  gapless) and OS media-session control (Windows SMTC on 8.1+ incl.
  flyout/lock-screen metadata; Linux MPRIS for desktop
  widgets/`playerctl`; Windows 7 keeps foreground media keys).
  No EQ preset buttons.
- Sound studio: 5-band EQ, bass, stereo width, reverb, and a
  redesigned Auto EQ — 4096-point FFT band-energy analysis of the pre-EQ
  signal, long-term attack/release smoothing, silence gating, a musical
  target curve, up to ±8 dB correction and automatic Bass / Width /
  Reverb / loudness-makeup adjustment with Gentle / Balanced / Strong
  strength, headroom compensation, a dynamic de-esser/harshness tamer
  (Auto EQ only; relative burst gate, so steady bright/loud-mastered
  material is untouched), gentler correction for dense loud-mastered
  songs, and a lookahead limiter. Manual
  sliders are the base; mint markers and `You`/`Auto` readouts show the
  effective value. Reset FX resets the manual sliders. **Samava Spatial Sound** is fully
  automatic with Auto EQ (adaptive headphone spatializer: frequency-
  dependent widening, crossfeed, early reflections, centre/vocal and mono
  stability; bypassed when Auto EQ is off). Spectrum visualizer reuses
  the same analysis.
- Single instance: a second launch forwards its files to the running
  Samava over a token-guarded loopback-only connection (which raises
  its window and plays them) and exits; any handoff failure falls
  back to a normal extra instance.
- Local state sidecars: `playback-state.json` holds the playing
  position (no whole-settings rewrite every few seconds) and
  `track-cache.json` caches probed duration/tags (size+mtime
  validated, capped), so restored libraries open without re-probing
  every file. `settings.json` format is unchanged.
- Optimized for low RAM/CPU: trimmed GUI features, subset embedded
  Vazirmatn font, streaming decode, no per-frame cloning/stat-ing,
  recycled analysis buffers, repaint-on-demand.
- English/Persian (EN/FA) interface with embedded Vazirmatn font.
- Cover art in Now Playing: embedded pictures and folder art, bounded
  on-demand cache, artwork-tinted glow, spinning-disc fallback.
- Broad format support via Symphonia: MP1/MP2/MP3, FLAC, WAV/ADPCM,
  AIFF/AIFC, OGG Vorbis, AAC/ALAC in M4A/MP4, CAF, MKV/WebM audio —
  the same set as the main build. Desktop does not play Opus/WMA.
  Folder import prunes hidden dot-entries below the picked root (the
  root itself / explicitly picked hidden files still import).
- Known limits at release: binaries are not yet release-signed
  (Windows unsigned / SmartScreen may warn; macOS ad-hoc signed only,
  not notarized / Gatekeeper may warn); macOS and the current Windows
  builds still need a real-device test.
- Verification at final packaging time (to be recorded in the release
  run): the desktop Rust test suites (main and legacy), the Android JVM
  unit tests and generated-sample decode checks, with every archive
  listed in `SHA256SUMS.txt`.
- MIT licensed. Owner: Samyar Bahrami (https://github.com/SAMYARBAHRAMI).

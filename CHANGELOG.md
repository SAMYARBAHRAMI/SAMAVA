# Changelog

## 1.0.0 — 2026-12-14

First public release of **Samava** (ساماوا), the native rebuild of the
original HTML/CSS/JavaScript PocketFX player. Tagline: "Your music. Your
sound. Offline." / «موسیقی تو، صدای تو، آفلاین»

- Native desktop app in Rust (egui/eframe + Symphonia + cpal) and a pure
  Kotlin Android app with zero third-party dependencies; no
  browser/Electron/WebView runtime, fully offline, no
  accounts/telemetry/update checks. Only online actions: the small GitHub
  button opens the owner's profile (https://github.com/SAMYARBAHRAMI) and
  the optional Donate chip opens the owner's donate page
  (https://daramet.com/SAMYARBAHRAMI) — both only in the browser, only
  when clicked; the app itself stays fully offline.
- Builds: Windows 10/11 x64, Linux x64, macOS 11+ (Apple Silicon + Intel,
  via CI), a separate legacy build for Windows 7 SP1 / 8 / 8.1 (x64 and
  x86), and Android 7+ universal APK/AAB. MIT licensed; owner Samyar
  Bahrami.
- Android hi-res/FLAC: declared float codec output is validated against
  the actual samples (vendor FLAC decoders that claim float but emit
  integer PCM are renegotiated as PCM16 instead of playing silently);
  hi-res sources above the device native output rate are resampled with
  a high-quality windowed-sinc resampler (no aliasing); flat/Auto-EQ-off
  playback is bit-exact so quality is never degraded; Auto EQ combines
  a static musical voicing with per-song adaptation so toggling it is
  clearly audible on all formats, with makeup gain (never quieter).
- Library: add files/folders recursively (folder scans prune hidden
  dot-files/dot-subfolders below the picked root — e.g. `.cache`, `.git`,
  macOS `._*` sidecars; the root itself and explicitly picked/dropped
  hidden files still import), drag-and-drop, misnamed files
  probed by content, accent/case-insensitive search across title /
  artist / album / file name, multi-select, sort (title / artist / size /
  recently added), All / Favorites / Playlists tabs, right-click menu,
  remove/clear. Durations and tags are probed lazily in the background.
- Playlists are always visible in the main panel (tabs + chips with track
  counts) with a dedicated playlist view: create, rename, delete with
  confirmation, add/remove/reorder tracks (move up/down; on Android also
  reorder the playlist list itself), play/shuffle, M3U/M3U8 import/export
  (UTF-8 and UTF-16). Playlists store real file paths and reconnect after
  reopening; the open playlist is restored on launch. No Sleep Timer and
  no Recently Played, by design.
- Playback: seek, volume/mute, repeat-one and shuffle (mutually
  exclusive), previous/next with wrap-around, restart-on-Previous after
  3 s, missing/unplayable-file skipping, auto-advance, last track +
  position + full queue context remembered between sessions, a Queue /
  Up-next view showing the exact play order (click/tap to jump), and
  desktop keyboard shortcuts (Space/K, N/P, J/L, arrows, Ctrl+arrows,
  M, Q). Next-track preloading for near-gapless transitions (not
  sample-exact gapless), automatic recovery when the output device
  disappears (headphones/Bluetooth unplugged: playback resumes at the
  same position on the new default output), and OS media-session
  control in the background
  (Windows SMTC incl. flyout/lock-screen metadata, timeline and
  shuffle/repeat; Linux MPRIS for desktop widgets/`playerctl`; Windows 7
  keeps foreground media keys). No EQ preset buttons.
- Sound studio: 5-band EQ (60/250/1k/4k/12k Hz), bass shelf, stereo
  width, reverb, Reset FX, and Auto EQ. On desktop Auto EQ analyzes the
  playing song locally (4096-point FFT band energy, long-term
  attack/release smoothing, silence gating, musical target curve) and
  per song corrects the EQ by up to ±8 dB and also adjusts Bass, Width,
  Reverb and loudness makeup, with Gentle / Balanced / Strong strength,
  headroom compensation and a lookahead limiter. Manual sliders are the
  base; mint markers and `You`/`Auto` readouts show the effective value.
  **Samava Spatial Sound** is fully automatic with Auto EQ (adaptive
  headphone spatializer: frequency-dependent widening, crossfeed, early
  reflections, centre/vocal and mono stability; bypassed when Auto EQ is
  off). While Auto EQ is on, a de-esser / harshness tamer dynamically
  pulls down short 5–10 kHz sibilance/harshness bursts only for the
  burst, and speech-like mono material (podcasts) gets its presence
  protected from cuts and its rumble/hiss bands protected from boosts.
  Spectrum visualizer reuses the same analysis. See `docs/AUTO_EQ.md`.
- Single instance on desktop (all builds incl. Windows 7/8 legacy): a
  second launch forwards its files/folders/playlists to the running
  Samava over a token-guarded loopback-only connection, which raises its
  window and plays them; `--help`/`--version` never touch the running
  instance, and any handoff failure falls back to a normal extra
  instance. Local state sidecars beside `settings.json`:
  `playback-state.json` (last track/position, so settings are not
  rewritten every few seconds) and `track-cache.json` (probed
  duration/tags, validated by file size + mtime).
- Cover art in Now Playing (desktop + Android): embedded pictures
  (ID3/FLAC/MP4/Vorbis) and `cover.jpg`-style folder art, bounded
  on-demand cache, artwork-tinted glow, spinning-disc fallback; on
  Android the art also appears in the notification and on the lock
  screen.
- English/Persian (EN/FA) interface with embedded Vazirmatn font and RTL
  layout; Persian track names, search and playlist names work on every
  platform.
- Broad desktop format support via Symphonia, tested with generated
  samples: MP1/MP2/MP3, FLAC, WAV/ADPCM (including 24-bit/192 kHz and
  5.1 downmix), AIFF/AIFC, OGG Vorbis, AAC/ALAC in M4A/MP4, CAF, and
  MKV/WebM audio — the Windows 7/8 legacy build plays the same set.
  Desktop does not play Opus/WMA; Android decodes with the phone's
  MediaCodec into Samava's own DSP (Opus included on most phones).
- Linux desktop integration: `.desktop` entry (EN/FA), hicolor icons
  (16–512px), AppStream metainfo and an `install.sh` in the tarball, so
  Samava appears in the launcher with its icon and opens audio files,
  folders and M3U playlists from the file manager / command line
  (`Samava song.mp3`, `--help`, `--version`); the Wayland app_id now
  matches the desktop entry. Flatpak manifest and AppImage builder are
  drafted with a readiness audit in `docs/LINUX_PACKAGING.md` — neither
  is published yet.
- Android: MediaStore library with live refresh, SAF file-picker
  fallback with persisted picks, search/sort, All / Favorites /
  Playlists, playlist CRUD + M3U import/export, foreground playback
  service with MediaSession + notification, audio focus/ducking, pause
  on headphone/Bluetooth disconnect, headset controls, home-screen
  widget (previous / play-pause / next), last track + position restored
  paused, adaptive launcher icon, EN/FA with RTL, GitHub button and
  optional Donate chip. Sound
  studio is Samava's own DSP on the decoded PCM (identical on every
  phone and output): 5-band EQ (60/250/1k/4k/12k), bass, width
  (100–200%), reverb, and signal-analyzing Auto EQ that also adjusts
  Bass/Width/Reverb, with automatic Spatial Sound only while Auto EQ
  is on and a limiter guarding peaks. Delayed audio-focus
  grants are handled: pressing play during a call waits for focus
  instead of erroring or starting over the call. No INTERNET
  permission; settings stay in private on-device storage, excluded from
  Android backup (`allowBackup=false`; Android 12+ data-extraction rules
  also exclude cloud backup and device-to-device transfer).
- Optimized for low RAM/CPU: size-optimized release profile
  (`opt-level = "s"`; measured Linux binary 14.63 → 11.06 MB, −24%,
  with decode/DSP still far above realtime — see
  `docs/PERFORMANCE.md`), trimmed GUI features, embedded subset
  Vazirmatn font, streaming decode (whole songs are never loaded into
  RAM), shared path/label handles, recycled analysis buffers,
  repaint-on-demand, no per-frame cloning/stat-ing.
- Store/release preparation (nothing submitted yet): EN+FA listing text,
  store icon + feature graphic, privacy policy and Play data-safety
  drafts, F-Droid metadata draft, desktop screenshots. See
  `docs/STORE_ASSETS.md`.
- Known limits at release: binaries are not yet release-signed
  (Windows SmartScreen / macOS Gatekeeper may warn — macOS is ad-hoc
  signed only, not Developer ID signed or notarized; Android test APK is
  debug-signed and the AAB debug-signed too, not store-ready —
  signing is prepared in
  `docs/SIGNING.md`); macOS and the current Windows builds still need a
  real-device test; Android effects vary by phone vendor, and the
  owner confirmed on 2026-12-14 that playback, FLAC and Auto EQ
  work correctly on his phone.
- Optional support: Samava is free/MIT with nothing locked; users who
  wish to support development can donate via
  https://daramet.com/SAMYARBAHRAMI (Donate chip in the app and Support
  section in the README, EN/FA). No donation is ever required.
- Verification at final packaging time (to be recorded in the release
  run, see `docs/RELEASE_CHECKLIST.md`): desktop Rust tests, Android JVM
  unit tests and generated-sample decode checks, with every archive
  listed in `SHA256SUMS.txt`.

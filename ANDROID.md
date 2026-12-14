# Samava for Android

**Status (2026-12-14): implemented; release packaging in progress, not
yet published.** A universal APK, an arm64 APK (the identical file —
there is no native code, so one APK runs on every ABI) and an AAB are
built and verified at packaging time (`apksigner verify`,
`aapt2 dump badging`, `bundletool validate`). The APKs are
**debug-signed sideload/testing builds** (under 1 MB), and the AAB is
**debug-signed too** (same fallback) — neither is store-ready; store
releases need the owner's release key via CI secrets (below), which
signs both. Users of the debug-signed test APK
must uninstall it before installing a release-signed build (different
signature). The owner has tested builds on his physical phone; on 2026-12-14 he confirmed playback, FLAC and Auto EQ work
correctly on his phone and approved publication. Please report device
results, especially audio effects and Bluetooth, which vary by vendor.

## Design

- **Pure Kotlin + framework APIs, zero third-party dependencies** (the
  PocketFX Android reference approach): tiny universal APK, installs on
  arm64 / armeabi-v7a / x86_64 / x86, F-Droid and Iranian-store friendly.
  Layout uses dp/sp throughout and handles density, font scale,
  orientation and RTL, so it adapts to all screen densities.
- **Library**: MediaStore scan (`is_music`, title sort) on a background
  thread with a `ContentObserver` live refresh, live search across
  title/artist/album, sort (title/artist/size/recently added), song
  count, scanning/empty/no-match states. Permission rationale with
  asked-before persistence and settings deep link. SAF `OPEN_DOCUMENT`
  browse-files fallback with persistable URI permissions; picked tracks
  persist across restarts. Tags (title/artist/album) win over filenames.
- **Playback**: foreground `PlaybackService` + `MediaSession` +
  MediaStyle notification (prev/play-pause/next, cover art in the
  notification and on the lock screen), audio focus with ducking and
  transient-loss resume, pause on `ACTION_AUDIO_BECOMING_NOISY`
  (headphone/Bluetooth disconnect), headset/media-button controls.
  Decoding is Samava's own pipeline — `MediaExtractor` +
  `MediaCodec` -> PCM -> Samava DSP -> `AudioTrack`
  (`USAGE_MEDIA`, so speaker/wired/Bluetooth/USB routing is the
  platform's, identical everywhere). This replaced the earlier
  `MediaPlayer` + session-audiofx architecture, which on some OEM
  stacks paused by itself after tap-to-play and left Sound Studio
  inaudible; the new path has no device effect to attach or fail.
  Delayed audio-focus grants wait and start on grant; permanent
  loss pauses without resume, transient loss (call) resumes only if
  it was playing, prompts duck to 25%, headset disconnect pauses
  and cancels any pending resume (no speaker blast), reconnect
  never auto-plays. Queue rules match desktop: wrap-around,
  Previous restarts after 3 s, shuffle/repeat mutually exclusive,
  invalid tracks skipped on auto-advance (a manually tapped bad
  track stops with one named message). An Up-next queue view shows
  the exact play order; tap a row to jump to it. The last track +
  position are restored paused after process death.
- **Home-screen widget**: last/current track title + artist with
  previous / play-pause / next, EN/FA with an RTL layout, push-only
  updates from the playback service (no periodic wakeups, zero cost
  when no widget is placed). Tapping the widget body opens the app;
  with nothing ever played, every tap just opens the app.
- **Playlists**: All / Favorites / Playlists tabs with Playlists always
  visible; create/rename/delete (confirm)/play/shuffle, add-remove
  multi-choice, move tracks up/down inside a playlist (in its own
  order: no search, Title sort) and reorder the playlist list itself,
  M3U import/export (UTF-8 and UTF-16), JSON persistence,
  open playlist restored. Favorites with heart toggles. No Sleep Timer,
  no Recently Played, no EQ preset buttons.
- **Sound studio**: Samava's own DSP on the PCM stream
  (`DspEngine`, pure Kotlin, unit-tested on measurable output) —
  5-band EQ (60/250/1k/4k/12k, ±12 dB), Bass shelf (±12 dB),
  Width (100–200% in the UI; the engine itself can also narrow),
  Freeverb-style Reverb, and Auto EQ with **automatic Spatial
  Sound active only while Auto EQ is on** (no manual spatial
  selector). Auto EQ analyzes the playing signal (5-band energy,
  long-term smoothing, silence gate), corrects toward a musical
  target (cap ±8 dB, Gentle/Balanced/Strong), and automatically
  adjusts Bass/Width/Reverb; manual sliders are the base and the
  UI shows the live effective values from the running DSP. A
  limiter (ceiling −1 dBFS) guards peaks; flat settings are a
  bit-exact bypass. Because the DSP is ours, Sound Studio sounds
  the same on every phone and every output (speaker, wired,
  Bluetooth, USB) and needs no `MODIFY_AUDIO_SETTINGS`. See
  `docs/AUTO_EQ.md`.
- **Licenses bundled in the package** (assets only, no UI change):
  `assets/licenses/LICENSE.txt` (Samava, MIT),
  `assets/licenses/THIRD_PARTY_NOTICES.txt` and
  `assets/licenses/APACHE-2.0.txt` (Kotlin standard library,
  Apache-2.0; the Android build has no other third-party
  dependencies).
- **EN/FA** toggle with RTL layout, GitHub icon button opening
  https://github.com/SAMYARBAHRAMI plus owner attribution and an
  optional Donate chip opening https://daramet.com/SAMYARBAHRAMI
  (both only in the browser, only on tap), fully offline —
  **no INTERNET permission**. Permissions used: media audio
  (`READ_MEDIA_AUDIO`, legacy storage up to API 32), foreground service
  (media playback), notifications, and wake lock. No
  `MODIFY_AUDIO_SETTINGS`: effects are Samava's own DSP.
  Settings/playlists live in private on-device storage, excluded from
  Android backup: `allowBackup=false`, and on Android 12+
  `dataExtractionRules` (`res/xml/data_extraction_rules.xml`) exclude
  every domain from both cloud backup and device-to-device transfer.

## Compatibility

- `applicationId`: `io.github.samyarbahrami.samava`
- `minSdk 24` (Android 7.0), `targetSdk/compileSdk 35` (Android 15).
- `versionCode 10000`, `versionName 1.0.0` (in sync with desktop).
- Formats: whatever the device's `MediaExtractor`/`MediaCodec`
  supports (MP3, AAC/M4A, FLAC, OGG/Vorbis, WAV, Opus on newer
  devices, …), decoded to PCM by Samava; mono and multichannel
  (5.1/7.1) are downmixed to stereo. Unplayable files are skipped
  with a message. (Desktop is the opposite in one respect: it
  does not play Opus/WMA.)

## Signing

Keys are **never committed**. Release signing reads
`SAMAVA_KEYSTORE_PATH` / `SAMAVA_KEYSTORE_PASSWORD` / `SAMAVA_KEY_ALIAS` /
`SAMAVA_KEY_PASSWORD` from CI secrets or a gitignored `keystore.properties`.
Without a release key the build falls back to debug signing and must be
labelled a sideload/testing build only. Full setup, backup rules and the
Windows/macOS equivalents: `docs/SIGNING.md`.

## Distribution

- Google Play: AAB + the privacy policy / data-safety drafts in
  `docs/privacy-policy.md` and `docs/play-data-safety.md`. Note: Play
  developer registration is not supported from Iran, so Play publication
  would need a supported-country account; Samava keeps **no proprietary
  Google dependencies** so GitHub releases, F-Droid and Iranian Android
  stores stay viable.
- F-Droid: listing text/icon in `fastlane/metadata/android/{en-US,fa-IR}/`
  plus the fdroiddata draft `metadata/io.github.samyarbahrami.samava.yml`.
- Store assets status and the phone-screenshot shot list:
  `docs/STORE_ASSETS.md` (phone screenshots still need a real device).

## Unit tests (JVM, no emulator)

Pure logic (FX math, search/sort normalization, playlist rules, M3U
import/export, settings persistence, gapless-preload planning and
audio-focus/Bluetooth policy) lives in `FxMath.kt`, `Models.kt`,
`LibraryLogic.kt` and `TransitionLogic.kt` with no Android
dependencies, and is covered by zero-dependency JVM tests in
`android/app/src/test`:

```sh
cd android
./run-unit-tests.sh   # needs JDK 17 + kotlinc 2.0.x; exits non-zero on failure
```

The script compiles the pure sources plus the tests and the
test-only `android.content`/`org.json` stand-ins in
`android/unit-tests/fakes` (in no Gradle source set, never in the
APK) and runs them on a plain JVM. The test sources also compile
under Gradle's `testDebugUnitTest` source set, but that task does
not execute the runner's `main()`; the script is canonical.

## Build locally

```sh
# Prerequisites: JDK 17, Android SDK (API 35)
cd android
./gradlew bundleRelease assembleRelease   # AAB + universal APK
```

GitHub Actions (`.github/workflows/android.yml`) does the same on a
hosted runner and stages `Samava-1.0.0-android-universal.apk`,
`Samava-1.0.0-android-arm64.apk` and `Samava-1.0.0-android.aab`.

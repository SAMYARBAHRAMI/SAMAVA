# Performance notes (measured 2026-12-13)

Numbers below were measured on the Linux x86-64 build in a shared
4-core VM (other builds running), so treat absolute times as
indicative and prefer the ratios. Re-measure before changing the
release profile again: a clean release build is ~13 CPU-minutes
here, almost all of it dependency codegen plus the single fat-LTO
link.

## Binary size

| Profile | Linux binary | gzip -9 | Notes |
| --- | ---: | ---: | --- |
| `opt-level = 3` (previous) | 14,632,016 B | 6,207,371 B | |
| `opt-level = 2` | 14,155,432 B | 5,973,594 B | only -3% size; decode speed equal to `3` |
| `opt-level = "s"` (current) | 11,055,912 B | 4,643,248 B | -24% size, slower decode/DSP (below) |
| `"s"` + per-package `3` for audio crates | 14,861,144 B | 5,559,949 B | fat LTO re-optimises at the final crate's level, so per-package overrides do not buy size back |

The Windows x64 exe (MinGW cross build, same profile family) was
7,331,328 B / 3,211,315 B gzipped at `opt-level = 3`. Linux is
roughly twice the Windows size because it statically carries both
X11 and Wayland stacks, AccessKit/AT-SPI (its own zbus 4), and the
xdg-portal file dialog (ashpd + zbus 5 + url/idna/ICU): ~330 unique
crates in the Linux tree vs ~190 for Windows. Known duplicate
stacks, all forced by eframe 0.29's pinned dependencies and only
fixable by an eframe upgrade: zbus 4 + 5, smithay-client-toolkit
0.19 + 0.20 (winit vs egui-winit's clipboard), calloop 0.13 + 0.14,
rustix 0.38 + 1.x, getrandom 0.2/0.3/0.4, rand 0.8 + 0.9
(transitive only; Samava itself uses the PRNG in `core.rs`).

`opt-level = "s"` is the shipped profile. Its costs, measured
with `examples/autoeq_bench.rs` and full-file decode of 180 s
stereo files (`examples/decode_check.rs`): Auto EQ analysis
24.9 -> 30.9 us per update (at 10 updates/s: 0.03% of one core),
full DSP chain 188 -> 203 ns/frame (0.9% of one core at
44.1 kHz), and decode slower by codec (FLAC ~+6%, AAC ~+17%,
Vorbis ~+33%, MP3 up to ~2x in a loaded-VM measurement, still
>200x realtime). `opt-level = 2` kept decode speed equal to `3`
(MP3 0.305 s vs 0.292 s per 180 s file) but saved only 3% size,
so it was rejected: the absolute CPU at `"s"` remains tiny even
on weak hardware, while the binary/archive shrink by a quarter.
Revisit if a future feature makes CPU, not size, the constraint.

Other profile choices, deliberately kept:

- `lto = "fat"`, `codegen-units = 1`, `strip = true`,
  `debug = false`: already maximal for size/speed; the cost is
  build time, which CI caching absorbs (release workflows build
  uncached on purpose, see `.github/workflows/ci.yml`).
- `panic = "unwind"` (default): five worker/playback sites use
  `catch_unwind` so a corrupt file cannot kill the app.
  `panic = "abort"` would save roughly the unwind tables
  (~1.1 MB of `.eh_frame`/`.gcc_except_table` on Linux) and is
  therefore not a safe trade.
- No UPX/packing: breaks signing/notarisation and SmartScreen
  reputation, and inflates startup RSS.

## Startup, idle, memory (Linux, Xvfb + llvmpipe, empty library)

- RSS plateau (~98-99 MiB total including Mesa/llvmpipe) reached
  within 0.5 s; total CPU to idle ~70-90 ms. First-ever run was
  ~112 MiB / ~310 ms CPU (cold page cache + shader compile).
- Idle CPU: exactly 0 scheduler ticks over 5.5 s paused/stopped.
  While playing, repaints are capped at ~8/s (120 ms) and tighten
  only near the track end; probe/cover/import workers wake the UI
  at 80-200 ms cadence only while they have work.
- `MALLOC_ARENA_MAX=1/2` changed RSS by ~1 MiB (noise), so no
  `mallopt` tuning is shipped.
- A 10k-track library heap was previously measured at ~4.77 MB;
  paths/labels are interned (`shared_path.rs`), search text is
  pre-normalised, and import/probe/cover work is batched and
  bounded per frame (see `tick` in `main.rs`).

## Cover art bounds

On-demand for the playing + next track only; rows never trigger
probing. Cache: 8 entries (positive and negative) of at most
256x256 RGBA = 2 MiB ceiling, plus the matching GPU textures.
Decode is bounded by encoded size (8 MiB), dimensions
(4096 px / 8 Mpx, checked from the header) and decoder allocation
limits. One caveat: Symphonia 0.5.5's metadata parsers ignore
`MetadataOptions` limits, so an oversized embedded picture still
lands in RAM transiently on the cover/duration workers before
being rejected; the duration probe now also requests
`limit_visual_bytes = 0` so it becomes a real bound when upstream
honours it.

## Embedded assets

Vazirmatn subset font 78,768 B (598 codepoints: Latin, Arabic,
presentation forms; GPOS/GSUB tables are unused by the renderer
but stripping them would save only ~20 KB and risks future
shaping, so the font is shipped as-is). The two 64x64 RGBA icons
are 16,384 B each raw but 1,873 / 5,270 B gzipped, so converting
them to PNG would save almost nothing in the archive. The Windows
`.ico` is 48,046 B of PNG entries (16-256 px), already minimal
for the sizes Windows requests.

## Persistence: probe cache + position sidecar (pass 9A)

Two sidecar files beside `settings.json` (whose format is
unchanged, so older versions read it exactly as before and ignore
the sidecars):

- `track-cache.json` persists probed duration/title/artist/album
  per file, validated against the file's size + mtime at import.
  A validated hit — including a cached negative result for
  corrupt/untagged files — queues no probe at all, so a restored
  10k library no longer re-opens every file on launch; a changed
  file (tag edit, re-encode) mismatches the fingerprint and
  re-probes. Entries are consumed on import (the track carries
  the metadata, so RAM does not hold a second copy), capped at
  50k, and written crash-safely (temp + fsync + rename) on a
  background thread once probing settles, periodically during a
  very long probe, and synchronously on exit. Deleting/corrupting
  it only costs one re-probe.
- `playback-state.json` holds only last track + position
  (~150 bytes) and is rewritten every 5 s while playing instead
  of the whole settings file. It is applied on load only when it
  names the settings file's last track and is at least as new as
  that file, so a downgrade's newer settings can never be
  overwritten by a stale sidecar. Full settings saves still record
  track/position/queue and refresh the sidecar afterwards.

Measured at 10k tracks (release, shared VM with other builds
running, `storage::tests::measure_10k_sidecars`): track-cache.json
1,877,799 B, serialize ~31 ms (background thread), parse ~28 ms at
startup — against re-probing 10k files; settings.json for the same
library (one 10k playlist + full queue/base) 2,826,031 B, so the
5-second position write drops from that whole file + fsync to a
148-byte sidecar.

## Known future wins (not done, with reasons)

- Replace `rfd`'s xdg-portal stack on Linux with a direct zbus
  FileChooser call (zbus 5 is already linked for MPRIS): would
  drop ashpd + url/idna/ICU from the Linux binary, but file-dialog
  behaviour differences need real-desktop testing.
- eframe upgrade past 0.29 to dedupe the zbus/smithay/calloop
  stacks above; large UI API churn, do it as its own change.

## Desktop optimization audit (pass 4, 2026-12-14)

Idle repaint: paused/stopped still schedules no repaint (0 ticks
measured previously); playing stays capped at ~8/s (120 ms,
tightening near track end). Two polling repaints were removed:
cover-art results and probe-cache-save completions now wake the UI
from their worker threads instead of a 100 ms poll / stranded
completion. Conversely, two *missing* wakes were added: the
700 ms settings-save debounce and the 30 s save/cache failure
retries now schedule exactly one wake at expiry, so a change from
the last interaction frame is persisted without waiting for an
unrelated frame. Import (80 ms) and duration-probe (200 ms)
cadences stay: their workers produce results in bulk, and the
cadence is what batches thousands of results into few redraws.

Per-frame allocations removed (all mirrored to the legacy build):

- The open-playlist view cloned the whole playlist every frame
  (Vec allocation + 3 Arc bumps per track; ~480 KB churn/frame at
  10k tracks). It now borrows; actions were already deferred.
- The queue window cloned the queue, the add-to-playlist picker
  materialised a `0..len` index Vec, and its picked set was
  collected every frame; all now borrow / materialise on click.
- Playlist chips, the playlists overview, the side playlists
  panel and the add-dialog playlist list built snapshot Vecs of
  cloned ids/names per frame; they borrow in place, clone ids
  only on click, and shape repeated card labels once per frame
  instead of once per card.
- Screen-reader labels (`sr_*`, icon buttons, playlist rows) were
  unshaped eagerly every frame although egui only asks for them
  on an event or with AccessKit active; they are built inside
  the `widget_info` closure now. Text-field callers also stopped
  cloning the field value per frame.
- `display_text`/`truncate` return `Cow`: Latin titles and
  already-fitting text borrow (egui still copies once into its
  own `RichText`), and truncation scans at most `max + 1` chars.
  Bilingual per-frame labels format only the displayed language
  (`pick_lazy`).
- With no OS media session live, the per-frame media snapshot
  (four string allocations) is no longer built; on Linux MPRIS,
  position-only frames update the shared snapshot in place
  instead of cloning it.
- Playlist rows skip the per-row `is_file()` stat when the
  cached missing count is zero (refreshed at most 5 s ago; a file
  deleted inside that window still fails gracefully on play).

Library virtualization: library, playlist view, queue and
add-dialog track lists use `show_rows` (only visible rows cost).
Playlist-count lists (chips, overview/side cards, add-dialog
playlist list) are not virtualized — card heights vary with
wrapped buttons — but they no longer allocate snapshots, and
playlist counts are small next to track counts.

Cover cache bounds unchanged (8 entries, <=256x256, 2 MiB
ceiling; encoded/dimension/pixel gates as above). Two fixes:
`ensure_cover` now touches the LRU entry, so prefetches cannot
evict the playing track's art and force a re-probe; and embedded
art is decoded from the borrowed metadata bytes instead of
copying up to 8 MiB of encoded picture out of the probe first.

Analysis thread: silent chunks (RMS below the -50 dBFS gate)
skip the 4096-point FFT and band aggregation and report a floor
spectrum, so the visualizer still falls dark and gains still
freeze. Measured with `examples/autoeq_bench.rs` on the shared
VM: loud update ~27-30 us (unchanged, 0.03% of one core at
10/s), silence update ~15 us in the same runs (~45% cheaper;
the remaining cost is the scalar RMS/window pass at
`opt-level = "s"`). Auto EQ off still analyses at ~2/s for the
spectrum visualizer, as before.

Known residual: the side panel's missing-file counts re-stat
every playlist track at most every 5 s on the UI thread (a
periodic hitch at very large playlist sizes); budgeting that
refresh across frames or moving it to a worker is future work.

## Desktop performance/RAM audit (pass 15, 2026-12-14)

Re-measured on the shared Linux VM (Xvfb + llvmpipe): empty-library
RSS plateau ~130 MiB including Mesa/llvmpipe (higher than the
2026-12-13 figure; shared-VM/driver variance, same binary family),
reached within ~1 s; idle CPU exactly 0 scheduler ticks over the
last 5 s of a 12 s paused run, empty and with a 2x10k-track
playlist library (RSS ~136 MiB). Startup restore, probe-cache
validation and first-frame deferral were already async/batched;
no change needed there.

The pass-4 known residual is fixed: missing-file counts no longer
stat every playlist track on the UI thread every 5 s. A lazily
spawned worker (`samava-missing`, no thread for an empty library)
runs the sweep, stat-ing each distinct path once however many
playlists contain it, and wakes the UI when counts land; stale
counts stay on screen meanwhile, and results whose
(id, track-count) signature no longer matches are discarded.
Measured with `measure_10k_sort_and_missing` (ignored test):
2x10k sweep 20.3 ms on the UI thread before, ~17.7-18.4 ms
deduped on the worker after — and, more importantly, off the
frame path entirely (job build is shared-handle clones only).
The playlist header's pre-cache fallback direct stat is gone too.

Filter/sort rebuild (paid per search keystroke and per
import/probe batch): `sort_key` now builds its key in one
allocation straight from the normalized character stream (was:
normalized string + key + a scratch string per digit run), and
`rebuild_filtered` reuses the previous index buffer instead of
allocating a fresh 80 KB Vec at 10k tracks (spare capacity is
handed back after a big shrink). Title-sort rebuild at 10k:
19.0 ms before, ~17.0-18.0 ms after (shared VM, best of 5).
Digit runs are length-prefixed instead of zero-padded to 20, so
natural order now holds for runs longer than 20 digits too;
keys are internal only, never persisted.

Channel memory bounds: duration-probe results are bounded to
2048 and cover-art results to 8 images (<= 2 MiB, matching the
texture cache) with worker backpressure, instead of unbounded
queues ahead of the per-frame drain budgets. Audited and left
as-is: analysis chunks (sync, capacity 2; recycle pool bounded
by chunks in flight), import results (8x128), single-instance
forwards, cover cache (8 entries), settings/track-cache/M3U/
cover decode caps, and the 10k-library heap budget test.

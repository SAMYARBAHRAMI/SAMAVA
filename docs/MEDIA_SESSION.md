# OS media session: Windows SMTC + Linux MPRIS

Samava registers with the operating system's media session so it can be
seen and controlled while it is in the background:

- **Windows (SMTC)** — hardware media keys, the volume flyout and lock
  screen media controls, Bluetooth headset buttons. Shows title,
  artist, album, playback status and (Windows 10+) a seekable timeline
  with shuffle/repeat state. Play, pause, stop, next, previous,
  fast-forward/rewind (±10 s), seek-to-position, shuffle and repeat
  requests are honoured.
- **Linux (MPRIS)** — `org.mpris.MediaPlayer2.samava` on the session
  bus at `/org/mpris/MediaPlayer2`: KDE/GNOME media widgets,
  `playerctl`, headset buttons via the desktop. Full Player interface:
  Play/Pause/PlayPause/Stop/Next/Previous/Seek/SetPosition, Metadata
  (title/artist/album/length/track id), PlaybackStatus, Position,
  Volume (read/write), Shuffle and LoopStatus (read/write), Can*
  properties, PropertiesChanged and Seeked signals; root interface
  with Raise/Quit/Identity/DesktopEntry.

Implementation: `src/media_session.rs`. Commands arrive on platform
threads, are queued over a channel, wake the UI (egui repaint), and are
applied on the UI thread in `SamavaApp::handle_media_commands`. State
is published from the UI tick and de-duplicated, so publishing every
frame costs a comparison, not OS calls.

## Dependency audit (why this is lightweight)

The obvious crates were rejected:

- `souvlaki` (SMTC+MPRIS+macOS) would add its own Windows bindings and
  a D-Bus stack; `windows`/`windows-sys` for SMTC alone is a large
  generated crate; `mpris-server`/`zbus` as a *new* dependency would
  duplicate the D-Bus stack.
- **Linux:** `zbus` is already linked into the Linux build via
  `rfd -> ashpd` (xdg-portal file dialog), with the `async-io` feature
  set. Declaring `zbus = { version = "5", default-features = false,
  features = ["async-io", "blocking-api"] }` directly adds **no new
  package** to `Cargo.lock` (`blocking-api` only enables a macro flag
  in the already-present `zbus_macros`); it merely keeps zbus's object
  server from being dead-stripped. Verified by diffing the package
  list before/after.
- **Windows:** no crate at all. The SMTC interfaces are called through
  hand-written COM vtables (layouts/GUIDs are the stable WinRT ABI,
  verified against the `windows` crate's generated bindings, which
  mirror the SDK metadata), and `raw-window-handle` (already in the
  tree via eframe) is declared directly only to obtain the HWND.
  Event-handler objects are minimal COM objects implementing
  `IUnknown` + the parameterized `TypedEventHandler<...>` interface +
  `IAgileObject`. The handler IIDs are the WinRT parameterized-type
  GUIDs: SHA-1 (UUIDv5-style, WinRT namespace prefix
  `11f47ad5-7b73-42c0-abae-878b1e16adee`) of
  `pinterface({9de1c534-6ae1-11e0-84e1-18a905bcc53f};rc(Windows.Media.SystemMediaTransportControls;{99fa3ff4-1742-42a6-902e-087d41f965ec});rc(Windows.Media.<Args>;{<args-iid>}))`,
  computed offline and cross-checked against the `windows-core`
  `GUID::from_signature` algorithm.
- **macOS:** inactive stub. `MPRemoteCommandCenter` /
  `MPNowPlayingInfoCenter` would need Objective-C runtime FFI
  (`objc_msgSend`) and linking `MediaPlayer.framework` — feasible with
  no new crate, but untestable in this environment, so it is
  documented rather than shipped blind. In-app shortcuts still work.

## Platform behaviour and fallbacks

- **Windows 7 (legacy build):** `combase.dll` does not exist, the
  dynamic load fails, the session stays inactive, and the pre-existing
  foreground media-key polling (`GetAsyncKeyState`, only while Samava
  is the foreground app) remains in charge. Nothing is linked
  statically against WinRT, so the binary still starts.
- **Windows 8.1:** base SMTC works (buttons, display, status). The
  timeline and shuffle/repeat requests live on
  `ISystemMediaTransportControls2` (Windows 10+); QueryInterface fails
  there and those features are skipped silently.
- **Windows 10/11:** everything above. When SMTC is live, the
  foreground key polling is disabled — Windows routes the keys to the
  active SMTC session, and polling too would double-trigger.
- **Linux without a session bus** (headless/SSH/container): session
  creation fails quietly; the app behaves as before.
- **Second Samava instance on Linux:** the MPRIS name is requested
  with `DoNotQueue`; if another instance owns it, this instance stays
  off MPRIS instead of stealing or queueing for the name.
- **Privacy:** MPRIS metadata contains title/artist/album/length and
  an opaque hashed track id — deliberately no `xesam:url`, so the
  local file path is not broadcast to every session-bus client. SMTC
  likewise receives only display metadata. No network is involved on
  either platform; the app remains fully offline.

## Known limits

- No cover-art thumbnail in SMTC/MPRIS (`mpris:artUrl`): Samava's art
  is embedded bytes decoded on demand; SMTC wants a
  `RandomAccessStreamReference` and MPRIS a URL, so both would need a
  temp-file/stream plumbing pass. The in-app art is unaffected.
- MPRIS `OpenUri` returns `NotSupported` and `SupportedUriSchemes` is
  empty: Samava plays files the user picked in the app, it does not
  import arbitrary URIs handed to it by other programs.
- Repeat is repeat-one only, so MPRIS `LoopStatus` reports
  `None`/`Track` (a client setting `Playlist` gets repeat-one, and
  the next PropertiesChanged corrects it to `Track`); SMTC
  `AutoRepeatMode.List` maps the same way. Shuffle and Repeat stay
  mutually exclusive, exactly like the in-app toggles.
- Playback rate is fixed: MPRIS `Rate`/`MinimumRate`/`MaximumRate`
  are all 1.0 and `SetRate` is ignored.
- MPRIS `DesktopEntry` is `io.github.samyarbahrami.samava` (the
  packaged desktop-file basename); if packaging renames the desktop
  file, update it so clients find the icon.

## Manual test checklist (needs real desktops)

Automated tests cover the pure mappings (status/button/time/track-id/
seek detection/property diff) and all targets compile, but the OS
integration itself can only be verified on real systems:

Windows 10/11:
1. Play a track, press the volume keys: the flyout shows Samava with
   title/artist/album and working play/pause/next/previous.
2. Minimise Samava; hardware/headset media keys still control it, and
   each press acts exactly once (no double toggle).
3. Drag the flyout/lock-screen seek bar: playback jumps; toggle
   shuffle/repeat there: the in-app toggles follow (and vice versa).
4. Start another player (e.g. a browser video): media keys go to the
   most recent session, Samava does not steal them.
5. Close Samava while paused: it disappears from the flyout.
6. Windows 7/8.1 legacy build: starts normally; on 7 media keys work
   while Samava is foreground; on 8.1 the SMTC controls appear.

Linux (KDE and GNOME):
1. `playerctl -l` lists `samava`; `playerctl -p samava metadata`
   shows title/artist/album/length; `playerctl -p samava play-pause`,
   `next`, `previous`, `position 30`, `volume 0.5`, `shuffle on`,
   `loop Track` all take effect in the app.
2. The KDE/GNOME media widget shows Samava with correct status and
   controls it while minimised; seeking in the widget moves playback
   and the widget position follows (Seeked/Position).
3. Pause, then use the widget/headset play button: resumes.
4. Launch a second Samava: `playerctl -l` still shows one `samava`
   (the first instance); closing it removes the entry.
5. No session bus (`DBUS_SESSION_BUS_ADDRESS=` unset in a bare TTY):
   Samava starts and plays normally.

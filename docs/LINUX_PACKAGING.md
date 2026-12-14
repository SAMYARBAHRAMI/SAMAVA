# Linux packaging — desktop entry, icons, Flatpak & AppImage audit

Pass 7A, 2026-12-13. **Nothing has been published or submitted** —
no Flathub submission, no AppImage release, no package repository.
This file records what now exists in the repo, what was verified
here, and what still needs a real desktop / submission step.

## What existed before this pass

The Linux release was a bare tarball: `Samava` binary + docs. No
`.desktop` file, no icon theme files, no AppStream metadata, no
Flatpak manifest, no AppImage tooling — so Samava did not appear in
app launchers, had no dock icon association, and could not be
chosen from a file manager's "Open With". Worse, the code already
*assumed* a desktop entry existed: the MPRIS `DesktopEntry`
property named `io.github.samyarbahrami.samava`, but no such file
was shipped, and the binary ignored command-line arguments, so an
`Exec=Samava %F` entry would have silently dropped opened files.

## Now in the repo

| Piece | Location |
|---|---|
| Desktop entry (EN + FA name/comment/keywords) | `packaging/linux/share/applications/io.github.samyarbahrami.samava.desktop` |
| hicolor icons 16/24/32/48/64/128/256/512 | `packaging/linux/share/icons/hicolor/<size>x<size>/apps/io.github.samyarbahrami.samava.png`, generated from the 1024px master by `scripts/generate-icons.py` (covered by its `--check`) |
| AppStream metainfo (EN + FA, screenshots, OARS rating) | `packaging/linux/share/metainfo/io.github.samyarbahrami.samava.metainfo.xml` |
| Installer / uninstaller (`--prefix`, `--destdir`, `--binary`) | `packaging/linux/install.sh` |
| Flatpak manifest draft | `packaging/flatpak/io.github.samyarbahrami.samava.yml` |
| AppImage AppDir builder (+ linuxdeploy/appimagetool when present) | `packaging/appimage/build-appimage.sh` |
| Consistency checker (stdlib only, no network) | `scripts/check-linux-packaging.py`, run in CI |

The `share/` tree mirrors `/usr/share`, so the tarball, `install.sh
--destdir`, the Flatpak manifest and the AppDir all consume the same
files. The Linux release tarball now contains `share/` +
`install.sh` next to the binary (see `release.yml`).

### One app id everywhere

`io.github.samyarbahrami.samava` is now a single `APP_ID` constant
in `src/main.rs`, used for the Wayland `app_id` (new in this pass —
without it Wayland compositors cannot match the window to the
desktop entry and show a generic icon), and it equals the
`.desktop` basename, the `Icon=` value, the hicolor file names,
the metainfo `<id>`/`<launchable>`, the Flatpak `app-id`, the
macOS bundle id and the MPRIS `DesktopEntry` (now referencing the
constant instead of a second literal). `StartupWMClass=Samava`
covers X11, where winit derives `WM_CLASS` from the binary name.
Side effect, checked: eframe also uses `app_id` as its storage
key, but Samava keeps all state in its own `settings.json`, so at
most egui's own memory file starts fresh once.
`scripts/check-linux-packaging.py` fails CI if any of these drift.

### Opening files actually works now

The binary parses its arguments (`parse_cli_args` in
`src/main.rs`): audio files, folders and `.m3u`/`.m3u8` playlists
are added to the library through the normal async import and
playback starts from the first playable track (a corrupt first
file is skipped, the opened queue becomes the play queue, an
explicit open wins over the paused last-track restore, and an
unplayable open falls back to that restore). `--help`/`--version`
print and exit; unknown options are an error (exit 2), never
silently ignored. That is what makes the desktop entry's `Exec=`
line and the `MimeType=` list honest. Note the shipped `.desktop`
file says `Exec=Samava %F` / `TryExec=Samava`, but `install.sh`
rewrites the *installed* copy to name the binary by absolute path
— `Exec="<prefix>/bin/Samava" %F` and `TryExec=<prefix>/bin/Samava`
(the final prefix, not `$DESTDIR$PREFIX` under staging) — because
the default `~/.local/bin` is not on every desktop session's PATH
and a failing `TryExec` would hide the launcher entry entirely.
Flatpak/AppImage consume the shipped file unchanged; their
runtimes rewrite `Exec` themselves. The MimeType list covers exactly the
decoder's formats (`AUDIO_EXTENSIONS`, which gained `weba`) plus
M3U and `inode/directory` (so a music folder can be opened with
Samava from the file manager and is walked recursively); it
deliberately claims no `video/*` types (Samava plays the
audio track of MKV/WebM/MP4, it is not a video player) and no
Opus/WMA (the desktop decoder cannot play them).

There are no desktop-entry Actions (Play/Pause etc.): Samava is
single-instance (a second launch forwards opened paths to the
running app over a token-guarded loopback connection and exits —
see `src/single_instance.rs`), but it has no CLI transport commands
for an action to invoke, and MPRIS already provides that control
properly.

## Installing from the tarball

```bash
tar -xzf Samava-1.0.0-linux-x64.tar.gz
./install.sh                    # ~/.local: launcher entry + icons
./install.sh --prefix /usr/local   # system-wide (with sudo)
./install.sh --uninstall
```

The installed launcher entry uses the absolute `Exec=`/`TryExec=`
path described above, so it works even when `<prefix>/bin` is not
on the session PATH (the installer prints a note in that case;
only running bare `Samava` in a terminal needs PATH).

Or just run `./Samava` / `./Samava song.mp3` without installing.
Runtime libraries are unchanged (see README): OpenGL, ALSA/
PulseAudio/PipeWire, X11/Wayland client libraries including
`libxkbcommon-x11-0` on X11. The binary is built on Ubuntu 22.04
(glibc 2.35+).

## Flatpak readiness audit

Draft manifest: `packaging/flatpak/io.github.samyarbahrami.samava.yml`.
**Not buildable/submittable yet** — blockers, in order:

1. **Cargo vendoring.** Flathub builds offline; the manifest needs
   a generated `cargo-sources.json` (flatpak-builder-tools'
   `flatpak-cargo-generator.py` against `Cargo.lock`) uncommented
   in its sources. Not generated here (needs that tool + network
   fetch of every crate).
2. **Source + runtime pins.** Replace the local `type: dir` source
   with the public git source (tag + commit) once the repo is
   pushed/tagged, and re-check `runtime-version` at submission
   time: the draft pins `26.08`, the current Freedesktop runtime
   as of 2026-12-13 (new Flathub apps should start on the current
   runtime; Flathub rejects EOL runtimes for new submissions).
3. **Filesystem permission.** The draft requests
   `--filesystem=home:ro`. Justification: playlists/favorites/the
   queue store real absolute paths, folder import walks
   recursively, and drag-and-drop delivers plain paths — a
   portal-only sandbox breaks all three (portal document paths
   are not the real paths playlists reconnect by). Read-only is
   enough: Samava writes only its sandbox config
   (`$XDG_CONFIG_HOME/samava`, redirected by Flatpak) and exports
   playlists through the file-chooser portal. Expect Flathub
   review to probe this; the narrowing path is
   `--filesystem=xdg-music:ro` + portal picks, at the cost of
   libraries outside `~/Music` needing re-picks and stored paths
   not reconnecting. That is a product decision for the owner,
   not something to silently change.
4. **Verify on a real Flatpak install** (none available here):
   ALSA→PipeWire/Pulse routing via `--socket=pulseaudio` (cpal
   speaks ALSA; the runtime routes it), Wayland + fallback-X11
   startup, portal file/folder dialogs (rfd/ashpd — no extra
   finish-arg should be needed), drag-and-drop under `home:ro`,
   the GitHub button (OpenURI portal; no network permission is
   granted, preserving the offline promise), and MPRIS
   (`--own-name=org.mpris.MediaPlayer2.samava` is in the manifest;
   without it the media widget silently never appears).

What is already Flathub-shaped: reverse-DNS app id matching the
desktop/metainfo/icon names, 128px+ icon, AppStream metadata with
screenshots and content rating, MIT license, offline build
commands installing to `/app/{bin,share}`, no network permission.
Screenshot URLs in the metainfo point at
`raw.githubusercontent.com/SAMYARBAHRAMI/SAMAVA/main/...` and only
resolve once the repository is public; the `<release>` has no
date until 1.0.0 actually ships — add both at release time.
`appstreamcli validate` / `flatpak-builder-lint` were not
available in this environment; run them before submitting.

## AppImage readiness audit

`packaging/appimage/build-appimage.sh` assembles a complete AppDir
(binary, desktop entry, hicolor icons, metainfo, root desktop +
icon + `.DirIcon`, argument-forwarding `AppRun`) and, when
`linuxdeploy` + `appimagetool` are on PATH, bundles libraries and
packs `Samava-1.0.0-<host-arch>.AppImage`. It downloads nothing.
Findings that shape it:

- `ldd` shows only `libasound`, `libc`, `libm`, `libgcc_s`: the
  whole windowing/GL stack (`libX11`, `libxkbcommon`,
  `libxkbcommon-x11`, `libwayland-client`/`-egl`, `libEGL`/
  `libGL`, `libXcursor`, `libXi`, `libXrender`) is `dlopen`ed by
  winit/glutin, so linuxdeploy cannot discover it from
  `DT_NEEDED`. GL/EGL/Wayland must come from the host
  (drivers/compositor; they are on the AppImage excludelist).
  `libxkbcommon` + `libxkbcommon-x11` are the pair most often
  missing on minimal installs — Samava exits at startup without
  the latter on X11 — so the script bundles them explicitly when
  the build host has them.
- Build on the oldest glibc to support (release CI: Ubuntu 22.04,
  glibc 2.35); an AppImage built on a newer distro silently raises
  the floor for everyone.
- ALSA config/plugins and the sound server stay host-side, as with
  the tarball; test playback, not just startup.
- Users need FUSE (or `--appimage-extract-and-run`); update info
  (zsync) and signing are optional and not configured — Samava
  itself never checks for updates, by design.

Not done here: no AppImage was built (linuxdeploy/appimagetool are
not installed in this environment and the script refuses to
download them). The AppDir assembly and its `AppRun` were tested;
the packed AppImage still needs a clean-system test on X11 and
Wayland before it could ship.

## Retry verification (2026-12-13, second pass)

Re-audited end to end; fixes from this pass: `inode/directory`
folder-open in the desktop entry, Flatpak runtime pin bumped to
the current `26.08`, AppStream `<supports>`/`<branding>` added,
and both shell scripts hardened — value-taking options fail
cleanly with exit 2 instead of a `set -u` crash, `install.sh`
requires an absolute `--prefix` and its `--uninstall` now works
from a lone script copy (hardcoded icon-size list, no `share/`
tree needed), and `build-appimage.sh` refuses to `rm -rf` an
`--appdir` that is `/`, `$HOME`, the repo root or a non-empty
directory without an `AppRun` marker, derives the output name /
`ARCH` / library search path from the host architecture instead
of hardcoding x86_64, and rejects `--binary`/`--output` inside
the AppDir. `scripts/check-linux-packaging.py` now also locks:
TryExec/StartupWMClass/EN-FA keys, semicolon-terminated list
keys, MimeType duplicates, metainfo categories == desktop
Categories, screenshot files/dimensions vs the repo, metainfo
release == Cargo version, Flatpak icon-size set and no wider
filesystem/device permission than the audited `home:ro`, both
scripts executable with the same APP_ID, and release.yml/CI
actually shipping/running the packaging.

Verified here: checker passes, `generate-icons.py --check`
passes (36 icons), DESTDIR install stages exactly binary +
desktop + metainfo + 8 icons and standalone uninstall removes
exactly those, a simulated release tarball (binary + `share/` +
`install.sh`) installs into a fresh `$HOME/.local` and
uninstalls cleanly, a fresh `cargo build --release --locked`
binary answers `--help`/`--version` (exit 0) and rejects unknown
options (exit 2) with no display present — the behaviour the
installed absolute-path `Exec="<prefix>/bin/Samava" %F` relies on
— and its `ldd` still shows only
libasound/libc/libm/libgcc_s, AppDir assembly + rerun + `AppRun`
argument forwarding work with that real binary, and the no-tools
AppImage path stops cleanly
after assembling the AppDir (exit 1, nothing downloaded).
`desktop-file-validate`, `appstreamcli`, `flatpak-builder`,
`linuxdeploy` and `appimagetool` are not installed in this
environment, so those validations remain pre-submission steps.

## Known gaps (all Linux packaging)

- **Single-instance: done, with one sandbox caveat.** Opening a
  file while Samava runs forwards it to the running instance
  (token-guarded loopback handoff, fail-open to a normal extra
  instance; `instance*.lock` in `$XDG_RUNTIME_DIR` when available,
  else the settings folder). Inside Flatpak without
  `--share=network` each launch has its own network namespace, so
  the handoff cannot reach the primary and the new launch runs as
  its own instance — the pre-single-instance behaviour. Native,
  AppImage, Windows and macOS installs get true single-instance.
  Wayland window-raising is best-effort (compositors may only flash
  the taskbar entry). MPRIS `OpenUri` and desktop Actions remain
  unimplemented.
- **No SVG icon.** There is no vector master; the hicolor PNGs go
  to 512px, which covers docks and software centres. A
  PNG-in-SVG would be a fake scalable icon, so none is shipped.
- **No deb/rpm (feasibility audited 2026-12-13, pass 8E).** A `.deb`
  is straightforward when wanted: stage with
  `install.sh --destdir <pkgroot> --prefix /usr --binary <Samava>`,
  add `DEBIAN/control` (`Package: samava`, `Version: 1.0.0`,
  `Architecture: amd64`, `Maintainer: Samyar Bahrami`,
  `Depends: libc6 (>= 2.35), libasound2, libxkbcommon0,
  libxkbcommon-x11-0, libwayland-client0, libgl1, libegl1` — the
  dlopen()ed X11/Wayland/GL stack must be declared even though
  `ldd` only shows libasound), ship README/LICENSE/CHANGELOG under
  `usr/share/doc/samava/`, `chmod 755` the staged directories
  (dpkg-deb rejects group-writable control dirs), then
  `dpkg-deb --build --root-owner-group`. This exact recipe was
  exercised in pass 8E against the current release binary: the
  package builds and contains binary + desktop entry + metainfo +
  8 hicolor icons + docs.
  The glibc floor ties the package to Ubuntu 22.04+/Debian 12+-era
  systems, matching the tarball. Still needed before shipping one:
  `lintian` clean, install/remove test on a clean Debian/Ubuntu VM
  (launcher entry + icon caches via dpkg triggers), and a decision
  on hosting (GitHub Release asset vs a real apt repository). An
  `.rpm` is the same staged tree plus a spec file; no new code.
  Neither is built or published today.
- **Real-desktop testing still needed:** GNOME + KDE, Wayland +
  X11 — launcher icon/name, dock matching (Wayland app_id, X11
  WM_CLASS), "Open With" for each claimed type, MPRIS widget,
  media keys. This environment has Xvfb only.

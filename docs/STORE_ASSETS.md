# Store / release assets — status & plan

Prepared 2026-12-13 (pass 4B); icons regenerated from the 1024px master in pass 6C. **Nothing has been published or submitted.**
Store-asset status for Samava 1.0.0. The ordered end-to-end
publish sequence (repo assembly, tagging, checksums, release) is
`docs/RELEASE_CHECKLIST.md`; this file covers the listing assets.

## Done in this repo

| Asset | Location | Notes |
|---|---|---|
| App icon master 1024×1024 | `assets/samava-1024.png` | Single source of truth. Every platform icon below is generated from it by `scripts/generate-icons.py` (run with `--check` to verify nothing drifted) |
| Desktop icons | `assets/samava.png` (256px), `assets/samava.ico` (16–256px, Windows), `assets/samava_64.rgba` (64px window icon), `assets/macos/Samava.iconset/` + `assets/macos/Samava.icns` | macOS artwork sits on Apple's 824px grid inside the 1024px canvas; release CI builds the bundle `.icns` from the checked-in iconset with `iconutil` |
| Android launcher icons | `android/app/src/main/res/mipmap-{mdpi…xxxhdpi}/ic_launcher{,_round}.png` | Legacy (<API 26) 48–192px; round variant is the adaptive composition under a circular mask, not a byte copy of the square |
| Store icon 512×512 | `fastlane/metadata/android/{en-US,fa-IR}/images/icon.png` | Full-bleed square (Play/F-Droid apply their own mask); meets Play hi-res icon spec |
| Feature graphic 1024×500 | `fastlane/metadata/android/en-US/images/featureGraphic.png` + Persian version in `fa-IR/images/` | Play spec; no alpha |
| Adaptive icon (Android 8+) | `android/app/src/main/res/mipmap-anydpi-v26/ic_launcher{,_round}.xml`, `drawable/ic_launcher_background.xml`, `drawable-nodpi/ic_launcher_foreground.png`, `drawable-nodpi/ic_launcher_monochrome.png` | Navy-gradient background + mark fitted inside the 66dp safe zone; monochrome layer enables Android 13+ themed icons |
| Listing text EN + FA | `fastlane/metadata/android/en-US/`, `fa-IR/` (`title`, `short_description`, `full_description`, `changelogs/10000.txt`) | Within Play limits: title ≤30, short ≤80, full ≤4000, changelog ≤500 chars (verified). Same tree serves F-Droid |
| Privacy policy (hosted-ready, EN+FA) | `docs/privacy-policy.md` | Intended URL `https://samyarbahrami.github.io/SAMAVA/privacy-policy` after enabling GitHub Pages (Settings → Pages → `main` / `/docs`) |
| Play data-safety + declarations | `docs/play-data-safety.md` | "No data collected/shared"; ads/app-access/rating/FGS answers |
| F-Droid metadata draft | `metadata/io.github.samyarbahrami.samava.yml` | Copy into fdroiddata fork; replace TODO commit with the v1.0.0 tag commit |
| Desktop screenshots | `docs/screenshots/samava-desktop-{en,fa,playlist,sound-studio}.png` | Generated under Xvfb from the release binary with a fictional demo library; all four are in the README |
| Linux desktop entry + hicolor icons + AppStream metainfo | `packaging/linux/share/{applications,icons/hicolor,metainfo}/io.github.samyarbahrami.samava.*` | EN/FA; icons generated from the 1024px master (16–512px); shipped in the Linux tarball with `install.sh`. Flatpak manifest + AppImage builder drafted, neither published — audit in `docs/LINUX_PACKAGING.md` |

### Icon polish check (findings)

- Design is consistent everywhere (navy gradient, purple S, mint play
  triangle + EQ bars) and legible at 48px.
- Only a 256px master existed — too small for Play's 512px icon; fixed by
  the 1024 redraw above (store icon derived from it).
- No adaptive icon existed; added (above). Legacy round icon was a byte
  copy of the square one; it is now a true circular rendering.
- Pass 6C visual check (contact sheet, light + dark, all sizes): the
  previous adaptive foreground overflowed the 66dp safe zone, so circle
  masks clipped the EQ bars; the regenerated foreground fits the safe
  zone and survives circle/squircle/square masks unclipped. macOS
  previously upscaled the 256px icon to 512/1024px in CI; the iconset
  now comes from the 1024px master. The mark stays recognisable down
  to 16px (S + mint bars), though fine detail merges at that size.
- The center EQ bar in the old 256px master runs into the bottom edge;
  the redraw keeps all bars inside the tile.

## Still needed before store submission

### Phone screenshots (real Android device — do not fake with desktop shots)

Play requires 2–8 phone screenshots (min 320px, max 3840px per side,
16:9–9:16); F-Droid reads the same fastlane folders. Capture on the
owner's phone with a clean demo library (fictional/public-domain tracks
with cover art, no personal notifications, battery/clock tidy), then save
as `fastlane/metadata/android/en-US/images/phoneScreenshots/1.png …` and
the Persian set under `fa-IR/images/phoneScreenshots/`.

Shot list (EN, then repeat in FA):

1. Library — All tracks, playlists chips visible, search bar
2. Now playing — cover art, seek bar mid-track, playing state
3. Sound Studio — Auto EQ on (Balanced), Spatial Sound automatic, EQ sliders
4. Playlists tab / open playlist with tracks
5. Favorites view
6. Notification + lock-screen playback controls
7. Search with results (Persian query in the FA set)
8. (Optional) Empty-library / permission rationale state

Also for Play: 7-inch and 10-inch tablet screenshots are optional;
skip unless a tablet is available. A short foreground-service demo video
may be requested (see `docs/play-data-safety.md`).

### Other blockers (owner decisions)

- Release signing keys (Android keystore; Windows/macOS signing) — see
  `docs/SIGNING.md`. Current APK and AAB are debug-signed (not store-ready).
- Play developer account in a supported country (registration is not
  supported from Iran); F-Droid and Iranian stores remain alternatives
  with the same fastlane metadata.
- Enable GitHub Pages so the privacy-policy URL resolves; push the repo
  and tag v1.0.0 (needed for the F-Droid build commit).
- The Sound Studio horizontal clipping spotted in an earlier screenshot
  round is fixed: `samava-desktop-sound-studio.png` (regenerated
  2026-12-13) shows all five EQ bands and slider ends inside the panel,
  and the shot is now used in the README. Re-shoot all desktop
  screenshots from the final packaged binary before store submission so
  they match the shipped build exactly.

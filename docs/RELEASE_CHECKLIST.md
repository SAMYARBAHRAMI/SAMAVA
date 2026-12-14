# Samava release / publish checklist

The single ordered checklist for shipping Samava 1.0.0. Nothing here
has been done yet: the GitHub repository
`SAMYARBAHRAMI/SAMAVA` exists but is empty, no tag exists, and no
build has been published. Companion docs: `docs/SIGNING.md` (keys),
`docs/STORE_ASSETS.md` (store listing), `docs/LINUX_PACKAGING.md`
(Flatpak/AppImage/deb), `docs/RELEASE_NOTES.md` (paste-ready notes).

**Gate rule:** satisfied 2026-12-14 — the owner confirmed the fix
on his phone and explicitly approved publication. Signing decisions
(below) remain the owner's.

## 1. Assemble the repository tree

The publishable tree is this project folder as-is. The canonical
legacy sources already live inside it at `legacy/`:

```text
<repo root> = pocketfx-rust/ contents
legacy/     = pocketfx-rust/legacy/ (canonical; its own Cargo.toml,
              src/, assets/, docs/, rust-toolchain.toml 1.77.2,
              .cargo/)
```

- [ ] Do **not** sync `legacy/` from the standalone
      `hidden_files/samava-legacy/` copy — that is a stale sibling
      outside the project tree, not a source of truth. Edit and
      verify `pocketfx-rust/legacy/` directly (same features as
      main; legacy README/docs are older variants — re-check them
      against the main README, especially Android/macOS/Linux
      claims, before publishing).
- [ ] Exclude from the commit: `target/` and `legacy/target/`,
      `android/.gradle/`, `android/app/build/`,
      `android/local.properties` (contains a local SDK path),
      `dist/`, `pkg*/`, `signed/`, any `*.keystore`/`*.jks`/`*.p12`/
      `keystore.properties`, built `*.apk`/`*.aab`. Root and
      `android/` `.gitignore` cover these; verify with
      `git status` before the first commit anyway.
- [ ] Confirm no secrets or personal paths are in the tree
      (`grep -rn` for the build machine's home path and any token
      shapes). Keys are never committed — see `docs/SIGNING.md`.

## 2. Version sync (all must say 1.0.0 / 10000)

The workflows hardcode `1.0.0` archive names and refuse a mismatched
tag; keep every version source in lockstep:

- [ ] `Cargo.toml` and `legacy/Cargo.toml` `version = "1.0.0"`
- [ ] `android/app/build.gradle` `versionName "1.0.0"`,
      `versionCode 10000`
- [ ] `.github/workflows/release.yml` + `android.yml` archive names
      and the `v1.0.0` tag guards
- [ ] macOS `Info.plist` version strings inside `release.yml`
- [ ] AppStream metainfo `<release version="1.0.0">` — add
      `date="YYYY-MM-DD"` on publish day
      (`packaging/linux/share/metainfo/…metainfo.xml`)
- [ ] `CHANGELOG.md` heading — replace "(unreleased — set the date
      when publishing)" with the real date
- [ ] `fastlane/metadata/android/{en-US,fa-IR}/changelogs/10000.txt`
- [ ] `metadata/io.github.samyarbahrami.samava.yml` (F-Droid draft)
      `versionName`/`versionCode`/`CurrentVersion*`
- [ ] Hardcoded archive names outside the workflows:
      `packaging/appimage/build-appimage.sh`
      (`Samava-1.0.0-<arch>.AppImage`), the README download table and
      `docs/RELEASE_NOTES.md` file lists

## 3. Final verification run (record the numbers)

- [ ] `cargo test --locked` (desktop) — record pass/ignored counts
- [ ] `android/run-unit-tests.sh` — record the count
- [ ] `python3 scripts/check-linux-packaging.py`
- [ ] `python3 scripts/generate-icons.py --check`
- [ ] Generated-sample decode checks (formats incl. the honest
      Opus/WMA desktop exclusion; Android plays device formats)
- [ ] Desktop folder import prunes hidden dot-entries below the picked
      root (root itself / explicitly picked hidden files still import),
      and Android backup exclusion is intact in the shipped manifest
      (`allowBackup=false` + `dataExtractionRules` excluding cloud
      backup and device-to-device transfer) and matches
      `docs/privacy-policy.md`
- [ ] Re-shoot desktop screenshots from the final binary if the UI
      changed since `docs/screenshots/`; phone screenshots on a real
      device per `docs/STORE_ASSETS.md` (never fake them)
- [ ] Real-device matrix, owner or trusted testers: Windows 10/11,
      Windows 7 SP1/8.1 x64 + x86 (legacy), Linux X11 + Wayland
      (launcher icon, "Open With", MPRIS widget, media keys), macOS
      Apple Silicon + Intel (Gatekeeper flow), Android phone
      (effects, Bluetooth, widget, notification/lock screen).
      macOS has never run on a real Mac — say so in the release
      notes until it has. Include the single-instance handoff in
      this matrix: open a second song from the file manager while
      Samava plays and confirm the running window raises and plays
      it (no second window, no settings clash).

## 4. Signing decisions (owner)

Current state: Windows unsigned (SmartScreen), macOS ad-hoc only
(Gatekeeper "Open Anyway"), Android APK and AAB debug-signed
(not store-ready).
CI activates signing automatically when the secrets exist; partial
secret sets now warn/fail instead of silently shipping unsigned.

- [ ] Android release keystore created by the owner, backed up
      offline twice, secrets added (or consciously ship the
      debug-signed sideload APK and say so — users must uninstall it
      before a future release-signed build)
- [ ] Windows: SignPath Foundation application approved + vars set,
      or consciously ship unsigned
- [ ] macOS: Apple Developer ID + notarization secrets, or
      consciously ship ad-hoc signed
- [ ] Release-notes "Honest limits" section matches the actual
      signing state of the shipped files

## 5. Push, tag, CI artifacts

- [ ] Push `main` (including the canonical in-tree `legacy/`) to
      `SAMYARBAHRAMI/SAMAVA`; confirm CI (`.github/workflows/ci.yml`)
      is green: Linux tests, Windows/macOS compile checks, Android
      debug build + JVM tests, Linux packaging checker
- [ ] Enable GitHub Pages (`main` / `/docs`) if the privacy-policy
      URL `https://samyarbahrami.github.io/SAMAVA/privacy-policy`
      will be used in store listings; remove the hosting note from
      `docs/privacy-policy.md`
- [ ] Tag `v1.0.0` and push the tag. This triggers `release.yml`
      (Windows, macOS arm64 + Intel, Linux, legacy Win7/8 x64 + x86)
      and `android.yml` (universal APK, identical arm64 APK, AAB)
- [ ] Download **all** workflow artifacts and confirm the legacy job
      actually produced its zips. The legacy job is deliberately
      **not** `continue-on-error`: a legacy build failure turns the
      workflow red, so a green workflow plus the downloaded legacy
      artifact (both zips present) is the proof they exist
- [ ] Spot-check each archive's contents (binary/app bundle, README,
      LICENSE, CHANGELOG, THIRD_PARTY_LICENSES, Vazirmatn license;
      Linux tarball also `share/` + `install.sh`; macOS zip holds
      `Samava.app` + docs)

Expected release files (10 archives + checksums):

```text
Samava-1.0.0-windows-x64.zip
Samava-1.0.0-windows7-8-legacy-x64.zip
Samava-1.0.0-windows7-8-legacy-x86.zip
Samava-1.0.0-linux-x64.tar.gz
Samava-1.0.0-macos-arm64.zip
Samava-1.0.0-macos-x64.zip
Samava-1.0.0-android-universal.apk
Samava-1.0.0-android-arm64.apk   (identical file, no native code)
Samava-1.0.0-android.aab
Samava-1.0.0-source.zip          (assembled manually, next step)
SHA256SUMS.txt                   (assembled manually, next step)
```

## 6. Source zip + combined checksums (manual — no workflow does this)

- [ ] Build `Samava-1.0.0-source.zip` from the tagged tree
      (e.g. `git archive --format=zip --prefix=Samava-1.0.0/ v1.0.0`),
      making sure `legacy/` and `android/` are inside and no
      `target/`/keystore/local files are
- [ ] Put every release file in one folder and generate the combined
      sums over exactly those files:
      `sha256sum Samava-1.0.0-* > SHA256SUMS.txt`, then verify with
      `sha256sum -c SHA256SUMS.txt` in a clean folder. CI's
      per-archive `.sha256` files must agree with the combined file.
- [ ] Never regenerate or re-zip an archive after its checksum is
      recorded; if a file changes, redo this whole step

## 7. Publish the GitHub Release

- [ ] Create the release from tag `v1.0.0`, paste the notes from
      `docs/RELEASE_NOTES.md` (EN + FA), attach all 11 files above
- [ ] Download the published files once from the release page and
      re-verify `SHA256SUMS.txt` against them
- [ ] Check the README download table, screenshot links and metainfo
      screenshot URLs resolve on the public repo
- [ ] Set the GitHub repository **About / description** to:
      `Samava — fast, lightweight, fully offline music player with Auto EQ & Spatial Sound for Windows, macOS, Linux & Android. Donate: https://daramet.com/SAMYARBAHRAMI`
      (fits GitHub's About length limit; do this only when publishing,
      with the owner's explicit approval)
- [ ] Confirm the owner GitHub profile link
      (https://github.com/SAMYARBAHRAMI) in the README / release notes /
      fastlane full descriptions (EN/FA), and the optional donate link
      (https://daramet.com/SAMYARBAHRAMI) at the top of the README
      description (EN/FA) and in its Support section, at the top of the
      release-notes description,
      `.github/FUNDING.yml` (Sponsor button), fastlane full descriptions
      (EN/FA), the AppStream metainfo `donation` URL and the F-Droid
      `Donate:` field — and that no feature is gated on donating

## 8. Stores / downstream (separate, later decisions)

- [ ] F-Droid: replace `TODO-REPLACE-WITH-v1.0.0-TAG-COMMIT` in
      `metadata/io.github.samyarbahrami.samava.yml` with the real tag
      commit, copy into a fdroiddata fork, open the merge request
- [ ] Google Play: needs a supported-country developer account
      (registration is not supported from Iran), release-signed AAB,
      privacy-policy URL, data-safety form (`docs/play-data-safety.md`),
      phone screenshots
- [ ] Flathub / AppImage / deb: drafts and blockers in
      `docs/LINUX_PACKAGING.md`; nothing submitted yet

## 9. Known time bombs

- **ubuntu-22.04 runner retirement (2027-04-17, brownouts from
  2027-03-23).** Only the shipped Linux binary still builds on that
  label, for the glibc 2.35 floor. Before then, move that job into an
  `ubuntu:22.04` container on a newer runner or raise the documented
  glibc floor (README + release notes) to the new baseline.
- **Action versions** use major tags (`actions/checkout@v7`,
  `actions/cache@v6`, `actions/upload-artifact@v7`,
  `actions/setup-java@v6`, `android-actions/setup-android@v4` —
  the Node-24 majors; the old v4/v3 Node-20 actions were bumped
  2026-12-14), not full-SHA pins. `.github/dependabot.yml`
  proposes monthly updates; review and merge them with CI green.
  Revisit SHA pinning if the signing secrets are added.
- **Rust `stable` is unpinned** for main builds (legacy is pinned to
  1.77.2). A future stable could raise OS baselines; the tag-time
  test/build steps are the canary — never tag without watching them.
- **`windows-latest` / `macos-15` images move.** Pin to a specific
  image if a runner update ever breaks the build; macOS deployment
  target is pinned to 11.0 in `release.yml`.

# Samava code signing — status and setup

**Current status (honest):** Samava 1.0.0 test builds are **not**
release-signed yet. The Android APK and AAB are debug-signed
(direct sideload testing only, not store-ready), Windows binaries
are unsigned (SmartScreen may
warn), and macOS bundles are only ad-hoc signed, not Developer ID
signed or notarized (Gatekeeper will warn). Everything below is prepared so signing can be switched on by
adding secrets — no code changes needed. **Never commit a keystore,
certificate, or password, and never send them in chat/email.**

## Android (release key — samyar creates it, once)

The release key identifies Samava forever; losing it means store
updates become impossible. Generate it **locally on your own computer**
with a strong password only you know:

```bash
keytool -genkeypair -v -keystore samava-release.keystore \
  -alias samava -keyalg RSA -keysize 4096 -validity 10000
```

Backup rules:
- Keep at least **two offline backups** (e.g. encrypted USB + password
  manager attachment). Store the password in your password manager.
- Never commit `*.keystore` / `keystore.properties` (both are
  gitignored) and never share them.
- For Google Play, this becomes your **upload key**; Play App Signing
  then holds the app signing key (recommended).

Local release build: create `android/keystore.properties` (gitignored):

```properties
storeFile=/absolute/path/samava-release.keystore
storePassword=…
keyAlias=samava
keyPassword=…
```

CI release build: add repository secrets
`SAMAVA_KEYSTORE_BASE64` (base64 of the keystore file),
`SAMAVA_KEYSTORE_PASSWORD`, `SAMAVA_KEY_ALIAS`, `SAMAVA_KEY_PASSWORD`.
The Android workflow decodes the keystore only when the secret exists;
without it, both the APK and the AAB stay debug-signed
(sideload/testing only; Play and other stores reject debug-signed
bundles).
Note: users who installed the debug-signed test APK must uninstall it
before installing the release-signed build (different signature).

## Windows (SignPath Foundation, free for open source)

Samava is MIT-licensed, so it can apply to the
[SignPath Foundation](https://signpath.org/) free code-signing program
for open-source projects. Checklist / application draft:

- [ ] Public GitHub repo with MIT LICENSE and README (done once published)
- [ ] Apply at signpath.org with: project name **Samava**, repo
      `SAMYARBAHRAMI/SAMAVA`, description "lightweight offline music
      player built with Rust", license MIT, maintainer Samyar Bahrami
- [ ] After approval, create in SignPath: organization, project
      `samava`, signing policy `release-signing`, and a **default**
      artifact configuration whose root element is `<zip-file>`
      containing `Samava.exe` (the workflow uploads the exe as a GitHub
      Actions artifact, which is a zip; the signing step uses the
      project's default artifact configuration)
- [ ] Add GitHub secrets/vars: secret `SIGNPATH_API_TOKEN`, vars
      `SIGNPATH_ORGANIZATION_ID`, `SIGNPATH_PROJECT_SLUG`,
      `SIGNPATH_SIGNING_POLICY_SLUG`
- [ ] The release workflow's Windows signing step activates
      automatically when `SIGNPATH_API_TOKEN` is present; until then
      builds are unsigned and SmartScreen may warn ("More info → Run
      anyway"). Signing builds reputation over time; SmartScreen
      warnings fade as downloads accumulate.

## macOS (Developer ID + notarization)

Requires a paid Apple Developer Program membership ($99/year).

- [ ] Create a **Developer ID Application** certificate; export `.p12`
- [ ] Add GitHub secrets: `APPLE_CERTIFICATE_BASE64`,
      `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`
      (e.g. `Developer ID Application: Samyar Bahrami (TEAMID)`),
      `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_PASSWORD`
      (app-specific password for notarytool)
- [ ] The release workflow then imports the certificate, codesigns
      `Samava.app` with hardened runtime, submits the zip to Apple
      notarization (`notarytool --wait`), and staples the ticket.
      Without these secrets the bundle stays ad-hoc signed only and
      Gatekeeper blocks first launch (macOS 15+: System Settings →
      Privacy & Security → Open Anyway; see README).

## Linux

No signing required for the tarball; integrity is covered by
`SHA256SUMS.txt`. A detached GPG signature can be added later if desired.

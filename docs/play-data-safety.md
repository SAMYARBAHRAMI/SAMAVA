# Google Play — Data safety & store declarations (ready answers)

Prepared 2026-12-13 for Samava 1.0.0
(`io.github.samyarbahrami.samava`, versionCode 10000).
Nothing here has been submitted; these are the answers to enter in Play
Console when the owner decides to publish. Every answer follows from one
fact: **the app has no `INTERNET` permission and collects nothing.**

## Data safety form

| Question | Answer |
|---|---|
| Does your app collect or share any of the required user data types? | **No** |
| (All data-type checkboxes: location, personal info, financial info, health, messages, photos/videos, audio files, files/docs, calendar, contacts, app activity, web browsing, app info & performance, device/other IDs) | **None collected, none shared** — audio files are read locally for playback only and never leave the device, so they are not "collected" in Play's sense (collection = transmitted off device) |
| Is all user data encrypted in transit? | Not applicable — no data is transmitted |
| Do you provide a way for users to request data deletion? | Not applicable — no data leaves the device; uninstalling / clearing storage deletes all local data (stated in the privacy policy) |
| Has your app been independently validated against a global security standard? | No (leave unchecked) |
| Privacy policy URL | `https://samyarbahrami.github.io/SAMAVA/privacy-policy` (after GitHub Pages is enabled; text ready in `docs/privacy-policy.md`) |

Resulting store label: **"No data collected · No data shared"**.

Local data is also excluded from Android backup (`allowBackup=false`;
on Android 12+ the data-extraction rules exclude cloud backup and
device-to-device transfer), matching `docs/privacy-policy.md`.

## Other Play Console declarations

- **Ads:** No, the app contains no ads.
- **App access:** All functionality is available without login or special
  access. (Reviewer note if asked: the app plays audio files already on
  the device; grant the media-audio permission to see the library.)
- **Content rating questionnaire:** Music/audio app; no violence, sexual
  content, profanity, gambling, drugs, or user-generated content; no
  sharing of user data; no digital purchases. Expected rating: Everyone.
  Note: lyrics/content of the user's own files are not provided by the app.
- **Target audience:** 13+ (or 18+ if preferred); not designed for
  children; no Families policy enrollment needed.
- **In-app purchases:** None.
- **Foreground service declaration (media playback):** Samava uses a
  `mediaPlayback` foreground service so music keeps playing in the
  background with a media-style notification (play/pause/next/previous)
  and headset controls. Playback is started by the user tapping a track;
  the service stops when playback is stopped. A short screen recording of
  starting playback and controlling it from the notification may be
  requested by Play review — record it on the test phone at submission.
- **Notification permission:** used only for the playback notification.
- **Photo/media permission (`READ_MEDIA_AUDIO`):** core functionality —
  listing and playing the user's local music library. No broad storage
  access; `READ_EXTERNAL_STORAGE` is capped at API 32.
- **Data deletion / account deletion:** no accounts exist.
- **Government / financial / health app:** No to all.
- **News app:** No.

## Listing assets (in this repo)

- Title / short / full description EN + FA: `fastlane/metadata/android/`
  (title ≤30 chars, short ≤80, full ≤4000, changelog ≤500 — verified).
- App icon 512×512 PNG: `fastlane/metadata/android/en-US/images/icon.png`
  (full-bleed; Play applies its own mask).
- Feature graphic 1024×500: `.../en-US/images/featureGraphic.png`
  (Persian version in `fa-IR/images/`).
- Phone screenshots: **still needed from a real Android device** — shot
  list and sizes in `docs/STORE_ASSETS.md`. Desktop screenshots in
  `docs/screenshots/` are for the README/GitHub, not for Play phone slots.
- Release notes: `fastlane/metadata/android/*/changelogs/10000.txt`.

## Submission blockers (owner decisions, not done here)

1. Play developer account in a supported country (registration is not
   supported from Iran — see ANDROID.md) and the one-time fee.
2. Release signing key (AAB must be release-signed; current AAB
   and APK are debug-signed, which Play rejects). See
   `docs/SIGNING.md`.
3. Enable GitHub Pages so the privacy-policy URL resolves.
4. Real-device phone screenshots + foreground-service demo video.

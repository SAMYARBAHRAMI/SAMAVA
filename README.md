# Samava — ساماوا

**Your music. Your sound. Offline.** · **«موسیقی تو، صدای تو، آفلاین»**

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20Android-blue)](#download--دانلود)
[![Offline](https://img.shields.io/badge/100%25-offline-green)](#privacy--حریم-خصوصی)

**Owner / سازنده:** Samyar Bahrami (سامیار بهرامی) — https://github.com/SAMYARBAHRAMI
**Repository / مخزن پروژه:** https://github.com/SAMYARBAHRAMI/SAMAVA
**Support / Donate (optional) — حمایت مالی (اختیاری):** https://daramet.com/SAMYARBAHRAMI

> **English** below, then **فارسی** — [jump to Persian / رفتن به بخش فارسی](#فارسی)
> توضیحات کامل ابتدا به انگلیسی و سپس به فارسی آمده است.

---

## Screenshots — اسکرین‌شات‌ها

**Desktop (Windows / macOS / Linux) — نسخه دسکتاپ**

![Samava desktop — music library and Now Playing](docs/screenshots/samava-desktop.svg)

![Samava desktop Sound Studio with Auto EQ](docs/screenshots/samava-desktop-sound-studio.svg)

![Samava desktop in Persian — محیط فارسی نسخه دسکتاپ](docs/screenshots/samava-desktop-fa.svg)

**Android — نسخه اندروید**

<p align="center">
  <img src="docs/screenshots/samava-android.svg" width="300" alt="Samava on Android — library and Now Playing">
  <img src="docs/screenshots/samava-android-sound-studio.svg" width="300" alt="Samava on Android — Sound Studio with Auto EQ">
</p>

---

## English

### What is Samava?

**Samava (ساماوا)** — from *Sam* (Samyar) + *Ava* (آوا, "voice/melody") — is a
free, **open-source (MIT)**, fully **offline** local music player for
**Windows, macOS, Linux and Android**, built to be fast, lightweight and
beautiful, and to make your music sound better. It plays the music files
already on your device: no streaming, no account, no ads, no telemetry, no
internet connection. On top of playback it has a built-in **Sound Studio**:
a five-band equalizer, bass, stereo width, reverb, adaptive **Auto EQ** and
automatic **Samava Spatial Sound**.

The interface is available in **English and Persian (فارسی)** with a small
`EN`/`FA` toggle (English by default; your choice is remembered, and Persian
uses a proper right-to-left layout with an embedded Vazirmatn font).

### Languages & technologies

| Part | Technology |
|---|---|
| Desktop app (Windows/macOS/Linux) | **Rust** — native, no Electron/WebView/browser runtime. UI: egui/eframe (OpenGL). Audio decode: Symphonia (streaming). Audio output: cpal. Custom DSP for EQ/bass/width/reverb/Auto EQ/spatial; FFT analysis for Auto EQ. |
| Windows 7/8 legacy build | Same Rust codebase on an older Rust/dependency baseline (Rust 1.77.2), OpenGL renderer, x64 + x86. |
| Android app | **Pure Kotlin** + Android framework APIs only, **zero third-party dependencies**, no native libraries — one universal APK for every phone (Android 7+). Playback is Samava's own pipeline: `MediaExtractor → MediaCodec → PCM → Samava DSP → AudioTrack`, so Sound Studio sounds the same on every phone and every output (speaker, wired, Bluetooth, USB) instead of depending on each vendor's system effects. |
| Build/CI | Cargo (desktop), Gradle (Android), GitHub Actions for Windows/macOS/Linux/Android release builds. |

Samava is **open source under the MIT license** (see [License](#license--مجوز)).
You may use, copy, modify and redistribute it under the MIT terms.

### Features

- **Library** — add files, add folders recursively, drag-and-drop (desktop);
  on Android a MediaStore library with live refresh plus a file-picker
  fallback. Search across title/artist/album/file name, sort options,
  multi-select, **All / Favorites / Playlists** tabs, cover art (embedded
  and folder art), lazy background tag/duration probing so large folders
  open fast. Title/artist/album come from embedded metadata tags when
  present, falling back to the file name.
- **Playlists, always visible** — create, rename, delete (with
  confirmation), add/remove/reorder tracks, play or shuffle, import/export
  `.m3u`/`.m3u8`. Playlists store real file paths, so they reconnect
  automatically after reopening the app; the open playlist and the last
  track/position/queue are restored.
- **Playback** — play/pause, previous/next (wrap-around; Previous restarts
  the track after 3 s), seek, volume + mute, repeat-one and shuffle
  (mutually exclusive), auto-advance skipping missing/unplayable files,
  an Up Next queue view, and OS media controls: Windows SMTC (media keys,
  lock screen), Linux MPRIS, Android notification/lock-screen/headset/
  Bluetooth controls and a home-screen widget. Background playback on
  Android with audio-focus handling (calls duck/pause, headphone unplug
  pauses).
- **Sound Studio** — 5-band EQ (60 / 250 / 1k / 4k / 12k Hz, ±12 dB),
  Bass shelf (115 Hz, ±12 dB), stereo Width (desktop 0–200%, Android
  100–200%), Reverb (0–60%), Reset FX, and **Auto EQ**: it analyzes the
  playing song locally, corrects each EQ band by up to ±8 dB toward a
  musical target curve, and also automatically adjusts **Bass, Width,
  Reverb and loudness** per song, with **Gentle / Balanced / Strong**
  strength. Your sliders stay the base; markers/readouts show the
  effective value (your setting + Auto EQ's correction). Turning Auto EQ
  off bypasses every automatic adjustment, bit-exactly. On desktop a
  de-esser/harshness tamer also works while Auto EQ is on.
- **Samava Spatial Sound** — fully automatic, active **only while Auto EQ
  is on** (no manual selector); it adapts width/crossfeed/reflections to
  each song and is fully bypassed when Auto EQ is off. (This is Samava's
  own spatializer, not Dolby Atmos.)
- **Performance** — streaming decode (whole songs are never loaded into
  RAM), low RAM/CPU/battery design, near-zero idle CPU, small binaries
  (Android APK under 1 MB), smooth native UI at every screen density/DPI.
- A small **GitHub button** linking to the owner's profile
  (https://github.com/SAMYARBAHRAMI) and an optional **Donate** chip
  (https://daramet.com/SAMYARBAHRAMI) — both only open your browser when
  clicked. Samava itself never connects to the internet.

### Supported formats

**Desktop** (Symphonia): MP3, MP2, MP1, WAV (including 24-bit/192 kHz and
5.1, downmixed to stereo), FLAC, OGG/Vorbis, AAC (M4A/MP4, ADTS), ALAC,
AIFF/AIFC, CAF, ADPCM, and audio tracks in MKV/WebM. Misnamed extensions
are probed by content for explicitly picked/dropped files.
**Not supported on desktop:** Opus, WMA/ASF, APE, WavPack, Musepack, DSD,
AMR, AC3/DTS, MIDI, and DRM-protected files.

**Android:** whatever the phone's `MediaExtractor`/`MediaCodec` supports —
on most phones MP3, AAC/M4A, FLAC (including hi-res), OGG/Vorbis, WAV, and
Opus on newer devices — decoded to PCM and processed by Samava's own DSP.
Mono and multichannel (5.1/7.1) are downmixed to stereo.

### Platforms

| OS | Architecture | Notes |
|---|---|---|
| Windows 10 / 11 | x64 | Main build; no install, no admin, no extra runtime. |
| Windows 7 SP1 / 8 / 8.1 | x64 and x86 | Separate legacy build; import-checked, real-device reports welcome. |
| macOS 11+ | Apple Silicon + Intel | Built by GitHub Actions CI; **not yet tested on a real Mac**. Ad-hoc signed, not notarized. |
| Linux | x64, glibc 2.35+ | X11/Wayland, OpenGL, ALSA/PulseAudio/PipeWire. |
| Android 7.0+ (API 24+) | Universal (all ABIs) | Pure Kotlin, no native code; one APK for every phone. |

Not supported: iOS, Android below 7.0, Windows XP/Vista.

### Download

Release files (version **1.0.0**): `Samava-1.0.0-windows-x64.zip`,
`Samava-1.0.0-windows7-8-legacy-x64.zip`,
`Samava-1.0.0-windows7-8-legacy-x86.zip`,
`Samava-1.0.0-linux-x64.tar.gz`,
`Samava-1.0.0-macos-arm64.zip` / `Samava-1.0.0-macos-x64.zip` (CI-built),
`Samava-1.0.0-android-universal.apk` (the `-arm64.apk` is the identical
file), `Samava-1.0.0-android.aab`, and `Samava-1.0.0-source.zip`.
Verify downloads against `SHA256SUMS.txt` from the same release.

- **Windows:** unzip anywhere, run `Samava.exe`. Not code-signed yet, so
  SmartScreen may warn ("More info → Run anyway") — only if you trust your
  copy. Use the legacy zip on Windows 7/8/8.1.
- **macOS:** unzip, open `Samava.app`. Ad-hoc signed only (not Developer
  ID/notarized), so Gatekeeper blocks the first launch: try opening once,
  then **System Settings → Privacy & Security → Open Anyway**.
- **Linux:** extract and run `./Samava`, or `./install.sh` (launcher,
  icon, "Open With"; `--prefix`/`--uninstall` supported). Needs OpenGL and
  ALSA/PulseAudio/PipeWire; on Debian/Ubuntu:
  `sudo apt install libasound2 libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libgl1 libegl1`.
- **Android:** install the universal APK (allow installs from your
  browser/files app). Current APK/AAB are **debug-signed testing builds**,
  not store releases; a future release-signed build will require
  uninstalling the test build first. Details: [`ANDROID.md`](ANDROID.md).

### Privacy

Samava is **fully offline**: no accounts, no telemetry, no analytics, no
update checks, no online assets, and on Android **no INTERNET permission**
at all. Your music files are never copied, moved, modified or uploaded.
Settings/playlists/favorites are stored locally only (desktop: one small
JSON file in your OS config folder; Android: private app storage excluded
from cloud backup and device transfer). The only online actions in the
whole app are clicking the GitHub or Donate links, which open your
browser. (Desktop single-instance handoff uses a token-guarded
loopback-only connection on your own machine; nothing leaves the device.)

### Build from source

**First, restore the binary assets.** Icons, the Vazirmatn font,
screenshots, the Gradle wrapper jar and the audio test fixtures are
stored in this repository as UTF-8 text files named `<file>.b64`, so
the whole source tree is plain text. After cloning, run once
(Python 3, standard library only; on Windows use `python` if
`python3` is unavailable):

```bash
python3 scripts/decode-assets.py
```

It recreates every original binary next to its `.b64` copy, is
idempotent, and verifies each file's SHA-256. CI runs it
automatically right after checkout. If you change a binary asset,
refresh its text copy with `python3 scripts/decode-assets.py --encode`.

Desktop — install [Rust](https://rustup.rs) (stable), then:

```bash
cargo build --release
cargo test
```

Linux also needs ALSA + X11/Wayland dev libraries
(`libasound2-dev libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libx11-dev`).
Android — JDK 17 + Android SDK 35, then in `android/`:
`./gradlew bundleRelease assembleRelease`; pure-logic unit tests run with
`android/run-unit-tests.sh`. GitHub Actions workflows in `.github/workflows/`
build/test Windows, macOS (both architectures, `.app` bundles), Linux,
the Windows 7/8 legacy zips, and Android on every release. Signing setup
(Android release key, Windows SignPath, macOS Developer ID/notarization)
is prepared in [`docs/SIGNING.md`](docs/SIGNING.md) and activates via CI
secrets; keys are never committed.

### Known limitations (honest list)

- Desktop does not play Opus/WMA/APE/WavPack/Musepack/DSD/AMR/AC3/DTS/MIDI
  or DRM files. Android format support depends on the phone's codecs.
- macOS builds are CI-built and **untested on real Mac hardware**;
  Windows 7/8 legacy builds are import-checked, not runtime-verified on
  real Windows 7/8. Linux is run-tested in a VM.
- Binaries are not release-signed yet: Windows SmartScreen and macOS
  Gatekeeper warnings are expected; Android APK/AAB are debug-signed
  testing builds, not store-ready.
- Auto EQ is a musical target-curve correction, not a measurement of your
  headphones; the reverb is a lightweight algorithmic reverb. Both are
  tuned to sound good, and Auto EQ can always be switched off for a
  bit-exact bypass.
- Typing Persian into desktop search/playlist-name fields has basic
  shaping (an egui limitation); searching/saving work on the logical text.

### Support

Samava is free and open source (MIT) — no ads, no accounts, no locked
features, and it stays that way whether or not you donate. If Samava
makes your music sound better and you'd like to support its development,
you can optionally donate here: **https://daramet.com/SAMYARBAHRAMI**
(also via the Donate chip in the app). Thank you!

---

#### Cryptocurrency donations

You can also support Samava with cryptocurrency. Please send only the
named coin to its matching address, and double-check the address before
sending.

**Bitcoin (BTC)**

```text
bc1qu7jh27rp0hpt998v88zesaqznydm7aekk9pk6g
```

**Ethereum (ETH)**

```text
0xd9De3DBa3bDE95d5dedeAE74aa47d3E78Be3F237
```

**Solana (SOL)**

```text
5ELcoSxhVkgmA914McA5vjJYrk5WoLi8avxBHnTCgFvh
```

**Tron (TRX)**

```text
TQhhSVtMGNDKhuqSovnoF9K8ANCAWaGwDW
```

---

**Telegram channel:** [@SAMYAR_CHANNEL_S](https://t.me/SAMYAR_CHANNEL_S)

---

## فارسی

### ساماوا چیست؟

**ساماوا (Samava)** — از «سام» (سامیار) + «آوا» — یک پخش‌کننده موسیقی
**رایگان، متن‌باز (مجوز MIT)** و کاملاً **آفلاین** برای **ویندوز، مک،
لینوکس و اندروید** است؛ ساخته شده تا سریع، سبک و زیبا باشد و صدای
موسیقی شما را بهتر کند. ساماوا فایل‌های موسیقی موجود روی دستگاه خودتان
را پخش می‌کند: بدون استریم، بدون حساب کاربری، بدون تبلیغات، بدون
ردیابی و بدون اتصال به اینترنت. در کنار پخش، یک **استودیو صدا
(Sound Studio)** داخلی دارد: اکولایزر پنج‌باندی، بیس، پهنای استریو،
ریورب، **Auto EQ** تطبیقی و **صدای فضایی خودکار ساماوا**.

رابط برنامه به **انگلیسی و فارسی** است و با دکمه کوچک `EN`/`FA` عوض
می‌شود (پیش‌فرض انگلیسی است؛ انتخاب شما ذخیره می‌شود و فارسی با چیدمان
راست‌به‌چپ درست و فونت وزیرمتن داخلی نمایش داده می‌شود).

### زبان‌ها و فناوری‌ها

| بخش | فناوری |
|---|---|
| برنامه دسکتاپ (ویندوز/مک/لینوکس) | **Rust** — بومی و سبک، بدون Electron و WebView و مرورگر. رابط کاربری: egui/eframe (OpenGL). دیکود صدا: Symphonia (استریمی). خروجی صدا: cpal. پردازش صدای اختصاصی ساماوا برای اکولایزر/بیس/پهنا/ریورب/Auto EQ/فضایی و تحلیل FFT برای Auto EQ. |
| نسخه قدیمی ویندوز ۷/۸ | همان کد Rust با خط مبنای قدیمی‌تر (Rust 1.77.2)، رندر OpenGL، نسخه‌های ۶۴ و ۳۲ بیتی. |
| برنامه اندروید | **Kotlin خالص** فقط با APIهای خود اندروید، **بدون هیچ وابستگی شخص ثالث** و بدون کد نیتیو — یک APK همگانی برای همه گوشی‌ها (اندروید ۷ به بالا). پخش با خط لوله اختصاصی ساماواست: `MediaExtractor → MediaCodec → PCM → پردازش صدای ساماوا → AudioTrack`؛ برای همین استودیو صدا روی همه گوشی‌ها و همه خروجی‌ها (اسپیکر، هندزفری سیمی، بلوتوث، USB) یکسان صدا می‌دهد و به افکت‌های سیستمی هر سازنده وابسته نیست. |
| ساخت و CI | Cargo برای دسکتاپ، Gradle برای اندروید، و GitHub Actions برای ساخت نسخه‌های ویندوز/مک/لینوکس/اندروید. |

ساماوا **متن‌باز با مجوز MIT** است (بخش [مجوز](#license--مجوز) را
ببینید)؛ می‌توانید طبق شرایط MIT از آن استفاده، کپی، تغییر و بازنشر کنید.

### امکانات

- **کتابخانه** — افزودن فایل و پوشه (بازگشتی) و کشیدن‌ورهاکردن در
  دسکتاپ؛ در اندروید کتابخانه MediaStore با به‌روزرسانی زنده و انتخاب
  فایل به‌عنوان راه جایگزین. جست‌وجو در عنوان/خواننده/آلبوم/نام فایل،
  مرتب‌سازی، انتخاب چندتایی، تب‌های **همه / علاقه‌مندی‌ها / پلی‌لیست‌ها**،
  کاور آلبوم (داخل فایل و پوشه) و خواندن تنبل تگ‌ها و مدت آهنگ در
  پس‌زمینه تا پوشه‌های بزرگ سریع باز شوند. نام آهنگ و خواننده از تگ‌های
  داخل فایل خوانده می‌شود و اگر نبود، از نام فایل.
- **پلی‌لیست‌های همیشه قابل مشاهده** — ساخت، تغییر نام، حذف (با تأیید)،
  افزودن/حذف/جابه‌جایی آهنگ‌ها، پخش و پخش تصادفی، وارد/صادر کردن
  `.m3u`/`.m3u8`. پلی‌لیست‌ها مسیر واقعی فایل‌ها را نگه می‌دارند و بعد از
  بستن و باز کردن برنامه خودکار وصل می‌شوند؛ پلی‌لیست باز و آخرین
  آهنگ/موقعیت/صف پخش هم بازیابی می‌شوند.
- **پخش** — پخش/توقف، قبلی/بعدی (چرخشی؛ «قبلی» بعد از ۳ ثانیه آهنگ را از
  اول می‌آورد)، جلو/عقب بردن، صدا و بی‌صدا، تکرار یک آهنگ و پخش تصادفی
  (هم‌زمان فعال نمی‌شوند)، رفتن خودکار به آهنگ بعدی با رد کردن فایل‌های
  خراب/گمشده، صف «آهنگ‌های بعدی»، و کنترل‌های سیستمی: SMTC در ویندوز
  (کلیدهای مدیا و صفحه قفل)، MPRIS در لینوکس، و در اندروید اعلان/صفحه
  قفل/هندزفری/بلوتوث و ویجت صفحه اصلی. پخش پس‌زمینه اندروید با مدیریت
  فوکوس صدا (تماس صدا را کم/متوقف می‌کند، کشیدن هندزفری متوقف می‌کند).
- **استودیو صدا (Sound Studio)** — اکولایزر پنج‌باندی
  (60 / 250 / 1k / 4k / 12k هرتز، ±12 دسی‌بل)، بیس (115 هرتز،
  ±12 دسی‌بل)، پهنای استریو (دسکتاپ ۰ تا ۲۰۰٪، اندروید ۱۰۰ تا ۲۰۰٪)،
  ریورب (۰ تا ۶۰٪)، بازنشانی افکت‌ها، و **Auto EQ**: هر آهنگ را به‌صورت
  محلی تحلیل می‌کند، هر باند اکولایزر را تا ±8 دسی‌بل به سمت منحنی
  هدف موسیقایی اصلاح می‌کند و **بیس، پهنا، ریورب و بلندی صدا** را هم
  برای هر آهنگ خودکار تنظیم می‌کند؛ با قدرت **ملایم / متعادل / قوی**
  (Gentle / Balanced / Strong). اسلایدرهای شما مبنا می‌مانند و نشانگرها
  مقدار مؤثر (تنظیم شما + اصلاح Auto EQ) را نشان می‌دهند. خاموش کردن
  Auto EQ همه تنظیم‌های خودکار را کاملاً و بیت‌دقیق کنار می‌گذارد. در
  دسکتاپ، هنگام روشن بودن Auto EQ، تیزی‌های کوتاه صدا (دی‌اسر) هم آرام
  می‌شوند.
- **صدای فضایی ساماوا** — کاملاً خودکار و **فقط وقتی Auto EQ روشن است**
  فعال می‌شود (انتخاب دستی ندارد)؛ پهنا و بازتاب‌ها را با هر آهنگ وفق
  می‌دهد و با خاموش شدن Auto EQ کاملاً غیرفعال است. (این فضایی‌ساز
  اختصاصی ساماواست، نه Dolby Atmos.)
- **کارایی** — دیکود استریمی (آهنگ کامل هرگز در RAM بارگذاری نمی‌شود)،
  طراحی کم‌مصرف برای RAM و CPU و باتری، مصرف نزدیک به صفر در حالت
  بی‌کار، فایل‌های کوچک (APK اندروید زیر ۱ مگابایت) و رابط روان در همه
  اندازه‌ها و DPIها.
- دکمه کوچک **GitHub** به پروفایل سازنده
  (https://github.com/SAMYARBAHRAMI) و دکمه اختیاری **حمایت مالی**
  (https://daramet.com/SAMYARBAHRAMI) — هر دو فقط با کلیک شما مرورگر را
  باز می‌کنند؛ خود ساماوا هرگز به اینترنت وصل نمی‌شود.

### فرمت‌های پشتیبانی‌شده

**دسکتاپ** (Symphonia): ‏MP3، MP2، MP1، WAV (از جمله ۲۴بیت/۱۹۲kHz و
۵٫۱ کاناله با تبدیل به استریو)، FLAC، OGG/Vorbis، AAC (در M4A/MP4 و
ADTS)، ALAC، AIFF/AIFC، CAF، ADPCM و ترک‌های صوتی MKV/WebM. فایل‌هایی که
دستی انتخاب یا رها می‌شوند بر اساس محتوا شناسایی می‌شوند، حتی اگر
پسوندشان اشتباه باشد.
**در دسکتاپ پشتیبانی نمی‌شود:** Opus، WMA/ASF، APE، WavPack، Musepack،
DSD، AMR، AC3/DTS، MIDI و فایل‌های دارای DRM.

**اندروید:** هر فرمتی که `MediaExtractor`/`MediaCodec` گوشی پشتیبانی کند —
در بیشتر گوشی‌ها MP3، AAC/M4A، FLAC (از جمله باکیفیت/های‌رز)،
OGG/Vorbis، WAV و در دستگاه‌های جدیدتر Opus — که به PCM دیکود و با
پردازش صدای خود ساماوا پخش می‌شود. صدای مونو و چندکاناله (۵٫۱/۷٫۱) به
استریو تبدیل می‌شود.

### سیستم‌عامل‌ها

| سیستم‌عامل | معماری | توضیح |
|---|---|---|
| ویندوز ۱۰ / ۱۱ | x64 | نسخه اصلی؛ بدون نصب، بدون دسترسی مدیر، بدون نیاز به ران‌تایم اضافه. |
| ویندوز ۷ SP1 / ۸ / ۸٫۱ | x64 و x86 | نسخه قدیمی جدا؛ بررسی ایمپورت شده و گزارش تست روی دستگاه واقعی خوشحال‌مان می‌کند. |
| مک‌اواس ۱۱ به بالا | Apple Silicon و Intel | با CI گیت‌هاب ساخته می‌شود؛ **هنوز روی مک واقعی تست نشده** و فقط امضای ad-hoc دارد (نوتارایز نشده). |
| لینوکس | x64، glibc 2.35+ | دسکتاپ X11/Wayland، OpenGL و ALSA/PulseAudio/PipeWire. |
| اندروید ۷٫۰ به بالا (API 24+) | همگانی (همه معماری‌ها) | Kotlin خالص، بدون کد نیتیو؛ یک APK برای همه گوشی‌ها. |

پشتیبانی نمی‌شود: iOS، اندروید پایین‌تر از ۷٫۰ و ویندوز XP/Vista.

### دانلود

فایل‌های انتشار (نسخه **1.0.0**): ‏`Samava-1.0.0-windows-x64.zip`،
`Samava-1.0.0-windows7-8-legacy-x64.zip`،
`Samava-1.0.0-windows7-8-legacy-x86.zip`،
`Samava-1.0.0-linux-x64.tar.gz`،
`Samava-1.0.0-macos-arm64.zip` / `Samava-1.0.0-macos-x64.zip` (ساخته‌شده
با CI)، `Samava-1.0.0-android-universal.apk` (فایل `-arm64.apk` دقیقاً
همان فایل است)، `Samava-1.0.0-android.aab` و
`Samava-1.0.0-source.zip`. سلامت دانلودها را با `SHA256SUMS.txt` همان
انتشار بررسی کنید.

- **ویندوز:** هرجا خواستید از حالت فشرده خارج کنید و `Samava.exe` را اجرا
  کنید. هنوز امضای کد ندارد، پس ممکن است SmartScreen هشدار بدهد
  («More info → Run anyway») — فقط اگر به نسخه‌ای که گرفته‌اید اعتماد
  دارید. در ویندوز ۷/۸/۸٫۱ از فایل legacy استفاده کنید.
- **مک:** از حالت فشرده خارج و `Samava.app` را باز کنید. فقط امضای
  ad-hoc دارد (Developer ID و نوتارایز نیست)، پس Gatekeeper اجرای اول را
  می‌بندد: یک بار بازش کنید، بعد در
  **System Settings → Privacy & Security** گزینه **Open Anyway** را بزنید.
- **لینوکس:** استخراج کنید و `./Samava` را اجرا کنید، یا با
  `./install.sh` نصبش کنید (لانچر، آیکون و «Open With»؛ گزینه‌های
  `--prefix` و `--uninstall` هم دارد). به OpenGL و
  ALSA/PulseAudio/PipeWire نیاز دارد؛ در Debian/Ubuntu:
  `sudo apt install libasound2 libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libgl1 libegl1`.
- **اندروید:** APK همگانی را نصب کنید (اجازه نصب از مرورگر/فایل‌منیجر را
  بدهید). APK و AAB فعلی **نسخه‌های تستی با امضای دیباگ** هستند و آماده
  فروشگاه نیستند؛ نسخه آینده با امضای انتشار، نیازمند حذف نسخه تستی
  خواهد بود. جزئیات: [`ANDROID.md`](ANDROID.md).

### حریم خصوصی

ساماوا کاملاً **آفلاین** است: بدون حساب کاربری، بدون ردیابی و آمار،
بدون بررسی به‌روزرسانی، بدون فایل آنلاین، و در اندروید اصلاً **مجوز
INTERNET ندارد**. فایل‌های موسیقی شما هرگز کپی، جابه‌جا، تغییر یا
آپلود نمی‌شوند. تنظیمات/پلی‌لیست‌ها/علاقه‌مندی‌ها فقط محلی ذخیره
می‌شوند (دسکتاپ: یک فایل JSON کوچک در پوشه کانفیگ سیستم‌عامل؛ اندروید:
حافظه خصوصی برنامه، خارج از بکاپ ابری و انتقال بین دستگاه‌ها). تنها
کارهای آنلاین برنامه، کلیک روی لینک‌های GitHub و حمایت مالی است که
مرورگر شما را باز می‌کند. (تحویل تک‌نمونه‌ای دسکتاپ از یک اتصال
loopback محافظت‌شده با توکن روی خود دستگاه شما استفاده می‌کند؛ هیچ
چیزی از دستگاه بیرون نمی‌رود.)

### ساخت از سورس

**اول فایل‌های باینری را برگردانید.** آیکون‌ها، فونت وزیرمتن،
اسکرین‌شات‌ها، فایل jar مربوط به Gradle wrapper و فایل‌های صوتی تست،
در این مخزن به‌صورت فایل متنی UTF-8 با نام `<file>.b64` ذخیره شده‌اند
تا کل سورس متن ساده باشد. بعد از کلون، یک بار اجرا کنید (پایتون ۳،
فقط کتابخانه استاندارد؛ در ویندوز اگر `python3` نبود از `python`
استفاده کنید):

```bash
python3 scripts/decode-assets.py
```

این دستور همه فایل‌های باینری اصلی را کنار نسخه `.b64` خودشان
می‌سازد، اجرای دوباره‌اش بی‌ضرر است و SHA-256 هر فایل را بررسی
می‌کند. CI آن را خودکار بلافاصله بعد از checkout اجرا می‌کند. اگر
فایل باینری را تغییر دادید، نسخه متنی‌اش را با
`python3 scripts/decode-assets.py --encode` به‌روز کنید.

دسکتاپ — [Rust](https://rustup.rs) (نسخه stable) را نصب کنید، بعد:

```bash
cargo build --release
cargo test
```

در لینوکس کتابخانه‌های توسعه ALSA و X11/Wayland هم لازم است
(`libasound2-dev libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libx11-dev`).
اندروید — JDK 17 و Android SDK 35، بعد در پوشه `android/`:
`./gradlew bundleRelease assembleRelease`؛ تست‌های واحد منطق خالص با
`android/run-unit-tests.sh` اجرا می‌شوند. ورک‌فلوهای GitHub Actions در
`.github/workflows/` نسخه‌های ویندوز، مک (هر دو معماری، به‌صورت
`.app`)، لینوکس، نسخه قدیمی ویندوز ۷/۸ و اندروید را می‌سازند و تست
می‌کنند. تنظیمات امضا (کلید انتشار اندروید، SignPath برای ویندوز و
Developer ID/نوتارایز مک) در [`docs/SIGNING.md`](docs/SIGNING.md) آماده
است و با سکرت‌های CI فعال می‌شود؛ کلیدها هرگز کامیت نمی‌شوند.

### محدودیت‌های شناخته‌شده (صادقانه)

- دسکتاپ Opus/WMA/APE/WavPack/Musepack/DSD/AMR/AC3/DTS/MIDI و فایل‌های
  DRM را پخش نمی‌کند. پشتیبانی فرمت در اندروید به کدک‌های گوشی بستگی
  دارد.
- نسخه‌های مک با CI ساخته می‌شوند و **روی مک واقعی تست نشده‌اند**؛
  نسخه‌های قدیمی ویندوز ۷/۸ بررسی ایمپورت شده‌اند ولی روی ویندوز واقعی
  ۷/۸ تست اجرایی نشده‌اند. لینوکس در ماشین مجازی تست شده است.
- فایل‌ها هنوز امضای انتشار ندارند: هشدار SmartScreen ویندوز و
  Gatekeeper مک طبیعی است؛ APK و AAB اندروید نسخه تستی با امضای دیباگ‌اند
  و آماده فروشگاه نیستند.
- Auto EQ اصلاحی بر اساس منحنی هدف موسیقایی است، نه اندازه‌گیری هدفون
  شما؛ ریورب هم یک ریورب الگوریتمی سبک است. هر دو برای صدای خوب تنظیم
  شده‌اند و Auto EQ همیشه قابل خاموش کردن است تا صدا بیت‌دقیق و بدون
  پردازش پخش شود.
- تایپ فارسی در فیلدهای جست‌وجو/نام پلی‌لیست دسکتاپ شکل‌دهی پایه دارد
  (محدودیت egui)؛ جست‌وجو و ذخیره روی متن منطقی درست کار می‌کنند.

### حمایت مالی

ساماوا رایگان و متن‌باز است (مجوز MIT) — بدون تبلیغات، بدون حساب
کاربری و بدون قابلیت قفل‌شده، و چه حمایت کنید چه نکنید همین‌طور
می‌ماند. اگر ساماوا صدای موسیقی‌تان را بهتر کرده و دوست دارید از
توسعه‌اش حمایت کنید، می‌توانید به‌صورت اختیاری اینجا دونیت کنید:
**https://daramet.com/SAMYARBAHRAMI** (از دکمه «حمایت مالی» داخل برنامه
هم می‌شود). ممنون!

---

#### دونیت با رمز ارز

همچنین می‌توانید با رمز ارز از ساماوا حمایت کنید. لطفاً هر ارز را فقط
به آدرس مخصوص خودش بفرستید و پیش از ارسال، آدرس را دوباره بررسی کنید.

**بیت‌کوین (BTC)**

```text
bc1qu7jh27rp0hpt998v88zesaqznydm7aekk9pk6g
```

**اتریوم (ETH)**

```text
0xd9De3DBa3bDE95d5dedeAE74aa47d3E78Be3F237
```

**سولانا (SOL)**

```text
5ELcoSxhVkgmA914McA5vjJYrk5WoLi8avxBHnTCgFvh
```

**ترون (TRX)**

```text
TQhhSVtMGNDKhuqSovnoF9K8ANCAWaGwDW
```

---

**کانال تلگرام:** [@SAMYAR_CHANNEL_S](https://t.me/SAMYAR_CHANNEL_S)

---

## License — مجوز

Samava is open source under the **MIT license** — see [`LICENSE`](LICENSE).
Copyright (c) 2026 Samyar Bahrami (GitHub: https://github.com/SAMYARBAHRAMI).

ساماوا متن‌باز و تحت **مجوز MIT** منتشر می‌شود — فایل [`LICENSE`](LICENSE)
را ببینید. حق نشر © ۲۰۲۶ سامیار بهرامی
(GitHub: https://github.com/SAMYARBAHRAMI).

Third-party components remain under their own licenses: Rust crates and
the embedded Vazirmatn font (SIL OFL 1.1) — see
[`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md) and
`assets/Vazirmatn-LICENSE.txt`; the Kotlin standard library (Apache-2.0)
notices ship inside the Android package. The GitHub mark is used only to
link to the owner's GitHub profile.

اجزای شخص ثالث تحت مجوزهای خودشان می‌مانند: کریت‌های Rust و فونت
وزیرمتن داخلی (SIL OFL 1.1) — فایل‌های
[`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md) و
`assets/Vazirmatn-LICENSE.txt` را ببینید؛ اطلاعیه‌های کتابخانه استاندارد
Kotlin (Apache-2.0) داخل بسته اندروید هست. نشان GitHub فقط برای لینک به
پروفایل سازنده استفاده شده است.

**Owner / سازنده:** Samyar Bahrami — https://github.com/SAMYARBAHRAMI ·
**Donate / حمایت مالی:** https://daramet.com/SAMYARBAHRAMI

<!-- Approved for publication by samyar on 2026-12-14, after he confirmed
     on his own phone that FLAC playback and Auto EQ are fixed.
     This file is used verbatim as the GitHub Release body
     (.github/workflows/release.yml, publish job). -->

# Samava 1.0.0 — ساماوا

**Your music. Your sound. Offline.** · **«موسیقی تو، صدای تو، آفلاین»**

> ## ❤️ Support Samava / حمایت از ساماوا
>
> Samava is free and open source, with nothing locked — and it stays
> that way whether or not you donate. If it makes your music sound
> better and you'd like to support its development, you can donate
> here: **https://daramet.com/SAMYARBAHRAMI** — thank you!
>
> ساماوا رایگان و متن‌باز است و هیچ قابلیتی قفل نیست — چه حمایت کنید
> چه نکنید، همین‌طور می‌ماند. اگر صدای موسیقی‌تان را بهتر کرده و
> دوست دارید از توسعه‌اش حمایت کنید، می‌توانید اینجا دونیت کنید:
> **https://daramet.com/SAMYARBAHRAMI** — ممنون!

**Owner / سازنده:** Samyar Bahrami (سامیار بهرامی) —
https://github.com/SAMYARBAHRAMI
**Repository / مخزن پروژه:** https://github.com/SAMYARBAHRAMI/SAMAVA
**Donate / حمایت مالی:** https://daramet.com/SAMYARBAHRAMI

---

## English

### What is Samava?

**Samava (ساماوا)** — from *Sam* (Samyar) + *Ava* (آوا, "voice/melody") —
is a free, **open-source (MIT)**, fully **offline** local music player
for **Windows, macOS, Linux and Android**: the native rebuild of the
original PocketFX player. It plays the music files already on your
device — no streaming, no account, no ads, no telemetry, no internet
connection. On top of playback it has a built-in **Sound Studio**: a
five-band equalizer, bass, stereo width, reverb, adaptive **Auto EQ**
and automatic **Samava Spatial Sound**, tuned for headphones and
Bluetooth earbuds.

The interface is available in **English and Persian (فارسی)** with a
small `EN`/`FA` toggle (English by default; your choice is remembered,
and Persian uses a proper right-to-left layout with an embedded
Vazirmatn font).

### Built with

- **Desktop (Windows/macOS/Linux): Rust** — native, lightweight, no
  Electron/WebView/browser runtime. Streaming decode (whole songs are
  never loaded into RAM), low RAM/CPU use, near-zero idle CPU.
- **Windows 7/8 legacy build:** the same Rust codebase on an older
  toolchain baseline, for Windows 7 SP1 / 8 / 8.1 (x64 and x86).
- **Android: pure Kotlin** with Android framework APIs only, **zero
  third-party dependencies** and no native libraries — one universal
  APK (under 1 MB) for every phone, Android 7 and above. Playback is
  Samava's own pipeline:
  `MediaExtractor → MediaCodec → PCM → Samava DSP → AudioTrack`.
  Sound Studio therefore runs inside Samava itself, on the decoded PCM
  stream, and sounds the same on every phone and every output
  (speaker, wired headphones, Bluetooth, USB) instead of depending on
  each vendor's system audio effects.
- **License: MIT open source.** Use, copy, modify and redistribute it
  under the MIT terms. Owner/source: Samyar Bahrami —
  https://github.com/SAMYARBAHRAMI

### Features

- **Sound Studio** — 5-band EQ (60/250/1k/4k/12k Hz), Bass, stereo
  Width, Reverb, and **Auto EQ** with automatic **Samava Spatial
  Sound** (active only while Auto EQ is on; no manual selector). Auto
  EQ analyzes each song locally and corrects the EQ (up to ±8 dB) and
  automatically adjusts Bass, Width, Reverb and loudness per song, in
  Gentle / Balanced / Strong modes; your sliders stay the base and
  markers show the effective value. On desktop a de-esser/harshness
  tamer also calms short sibilance bursts while Auto EQ is on, and a
  lookahead limiter keeps boosts clean. Turning Auto EQ off bypasses
  every automatic adjustment bit-exactly. No EQ preset buttons — just
  your sound.
- **Library, clearly organized** — add files and folders (desktop:
  recursive folder import and drag-and-drop; Android: MediaStore
  library with live refresh plus a file-picker fallback), instant
  search across title/artist/album/file name, sort, multi-select,
  cover art, and **playlists always visible** in the main panel, with
  Favorites, create/rename/delete, reorder, and M3U/M3U8
  import/export. Playlists store real file paths, so they reconnect
  after reopening the app.
- **Playback** — play/pause, Previous/Next (wrap-around), seek,
  volume, Shuffle and Repeat (mutually exclusive), an Up Next queue
  view showing exactly what plays next, auto-advance that skips
  missing/unplayable files, and your last track, position and queue
  remembered between sessions. OS media controls: Windows SMTC
  (media keys, lock screen), Linux MPRIS, and on Android
  notification/lock-screen/headset/Bluetooth controls, background
  playback and a home-screen widget. Opening a song while Samava is
  already running hands it to the running app instead of opening a
  second window.
- **Formats (desktop):** MP3, MP2, WAV (including 24-bit/192 kHz),
  FLAC, OGG/Vorbis, AAC/M4A, ALAC, AIFF, CAF, and audio tracks in
  MKV/WebM. **Android** plays whatever your phone's codecs support —
  on most phones MP3, AAC/M4A, FLAC (including hi-res), OGG/Vorbis,
  WAV, and Opus on newer devices — decoded to PCM and processed by
  Samava's own DSP.
- **Offline & private** — no accounts, no ads, no telemetry, no
  analytics, no update checks; on Android **no INTERNET permission at
  all**, and settings/playlists are excluded from Android cloud
  backup and device-to-device transfer. Your music files are never
  copied, moved, modified or uploaded. The only online actions in the
  whole app are the small GitHub button
  (https://github.com/SAMYARBAHRAMI) and the optional Donate chip
  (https://daramet.com/SAMYARBAHRAMI), which open your browser only
  when you click/tap them.

### Downloads

| Platform | File |
|---|---|
| Windows 10/11 (64-bit) | `Samava-1.0.0-windows-x64.zip` |
| Windows 7 SP1 / 8 / 8.1 (64-bit) | `Samava-1.0.0-windows7-8-legacy-x64.zip` |
| Windows 7 SP1 / 8 / 8.1 (32-bit) | `Samava-1.0.0-windows7-8-legacy-x86.zip` |
| Linux (64-bit, glibc 2.35+) | `Samava-1.0.0-linux-x64.tar.gz` |
| macOS 11+ (Apple Silicon) | `Samava-1.0.0-macos-arm64.zip` |
| macOS 11+ (Intel) | `Samava-1.0.0-macos-x64.zip` |
| Android 7+ (universal, under 1 MB) | `Samava-1.0.0-android-universal.apk` |
| Android (same universal file, arm64 name) | `Samava-1.0.0-android-arm64.apk` |
| Android App Bundle (for stores) | `Samava-1.0.0-android.aab` |
| Source code | `Samava-1.0.0-source.zip` |
| Checksums | `SHA256SUMS.txt` |

Verify every downloaded file against `SHA256SUMS.txt` from this
release, and only run copies whose SHA-256 matches.

- **Windows:** unzip anywhere and run `Samava.exe` — no install, no
  admin, no extra runtime. Use the legacy zip on Windows 7/8/8.1.
- **macOS:** unzip and open `Samava.app` (see the Gatekeeper note
  below).
- **Linux:** extract and run `./Samava`, or `./install.sh` to add a
  launcher entry, icon and "Open With" association.
- **Android:** install the universal APK (allow installs from your
  browser/files app when asked).

### Honest limits

- **Windows builds are not code-signed yet**, so SmartScreen may warn
  on first run ("More info → Run anyway") — only continue for a copy
  whose SHA-256 matches `SHA256SUMS.txt`.
- **macOS builds are CI-built** (GitHub Actions), **ad-hoc signed
  only — not Developer ID signed and not notarized** — and have
  **not been tested on a real Mac** yet. Gatekeeper will block the
  first launch: try opening once, then **System Settings → Privacy &
  Security → Open Anyway**. Please report how it runs on your Mac.
- **Windows 7/8 legacy builds** are import-checked in CI but have
  **not been runtime-tested on real Windows 7/8** yet; reports are
  very welcome.
- **The Android APK/AAB are debug-signed** sideload/testing builds,
  not store releases; the AAB is not store-ready until it is signed
  with the owner's release key, and a future release-signed build
  will require uninstalling this APK first (different signature).
- **Desktop does not play Opus or WMA** (nor APE/WavPack/DSD/DRM
  files). Android format support depends on your phone's codecs and
  includes Opus on most newer phones.
- Android stereo Width can only widen (100–200%); desktop Width goes
  0–200%. Auto EQ is a musical target-curve correction, not a
  measurement of your headphones — and it can always be switched off
  for a bit-exact bypass.
- Not supported: iOS, Android below 7.0, Windows XP/Vista.

### Support

Samava is free and open source (MIT) — no ads, no accounts, no locked
features. If you'd like to support its development, you can optionally
donate at **https://daramet.com/SAMYARBAHRAMI** (also via the Donate
chip in the app). Thank you!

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

License: MIT. Owner/source: Samyar Bahrami —
https://github.com/SAMYARBAHRAMI ·
Repository: https://github.com/SAMYARBAHRAMI/SAMAVA

---

## فارسی

### ساماوا چیست؟

**ساماوا (Samava)** — از «سام» (سامیار) + «آوا» — یک پخش‌کننده موسیقی
**رایگان، متن‌باز (مجوز MIT)** و کاملاً **آفلاین** برای **ویندوز، مک،
لینوکس و اندروید** است؛ بازسازی بومی پخش‌کننده اصلی PocketFX. ساماوا
فایل‌های موسیقی موجود روی دستگاه خودتان را پخش می‌کند: بدون استریم،
بدون حساب کاربری، بدون تبلیغات، بدون ردیابی و بدون هیچ اتصال
اینترنتی. در کنار پخش، یک **استودیوی صدا (Sound Studio)** داخلی دارد:
اکولایزر پنج‌باندی، بیس، پهنای استریو، ریورب، **Auto EQ** تطبیقی و
**صدای فضایی خودکار ساماوا**؛ ساخته‌شده برای هدفون و هندزفری بلوتوثی.

رابط برنامه به **انگلیسی و فارسی** است و با دکمه کوچک `EN`/`FA` عوض
می‌شود (پیش‌فرض انگلیسی است؛ انتخاب شما ذخیره می‌شود و فارسی با
چیدمان راست‌به‌چپ درست و فونت وزیرمتن داخلی نمایش داده می‌شود).

### با چه چیزی ساخته شده؟

- **دسکتاپ (ویندوز/مک/لینوکس): Rust** — بومی و سبک، بدون Electron و
  WebView و مرورگر. دیکود استریمی (آهنگ کامل هرگز در RAM بارگذاری
  نمی‌شود)، مصرف کم RAM و CPU و مصرف نزدیک به صفر در حالت بی‌کار.
- **نسخه قدیمی ویندوز ۷/۸:** همان کد Rust با خط مبنای قدیمی‌تر، برای
  ویندوز ۷ SP1 / ۸ / ۸٫۱ (۶۴ و ۳۲ بیتی).
- **اندروید: Kotlin خالص** فقط با APIهای خود اندروید، **بدون هیچ
  وابستگی شخص ثالث** و بدون کد نیتیو — یک APK همگانی (کمتر از
  ۱ مگابایت) برای همه گوشی‌ها، اندروید ۷ به بالا. پخش با خط لوله
  اختصاصی خود ساماواست:
  `MediaExtractor → MediaCodec → PCM → پردازش صدای ساماوا → AudioTrack`.
  برای همین استودیوی صدا داخل خود ساماوا و روی جریان PCM دیکودشده کار
  می‌کند و روی همه گوشی‌ها و همه خروجی‌ها (اسپیکر، هندزفری سیمی،
  بلوتوث، USB) یکسان صدا می‌دهد و به افکت‌های صوتی سیستمی هر سازنده
  وابسته نیست.
- **مجوز: MIT، متن‌باز.** می‌توانید طبق شرایط MIT از آن استفاده، کپی،
  تغییر و بازنشر کنید. مالک/منبع: سامیار بهرامی —
  https://github.com/SAMYARBAHRAMI

### امکانات

- **استودیوی صدا** — اکولایزر پنج‌باندی (60/250/1k/4k/12k هرتز)،
  بیس، پهنای استریو، ریورب و **Auto EQ** با **صدای فضایی خودکار
  ساماوا** (فقط وقتی Auto EQ روشن است فعال می‌شود؛ انتخاب دستی
  ندارد). Auto EQ هر آهنگ را به‌صورت محلی تحلیل می‌کند، اکولایزر را
  تا ±8 دسی‌بل اصلاح می‌کند و بیس، پهنا، ریورب و بلندی صدا را هم
  برای هر آهنگ خودکار تنظیم می‌کند؛ با حالت‌های ملایم / متعادل / قوی
  (Gentle / Balanced / Strong). اسلایدرهای شما مبنا می‌مانند و
  نشانگرها مقدار مؤثر را نشان می‌دهند. در دسکتاپ، هنگام روشن بودن
  Auto EQ، تیزی‌های کوتاه صدا (دی‌اسر) هم آرام می‌شوند و
  محدودکننده پیش‌نگر نمی‌گذارد تقویت‌ها صدا را خراب کنند. خاموش
  کردن Auto EQ همه تنظیم‌های خودکار را کاملاً و بیت‌دقیق کنار
  می‌گذارد. بدون دکمه‌های آماده (پریست) — فقط صدای شما.
- **کتابخانه‌ای مرتب و شفاف** — افزودن فایل و پوشه (در دسکتاپ:
  واردکردن بازگشتی پوشه و کشیدن‌ورهاکردن؛ در اندروید: کتابخانه
  MediaStore با به‌روزرسانی زنده و انتخاب فایل به‌عنوان راه
  جایگزین)، جست‌وجوی فوری در عنوان/خواننده/آلبوم/نام فایل،
  مرتب‌سازی، انتخاب چندتایی، کاور آهنگ و **پلی‌لیست‌هایی که همیشه
  در پنل اصلی دیده می‌شوند**، با علاقه‌مندی‌ها، ساخت/تغییر نام/حذف،
  جابه‌جایی ترتیب و ورود/خروج M3U/M3U8. پلی‌لیست‌ها مسیر واقعی
  فایل‌ها را نگه می‌دارند و بعد از بستن و باز کردن برنامه خودکار
  وصل می‌شوند.
- **پخش** — پخش/توقف، قبلی/بعدی (چرخشی)، جلو/عقب بردن، صدا، پخش
  تصادفی و تکرار (هم‌زمان فعال نمی‌شوند)، صف «آهنگ‌های بعدی» که
  دقیقاً نشان می‌دهد آهنگ بعدی چیست، رفتن خودکار به آهنگ بعدی با رد
  کردن فایل‌های خراب/گمشده، و به‌یاد ماندن آخرین آهنگ، موقعیت و صف
  پخش بین اجراها. کنترل‌های سیستمی: SMTC در ویندوز (کلیدهای مدیا و
  صفحه قفل)، MPRIS در لینوکس، و در اندروید کنترل اعلان/صفحه
  قفل/هندزفری/بلوتوث، پخش پس‌زمینه و ویجت صفحه اصلی. باز کردن آهنگ
  هنگام اجرای ساماوا، آن را به همان برنامه در حال اجرا می‌دهد و
  پنجره دومی باز نمی‌شود.
- **فرمت‌ها (دسکتاپ):** ‏MP3، MP2، WAV (از جمله ۲۴بیت/۱۹۲kHz)،
  FLAC، OGG/Vorbis، AAC/M4A، ALAC، AIFF، CAF و ترک‌های صوتی MKV و
  WebM. **اندروید** هر فرمتی را که کدک‌های گوشی پشتیبانی کنند پخش
  می‌کند — در بیشتر گوشی‌ها MP3، AAC/M4A، FLAC (از جمله
  باکیفیت/های‌رز)، OGG/Vorbis، WAV و در دستگاه‌های جدیدتر Opus — که
  به PCM دیکود و با پردازش صدای خود ساماوا پخش می‌شود.
- **آفلاین و خصوصی** — بدون حساب کاربری، بدون تبلیغات، بدون ردیابی و
  آمار و بدون بررسی به‌روزرسانی؛ در اندروید اصلاً **مجوز اینترنت
  (INTERNET) ندارد** و تنظیمات و پلی‌لیست‌ها از پشتیبان‌گیری ابری
  اندروید و انتقال دستگاه‌به‌دستگاه مستثنا هستند. فایل‌های موسیقی
  شما هرگز کپی، جابه‌جا، تغییر یا آپلود نمی‌شوند. تنها کارهای
  آنلاین برنامه، دکمه کوچک گیت‌هاب
  (https://github.com/SAMYARBAHRAMI) و دکمه اختیاری «حمایت مالی»
  (https://daramet.com/SAMYARBAHRAMI) هستند که فقط با کلیک/لمس شما
  مرورگر را باز می‌کنند.

### دانلود

| سیستم‌عامل | فایل |
|---|---|
| ویندوز ۱۰/۱۱ (۶۴ بیتی) | `Samava-1.0.0-windows-x64.zip` |
| ویندوز ۷ SP1 / ۸ / ۸٫۱ (۶۴ بیتی) | `Samava-1.0.0-windows7-8-legacy-x64.zip` |
| ویندوز ۷ SP1 / ۸ / ۸٫۱ (۳۲ بیتی) | `Samava-1.0.0-windows7-8-legacy-x86.zip` |
| لینوکس (۶۴ بیتی، glibc 2.35+) | `Samava-1.0.0-linux-x64.tar.gz` |
| مک ۱۱ به بالا (اپل سیلیکون) | `Samava-1.0.0-macos-arm64.zip` |
| مک ۱۱ به بالا (اینتل) | `Samava-1.0.0-macos-x64.zip` |
| اندروید ۷ به بالا (همگانی، کمتر از ۱ مگابایت) | `Samava-1.0.0-android-universal.apk` |
| اندروید (همان فایل همگانی با نام arm64) | `Samava-1.0.0-android-arm64.apk` |
| بسته اندروید برای فروشگاه‌ها (AAB) | `Samava-1.0.0-android.aab` |
| کد منبع | `Samava-1.0.0-source.zip` |
| چک‌سام‌ها | `SHA256SUMS.txt` |

هر فایل دانلودشده را با `SHA256SUMS.txt` همین انتشار بررسی کنید و
فقط نسخه‌ای را اجرا کنید که SHA-256 آن مطابقت دارد.

- **ویندوز:** هرجا خواستید از حالت فشرده خارج کنید و `Samava.exe` را
  اجرا کنید — بدون نصب، بدون دسترسی مدیر و بدون ران‌تایم اضافه. در
  ویندوز ۷/۸/۸٫۱ از فایل legacy استفاده کنید.
- **مک:** از حالت فشرده خارج و `Samava.app` را باز کنید (توضیح
  Gatekeeper در بخش محدودیت‌ها آمده است).
- **لینوکس:** استخراج کنید و `./Samava` را اجرا کنید، یا با
  `./install.sh` برایش لانچر، آیکون و گزینه «Open With» بسازید.
- **اندروید:** APK همگانی را نصب کنید (اگر پرسیده شد، اجازه نصب از
  مرورگر/فایل‌منیجر را بدهید).

### محدودیت‌های صادقانه

- **نسخه‌های ویندوز هنوز امضای کد ندارند**، پس ممکن است SmartScreen
  در اجرای اول هشدار بدهد («More info → Run anyway») — فقط برای
  نسخه‌ای ادامه دهید که SHA-256 آن با `SHA256SUMS.txt` مطابقت دارد.
- **نسخه‌های مک با CI ساخته شده‌اند** (GitHub Actions)، **فقط امضای
  ad-hoc دارند — Developer ID و نوتارایز نیستند** — و **هنوز روی مک
  واقعی تست نشده‌اند**. Gatekeeper اجرای اول را می‌بندد: یک بار بازش
  کنید، بعد در **System Settings → Privacy & Security** گزینه
  **Open Anyway** را بزنید. لطفاً نتیجه اجرا روی مک خودتان را گزارش
  کنید.
- **نسخه‌های قدیمی ویندوز ۷/۸** در CI از نظر ایمپورت بررسی شده‌اند
  ولی **هنوز روی ویندوز واقعی ۷/۸ تست اجرایی نشده‌اند**؛ گزارش شما
  خیلی کمک می‌کند.
- **APK و AAB اندروید امضای دیباگ دارند** و نسخه تستی/نصب مستقیم‌اند،
  نه نسخه فروشگاهی؛ AAB تا وقتی با کلید نهایی مالک امضا نشود آماده
  فروشگاه نیست و نسخه آینده با امضای نهایی، نیازمند حذف این APK
  خواهد بود (امضاها متفاوت‌اند).
- **دسکتاپ Opus و WMA پخش نمی‌کند** (و نه APE/WavPack/DSD و فایل‌های
  DRM). پشتیبانی فرمت در اندروید به کدک‌های گوشی بستگی دارد و در
  بیشتر گوشی‌های جدید Opus هم هست.
- پهنای استریو در اندروید فقط پهن می‌کند (۱۰۰ تا ۲۰۰٪)؛ در دسکتاپ
  ۰ تا ۲۰۰٪ است. Auto EQ اصلاحی بر اساس منحنی هدف موسیقایی است، نه
  اندازه‌گیری هدفون شما — و همیشه می‌توانید خاموشش کنید تا صدا
  بیت‌دقیق و بدون پردازش پخش شود.
- پشتیبانی نمی‌شود: iOS، اندروید پایین‌تر از ۷٫۰ و ویندوز XP/Vista.

### حمایت مالی

ساماوا رایگان و متن‌باز است (مجوز MIT) — بدون تبلیغات، بدون حساب
کاربری و بدون قابلیت قفل‌شده. اگر دوست دارید از توسعه‌اش حمایت کنید،
می‌توانید به‌صورت اختیاری اینجا دونیت کنید:
**https://daramet.com/SAMYARBAHRAMI** (از دکمه «حمایت مالی» داخل
برنامه هم می‌شود). ممنون!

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

مجوز: MIT. مالک/منبع: سامیار بهرامی — https://github.com/SAMYARBAHRAMI ·
مخزن: https://github.com/SAMYARBAHRAMI/SAMAVA

---

**Telegram channel / کانال تلگرام:** [@SAMYAR_CHANNEL_S](https://t.me/SAMYAR_CHANNEL_S)

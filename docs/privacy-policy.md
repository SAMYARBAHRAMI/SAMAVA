# Samava Privacy Policy

**Effective date / last updated: 2026-12-14**
**App:** Samava 1.0.0 (ساماوا) — offline local music player for Android, Windows,
macOS and Linux
**Developer / owner:** Samyar Bahrami — https://github.com/SAMYARBAHRAMI
**Source code:** https://github.com/SAMYARBAHRAMI/SAMAVA (MIT license)

> Hosting note (remove before publishing if desired): this file is ready to
> host as-is. The intended public URL is
> `https://samyarbahrami.github.io/SAMAVA/privacy-policy` once GitHub Pages
> is enabled for the repository (Settings → Pages → deploy from `main`,
> `/docs` folder). Use that URL in the Google Play Console "Privacy policy"
> field and in F-Droid / other store listings.

## Summary

Samava plays audio files that are already stored on your device. It is
**fully offline by design**:

- Samava collects **no personal data** and **no usage data**.
- Samava has **no accounts, no sign-in, no analytics, no advertising and
  no tracking** of any kind.
- Samava makes **no network requests** and never connects to the
  internet. The Android app does not even declare the `INTERNET`
  permission. (Desktop only: when you open a file while Samava is
  already running, the second launch passes the file paths to the
  running copy over a loopback connection on your own device,
  guarded by a random token in a private local file. Nothing is sent
  off the device.)
- The only online actions in the app are the optional GitHub button and
  the optional Donate button, which open the developer's GitHub profile
  (https://github.com/SAMYARBAHRAMI) / donate page
  (https://daramet.com/SAMYARBAHRAMI) in your default browser when you
  tap/click them. Samava itself sends nothing; your browser then behaves
  according to those sites' own privacy policies. Donating is never
  required and no feature is locked.

## Data stored on your device

To work as a music player, Samava stores a small amount of data **only on
your device**. It is never transmitted anywhere:

- Playlists you create (track file paths / media identifiers and names)
- Favorites
- Settings: volume, equalizer / bass / width / reverb values, Auto EQ
  on/off and strength, shuffle/repeat, sort order, interface language
- The last played track and playback position, so playback can resume
- A cache of probed track duration/title/artist/album (with each
  file's path, size and modification time), so tags are not re-read
  from every file on every launch

On desktop these are local files in one folder (Windows:
`%APPDATA%\Samava\`; macOS: `~/Library/Application Support/Samava/`;
Linux: `~/.config/samava/` — `settings.json` plus the
`playback-state.json` and `track-cache.json` sidecars). On Android it is stored in the app's
private storage, and it is excluded from Android backup:
`allowBackup=false` disables cloud backup, and on Android 12+ the app's
data-extraction rules additionally exclude every domain from both cloud
backup and device-to-device transfer, so this data is not backed up to
Google servers or transferred to a new phone either.

Your music files are read only to play them and to read their embedded
title/artist/album tags, duration and cover art for display. Samava never
copies, moves, modifies or uploads your music files.

## Permissions (Android)

| Permission | Why Samava needs it |
|---|---|
| Read media audio (`READ_MEDIA_AUDIO`; `READ_EXTERNAL_STORAGE` only on Android 12 and below) | To list and play the music files on your device |
| Foreground service — media playback | To keep playing music in the background with notification controls |
| Notifications (`POST_NOTIFICATIONS`) | To show the playback notification (play/pause/next/previous) |
| Wake lock | To prevent the CPU sleeping mid-song while playing |
| Modify audio settings (`MODIFY_AUDIO_SETTINGS`) | To apply the equalizer, bass, width, reverb and Auto EQ effects |

Samava does **not** request internet, location, contacts, camera,
microphone, phone, SMS or any other permission. Files you pick through the
system file picker are accessed only with the permission you grant there.

## Data sharing and third parties

No data is shared with anyone, because no data leaves your device. Samava
contains no third-party analytics, advertising or tracking SDKs. The
Android app has zero third-party dependencies; the desktop app bundles
open-source libraries listed in `THIRD_PARTY_LICENSES.md`, none of which
collect data.

## Data deletion

Because everything is stored locally, you are always in control:

- Delete playlists/favorites inside the app, or
- Clear the app's storage in Android Settings, or uninstall the app, or
- On desktop, delete the settings file listed above.

Uninstalling Samava removes all of its local data. There is no server-side
data to request deletion of.

## Children

Samava does not collect data from anyone, including children. It contains
no ads, no in-app purchases and no user-generated content. It only plays
audio files already present on the device.

## Changes to this policy

If this policy ever changes (for example if a future version adds an
optional online feature), the updated version will be published at the
same URL with a new effective date before that version is released. The
current version of Samava has no online features.

## Contact

Questions about this policy: open an issue at
https://github.com/SAMYARBAHRAMI/SAMAVA/issues or contact the developer via
https://github.com/SAMYARBAHRAMI

---

# سیاست حریم خصوصی ساماوا

**تاریخ اجرا / آخرین به‌روزرسانی: 2026-12-14**
**برنامه:** ساماوا (Samava) — پخش‌کننده آفلاین موسیقی محلی برای اندروید،
ویندوز، مک و لینوکس
**توسعه‌دهنده / مالک:** سامیار بهرامی — https://github.com/SAMYARBAHRAMI

## خلاصه

ساماوا فایل‌های صوتی موجود روی دستگاه شما را پخش می‌کند و **از طراحی
کاملاً آفلاین** است:

- ساماوا **هیچ داده شخصی و هیچ داده استفاده‌ای جمع‌آوری نمی‌کند**.
- ساماوا **حساب کاربری، ورود، آمارگیری، تبلیغات و ردیابی ندارد**.
- ساماوا **هیچ درخواست شبکه‌ای ارسال نمی‌کند** و هرگز به اینترنت وصل
  نمی‌شود؛ نسخه اندروید حتی مجوز اینترنت (`INTERNET`) هم ندارد. (فقط
  در دسکتاپ: وقتی هنگام اجرای ساماوا فایلی را باز می‌کنید، اجرای دوم
  مسیر فایل‌ها را از طریق یک اتصال محلی (loopback) روی دستگاه خودتان،
  با یک توکن تصادفی در فایلی خصوصی، به نسخه در حال اجرا می‌دهد. هیچ
  داده‌ای از دستگاه خارج نمی‌شود.)
- تنها اقدام‌های آنلاین برنامه، دکمه اختیاری گیت‌هاب
  (https://github.com/SAMYARBAHRAMI) و دکمه اختیاری «حمایت مالی»
  (https://daramet.com/SAMYARBAHRAMI) هستند که با لمس آن‌ها، پروفایل
  توسعه‌دهنده / صفحه دونیت در مرورگر شما باز می‌شود. خود ساماوا چیزی
  ارسال نمی‌کند؛ دونیت هرگز لازم نیست و هیچ قابلیتی قفل نیست.

## داده‌های ذخیره‌شده روی دستگاه شما

برای کار به‌عنوان پخش‌کننده موسیقی، ساماوا مقدار کمی داده را **فقط روی
دستگاه شما** ذخیره می‌کند و هرگز به جایی ارسال نمی‌شود: پلی‌لیست‌هایی که
می‌سازید، علاقه‌مندی‌ها، تنظیمات (صدا، اکولایزر، بیس، پهنا، ریورب،
Auto EQ، زبان رابط و…) و آخرین آهنگ و موقعیت پخش برای ادامه دادن.

در اندروید این داده‌ها در فضای خصوصی برنامه ذخیره می‌شوند و از پشتیبان‌گیری
اندروید مستثنا هستند: پشتیبان‌گیری ابری غیرفعال است
(`allowBackup=false`) و در اندروید ۱۲ به بالا، قواعد استخراج داده
(data-extraction rules) این داده‌ها را از پشتیبان‌گیری ابری و انتقال
دستگاه‌به‌دستگاه هم مستثنا می‌کنند. فایل‌های موسیقی شما
فقط برای پخش و خواندن عنوان/خواننده/کاور خوانده می‌شوند و هرگز کپی،
جابه‌جا، تغییر یا آپلود نمی‌شوند.

## مجوزها (اندروید)

- خواندن فایل‌های صوتی: برای نمایش و پخش موسیقی‌های روی گوشی
- سرویس پیش‌زمینه پخش رسانه: برای ادامه پخش در پس‌زمینه با کنترل از اعلان
- اعلان‌ها: برای نمایش اعلان پخش (پخش/توقف/بعدی/قبلی)
- بیدار نگه داشتن پردازنده: برای قطع نشدن آهنگ هنگام پخش
- تغییر تنظیمات صدا: برای اعمال اکولایزر، بیس، پهنا، ریورب و Auto EQ

ساماوا مجوز اینترنت، موقعیت، مخاطبین، دوربین، میکروفون یا هیچ مجوز دیگری
درخواست نمی‌کند.

## اشتراک‌گذاری داده و حذف آن

هیچ داده‌ای با هیچ‌کس به اشتراک گذاشته نمی‌شود، چون هیچ داده‌ای از
دستگاه شما خارج نمی‌شود. ساماوا هیچ ابزار آمارگیری، تبلیغات یا ردیابی
شخص ثالثی ندارد.

برای حذف داده‌ها: پلی‌لیست‌ها و علاقه‌مندی‌ها را داخل برنامه حذف کنید،
حافظه برنامه را در تنظیمات اندروید پاک کنید، یا برنامه را حذف نصب کنید.
با حذف نصب، همه داده‌های محلی ساماوا پاک می‌شوند و داده‌ای روی سرور
وجود ندارد که نیاز به درخواست حذف داشته باشد.

## کودکان و تغییرات سیاست

ساماوا از هیچ‌کس، از جمله کودکان، داده‌ای جمع‌آوری نمی‌کند؛ تبلیغات و
خرید درون‌برنامه‌ای ندارد و فقط فایل‌های صوتی موجود روی دستگاه را پخش
می‌کند. اگر این سیاست در آینده تغییر کند، نسخه جدید با تاریخ اجرای تازه
در همین نشانی و پیش از انتشار آن نسخه منتشر می‌شود.

## تماس

پرسش درباره این سیاست:
https://github.com/SAMYARBAHRAMI/SAMAVA/issues

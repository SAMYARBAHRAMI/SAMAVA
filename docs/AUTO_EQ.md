# Auto EQ — how it works / اکولایزر خودکار — چطور کار می‌کند

## English

On **desktop** (Windows/macOS/Linux), Auto EQ is a per-song automatic
mastering pass. It starts **off**, with strength **Balanced**; while it
is **on**, Samava continuously analyzes the playing track (fully
offline, on your device) and smoothly adjusts, for that song:

- **5-band EQ** (60 / 250 / 1k / 4k / 12k) toward a musical target curve:
  muddy low-mids and harsh presence are cut firmly, vocals are protected,
  dull recordings get clarity and air back, boomy bass is tightened.
  Corrections are bounded (±8 dB max, boosts capped lower) and move slowly,
  so the sound never pumps or oscillates.
- **Bass** — an automatic shelf offset (max ±3.5 dB) added to your Bass
  slider: warmth/punch for thin songs, tightening for bass-heavy ones.
- **Width** — an automatic factor (×0.78–×1.32) multiplying your Width
  slider: narrow mixes are widened, overly wide/phasey mixes are tamed.
  If you set Width to mono (0), it stays mono.
- **Reverb** — a subtle automatic room (max 0.22) added under your Reverb
  slider, only for dynamic/sparse material that benefits from it; dense,
  loud, or bass-heavy songs get little or none.
- **De-esser / harshness tamer** — while Auto EQ is on, short sibilance
  and harshness bursts (5–10 kHz suddenly dominating the mix) are pulled
  down dynamically, only for the burst; a burst must stand out from the
  song's own recent brightness, so steady bright material (dense metal,
  loud masters) and the vocal body between bursts are left alone.
  Speech-like mono material (podcasts)
  also gets its presence protected from cuts and its rumble/hiss bands
  protected from boosts, for intelligibility.
- **Spatial Sound** — automatic headphone spatializer (only with Auto EQ);
  narrow mixes are widened most, already-wide mixes are left mostly alone.
- **Loudness/headroom** — makeup gain compensates the EQ's loudness change
  (cuts don't make the song thin and quiet) and gently lifts quiet tracks,
  limited by measured peak headroom. Already loud-mastered, dense songs
  (low crest factor) are corrected more gently — boosts most of all —
  because full correction there mostly creates peaks for the limiter and
  loses loudness instead of improving balance. A lookahead limiter keeps
  peaks clean with no clipping distortion.

**Gentle / Balanced / Strong** scales how far all of the above go,
including the Spatial Sound amount. Effective EQ/Bass values are capped
at ±14 dB combined, and the loudness makeup stays within −6…+5 dB. The
Reset FX button resets only your manual sliders; it does not switch
Auto EQ off or change its strength.

### Precedence and persistence

Your manual EQ / Bass / Width / Reverb sliders are always the base/trim:
automatic values are added on top (Width multiplies). The mint marker in
Sound Studio shows the **effective** value (manual + automatic); the knob is
your manual setting. Only your manual settings, the Auto EQ on/off switch,
and the strength are saved — automatic values are per-song and transient.
Turning Auto EQ **off** bypasses every automatic adjustment completely; you
hear exactly your manual settings.

When a new song starts — auto-advance, skip, repeat or seek, with or
without a silence gap — Auto EQ re-analyzes from
scratch and settles within a few seconds. During silence it freezes instead
of chasing noise.

### On Android (honest difference)

Android does not expose the playing audio to apps, so there is **no
per-song analyzer** on the phone — and therefore no desktop de-esser /
harshness tamer or speech protection either. Android Auto EQ instead
combines:

- the same musical target curve, applied as a static voicing scaled by
  Gentle / Balanced / Strong (largest boost about +4.4 dB at 60 Hz on
  Strong), through `DynamicsProcessing` pre-EQ on API 28+ or folded into
  the device Equalizer below that;
- signal-adaptive multiband compression (`DynamicsProcessing`, API 28+)
  that reacts to the actual song, with makeup gain and a −1 dB limiter;
- fixed automatic Bass / Width / Reverb offsets by strength (up to
  +2.5 dB / +28% / +11%), ramped in smoothly, inside the desktop bounds;
- automatic Spatial Sound (Virtualizer widening) only while Auto EQ is
  on. Android Width is 100–200% (widen-only; it cannot narrow to mono).

The precedence rule is the same: your sliders are the base, effective
values are shown, and turning Auto EQ off bypasses every automatic
addition. Exact results vary by phone vendor's audio effects.

## فارسی

در **دسکتاپ** (ویندوز/مک/لینوکس) اکولایزر خودکار یک پردازش خودکار برای
هر آهنگ است. پیش‌فرض **خاموش** است و قدرت آن **متعادل**؛ وقتی **روشن**
باشد، ساماوا آهنگ در حال پخش را پیوسته تحلیل می‌کند (کاملاً آفلاین، روی
دستگاه خودتان) و برای همان آهنگ، به‌آرامی این‌ها را تنظیم می‌کند:

- **اکولایزر ۵ بانده** (60 / 250 / 1k / 4k / 12k) به‌سوی یک منحنی هدف
  موسیقایی: صدای گل‌آلود و تیزی آزاردهنده کم می‌شود، صدای خواننده حفظ
  می‌شود، ضبط‌های کدر وضوح و هوا می‌گیرند و بیس سنگین جمع‌وجور می‌شود.
  اصلاح‌ها محدودند (حداکثر ±8 dB) و آهسته حرکت می‌کنند تا صدا پمپاژ نکند.
- **بیس** — یک مقدار خودکار (حداکثر ±3.5 dB) که به اسلایدر بیس شما اضافه
  می‌شود: گرما و قدرت برای آهنگ‌های لاغر، جمع‌وجور کردن آهنگ‌های پر‌بیس.
- **پهنای استریو** — یک ضریب خودکار (×0.78 تا ×1.32) که در اسلایدر پهنای
  شما ضرب می‌شود: میکس‌های باریک پهن‌تر و میکس‌های بیش‌ازحد پهن آرام‌تر
  می‌شوند. اگر پهنا را روی مونو (0) بگذارید، مونو می‌ماند.
- **ریورب** — یک فضای ظریف خودکار (حداکثر 0.22) زیر اسلایدر ریورب شما،
  فقط برای آهنگ‌های پویا و خلوت که از آن سود می‌برند؛ آهنگ‌های شلوغ و
  بلند و پر‌بیس تقریباً هیچ ریورب خودکاری نمی‌گیرند.
- **حذف تیزی صدا (دی‌اسر)** — هنگام روشن بودن اکولایزر خودکار، انفجارهای
  کوتاه تیزی و صدای «س» (۵ تا ۱۰ کیلوهرتز) فقط در همان لحظه به‌آرامی کم
  می‌شوند؛ انفجار باید از روشنایی اخیر خود آهنگ برجسته‌تر باشد، پس صدای
  روشنِ ثابت (متال شلوغ، مسترهای بلند) و بدنه صدای خواننده دست‌نخورده
  می‌مانند. در
  صدای گفتاری مونو (پادکست) هم وضوح کلام از کم‌شدن و باندهای نویز از
  تقویت‌شدن محافظت می‌شوند.
- **صدای فضایی** — فضایی‌ساز خودکار هدفون (فقط همراه اکولایزر خودکار)؛
  میکس‌های باریک بیشتر پهن می‌شوند و میکس‌های از قبل پهن تقریباً
  دست‌نخورده می‌مانند.
- **بلندی صدا و هدروم** — بهره جبرانی تغییر بلندی اکولایزر را جبران می‌کند
  (کم‌کردن باندها آهنگ را لاغر و کم‌صدا نمی‌کند) و آهنگ‌های کم‌صدا را
  به‌آرامی بالا می‌آورد، با محدودیت هدروم واقعی آهنگ. آهنگ‌های از قبل
  مسترشده و شلوغ (کرست پایین) ملایم‌تر اصلاح می‌شوند — به‌ویژه تقویت‌ها —
  چون اصلاح کامل در آن‌ها بیشتر قله برای محدودکننده می‌سازد و بلندی صدا
  را کم می‌کند. یک محدودکننده پیش‌نگر (lookahead limiter) قله‌ها را بدون
  اعوجاج و کلیپینگ نگه می‌دارد.

**ملایم / متعادل / قوی** تعیین می‌کند همه این‌ها چقدر پیش بروند، از جمله
مقدار صدای فضایی. مقدار مؤثر اکولایزر/بیس حداکثر ±14 dB است و بهره
جبرانی بلندی بین ‎-6 تا ‎+5 dB می‌ماند. دکمه بازنشانی افکت‌ها فقط
اسلایدرهای دستی شما را بازنشانی می‌کند و اکولایزر خودکار را خاموش
نمی‌کند.

### اولویت و ذخیره‌سازی

اسلایدرهای دستی اکولایزر / بیس / پهنا / ریورب همیشه پایه و تنظیم شما
هستند و مقادیر خودکار روی آن‌ها اضافه می‌شوند (پهنا ضرب می‌شود). نشان سبز
در استودیوی صدا مقدار **مؤثر** (دستی + خودکار) را نشان می‌دهد و دستگیره
تنظیم دستی شماست. فقط تنظیمات دستی، روشن/خاموش بودن اکولایزر خودکار و
قدرت آن ذخیره می‌شوند؛ مقادیر خودکار برای هر آهنگ‌اند و ذخیره نمی‌شوند.
با **خاموش** کردن اکولایزر خودکار، همه تنظیمات خودکار کاملاً کنار
می‌روند و دقیقاً تنظیمات دستی خودتان را می‌شنوید.

وقتی آهنگ جدیدی شروع می‌شود (بعد از سکوت بین آهنگ‌ها)، اکولایزر خودکار از
نو تحلیل می‌کند و ظرف چند ثانیه جا می‌افتد. در سکوت، مقادیر ثابت می‌مانند
و دنبال نویز نمی‌روند.

### در اندروید (تفاوت صادقانه)

اندروید صدای در حال پخش را در اختیار برنامه‌ها نمی‌گذارد، پس روی گوشی
**تحلیل‌گر هر آهنگ وجود ندارد** و در نتیجه دی‌اسر و محافظت گفتار دسکتاپ
هم در اندروید نیست. اکولایزر خودکار اندروید به‌جای آن این‌ها را ترکیب
می‌کند:

- همان منحنی هدف موسیقایی به‌صورت یک تنظیم ثابت، با مقیاس
  ملایم/متعادل/قوی (بیشترین تقویت حدود ‎+4.4 dB در 60 هرتز در حالت قوی)،
  از طریق `DynamicsProcessing` در اندروید ۹ (API 28) به بالا و در
  نسخه‌های پایین‌تر داخل اکولایزر خود گوشی؛
- فشرده‌سازی چندبانده واکنش‌پذیر به صدای واقعی آهنگ
  (`DynamicsProcessing`، API 28 به بالا) با بهره جبرانی و محدودکننده
  ‎-1 dB؛
- مقادیر خودکار ثابت بیس/پهنا/ریورب بر اساس قدرت (حداکثر ‎+2.5 dB،
  ‎+28٪ و ‎+11٪) که به‌آرامی اعمال می‌شوند و داخل محدوده دسکتاپ‌اند؛
- صدای فضایی خودکار (پهن‌کردن با Virtualizer) فقط هنگام روشن بودن
  اکولایزر خودکار. پهنای اندروید ۱۰۰ تا ۲۰۰٪ است و فقط پهن می‌کند؛
  باریک‌کردن تا مونو ممکن نیست.

قانون اولویت همان است: اسلایدرهای شما پایه‌اند، مقدار مؤثر نمایش داده
می‌شود و با خاموش کردن اکولایزر خودکار همه مقادیر خودکار کنار می‌روند.
نتیجه دقیق به افکت‌های صوتی سازنده گوشی بستگی دارد.

## Effective-value display (implemented)

Sound Studio shows the mint diamond marker plus `You`/`Auto` readouts on
every slider. `dsp::Params` exposes the values behind them:

- `effective_eq(i)`, `effective_bass()`, `effective_width()`,
  `effective_reverb()` — combined manual+automatic values actually applied
  (exactly the manual values when Auto EQ is off). Use these for the mint
  effective marker, same pattern as the existing EQ sliders.
- `auto(i)`, `auto_bass()`, `auto_width_factor()`, `auto_reverb()`,
  `auto_makeup()` — the raw automatic components, for optional readouts
  like `Bass +2.0 dB (auto +1.5)`, `Width 118% (auto ×1.18)`,
  `Reverb 12% (auto +9%)`.
- Tooltip — EN: "Mint marker = effective value with Auto EQ, knob =
  your manual setting" · FA: «نشان سبز = مقدار مؤثر با اکولایزر خودکار،
  دستگیره = تنظیم دستی شما».
- Nothing new to persist: manual settings + `auto_eq` + `auto_strength`
  already round-trip in `storage.rs`; automatic values must not be saved.

## Voicing simulation (developers)

`cargo run --release --example autoeq_corpus` renders a deterministic
synthetic corpus (bass-heavy, vocal/pop, acoustic, metal/harsh,
lofi/dull, classical, podcast/mono, EDM) plus event-based stress
signals (sibilant vocal, transient drums, sub-heavy, quiet acoustic,
loud mastered, mono podcast, wide EDM, harsh metal) through the real
analyzer and DSP chain and reports before/after band balance vs the
target curve, loudness, peak, crest, HF burst ratio, side/mid, auto
Bass/Width/Reverb/makeup, and sine-probe THD at Gentle/Balanced/Strong. The target curve, shelf scaling,
absent-band boost caps, width coefficient, reverb gating, and makeup
compensation in `src/analysis.rs` were tuned against this corpus;
genre-archetype regression tests live in `analysis::tests`.

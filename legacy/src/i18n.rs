//! English / Persian (Farsi) UI strings.
//!
//! egui/epaint does not shape Arabic-script text or apply the bidi algorithm,
//! so Persian strings are reshaped (letter joining) and reordered to visual
//! order at runtime with `arabic-reshaper` + `unicode-bidi`, then drawn with
//! the embedded Vazirmatn font. User-entered text (search, playlist names)
//! stays in logical order for matching/storage; its on-screen shaping in
//! text fields is a known egui limitation.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Fa,
}

impl Lang {
    pub fn from_code(code: &str) -> Lang {
        // Accept the spellings a hand-edited / migrated settings
        // file plausibly contains ("FA", "fa-IR", "fa_IR", padded)
        // instead of silently resetting a Persian user to English.
        let code = code.trim().to_ascii_lowercase();
        if code == "fa" || code.starts_with("fa-") || code.starts_with("fa_") {
            Lang::Fa
        } else {
            Lang::En
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Fa => "fa",
        }
    }
    pub fn toggled(self) -> Lang {
        match self {
            Lang::En => Lang::Fa,
            Lang::Fa => Lang::En,
        }
    }
}

macro_rules! define_strings {
    ($($key:ident => ($en:expr, $fa:expr)),+ $(,)?) => {
        pub struct Strings {
            $(pub $key: &'static str),+
        }
        pub const EN: Strings = Strings { $($key: $en),+ };
        pub const FA: Strings = Strings { $($key: $fa),+ };
        /// Every (key, English, Persian) triple, for completeness tests.
        #[allow(dead_code)]
        pub const ALL: &[(&str, &str, &str)] = &[$((stringify!($key), $en, $fa)),+];
    };
}

define_strings! {
    brand_subtitle => ("OFFLINE PLAYER", "پخش‌کننده آفلاین"),
    tagline => ("Your music. Your sound. Offline.", "موسیقی تو، صدای تو، آفلاین."),
    add_music => ("Add music", "افزودن موسیقی"),
    add_folder => ("Add folder", "افزودن پوشه"),
    music_stays_device => ("Your music stays on this device", "موسیقی شما روی همین دستگاه می‌ماند"),
    your_collection => ("YOUR COLLECTION", "مجموعه شما"),
    music_library => ("Music library", "کتابخانه موسیقی"),
    search_hint => ("Search songs, artists, albums or filenames", "جستجوی آهنگ، خواننده، آلبوم یا نام فایل"),
    add_selected => ("Add selected", "افزودن انتخاب‌شده‌ها"),
    add_selected_tip => ("Add the checked tracks to a playlist", "آهنگ‌های تیک‌خورده را به یک لیست پخش اضافه کن"),
    all => ("All", "همه"),
    favorites => ("Favorites", "علاقه‌مندی‌ها"),
    clear_library => ("Clear library", "پاک‌کردن کتابخانه"),
    clear_library_tip => ("Remove all tracks from the library view (files and playlists are kept)", "همه آهنگ‌ها را از نمای کتابخانه حذف کن (فایل‌ها و لیست‌های پخش می‌مانند)"),
    sort_title => ("Sort: Title", "مرتب‌سازی: عنوان"),
    sort_artist => ("Sort: Artist", "مرتب‌سازی: خواننده"),
    sort_size => ("Sort: Size", "مرتب‌سازی: حجم"),
    sort_recent => ("Sort: Recently added", "مرتب‌سازی: تازه‌افزوده‌ها"),
    title => ("Title", "عنوان"),
    artist => ("Artist", "خواننده"),
    size => ("Size", "حجم"),
    recently_added => ("Recently added", "تازه‌افزوده‌ها"),
    drop_here => ("Drop music here", "موسیقی را اینجا رها کن"),
    drop_to_add => ("Drop to add music", "رها کن تا اضافه شود"),
    drop_hint => ("Files or folders — or use Add music / Add folder above", "فایل یا پوشه — یا از دکمه‌های افزودن موسیقی / پوشه استفاده کن"),
    empty_title => ("Your soundtrack starts here", "موسیقی شما از اینجا شروع می‌شود"),
    empty_hint => ("Choose audio files or add a music folder. Files are read locally and never uploaded.", "فایل‌های صوتی را انتخاب کن یا یک پوشه موسیقی اضافه کن. فایل‌ها محلی خوانده می‌شوند و هرگز بارگذاری نمی‌شوند."),
    choose_music => ("Choose music", "انتخاب موسیقی"),
    no_match => ("No tracks match your search.", "آهنگی با جستجوی شما پیدا نشد."),
    on_this_device => ("ON THIS DEVICE", "روی این دستگاه"),
    now_playing => ("Now playing", "در حال پخش"),
    pick_song => ("Pick a song to play", "یک آهنگ برای پخش انتخاب کن"),
    album_art => ("Album art", "تصویر آلبوم"),
    album_art_missing => ("No album art — Samava disc", "بدون تصویر آلبوم — صفحه ساماوا"),
    repeat => ("Repeat", "تکرار"),
    shuffle => ("Shuffle", "پخش تصادفی"),
    play => ("Play", "پخش"),
    pause => ("Pause", "توقف"),
    previous_tip => ("Previous track (Ctrl+Left / P)", "آهنگ قبلی (Ctrl+چپ / P)"),
    next_tip => ("Next track (Ctrl+Right / N)", "آهنگ بعدی (Ctrl+راست / N)"),
    repeat_tip => ("Repeat one (turns Shuffle off)", "تکرار همین آهنگ (پخش تصادفی را خاموش می‌کند)"),
    shuffle_tip => ("Shuffle queue (turns Repeat off)", "صف پخش تصادفی (تکرار را خاموش می‌کند)"),
    play_pause_tip => ("Play / pause (Space / K)", "پخش / توقف (Space / K)"),
    queue => ("Queue", "صف پخش"),
    queue_tip => ("Show the play queue (Q)", "نمایش صف پخش (Q)"),
    queue_empty => ("The play queue is empty. Play a song first.", "صف پخش خالی است. اول یک آهنگ پخش کن."),
    up_next => ("Up next", "آهنگ بعدی"),
    move_up_tip => ("Move up in playlist", "انتقال به بالا در لیست پخش"),
    move_down_tip => ("Move down in playlist", "انتقال به پایین در لیست پخش"),
    favorite_tip => ("Favorite", "علاقه‌مندی"),
    add_favorite_tip => ("Add to favorites", "افزودن به علاقه‌مندی‌ها"),
    remove_favorite_tip => ("Remove from favorites", "حذف از علاقه‌مندی‌ها"),
    add_to_playlist_tip => ("Add to a playlist", "افزودن به لیست پخش"),
    play_menu => ("Play", "پخش"),
    add_to_playlist_menu => ("Add to playlist…", "افزودن به لیست پخش…"),
    remove_from_library_menu => ("Remove from library", "حذف از کتابخانه"),
    mute_tip => ("Mute / unmute (M)", "بی‌صدا / صدادار (M)"),
    seek_tip => ("Seek — drag, or J / L (±10 s), Left / Right (±5 s)", "موقعیت پخش — بکش، یا J / L برای 10 ثانیه و چپ / راست برای 5 ثانیه"),
    volume_tip => ("Volume — drag, or Up / Down", "صدا — بکش، یا بالا / پایین"),
    volume_label => ("VOL", "صدا"),
    software_fx => ("SOFTWARE AUDIO FX", "افکت‌های صوتی نرم‌افزاری"),
    sound_studio => ("Sound studio", "استودیوی صدا"),
    sound_studio_tip => ("Open Sound Studio — EQ, Bass, Width, Reverb and Auto EQ", "باز کردن استودیوی صدا — اکولایزر، بیس، پهنای استریو، ریورب و اکولایزر خودکار"),
    on_this_pc => ("ON THIS DEVICE", "روی این دستگاه"),
    reset_fx => ("Reset FX", "بازنشانی افکت‌ها"),
    reset_fx_tip => ("Reset EQ, Bass, Width and Reverb to neutral (Auto EQ stays as it is)", "اکولایزر، بیس، پهنای استریو و ریورب را خنثی کن (اکولایزر خودکار می‌ماند)"),
    fx_note => ("Audio processing runs locally in the native Rust engine.", "پردازش صدا به‌صورت محلی در موتور بومی Rust انجام می‌شود."),
    auto_eq => ("Auto EQ", "اکولایزر خودکار"),
    auto_eq_hint => ("Adapts gently to the playing sound", "به‌آرامی با صدای در حال پخش هماهنگ می‌شود"),
    auto_eq_tip => ("Auto EQ adapts to each song and also drives Bass, Width, Reverb and Spatial Sound", "اکولایزر خودکار با هر آهنگ هماهنگ می‌شود و بیس، پهنای استریو، ریورب و صدای فضایی را هم تنظیم می‌کند"),
    bass => ("Bass", "بیس"),
    width => ("Width", "پهنای استریو"),
    reverb => ("Reverb", "ریورب"),
    made_by_you => ("MADE BY YOU", "ساخته شما"),
    playlists => ("Playlists", "لیست‌های پخش"),
    import_m3u => ("Import M3U", "واردکردن M3U"),
    import_m3u_tip => ("Import an .m3u / .m3u8 playlist file", "یک فایل لیست پخش ‎.m3u / .m3u8‎ وارد کن"),
    playlists_note => ("Saved on this device with file paths, so playlists reconnect after reopening.", "روی این دستگاه ذخیره می‌شوند و دوباره وصل می‌شوند."),
    new_playlist_name => ("New playlist name", "نام لیست پخش جدید"),
    create => ("Create", "ساختن"),
    create_playlist_tip => ("Create playlist from the name below", "از نام پایین یک لیست پخش بساز"),
    no_playlists_hint => ("Create a playlist and add your favorite tracks.", "یک لیست پخش بساز و آهنگ‌های محبوبت را اضافه کن."),
    rename => ("Rename", "تغییر نام"),
    rename_playlist => ("Rename playlist", "تغییر نام لیست پخش"),
    rename_playlist_tip => ("Rename this playlist", "نام این لیست پخش را تغییر بده"),
    playlist_name => ("Playlist name", "نام لیست پخش"),
    save => ("Save", "ذخیره"),
    cancel => ("Cancel", "لغو"),
    delete_playlist_tip => ("Delete playlist", "حذف لیست پخش"),
    delete_confirm => ("Delete?", "حذف شود؟"),
    delete => ("Delete", "حذف"),
    add_music_btn => ("+ Add music", "+ افزودن موسیقی"),
    add_music_tip => ("Add checked library tracks, or pick from the library", "آهنگ‌های تیک‌خورده کتابخانه را اضافه کن یا از کتابخانه انتخاب کن"),
    export => ("Export", "خروجی"),
    export_tip => ("Export as .m3u8", "خروجی به‌صورت ‎.m3u8‎"),
    play_track_tip => ("Play this track", "پخش این آهنگ"),
    file_not_found_tip => ("File not found on this device", "فایل روی این دستگاه پیدا نشد"),
    remove_from_playlist_tip => ("Remove from playlist", "حذف از لیست پخش"),
    add_to_playlist_title => ("Add to playlist", "افزودن به لیست پخش"),
    select_songs => ("Select songs from your library.", "آهنگ‌ها را از کتابخانه انتخاب کن."),
    library_empty_add => ("Your library is empty — add music first.", "کتابخانه خالی است — اول موسیقی اضافه کن."),
    selected => ("selected", "انتخاب شده"),
    add_selected_btn => ("Add selected", "افزودن انتخاب‌شده‌ها"),
    no_playlists_yet => ("No playlists yet — create one below.", "هنوز لیست پخشی نیست — پایین یکی بساز."),
    create_and_add => ("Create & add", "بساز و اضافه کن"),
    playlist_default => ("Playlist", "لیست پخش"),
    imported_playlist => ("Imported playlist", "لیست پخش واردشده"),
    unknown_track => ("Unknown track", "آهنگ ناشناس"),
    local_audio => ("Local audio", "صدای محلی"),
    private_note => ("Private by design · No accounts · No uploads · Space play/pause", "خصوصی از طراحی · بدون حساب · بدون بارگذاری · Space برای پخش/توقف"),
    github_tip => ("GitHub — SAMYARBAHRAMI", "گیت‌هاب — SAMYARBAHRAMI"),
    owner_github_tip => ("Open the owner's GitHub profile", "پروفایل گیت‌هاب سازنده را باز کن"),
    donate => ("Donate", "حمایت مالی"),
    donate_tip => ("Support Samava — open the donate page", "از ساماوا حمایت کن — صفحه دونیت را باز کن"),
    language_tip => ("Switch language / تغییر زبان", "Switch language / تغییر زبان"),
    ready => ("Ready when you are.", "هر وقت آماده بودی."),
    all_tracks => ("All tracks", "همه آهنگ‌ها"),
    open_playlist => ("Open", "باز کردن"),
    viewing => ("Viewing", "در حال نمایش"),
    back_to_library => ("Back to library", "بازگشت به کتابخانه"),
    open_playlist_tip => ("Open this playlist", "باز کردن این لیست پخش"),
    playlist_empty_hint => ("This playlist is empty. Add music to it.", "این لیست پخش خالی است. به آن موسیقی اضافه کن."),
    auto_marker_tip => ("Mint marker = Auto EQ gain, knob = your manual gain", "نشان سبز = بهره اکولایزر خودکار، دستگیره = بهره دستی شما"),
    strength_gentle => ("Gentle", "ملایم"),
    strength_balanced => ("Balanced", "متعادل"),
    strength_strong => ("Strong", "قوی"),
    auto_strength_tip => ("How strongly Auto EQ corrects the sound", "اکولایزر خودکار چقدر قوی صدا را اصلاح کند"),
    spatial => ("Spatial Sound · Automatic", "صدای فضایی · خودکار"),
    spatial_hint => ("Headphone spatializer — active with Auto EQ", "فضایی‌ساز هدفون — همراه اکولایزر خودکار فعال می‌شود"),
    spatial_needs_auto => ("Turn on Auto EQ to use Spatial Sound", "برای صدای فضایی، اکولایزر خودکار را روشن کن"),
    fx_base_hint => ("Sliders are your base. The mint diamond is the effective value after Auto EQ's per-song correction.", "اسلایدرها مبنای شما هستند؛ لوزی سبز مقدار نهایی است."),
    fx_base_hint_off => ("Sliders are your base. Turn on Auto EQ and its per-song correction appears as mint markers.", "اسلایدرها مبنای شما هستند؛ اکولایزر خودکار را روشن کن تا لوزی سبز دیده شود."),
    you_label => ("You", "شما"),
    auto_label => ("Auto", "خودکار"),
    fx_effective_tip => ("Effective value: your base with the Auto EQ correction for this song applied", "مقدار نهایی: مبنای شما به‌علاوه اصلاح اکولایزر خودکار برای این آهنگ"),
    // Screen-reader-only labels: controls whose visible text is a
    // glyph, an abbreviation, or nothing at all.
    select_track => ("Select track", "انتخاب آهنگ"),
    seek_label => ("Seek", "موقعیت پخش"),
    volume_full => ("Volume", "صدا"),
    equalizer => ("Equalizer", "اکولایزر"),
    fx_slider_tip => ("Drag to set your base value. Auto EQ adds its correction on top (mint marker).", "برای تنظیم مقدار مبنای خود بکش. اکولایزر خودکار اصلاحش را روی آن اضافه می‌کند (نشان سبز)."),
}

pub fn strings(lang: Lang) -> &'static Strings {
    match lang {
        Lang::En => &EN,
        Lang::Fa => &FA,
    }
}

pub fn contains_arabic_script(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c, '\u{0600}'..='\u{06ff}' | '\u{0750}'..='\u{077f}' | '\u{0870}'..='\u{08ff}' | '\u{fb50}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}')
    })
}

/// Reshape + bidi-reorder a Persian UI string into visual order
/// for egui, as an RTL paragraph. UI strings are Persian sentences
/// even when they start with a Latin word, number or symbol
/// ("Switch language / ...", "+ ..."), and the screen-reader
/// unshaper (`sr_text` in main.rs) relies on that paragraph
/// direction to put the runs back in logical order -- the visual
/// form alone cannot distinguish "Latin then Persian" (LTR) from
/// "Persian then Latin" (RTL). Latin-only text is unchanged.
pub fn shape(text: &str) -> String {
    shape_with_base(text, Some(unicode_bidi::Level::rtl())).into_owned()
}

/// Borrowing form for user text (track/playlist names): Latin-only
/// text (the common case for track titles) costs no allocation at
/// all. Per-frame row rendering uses this; egui still copies once
/// into its own `RichText`. The paragraph direction comes from
/// the first strong character (UAX #9 P2/P3), not forced RTL: a
/// Latin-first title ("Hello <persian> (Remix)") is an LTR
/// paragraph whose segments keep their written order, where
/// forcing RTL reversed them and flipped the parentheses
/// (")Remix( ... Hello"). Persian-first names shape exactly as
/// [`shape`] does.
pub fn shape_cow(text: &str) -> std::borrow::Cow<'_, str> {
    shape_with_base(text, None)
}

fn shape_with_base(text: &str, base: Option<unicode_bidi::Level>) -> std::borrow::Cow<'_, str> {
    if !contains_arabic_script(text) {
        return std::borrow::Cow::Borrowed(text);
    }
    // Shape each line separately: BidiInfo paragraph ranges exclude
    // the separator itself, so shaping multi-line text in one pass
    // dropped the break and ran the lines together reversed. Every
    // separator a tag/label can carry is preserved verbatim (LF,
    // CR, CRLF, U+2028/U+2029), not just LF.
    if text.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        let mut out = String::with_capacity(text.len());
        let mut start = 0;
        for (index, c) in text.char_indices() {
            if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                out.push_str(&shape_with_base(&text[start..index], base));
                out.push(c);
                start = index + c.len_utf8();
            }
        }
        out.push_str(&shape_with_base(&text[start..], base));
        return std::borrow::Cow::Owned(out);
    }
    let reshaped = arabic_reshaper::arabic_reshape(text);
    let bidi = unicode_bidi::BidiInfo::new(&reshaped, base);
    let mut out = String::with_capacity(reshaped.len());
    for paragraph in &bidi.paragraphs {
        let line = paragraph.range.clone();
        let (levels, runs) = bidi.visual_runs(paragraph, line.clone());
        for run in runs {
            let slice = &reshaped[run.clone()];
            if levels[run.start].is_rtl() {
                out.extend(slice.chars().rev());
            } else {
                out.push_str(slice);
            }
        }
    }
    std::borrow::Cow::Owned(if out.is_empty() { reshaped } else { out })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_string_has_english_and_persian() {
        assert!(ALL.len() > 80);
        for (key, en, fa) in ALL {
            assert!(!en.trim().is_empty(), "missing EN for {key}");
            assert!(!fa.trim().is_empty(), "missing FA for {key}");
            if *key != "language_tip" {
                assert_ne!(en, fa, "FA identical to EN for {key}");
            }
            // A Persian string with no Persian in it is an
            // untranslated leftover, however plausible it looks.
            assert!(
                contains_arabic_script(fa),
                "FA has no Persian text for {key}: {fa:?}"
            );
            // Numbers (seek seconds, .m3u8, M3U) must survive
            // translation: dropping one changes the instruction.
            let numbers = |text: &str| -> Vec<String> {
                let mut out: Vec<String> = Vec::new();
                let mut current = String::new();
                for c in text.chars() {
                    if c.is_ascii_digit() {
                        current.push(c);
                    } else if !current.is_empty() {
                        out.push(std::mem::take(&mut current));
                    }
                }
                if !current.is_empty() {
                    out.push(current);
                }
                out
            };
            assert_eq!(numbers(en), numbers(fa), "numbers differ EN/FA for {key}");
        }
    }

    #[test]
    fn device_wording_is_consistent_across_panels() {
        // Now Playing and Sound Studio eyebrows: same FA, so the EN
        // must match too (and "device", not "PC" — macOS/Linux too).
        assert_eq!(EN.on_this_device, EN.on_this_pc);
        assert_eq!(FA.on_this_device, FA.on_this_pc);
    }

    #[test]
    fn shaping_joins_and_reorders_persian() {
        // "سلام" (salaam): letters must join into presentation forms and the
        // visual order must differ from the logical order.
        let shaped = shape("سلام");
        assert_ne!(shaped, "سلام");
        assert!(
            shaped
                .chars()
                .any(|c| ('\u{fb50}'..='\u{feff}').contains(&c)),
            "expected presentation forms in {shaped:?}"
        );
        // Latin text passes through untouched.
        assert_eq!(shape("Samava 123"), "Samava 123");
        // Mixed text keeps the number readable.
        let mixed = shape("۵ آهنگ"); // Persian digit + word
        assert!(!mixed.is_empty());
        let mixed2 = shape("5 آهنگ");
        assert!(mixed2.contains('5'), "{mixed2:?}");
    }

    #[test]
    fn shaping_keeps_segment_order_for_latin_first_mixed_text() {
        // Latin-first title: segments stay in written order and
        // parentheses keep their orientation (forced-RTL shaping
        // produced ")Remix( <persian> Hello").
        let shaped = shape_cow("Hello \u{633}\u{644}\u{627}\u{645} (Remix)");
        assert!(shaped.starts_with("Hello "), "{shaped:?}");
        assert!(shaped.ends_with(" (Remix)"), "{shaped:?}");
        // Persian-first text is still an RTL paragraph: the Latin
        // tail lands on the left, as before.
        let shaped = shape_cow("\u{633}\u{644}\u{627}\u{645} Hello");
        assert!(shaped.starts_with("Hello "), "{shaped:?}");
        // UI strings stay RTL paragraphs even when Latin-first
        // (the sr_text round-trip relies on it): the bilingual
        // language toggle shows its Persian half first in FA mode.
        let shaped = shape(FA.language_tip);
        assert!(shaped.ends_with("Switch language"), "{shaped:?}");
        // ...while the same text as a user label keeps written order.
        assert!(shape_cow(FA.language_tip).starts_with("Switch language / "));
        // Number-first Persian (dynamic count messages) stays RTL:
        // the number ends up on the right of the shaped text.
        let shaped = shape_cow("5 \u{622}\u{647}\u{646}\u{6af}");
        assert!(shaped.ends_with(" 5"), "{shaped:?}");
    }

    #[test]
    fn shape_cow_borrows_latin_and_owns_persian() {
        assert!(matches!(
            shape_cow("Samava 123"),
            std::borrow::Cow::Borrowed("Samava 123")
        ));
        assert!(matches!(shape_cow("سلام"), std::borrow::Cow::Owned(_)));
        assert_eq!(shape("Samava 123"), "Samava 123");
    }

    #[test]
    fn lang_codes_round_trip() {
        assert_eq!(Lang::from_code("fa"), Lang::Fa);
        assert_eq!(Lang::from_code("en"), Lang::En);
        assert_eq!(Lang::from_code("anything"), Lang::En);
        assert_eq!(Lang::Fa.toggled(), Lang::En);
        // Migrated / hand-edited spellings still mean Persian.
        assert_eq!(Lang::from_code("FA"), Lang::Fa);
        assert_eq!(Lang::from_code("fa-IR"), Lang::Fa);
        assert_eq!(Lang::from_code(" fa_IR "), Lang::Fa);
        assert_eq!(Lang::from_code("fr"), Lang::En);
    }

    #[test]
    fn shaping_preserves_line_breaks() {
        let shaped = shape("سلام\nدنیا");
        let lines: Vec<&str> = shaped.split('\n').collect();
        assert_eq!(lines.len(), 2, "{shaped:?}");
        assert_eq!(lines[0], shape("سلام"));
        assert_eq!(lines[1], shape("دنیا"));
        // Arabic Extended-A letters count as Arabic script too.
        assert!(contains_arabic_script("\u{08a0}"));
        // CR, CRLF and the Unicode line/paragraph separators are
        // preserved verbatim, each side shaped on its own.
        let salaam = "\u{633}\u{644}\u{627}\u{645}";
        let donya = "\u{62f}\u{646}\u{6cc}\u{627}";
        for sep in ["\r", "\r\n", "\u{2028}", "\u{2029}"] {
            assert_eq!(
                shape(&format!("{salaam}{sep}{donya}")),
                format!("{}{sep}{}", shape(salaam), shape(donya)),
                "separator {sep:?}"
            );
        }
    }
}

package io.github.samyarbahrami.samava

private fun track(
    uri: String, title: String, artist: String = "", album: String = "",
    durationMs: Long = 0, sizeBytes: Long = 0, dateAdded: Long = 0,
) = Track(uri, title, artist, album, durationMs, sizeBytes, dateAdded)

fun textNormTests() {
    T.test("norm: accents, case, ligatures fold") {
        T.expectEq("cafe", TextNorm.normalize("Café"))
        T.expectEq("naive", TextNorm.normalize("NAÏVE"))
        T.expectEq("i", TextNorm.normalize("İ"), "dotted capital I")
        T.expectEq("fi", TextNorm.normalize("ﬁ"), "ligature")
        T.expectEq("hello world", TextNorm.normalize("Hello World"))
        T.expectEq("", TextNorm.normalize(""))
        T.expectEq("", TextNorm.normalize("\u0301\u064B"), "only combining marks")
    }

    T.test("norm: Arabic-script variants fold to Persian") {
        // Arabic yeh/kaf/teh-marbuta/alef-hamza -> Persian forms.
        T.expectEq("یکی", TextNorm.normalize("يكي"))
        T.expectEq("مدرسه", TextNorm.normalize("مدرسة"))
        T.expectEq("امید", TextNorm.normalize("أمید"))
        T.expectEq("ایمان", TextNorm.normalize("إيمان"))
        T.expectEq("موسی", TextNorm.normalize("موسى"))
        // Tatweel and vowel marks disappear.
        T.expectEq("سلام", TextNorm.normalize("ســـلام"))
        T.expectEq("سلام", TextNorm.normalize("سَلَام"))
        // ZWNJ/ZWJ disappear so joined/separated spellings match.
        T.expectEq("میخواهم", TextNorm.normalize("می‌خواهم"))
        T.expectEq(TextNorm.compact("می خواهم"), TextNorm.compact("می‌خواهم"))
    }

    T.test("norm: Persian and Arabic-Indic digits fold to ASCII") {
        T.expectEq("123", TextNorm.normalize("۱۲۳"))
        T.expectEq("123", TextNorm.normalize("١٢٣"))
        T.expectEq(TextNorm.compact("آهنگ ۱۲"), TextNorm.compact("آهنگ 12"))
    }

    T.test("pass24: norm folds non-decomposing letters, desktop parity") {
        // NFKD leaves these letters whole; desktop folds them, so
        // the plain-ASCII query worked there and matched nothing here.
        T.expectEq("strasse", TextNorm.normalize("Straße"))
        T.expectEq("strasse", TextNorm.normalize("STRASSE"))
        T.expectEq("aesop", TextNorm.normalize("Æsop"))
        T.expectEq("oeuvre", TextNorm.normalize("Œuvre"))
        T.expectEq("soren", TextNorm.normalize("Søren"))
        T.expectEq("dorde", TextNorm.normalize("Đorđe"))
        T.expectEq("lukasz", TextNorm.normalize("Łukasz"))
        T.expectEq("thor", TextNorm.normalize("Þór"))
        // Hamza/wasla carriers fold to the base letter.
        T.expectEq("الله", TextNorm.normalize("ٱلله"))
        T.expectEq("مومن", TextNorm.normalize("مؤمن"))
        // Qur'anic annotation marks and extended combining marks
        // disappear like vowel marks: plain query, vocalised tag.
        T.expectEq("سلام", TextNorm.normalize("س\u06D6ل\u06D6ام\u06ED"))
        T.expectEq("ab", TextNorm.normalize("a\u1DC0b\u20D0"))
        T.expectTrue(
            TextNorm.compact("Straße").contains(TextNorm.compact("strasse")),
            "ascii query finds sharp-s title",
        )
    }

    T.test("pass24: invisible-only labels are blank, desktop parity") {
        T.expectTrue(LibraryLogic.isEffectivelyBlank("\u034F\u061C\u180E"), "joiner/marks")
        T.expectTrue(LibraryLogic.isEffectivelyBlank("\uFE0F"), "variation selector")
        T.expectTrue(LibraryLogic.isEffectivelyBlank("\u115F\u3164\uFFA0"), "Hangul fillers")
        // Supplementary variation selector / tag char (surrogate pair).
        T.expectTrue(
            LibraryLogic.isEffectivelyBlank("\uDB40\uDD00"),
            "VS supplement only",
        )
        T.expectTrue(
            LibraryLogic.isEffectivelyBlank("\uDB40\uDC61"),
            "tag character only",
        )
        T.expectFalse(LibraryLogic.isEffectivelyBlank("🎵"), "emoji is visible")
        T.expectEq("", LibraryLogic.cleanPlaylistName("\uFE0F\uDB40\uDD00"), "blank name")
        T.expectEq("Song", LibraryLogic.cleanLabel("\uFE0FSong\u034F"), "invisible edges trimmed")
    }

    T.test("pass29: supplementary invisible chars trim edges, fold in search") {
        // VS supplement (U+E0100) / tag char as surrogate pairs:
        // blank alone since pass 24, but kept at label edges and
        // in the search haystack, so the plain query missed.
        T.expectEq(
            "Song",
            LibraryLogic.cleanLabel("\uDB40\uDD00Song\uDB40\uDD00\uFE0F"),
            "supplementary invisible edges trimmed",
        )
        T.expectEq(
            "Song",
            LibraryLogic.cleanPlaylistName("\uDB40\uDC61Song"),
            "tag-char edge trimmed",
        )
        // Interior pairs stay in the displayed label (flag emoji
        // tag sequences), but search folds them away.
        T.expectEq(
            "So\uDB40\uDD00ng",
            LibraryLogic.cleanLabel("So\uDB40\uDD00ng"),
            "interior pair kept in label",
        )
        T.expectEq("song", TextNorm.normalize("So\uDB40\uDD00ng"), "VS supplement folds")
        T.expectEq("song", TextNorm.normalize("So\uDB40\uDC61ng"), "tag char folds")
        T.expectEq("song", TextNorm.normalize("So\uFE0Fng"), "variation selector folds")
        T.expectEq("song", TextNorm.normalize("So\u034Fng"), "CGJ folds")
        T.expectTrue(
            TextNorm.compact("So\uDB40\uDD00ng").contains(TextNorm.compact("song")),
            "plain query finds VS-carrying title",
        )
        // Visible supplementary chars are untouched.
        T.expectEq("🎵song", TextNorm.compact("🎵 Song"), "emoji kept")
    }

    T.test("norm: compact removes all whitespace incl no-break spaces") {
        T.expectEq("abc", TextNorm.compact(" a b\tc "))
        T.expectEq("ab", TextNorm.compact("a\u00A0b"), "NBSP")
        T.expectEq("ab", TextNorm.compact("a\u2007b"), "figure space")
        T.expectEq("ab", TextNorm.compact("a\u202Fb"), "narrow NBSP")
        // A query typed with a regular space matches an NBSP title.
        T.expectTrue(
            TextNorm.compact("Blue\u00A0Sky").contains(TextNorm.compact("blue sky")),
            "NBSP title, space query",
        )
    }

    T.test("norm: compact strips search punctuation, desktop parity") {
        // These natural queries worked on desktop and matched
        // nothing on Android while compact kept punctuation.
        T.expectEq("spiderman", TextNorm.compact("Spider-Man"))
        T.expectEq("dontstop", TextNorm.compact("Don't Stop"))
        T.expectEq("acdc", TextNorm.compact("AC/DC"))
        T.expectEq("مرغسحر", TextNorm.compact("«مرغ سحر»"))
        T.expectEq("songlive", TextNorm.compact("Song (Live)"))
        T.expectEq("اهنگ", TextNorm.compact("آهنگ؟"))
        T.expectEq("siasnowmanlivemp3", TextNorm.compact("sia-snowman-live.mp3"))
        // Symbols/emoji stay searchable.
        T.expectTrue(TextNorm.compact("🎵 Song").contains("🎵"), "emoji kept")
        T.expectEq("", TextNorm.compact("!!!"), "punctuation only")
    }
}

fun libraryLogicTests() {
    val library = listOf(
        track("u1", "Blue Sky", "Aria", "Horizons", sizeBytes = 300, dateAdded = 30),
        track("u2", "café del mar", "Boris", "Horizons", sizeBytes = 100, dateAdded = 10),
        track("u3", "آهنگ یک", "خواننده", "آلبوم", sizeBytes = 200, dateAdded = 20),
        track("u4", "Blue Moon", "Aria", "Night", sizeBytes = 400, dateAdded = 40),
    )
    val keys = LibraryLogic.buildKeys(library)
    fun visible(
        base: List<Track> = library, query: String = "", sort: String = "title",
        preserve: Boolean = false,
    ) = LibraryLogic.filterAndSort(base, query, sort, preserve) {
        LibraryLogic.keysFor(it, keys)
    }.map { it.uri }

    T.test("pass34: tap debounce key distinguishes whole queues") {
        // Same size, same first/last, same tapped position+song,
        // different middle: the old size+first+last key collided
        // and swallowed the second list's tap as a duplicate.
        val a = listOf(
            track("u1", "One"), track("u2", "Two"),
            track("u3", "Three"), track("u4", "Four"),
        )
        val b = listOf(
            track("u1", "One"), track("u9", "Nine"),
            track("u3", "Three"), track("u4", "Four"),
        )
        T.expectTrue(
            LibraryLogic.tapDebounceKey(a, 2) !=
                LibraryLogic.tapDebounceKey(b, 2),
            "different middle, different key",
        )
        // A genuine duplicate dispatch (same queue, same row)
        // still keys identically, and another row differs.
        T.expectEq(
            LibraryLogic.tapDebounceKey(a, 2),
            LibraryLogic.tapDebounceKey(a.toList(), 2),
            "same tap, same key",
        )
        T.expectTrue(
            LibraryLogic.tapDebounceKey(a, 2) !=
                LibraryLogic.tapDebounceKey(a, 1),
            "different row, different key",
        )
        T.expectTrue(
            LibraryLogic.tapDebounceKey(emptyList(), 0) !=
                LibraryLogic.tapDebounceKey(a, 0),
            "empty queue differs",
        )
    }

    T.test("search: title/artist/album, folding, whitespace") {
        T.expectEq(listOf("u1", "u4"), visible(query = "blue").sorted(), "title")
        T.expectEq(listOf("u1", "u4"), visible(query = "ARIA").sorted(), "artist case")
        T.expectEq(listOf("u1", "u2"), visible(query = "horizons").sorted(), "album")
        T.expectEq(listOf("u2"), visible(query = "cafe"), "accent query")
        T.expectEq(listOf("u2"), visible(query = "café"), "accented query")
        T.expectEq(listOf("u1"), visible(query = "blue sky"), "space query")
        T.expectEq(listOf("u1"), visible(query = "bluesky"), "joined query")
        T.expectEq(listOf("u3"), visible(query = "اهنگ"), "Arabic-typed query")
        T.expectEq(listOf("u3"), visible(query = "اهنگيك"), "Arabic yeh/kaf query")
        T.expectEq(emptyList(), visible(query = "zzz"), "no match")
        T.expectEq(4, visible(query = "   ").size, "blank query matches all")
        T.expectEq(4, visible(query = "").size, "empty query matches all")
    }

    T.test("search: multi-word tokens match in any order") {
        // Artist-then-title and album-then-title used to miss:
        // the haystack is title+artist+album, so only that exact
        // word order matched as one substring.
        T.expectEq(listOf("u1"), visible(query = "aria blue sky"), "artist first")
        T.expectEq(listOf("u1"), visible(query = "horizons aria"), "album + artist")
        T.expectEq(listOf("u4"), visible(query = "night blue"), "album + title word")
        T.expectEq(emptyList(), visible(query = "aria horizons night"), "all tokens required")
        T.expectEq(listOf("u1", "u4"), visible(query = "blue aria").sorted(), "both Aria blues")
        T.expectEq(
            listOf("road", "trip"),
            LibraryLogic.queryTokens("  Road\u00A0Trip "),
            "NBSP splits tokens",
        )
        T.expectEq(emptyList(), LibraryLogic.queryTokens(" \u200C "), "invisible query, no tokens")
    }

    T.test("sort: ties break by title then uri, deterministically") {
        val tied = listOf(
            track("b", "Same", "Zed", sizeBytes = 100, dateAdded = 5),
            track("a", "Same", "Amy", sizeBytes = 100, dateAdded = 5),
            track("c", "Alpha", "Zed", sizeBytes = 100, dateAdded = 5),
        )
        val tiedKeys = LibraryLogic.buildKeys(tied)
        fun order(sort: String) = LibraryLogic.filterAndSort(tied, "", sort, false) {
            LibraryLogic.keysFor(it, tiedKeys)
        }.map { it.uri }
        T.expectEq(listOf("c", "a", "b"), order("size"), "size tie: title, then artist")
        T.expectEq(listOf("c", "a", "b"), order("recent"), "recent tie: title, then artist")
        T.expectEq(listOf("c", "a", "b"), order("title"), "title tie: artist")
        // Reversed input gives the identical order (no rescan shuffle).
        val reversed = tied.reversed()
        T.expectEq(
            listOf("c", "a", "b"),
            LibraryLogic.filterAndSort(reversed, "", "size", false) {
                LibraryLogic.keysFor(it, tiedKeys)
            }.map { it.uri },
            "input order does not leak into ties",
        )
    }

    T.test("widget: layout fits placed size") {
        T.expectEq(
            LibraryLogic.WidgetLayout(true, true),
            LibraryLogic.widgetLayout(320, 72), "full size",
        )
        T.expectEq(
            LibraryLogic.WidgetLayout(false, true),
            LibraryLogic.widgetLayout(200, 72), "minimum width drops prev/next",
        )
        T.expectEq(
            LibraryLogic.WidgetLayout(true, false),
            LibraryLogic.widgetLayout(320, 48), "short drops artist",
        )
        T.expectEq(
            LibraryLogic.WidgetLayout(true, true),
            LibraryLogic.widgetLayout(0, 0), "unknown size shows all",
        )
    }

    T.test("sort: title/artist/size/recent/unknown") {
        // Normalized title order: blue moon, blue sky, cafe..., Persian last.
        T.expectEq(listOf("u4", "u1", "u2", "u3"), visible(sort = "title"))
        T.expectEq(listOf("u4", "u1", "u2", "u3"), visible(sort = "bogus"), "unknown = title")
        // Artist, then title: Aria(Blue Moon, Blue Sky), Boris, Persian.
        T.expectEq(listOf("u4", "u1", "u2", "u3"), visible(sort = "artist"))
        T.expectEq(listOf("u4", "u1", "u3", "u2"), visible(sort = "size"))
        T.expectEq(listOf("u4", "u1", "u3", "u2"), visible(sort = "recent"))
    }

    T.test("sort: open playlist keeps order until searched") {
        val playlistOrder = listOf(library[3], library[0], library[1])
        T.expectEq(
            listOf("u4", "u1", "u2"),
            visible(base = playlistOrder, preserve = true), "unfiltered order",
        )
        T.expectEq(
            listOf("u4", "u1", "u2"),
            visible(base = playlistOrder, query = "  ", preserve = true),
            "whitespace query is not a search",
        )
        T.expectEq(
            listOf("u4", "u1"),
            visible(base = playlistOrder, query = "blue", preserve = true),
            "searched playlist sorts by title",
        )
        T.expectEq(
            listOf("u4", "u1", "u2"),
            visible(
                base = listOf(library[1], library[0], library[3]),
                sort = "size", preserve = true,
            ),
            "explicit sort still applies in playlist",
        )
        T.expectEq(
            listOf("u4", "u1", "u2"),
            visible(base = playlistOrder, preserve = false),
            "title sort outside playlist",
        )
    }

    T.test("playlists: name search with cache and rename") {
        val playlists = mutableListOf(
            Playlist(id = "p1", name = "Road Trip"),
            Playlist(id = "p2", name = "لیست من"),
            Playlist(id = "p3", name = "Café Mix"),
        )
        val cache = HashMap<String, Pair<String, String>>()
        fun names(q: String) =
            LibraryLogic.filterPlaylistsByName(playlists, q, cache).map { it.id }
        T.expectEq(listOf("p1", "p2", "p3"), names(""), "empty query all")
        T.expectEq(listOf("p1"), names("roadtrip"), "joined query")
        T.expectEq(listOf("p1"), names("trip road"), "tokens any order")
        T.expectEq(listOf("p3"), names("cafe"), "accent folding")
        T.expectEq(listOf("p2"), names("ليست"), "Arabic-typed query")
        T.expectEq(emptyList(), names("zzz"))
        playlists[0].name = "Renamed"
        T.expectEq(emptyList(), names("road"), "rename invalidates cache")
        T.expectEq(listOf("p1"), names("renamed"))
    }

    T.test("playlists: add/remove merge rules") {
        val snapshot = listOf(
            track("a", "A"), track("b", "B"), track("c", "C"), track("d", "D"),
        )
        // Existing b (kept, checked), x (unavailable, kept), a (unchecked).
        val merged = LibraryLogic.mergeAddRemove(
            existingUris = listOf("b", "x", "a"),
            snapshot = snapshot,
            checked = booleanArrayOf(false, true, true, false),
        )
        T.expectEq(listOf("b", "x", "c"), merged, "order + unavailable kept + append")
        // Duplicates in inputs collapse.
        T.expectEq(
            listOf("a", "b"),
            LibraryLogic.mergeAddRemove(
                listOf("a", "a"), snapshot + track("b", "B2"),
                booleanArrayOf(true, true, false, false, true),
            ),
            "dedupe",
        )
        // Short checked array must not crash.
        T.expectEq(
            listOf("x"),
            LibraryLogic.mergeAddRemove(listOf("a", "x"), snapshot, BooleanArray(0)),
            "short checked",
        )
        T.expectEq(
            emptyList(),
            LibraryLogic.mergeAddRemove(emptyList(), snapshot, BooleanArray(4)),
            "nothing checked",
        )
    }

    T.test("names: cleanPlaylistName / cleanLabel bounds") {
        T.expectEq("My Mix", LibraryLogic.cleanPlaylistName("  My Mix  "))
        T.expectEq("a b", LibraryLogic.cleanPlaylistName("a\nb"), "newline to space")
        T.expectEq("a b", LibraryLogic.cleanPlaylistName("a\u0007b"), "control to space")
        T.expectEq("", LibraryLogic.cleanPlaylistName("   "), "blank")
        T.expectEq("", LibraryLogic.cleanPlaylistName("\u200C\u200D"), "zero-width only")
        T.expectEq("", LibraryLogic.cleanPlaylistName("\u00A0"), "NBSP only")
        T.expectEq(80, LibraryLogic.cleanPlaylistName("x".repeat(200)).length, "cap 80")
        // A surrogate pair straddling the cap is dropped whole, not split.
        val emojiName = "x".repeat(79) + "\uD83C\uDFB5" + "tail"
        val cleaned = LibraryLogic.cleanPlaylistName(emojiName)
        T.expectEq(79, cleaned.length, "surrogate-safe cap")
        T.expectFalse(cleaned.last().isHighSurrogate(), "no lone surrogate")
        T.expectEq(
            300, LibraryLogic.cleanLabel("y".repeat(500)).length, "label cap 300",
        )
        T.expectEq("می‌خواهم", LibraryLogic.cleanLabel("می‌خواهم"), "ZWNJ inside word kept")
        // Huge corrupt labels: leading blank/control run must not eat
        // the cap (content after it survives), and the result stays
        // capped without materialising the whole input.
        T.expectEq(
            "abc " + "x".repeat(296),
            LibraryLogic.cleanLabel(" ".repeat(100_000) + "\u0001\n abc " + "x".repeat(100_000)),
            "huge leading blank run",
        )
        T.expectEq(
            300, LibraryLogic.cleanLabel("y".repeat(1_000_000)).length, "huge label cap",
        )
        T.expectEq("", LibraryLogic.cleanLabel(" ".repeat(100_000)), "huge blank label")
    }

    T.test("names: defaultPlaylistName never collides") {
        fun name(existing: List<String>) =
            LibraryLogic.defaultPlaylistName(existing, "Playlist")
        T.expectEq("Playlist 1", name(emptyList()), "first")
        T.expectEq("Playlist 3", name(listOf("Road", "Chill")), "count+1")
        // After deleting "Playlist 1", count+1 would reuse the
        // surviving "Playlist 2"; skip to a free number instead.
        T.expectEq("Playlist 3", name(listOf("Playlist 2")), "deletion collision")
        T.expectEq(
            "Playlist 4",
            name(listOf("Playlist 2", "playlist 3")),
            "case-insensitive skip",
        )
        T.expectEq(
            "لیست پخش 2",
            LibraryLogic.defaultPlaylistName(listOf("Road"), "لیست پخش"),
            "localized base",
        )
    }

    T.test("names: truncateChars / isEffectivelyBlank") {
        T.expectEq("abc", LibraryLogic.truncateChars("abcdef", 3))
        T.expectEq("abc", LibraryLogic.truncateChars("abc", 3))
        T.expectEq("", LibraryLogic.truncateChars("abc", 0))
        T.expectEq("", LibraryLogic.truncateChars("abc", -1))
        T.expectEq("a", LibraryLogic.truncateChars("a\uD83C\uDFB5", 2), "pair not split")
        T.expectEq("a\uD83C\uDFB5", LibraryLogic.truncateChars("a\uD83C\uDFB5", 3))
        T.expectTrue(LibraryLogic.isEffectivelyBlank(" \u00A0\u200C"), "invisible")
        T.expectFalse(LibraryLogic.isEffectivelyBlank(" a "), "visible")
        T.expectTrue(LibraryLogic.isEffectivelyBlank(""), "empty is blank")
    }

    T.test("time: formatTime") {
        T.expectEq("0:00", LibraryLogic.formatTime(0))
        T.expectEq("0:00", LibraryLogic.formatTime(-5000))
        T.expectEq("0:00", LibraryLogic.formatTime(999))
        T.expectEq("0:59", LibraryLogic.formatTime(59_999))
        T.expectEq("1:00", LibraryLogic.formatTime(60_000))
        T.expectEq("59:59", LibraryLogic.formatTime(3_599_000))
        T.expectEq("1:00:00", LibraryLogic.formatTime(3_600_000))
        T.expectEq("25:01:01", LibraryLogic.formatTime(90_061_000))
        // Hand-built formatter (pass 15): padding boundaries must
        // stay byte-identical to the old String.format output.
        T.expectEq("0:09", LibraryLogic.formatTime(9_000))
        T.expectEq("0:10", LibraryLogic.formatTime(10_000))
        T.expectEq("9:05", LibraryLogic.formatTime(545_000))
        T.expectEq("10:00", LibraryLogic.formatTime(600_000))
        T.expectEq("1:02:03", LibraryLogic.formatTime(3_723_000))
        T.expectEq("10:00:00", LibraryLogic.formatTime(36_000_000))
        T.expectEq("100:00:00", LibraryLogic.formatTime(360_000_000))
    }

    T.test("keys: rescan reuses unchanged tracks, subset reuses cache") {
        val a = Track("u1", "Alpha", "Artist", "Album", 1000, 10, 1)
        val b = Track("u2", "Beta", "Artist", "Album", 2000, 20, 2)
        val first = LibraryLogic.buildKeys(listOf(a, b))
        val previousByUri = listOf(a, b).associateBy { it.uri }
        // Same metadata (fresh instances, as a rescan produces):
        // the very same TrackKeys objects come back, no re-normalize.
        val rescanned = LibraryLogic.buildKeys(
            listOf(a.copy(), b.copy()), previousByUri, first,
        )
        T.expectTrue(rescanned["u1"] === first["u1"], "unchanged a reused")
        T.expectTrue(rescanned["u2"] === first["u2"], "unchanged b reused")
        // Changed metadata re-keys only that track, with new keys.
        val renamed = a.copy(title = "Gamma")
        val changed = LibraryLogic.buildKeys(
            listOf(renamed, b.copy()), previousByUri, first,
        )
        T.expectTrue(changed["u1"] !== first["u1"], "renamed re-keyed")
        T.expectEq("gamma", changed["u1"]?.title, "new title key")
        T.expectTrue(changed["u2"] === first["u2"], "sibling still reused")
        // Vanished tracks drop out; new tracks are keyed fresh.
        val c = Track("u3", "Delta", "Artist", "Album", 3000, 30, 3)
        val swapped = LibraryLogic.buildKeys(
            listOf(b.copy(), c), previousByUri, first,
        )
        T.expectEq(setOf("u2", "u3"), swapped.keys, "swap membership")
        T.expectEq("delta", swapped["u3"]?.title, "new track keyed")
        // Empty previous cache falls back to a full build.
        val cold = LibraryLogic.buildKeys(listOf(a), emptyMap(), emptyMap())
        T.expectEq("alpha", cold["u1"]?.title, "cold build")
        // Subset (picked-only fallback): cached entries are reused
        // by identity, uncached ones keyed fresh and correctly.
        val subset = LibraryLogic.keysSubset(listOf(b, c), first)
        T.expectTrue(subset["u2"] === first["u2"], "subset reuses cache")
        T.expectEq("delta", subset["u3"]?.title, "subset keys missing")
        T.expectEq(2, subset.size, "subset size")
    }

    T.test("models: defaults and unique playlist ids") {
        val t = Track("u", "T", "A")
        T.expectEq("", t.album); T.expectEq(0L, t.durationMs)
        val ids = (1..100).map { Playlist(name = "P").id }.toSet()
        T.expectEq(100, ids.size, "unique ids")
        T.expectTrue(Playlist(name = "P").trackUris.isEmpty(), "empty tracks")
    }

    T.test("strings: EN/FA present, GitHub attribution both") {
        val en = Strings(false)
        val fa = Strings(true)
        T.expectTrue(en.library.isNotBlank() && fa.library.isNotBlank(), "library")
        T.expectTrue(en.library != fa.library, "localized")
        T.expectTrue("SAMYARBAHRAMI" in en.githubTip, "en github")
        T.expectTrue("SAMYARBAHRAMI" in fa.githubTip, "fa github")
        T.expectTrue("SAMYARBAHRAMI" in en.ownerCredit, "en credit")
        T.expectTrue("SAMYARBAHRAMI" in fa.ownerCredit, "fa credit")
    }

    T.test("SAF stale persisted grants are exactly the unreferenced ones") {
        T.expectEq(
            listOf("content://old", "content://older"),
            LibraryLogic.stalePersistedGrants(
                listOf(
                    "content://kept", "content://old",
                    "content://old", "content://older",
                ),
                setOf("content://kept", "content://new-pick"),
            ),
            "unreferenced, order-preserving, de-duplicated",
        )
        T.expectTrue(
            LibraryLogic.stalePersistedGrants(
                listOf("content://a"), setOf("content://a"),
            ).isEmpty(),
            "referenced grant is never released",
        )
        T.expectTrue(
            LibraryLogic.stalePersistedGrants(emptyList(), emptySet()).isEmpty(),
            "no grants, nothing to release",
        )
    }

    T.test("search: punctuation-insensitive FA/EN, album artist, genre") {
        val lib = listOf(
            track("p1", "Spider-Man Theme", "Aria"),
            track("p2", "Don't Stop", "Boris"),
            track("p3", "مرغ سحر", "خواننده"),
            track("p4", "Compilation Cut", "Guest", "Hits")
                .copy(albumArtist = "Various Artists", genre = "Jazz"),
        )
        val libKeys = LibraryLogic.buildKeys(lib)
        fun find(q: String) = LibraryLogic.filterAndSort(lib, q, "title", false) {
            LibraryLogic.keysFor(it, libKeys)
        }.map { it.uri }
        T.expectEq(listOf("p1"), find("spider man"), "space query, hyphen title")
        T.expectEq(listOf("p1"), find("spiderman"), "joined query, hyphen title")
        T.expectEq(listOf("p2"), find("dont stop"), "no apostrophe")
        T.expectEq(listOf("p2"), find("don't"), "with apostrophe")
        T.expectEq(listOf("p3"), find("مرغ سحر"), "no guillemets needed")
        T.expectEq(listOf("p4"), find("various artists"), "album artist")
        T.expectEq(listOf("p4"), find("jazz"), "genre")
        // Visible punctuation-only query matches nothing, not all.
        T.expectEq(emptyList(), find("!!!"), "punctuation-only query")
        T.expectEq(emptyList(), find("؟؟؟"), "FA punctuation-only query")
        T.expectEq(4, find(" \u200C ").size, "invisible query still unfiltered")
    }

    T.test("search: query tokens bounded, distinct, longest first") {
        val tokens = LibraryLogic.queryTokens(
            (1..100).joinToString(" ") { "word$it" } + " word1 word1",
        )
        T.expectEq(16, tokens.size, "token cap")
        T.expectEq(tokens.distinct(), tokens, "distinct")
        T.expectTrue(
            tokens.zipWithNext().all { (a, b) -> a.length >= b.length },
            "longest first",
        )
        T.expectEq(
            listOf("longerword", "a"),
            LibraryLogic.queryTokens("a longerword a"),
            "dedup + order",
        )
        // A megabyte paste is truncated before normalization.
        T.expectTrue(
            LibraryLogic.queryTokens("x".repeat(1_000_000)).single().length <= 1024,
            "huge query bounded",
        )
        T.expectFalse(
            LibraryLogic.matchesTokens("short", listOf("muchlongertoken")),
            "over-long token cannot match",
        )
    }

    T.test("sort: natural numeric order EN and FA") {
        T.expectTrue(LibraryLogic.compareNatural("track 2", "track 10") < 0, "2 < 10")
        T.expectTrue(LibraryLogic.compareNatural("track 10", "track 2") > 0, "10 > 2")
        T.expectEq(0, LibraryLogic.compareNatural("same", "same"))
        T.expectTrue(LibraryLogic.compareNatural("a01", "a1") != 0, "padding total order")
        T.expectTrue(LibraryLogic.compareNatural("a", "a1") < 0, "prefix first")
        val numbered = listOf(
            track("n10", "Track 10"), track("n2", "Track 2"),
            track("n1", "Track 1"), track("f10", "آهنگ ۱۰"), track("f2", "آهنگ ۲"),
        )
        val nKeys = LibraryLogic.buildKeys(numbered)
        T.expectEq(
            listOf("n1", "n2", "n10", "f2", "f10"),
            LibraryLogic.filterAndSort(numbered, "", "title", false) {
                LibraryLogic.keysFor(it, nKeys)
            }.map { it.uri },
            "numbered titles in value order",
        )
    }

    T.test("scan merge: duplicates collapse, referenced picks kept") {
        val media = listOf(
            track("content://media/1", "Blue Sky", "Aria", "Horizons", 200_000, 5_000),
            track("content://media/1", "Blue Sky", "Aria", "Horizons", 200_000, 5_000),
            // A second real copy in MediaStore is kept.
            track("content://media/2", "Blue Sky", "Aria", "Horizons", 200_000, 5_000),
            track("content://media/3", "Unknown", "", "", 100_000, 1_000),
        )
        val picked = listOf(
            // Same file as media/1 via a document URI (duration
            // rounded differently): duplicate, dropped.
            track("content://doc/9", "Blue Sky", "Aria", "Horizons", 200_800, 5_000),
            // Same identity but referenced by a playlist: kept, or
            // the song would vanish from that playlist.
            track("content://doc/10", "Blue Sky", "Aria", "Horizons", 200_000, 5_000),
            // Untagged unknown of the same size: not identifiable.
            track("content://doc/11", "Unknown", "", "", 100_000, 1_000),
            // Genuinely new pick, then the same file via another
            // provider: second collapses.
            track("content://doc/12", "New Song", "Nia", "", 180_000, 4_000),
            track("content://doc/13", "New Song", "Nia", "", 180_000, 4_000),
            // Same title/size but a different recording (duration
            // far apart, different artist): kept.
            track("content://doc/14", "Blue Sky", "Other", "Horizons", 90_000, 5_000),
            // No size reported: never fingerprint-matched.
            track("content://doc/15", "Blue Sky", "Aria", "Horizons", 200_000, 0),
        )
        val merged = LibraryLogic.mergeLibrary(
            media, picked, referencedUris = setOf("content://doc/10"),
        ).map { it.uri }
        T.expectEq(
            listOf(
                "content://media/1", "content://media/2", "content://media/3",
                "content://doc/10", "content://doc/11", "content://doc/12",
                "content://doc/14", "content://doc/15",
            ),
            merged,
            "merge dedupe rules",
        )
        T.expectEq(
            listOf("content://doc/12"),
            LibraryLogic.mergeLibrary(
                emptyList(),
                listOf(picked[3], picked[4]),
                emptySet(),
            ).map { it.uri },
            "picked-only dedupe",
        )
    }

    T.test("scan labels: unknown placeholder and file-name fallback") {
        T.expectEq("", LibraryLogic.mediaLabel("<unknown>"))
        T.expectEq("", LibraryLogic.mediaLabel("<Unknown>"))
        T.expectEq("", LibraryLogic.mediaLabel(null))
        T.expectEq("Aria", LibraryLogic.mediaLabel(" Aria "))
        T.expectEq("Blue Sky", LibraryLogic.mediaTitle("Blue Sky", "file.mp3"))
        T.expectEq("my song", LibraryLogic.mediaTitle("<unknown>", "my song.mp3"))
        T.expectEq("my song", LibraryLogic.mediaTitle("", "Music/my song.flac"))
        T.expectEq("Unknown", LibraryLogic.mediaTitle(null, null))
        T.expectEq("Unknown", LibraryLogic.mediaTitle("<unknown>", ".mp3"))
    }

    T.test("large library: 12k tracks search, sort and merge") {
        val big = (0 until 12_000).map { i ->
            track(
                "content://media/$i", "Song $i", "Artist ${i % 500}",
                "Album ${i % 200}", durationMs = 180_000L + i,
                sizeBytes = 3_000_000L + i, dateAdded = i.toLong(),
            )
        }
        val bigKeys = LibraryLogic.buildKeys(big)
        T.expectEq(12_000, bigKeys.size, "keys for all")
        fun run(q: String, sort: String) =
            LibraryLogic.filterAndSort(big, q, sort, false) {
                LibraryLogic.keysFor(it, bigKeys)
            }
        // Natural order across the whole library.
        val byTitle = run("", "title")
        T.expectEq("content://media/0", byTitle.first().uri, "title first")
        T.expectEq("content://media/11999", byTitle.last().uri, "title last")
        T.expectEq("content://media/2", byTitle[2].uri, "Song 2 before Song 10")
        val byRecent = run("", "recent")
        T.expectEq("content://media/11999", byRecent.first().uri, "recent first")
        val found = run("song 11999", "title")
        T.expectEq(listOf("content://media/11999"), found.map { it.uri }, "exact search")
        T.expectEq(24, run("artist499", "title").size, "artist token search")
        // Every picked track duplicating a scanned file collapses.
        val dupPicks = big.take(1_000).map { it.copy(uri = "content://doc/${it.uri}") }
        T.expectEq(
            12_000,
            LibraryLogic.mergeLibrary(big, dupPicks, emptySet()).size,
            "1k duplicate picks collapse",
        )
    }


    T.test("pass20: invisible format chars do not block search") {
        T.expectEq("bluesky", TextNorm.compact("Blue\u200b Sky"), "ZWSP")
        T.expectEq("bluesky", TextNorm.compact("\ufeffBlue\u2060Sky"), "BOM + word joiner")
        T.expectEq("bluesky", TextNorm.compact("Blue\u00adSky"), "soft hyphen")
    }

    T.test("pass20: mediaTitle strips document paths, dots-only stems") {
        T.expectEq("song", LibraryLogic.mediaTitle(null, "primary:Music/song.mp3"))
        T.expectEq("song", LibraryLogic.mediaTitle("<UNKNOWN>", "Music\\song.mp3"))
        T.expectEq("Unknown", LibraryLogic.mediaTitle(null, ".mp3"))
        T.expectEq("Unknown", LibraryLogic.mediaTitle(null, "..mp3"))
        T.expectEq(".hidden", LibraryLogic.mediaTitle(null, ".hidden.mp3"))
        T.expectEq("", LibraryLogic.mediaLabel("<UNKNOWN>"), "unknown any casing")
    }

    T.test("pass20: superscript COM/LPT export names are reserved") {
        T.expectEq("_COM\u00b9", LibraryLogic.sanitizeExportName("COM\u00b9", "Playlist"))
        T.expectEq("_lpt\u00b3.txt", LibraryLogic.sanitizeExportName("lpt\u00b3.txt", "Playlist"))
        T.expectEq("COM0", LibraryLogic.sanitizeExportName("COM0", "Playlist"), "COM0 not reserved")
    }

    T.test("pass21: invisible-only labels are blank, edges trimmed") {
        // ZWSP / word joiner / soft hyphen alone name nothing,
        // exactly like the ZWNJ/NBSP cases above.
        T.expectEq("", LibraryLogic.cleanPlaylistName("\u200B\u2060\u00AD"), "invisible only")
        T.expectTrue(LibraryLogic.isEffectivelyBlank("\u200B\u2060"), "ZWSP+WJ blank")
        // Invisible edges are trimmed; interior ZWNJ is kept.
        T.expectEq("Song", LibraryLogic.cleanLabel("\u00A0\u200BSong\u200B\u00A0"), "edges trimmed")
        T.expectEq("می‌خواهم", LibraryLogic.cleanLabel("\u200Cمی‌خواهم\u200C"), "edge ZWNJ trimmed, inner kept")
    }

    T.test("pass21: leading-dot export names are not hidden files") {
        T.expectEq("_.hidden", LibraryLogic.sanitizeExportName(".hidden", "Playlist"))
        T.expectEq("_..mix", LibraryLogic.sanitizeExportName("..mix", "Playlist"))
    }

    T.test("pass22: bidi overrides dropped from labels, search, export") {
        // U+202E reverses display of its tail: extension spoof in
        // file names, reversed rows in the library.
        T.expectEq("song3pm", LibraryLogic.cleanLabel("song\u202E3pm"), "label")
        T.expectEq("", LibraryLogic.cleanPlaylistName("\u202A\u2066\u2069"), "bidi only")
        T.expectTrue(LibraryLogic.isEffectivelyBlank("\u202E"), "bidi blank")
        T.expectEq("bluesky", TextNorm.compact("Blue\u202E Sky"), "search")
        T.expectEq(
            "song_3pm",
            LibraryLogic.sanitizeExportName("song\u202E3pm", "Playlist"),
            "export name",
        )
        T.expectEq("a b", LibraryLogic.sanitizeM3uField("a\u2066 b"), "m3u field")
        // Benign marks Persian titles use are kept.
        T.expectEq("سلام\u200F", LibraryLogic.cleanLabel("سلام\u200F"), "RLM kept")
    }

    T.test("pass22: seekMsForProgress exact Long math") {
        T.expectEq(0, LibraryLogic.seekMsForProgress(500, 0), "unknown duration")
        T.expectEq(0, LibraryLogic.seekMsForProgress(500, -5), "negative duration")
        T.expectEq(0, LibraryLogic.seekMsForProgress(-10, 60_000), "progress clamps low")
        T.expectEq(60_000, LibraryLogic.seekMsForProgress(2_000, 60_000), "clamps high")
        T.expectEq(28_771_200, LibraryLogic.seekMsForProgress(333, 86_400_000), "24 h file")
        // Float math landed ~100 ms off here; Long is exact.
        T.expectEq(
            2_145_336_163,
            LibraryLogic.seekMsForProgress(999, Int.MAX_VALUE.toLong()),
            "max duration exact",
        )
        // Pass 23: progress * duration overflowed Long here and
        // wrapped negative.
        T.expectEq(
            Int.MAX_VALUE,
            LibraryLogic.seekMsForProgress(1000, Long.MAX_VALUE),
            "hostile duration saturates, never negative",
        )
        T.expectEq(
            Int.MAX_VALUE,
            LibraryLogic.seekMsForProgress(500, Long.MAX_VALUE),
            "hostile duration half saturates",
        )
    }

    T.test("pass23: U+2028/U+2029 cannot break labels, M3U or file names") {
        T.expectEq("a b", LibraryLogic.cleanLabel("a\u2028b"), "label LS")
        T.expectEq("a b", LibraryLogic.cleanLabel("a\u2029b"), "label PS")
        T.expectEq("a b", LibraryLogic.sanitizeM3uField("a\u2028b"), "m3u LS")
        T.expectEq(
            "a_b",
            LibraryLogic.sanitizeExportName("a\u2029b", "Playlist"),
            "export PS",
        )
        T.expectEq(
            "a_b",
            LibraryLogic.sanitizeExportName("a\u0085b", "Playlist"),
            "export C1",
        )
    }

}

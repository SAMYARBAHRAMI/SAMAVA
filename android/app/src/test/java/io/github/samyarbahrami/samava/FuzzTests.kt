package io.github.samyarbahrami.samava

import kotlin.random.Random

/**
 * Seeded property/fuzz tests (pass 7B): deterministic pseudo-random
 * inputs over the pure logic — search normalization, library/queue
 * operations, M3U import/export/decode, FxMath bounds, transition
 * decisions and Store persistence salvage. Same seed every run, so a
 * failure reproduces exactly; invariants are asserted rather than
 * golden outputs.
 */
fun fuzzTests() {
    val pieces = listOf(
        "Café", "سلام", "می‌خواهم", "يكي", "Track123", "۱۲۳", "İstanbul", "ﬁnal",
        "🎵", " ", "\t", "\n", "\u00A0", "\u200C", "\u0001", "-", " - ", "Blue",
        "Sky", "a", "Z", "0", "\uD83D", "\uDE00", "e\u0301", "سَلَام",
    )
    fun randomText(rng: Random, maxPieces: Int): String =
        (0 until rng.nextInt(maxPieces + 1)).joinToString("") { pieces[rng.nextInt(pieces.size)] }

    T.test("fuzz: search normalization idempotent, compact whitespace-free") {
        val rng = Random(0x5eed_1001)
        repeat(4_000) {
            val text = randomText(rng, 12)
            val once = TextNorm.normalize(text)
            T.expectEq(once, TextNorm.normalize(once), "normalize idempotent <$text>")
            val compact = TextNorm.compact(text)
            T.expectTrue(
                compact.none { it.isWhitespace() || it == '\u00A0' || it == '\u2007' || it == '\u202F' },
                "compact has whitespace <$text>",
            )
            T.expectEq(compact, TextNorm.compact(compact), "compact idempotent")
        }
    }

    T.test("fuzz: label cleaning bounds and surrogate safety") {
        val rng = Random(0x5eed_1002)
        repeat(4_000) {
            val text = randomText(rng, 40)
            val max = listOf(-1, 0, 1, 2, 5, 80, 300)[rng.nextInt(7)]
            val truncated = LibraryLogic.truncateChars(text, max)
            T.expectTrue(truncated.length <= max.coerceAtLeast(0), "truncate length")
            // When truncation actually cuts, it must not leave a
            // dangling high surrogate (a lone surrogate already in
            // the source and returned whole is the source's problem).
            if (text.length > max && max > 0) {
                T.expectTrue(
                    truncated.isEmpty() || !truncated.last().isHighSurrogate(),
                    "truncate split a surrogate pair",
                )
            }
            T.expectTrue(text.startsWith(truncated), "truncate is a prefix")
            val cleaned = LibraryLogic.cleanLabel(text, max)
            T.expectTrue(cleaned.length <= max.coerceAtLeast(0), "cleanLabel length")
            T.expectTrue(cleaned.none { it.isISOControl() }, "cleanLabel controls")
            T.expectTrue(
                cleaned.isEmpty() || !LibraryLogic.isEffectivelyBlank(cleaned),
                "cleanLabel invisible-only <$cleaned>",
            )
            val name = LibraryLogic.cleanPlaylistName(text)
            T.expectTrue(name.length <= 80 && name.none { it.isISOControl() }, "playlist name")
        }
    }

    T.test("fuzz: filterAndSort completeness, matching and ordering") {
        val rng = Random(0x5eed_1003)
        val titles = listOf("Blue Sky", "café del mar", "آهنگ یک", "Blue Moon", "İstanbul", "ﬁnal Song")
        val artists = listOf("Aria", "Boris", "خواننده", "", "Sia")
        repeat(600) {
            val library = (0 until rng.nextInt(15)).map { i ->
                Track(
                    uri = "u$i",
                    title = titles[rng.nextInt(titles.size)],
                    artist = artists[rng.nextInt(artists.size)],
                    album = titles[rng.nextInt(titles.size)],
                    durationMs = rng.nextLong(-5, 600_000),
                    sizeBytes = rng.nextLong(-5, 10_000_000),
                    dateAdded = rng.nextLong(-5, 1_000_000),
                )
            }
            val keys = LibraryLogic.buildKeys(library)
            val query = listOf("", " ", "blue", "CAFE", "آهنگ", "istanbul", "final", "zzz")[rng.nextInt(8)]
            val sort = listOf("title", "artist", "size", "recent", "bogus")[rng.nextInt(5)]
            val preserve = rng.nextBoolean()
            val result = LibraryLogic.filterAndSort(library, query, sort, preserve) { t ->
                LibraryLogic.keysFor(t, keys)
            }
            val compactQuery = TextNorm.compact(query)
            val expected = library.filter {
                compactQuery.isEmpty() || keys.getValue(it.uri).haystack.contains(compactQuery)
            }
            T.expectEq(
                expected.map { it.uri }.sorted(), result.map { it.uri }.sorted(),
                "filter completeness q=<$query> sort=$sort",
            )
            when (sort) {
                "size" -> T.expectTrue(
                    result.zipWithNext().all { (a, b) -> a.sizeBytes >= b.sizeBytes }, "size order",
                )
                "recent" -> T.expectTrue(
                    result.zipWithNext().all { (a, b) -> a.dateAdded >= b.dateAdded }, "recent order",
                )
                "artist" -> T.expectTrue(
                    result.zipWithNext().all { (a, b) ->
                        keys.getValue(a.uri).artist < keys.getValue(b.uri).artist ||
                            (keys.getValue(a.uri).artist == keys.getValue(b.uri).artist &&
                                keys.getValue(a.uri).title <= keys.getValue(b.uri).title)
                    },
                    "artist order",
                )
                else -> if (!(preserve && compactQuery.isEmpty())) {
                    T.expectTrue(
                        result.zipWithNext().all { (a, b) ->
                            keys.getValue(a.uri).title <= keys.getValue(b.uri).title
                        },
                        "title order",
                    )
                } else {
                    T.expectEq(expected.map { it.uri }, result.map { it.uri }, "preserve order")
                }
            }
        }
    }

    T.test("fuzz: mergeAddRemove, moved, reorder, queueUpNext invariants") {
        val rng = Random(0x5eed_1004)
        repeat(2_000) {
            val pool = (0 until 8).map { "u$it" }
            val snapshot = pool.shuffled(rng).take(rng.nextInt(9))
                .map { Track(it, "T$it", "A") }
            // checked may be shorter/longer than the snapshot (stale UI).
            val checked = BooleanArray(rng.nextInt(12)) { rng.nextBoolean() }
            val existing = (0 until rng.nextInt(10)).map { pool[rng.nextInt(pool.size)] }
            val merged = LibraryLogic.mergeAddRemove(existing, snapshot, checked)
            T.expectEq(merged.distinct(), merged, "merge dedup")
            val snapshotUris = snapshot.map { it.uri }.toSet()
            for ((i, track) in snapshot.withIndex()) {
                if (checked.getOrElse(i) { false }) {
                    T.expectTrue(track.uri in merged, "checked track kept")
                } else if (track.uri !in existing) {
                    T.expectTrue(track.uri !in merged, "unchecked new track not added")
                }
            }
            for (uri in existing) {
                if (uri !in snapshotUris) {
                    T.expectTrue(uri in merged, "unavailable track kept")
                }
            }

            val list = (0 until rng.nextInt(9)).toList()
            val from = listOf(-1, 0, 1, list.size, Int.MAX_VALUE, Int.MIN_VALUE)[rng.nextInt(6)]
            val delta = listOf(-2, -1, 0, 1, 2, Int.MAX_VALUE, Int.MIN_VALUE)[rng.nextInt(7)]
            val moved = LibraryLogic.moved(list, from, delta)
            if (moved != null) {
                T.expectEq(list.sorted(), moved.sorted(), "moved permutation")
                T.expectEq(list[from], moved[from + delta], "moved element lands")
            }

            val trackUris = (0 until rng.nextInt(10)).map { pool[rng.nextInt(4)] }
            val displayed = trackUris.filter { rng.nextBoolean() }
            val pos = if (displayed.isEmpty()) 0 else rng.nextInt(displayed.size)
            val reordered = LibraryLogic.reorderPlaylistUris(
                trackUris, displayed, pos, listOf(-1, 1, Int.MAX_VALUE, Int.MIN_VALUE)[rng.nextInt(4)],
            )
            if (reordered != null) {
                T.expectEq(trackUris.sorted(), reordered.sorted(), "reorder permutation")
                T.expectEq(trackUris.size, reordered.size, "reorder size")
            }

            val queueSize = rng.nextInt(-2, 12)
            val playOrder = (0 until rng.nextInt(14)).map { rng.nextInt(-2, 14) }
            val rows = LibraryLogic.queueUpNext(playOrder, rng.nextInt(-2, 14), queueSize)
            T.expectEq(rows.map { it.offset }, rows.indices.toList(), "queue offsets")
            T.expectEq(rows.map { it.queueIndex }.distinct().size, rows.size, "queue dedup")
            T.expectTrue(rows.all { it.queueIndex in 0 until queueSize }, "queue index range")
        }
    }

    T.test("fuzz: M3U export/import round-trip and hostile text") {
        val rng = Random(0x5eed_1005)
        val labels = listOf("Artist", "مرغ سحر", "a\nb\rc", "nul\u0000byte", "tab\there", "#hash", "", "🎵")
        repeat(600) {
            val count = rng.nextInt(9)
            val library = (0 until count).map { i ->
                Track(
                    uri = "content://media/$i",
                    title = labels[rng.nextInt(labels.size)],
                    artist = labels[rng.nextInt(labels.size)],
                    durationMs = listOf(-1L, 0L, 1L, 123_600L, Long.MAX_VALUE)[rng.nextInt(5)],
                )
            }
            val byUri = library.associateBy { it.uri }
            val text = LibraryLogic.m3uExportText(library.map { it.uri }, byUri)
            T.expectEq(1 + count * 2, text.lines().count { it.isNotEmpty() }, "export line count")
            T.expectTrue(text.none { it.isISOControl() && it != '\n' }, "export controls <$text>")
            for (line in text.lines()) {
                if (line.startsWith("#EXTINF:")) {
                    val seconds = line.removePrefix("#EXTINF:").substringBefore(',').toLong()
                    T.expectTrue(seconds >= -1, "EXTINF seconds $seconds")
                }
            }
            val imported = LibraryLogic.importM3uUris(text, library, byUri)
            T.expectEq(library.map { it.uri }, imported, "export->import round-trip")
            // Hostile import text: never crashes, result is a deduped
            // subset of the library.
            val junkLines = listOf(
                "#EXTM3U", "#EXTINF:1e30,Artist - Title", "#EXTINF:-1e30,X - Y",
                "#EXTINF:NaN,", "#EXTINF:Infinity,", "#EXTINF", "#", "",
                "https://example.com/x.mp3", "/music/Artist - Title.mp3",
                "file:///music/My%20Song%zz%.flac", "%", "%%41", "🎵/مرغ سحر.flac",
                "content://media/0", "x".repeat(9_000),
            )
            val junk = (0 until rng.nextInt(30)).joinToString("\n") { junkLines[rng.nextInt(junkLines.size)] }
            val result = LibraryLogic.importM3uUris(junk, library, byUri)
            T.expectEq(result.distinct(), result, "import dedup")
            T.expectTrue(result.all { it in byUri }, "import subset")
            // Arbitrary bytes decode without crashing.
            val bytes = ByteArray(rng.nextInt(200)) { rng.nextInt(256).toByte() }
            LibraryLogic.decodeM3uBytes(bytes)
            // Percent-decode round-trip for valid encodings.
            // Valid Unicode only: lone surrogates cannot round-trip
            // through UTF-8 percent-encoding by construction.
            val raw = (0 until rng.nextInt(7)).joinToString("") {
                pieces.filter { p -> p != "\uD83D" && p != "\uDE00" }
                    .let { it[rng.nextInt(it.size)] }
            }
            val encoded = raw.toByteArray(Charsets.UTF_8)
                .joinToString("") { "%%%02X".format(it) }
            T.expectEq(raw, LibraryLogic.percentDecode(encoded), "percent round-trip")
            T.expectEq("a+b", LibraryLogic.percentDecode("a+b"), "plus stays literal")
        }
    }

    T.test("fuzz: export name and formatTime safety") {
        val rng = Random(0x5eed_1006)
        val pieces = listOf("CON", "com1", "LPT9", "aux.txt", "a/b", "a\\b", "..", ".", " ", "\u200C", "🎵", "name.", "\u0001", "x")
        repeat(4_000) {
            val name = (0 until rng.nextInt(8)).joinToString("") { pieces[rng.nextInt(pieces.size)] }
            val exported = LibraryLogic.sanitizeExportName(name, "Playlist")
            T.expectTrue(exported.isNotEmpty(), "empty export name")
            T.expectTrue(exported.length <= 81, "export name length <$exported>")
            T.expectTrue(
                exported.none { it in "/\\:*?\"<>|" || it.code < 0x20 || it.code == 0x7F },
                "unsafe export name <$exported>",
            )
            T.expectTrue(!exported.endsWith('.') && !exported.endsWith(' '), "export tail")
            val stem = exported.substringBefore('.').trim().uppercase()
            T.expectTrue(
                stem !in setOf("CON", "PRN", "AUX", "NUL") &&
                    !Regex("(COM|LPT)[1-9]").matches(stem),
                "reserved export name <$exported>",
            )
            val ms = rng.nextLong()
            val formatted = LibraryLogic.formatTime(ms)
            T.expectTrue(
                Regex("\\d+:\\d{2}(:\\d{2})?").matches(formatted),
                "formatTime($ms)=<$formatted>",
            )
            if (ms <= 0) T.expectEq("0:00", formatted, "formatTime non-positive")
        }
    }

    T.test("fuzz: FxMath outputs finite and in bounds for raw bit patterns") {
        val rng = Random(0x5eed_1007)
        val strengths = listOf("gentle", "balanced", "strong", "bogus", "")
        repeat(4_000) {
            fun f() = Float.fromBits(rng.nextInt())
            val auto = rng.nextBoolean()
            val strength = strengths[rng.nextInt(strengths.size)]
            val manual = FloatArray(rng.nextInt(9)) { f() }
            val bass = FxMath.effectiveBassDb(f(), auto, strength)
            val width = FxMath.effectiveWidthPercent(f(), auto, strength)
            val reverb = FxMath.effectiveReverbPercent(f(), auto, strength)
            T.expectTrue(bass.isFinite() && bass in -12f..12f, "bass $bass")
            T.expectTrue(width.isFinite() && width in 100f..200f, "width $width")
            T.expectTrue(reverb.isFinite() && reverb in 0f..60f, "reverb $reverb")
            val effective = FxMath.effectiveEqDb(manual, auto, strength)
            val applied = FxMath.autoEqAppliedCurveDb(manual, auto, strength)
            T.expectEq(5, effective.size, "effective size")
            for (i in 0 until 5) {
                T.expectTrue(
                    effective[i].isFinite() && effective[i] in -14f..14f, "eq[$i]=${effective[i]}",
                )
                val manualBand = manual.getOrElse(i) { 0f }
                    .let { if (it.isNaN()) 0f else it }.coerceIn(-12f, 12f)
                T.expectFloatEq(
                    effective[i], manualBand + applied[i], "manual+applied=effective[$i]", 0.001f,
                )
            }
            val gains = FloatArray(rng.nextInt(9)) { f() }
            val gain = FxMath.interpolatedGainDb(rng.nextInt(), gains)
            T.expectTrue(gain.isFinite(), "interpolated gain $gain")
            T.expectTrue(FxMath.boostHeadroomDb(f()) in 0f..6f, "headroom")
            T.expectTrue(FxMath.autoHeadroomDb(auto, strength) in -6f..0f, "auto headroom")
            T.expectTrue(FxMath.bassBoostStrength(f()) in 0..1000, "bass strength")
            T.expectTrue(FxMath.virtualizerStrength(f()) in 0..1000, "virtualizer strength")
            val send = FxMath.reverbSendLevel(f())
            T.expectTrue(send.isFinite() && send in 0f..1f, "reverb send $send")
            T.expectTrue(FxMath.autoEqCurveDb(auto, strength).all { it.isFinite() }, "curve finite")
        }
    }

    T.test("fuzz: transition decisions invariants over extreme inputs") {
        val rng = Random(0x5eed_1008)
        repeat(4_000) {
            fun i() = listOf(0, 1, 2, 5, -1, Int.MAX_VALUE, Int.MIN_VALUE, rng.nextInt(20))[rng.nextInt(8)]
            val queueSize = i(); val orderSize = i(); val orderPos = i()
            val shuffle = rng.nextBoolean(); val repeat = rng.nextBoolean()
            val playing = rng.nextBoolean()
            val duration = i(); val position = i()
            when (val plan = TransitionLogic.preloadPlan(
                queueSize, orderSize, orderPos, shuffle, repeat, playing, duration, position,
            )) {
                is TransitionLogic.PreloadPlan.Arm -> {
                    T.expectTrue(playing && !repeat, "arm only while playing, no repeat")
                    T.expectTrue(queueSize >= 2 && orderSize >= 2, "arm queue size")
                    T.expectTrue(orderPos in 0 until orderSize, "arm order pos")
                    T.expectTrue(plan.nextOrderPos in 0 until orderSize, "arm next pos")
                    T.expectTrue(plan.delayMs >= 0, "arm delay")
                    T.expectTrue(duration > 0, "arm duration")
                }
                TransitionLogic.PreloadPlan.None -> Unit
            }
            val change = listOf(-3, -2, -1, 0, 1, 2, Int.MAX_VALUE)[rng.nextInt(7)]
            val wants = rng.nextBoolean(); val ducked = rng.nextBoolean()
            val resumeOnGain = rng.nextBoolean()
            val decision = TransitionLogic.focusDecision(change, wants, ducked, resumeOnGain)
            if (decision.resume) {
                T.expectTrue(change == TransitionLogic.FOCUS_GAIN && resumeOnGain, "resume rule")
            }
            if (change !in -3..1 || change == 0) {
                T.expectTrue(
                    decision.hasFocus == null && !decision.pause && !decision.resume,
                    "unknown focus change is a no-op",
                )
            }
        }
    }

    T.test("fuzz: Store salvage of corrupt prefs never crashes, stays canonical") {
        val rng = Random(0x5eed_1009)
        val fragments = listOf(
            "{", "}", "[", "]", "\"id\"", "\"name\"", "\"tracks\"", "\"uri\"",
            "\"title\"", ":", ",", "123", "-1e30", "true", "null", "\"/m/a.mp3\"",
            "\"content://media/1\"", "\"🎵\"", "\"\\u200c\"", " ", "\"eq\"",
        )
        fun junkJson(): String =
            (0 until rng.nextInt(40)).joinToString("") { fragments[rng.nextInt(fragments.size)] }
        repeat(600) {
            val prefs = FakePrefs()
            // Wrong-typed and corrupt values under every key.
            prefs.raw["language"] = junkJson()
            prefs.raw["sort"] = junkJson()
            prefs.raw["auto_strength"] = junkJson()
            prefs.raw["eq_db"] = junkJson()
            prefs.raw["bass_db"] = if (rng.nextBoolean()) Float.fromBits(rng.nextInt()) else junkJson()
            prefs.raw["width"] = Float.fromBits(rng.nextInt())
            prefs.raw["reverb"] = Float.fromBits(rng.nextInt())
            prefs.raw["shuffle"] = junkJson()
            prefs.raw["playlists"] = junkJson()
            prefs.raw["picked_tracks"] = junkJson()
            prefs.raw["last_track"] = junkJson()
            prefs.raw["last_position_ms"] = rng.nextInt()
            prefs.raw["favorites"] = junkJson()
            prefs.raw["open_playlist"] = junkJson().repeat(rng.nextInt(4))
            val store = Store(prefs)
            T.expectTrue(store.language in setOf("en", "fa"), "language <${store.language}>")
            T.expectTrue(
                store.sortMode in setOf("title", "artist", "size", "recent"),
                "sort <${store.sortMode}>",
            )
            T.expectTrue(store.autoStrength in setOf("gentle", "balanced", "strong"), "strength")
            T.expectEq(5, store.eqDb.size, "eq size")
            T.expectTrue(store.eqDb.all { it.isFinite() && it in -12f..12f }, "eq bounds")
            T.expectTrue(store.bassDb in -12f..12f, "bass bounds")
            T.expectTrue(store.widthPercent in 100f..200f, "width bounds")
            T.expectTrue(store.reverbPercent in 0f..60f, "reverb bounds")
            T.expectTrue(store.lastPositionMs >= 0, "position bounds")
            val playlists = store.playlists()
            T.expectEq(
                playlists.map { it.id }.distinct().size, playlists.size, "playlist ids unique",
            )
            for (playlist in playlists) {
                T.expectTrue(playlist.id.isNotEmpty(), "playlist id")
                T.expectTrue(
                    playlist.name.isNotEmpty() && playlist.name.length <= 80, "playlist name",
                )
                T.expectEq(
                    playlist.trackUris.distinct(), playlist.trackUris, "playlist uri dedup",
                )
                T.expectTrue(
                    playlist.trackUris.all { it.isNotBlank() && it.none { c -> c.isISOControl() } },
                    "playlist uri clean",
                )
            }
            val picked = store.pickedTracks()
            T.expectEq(picked.map { it.uri }.distinct().size, picked.size, "picked dedup")
            for (track in picked) {
                T.expectTrue(track.durationMs in 0..(30L * 24 * 3600 * 1000), "picked duration")
                T.expectTrue(track.title.isNotEmpty() && track.title.length <= 300, "picked title")
            }
            store.lastTrack()?.let { track ->
                T.expectTrue(track.durationMs in 0..(30L * 24 * 3600 * 1000), "last duration")
            }
            T.expectTrue(store.favorites().all { it.isNotBlank() }, "favorites clean")
        }
        // Deeply nested JSON in prefs must not stack-overflow startup.
        val prefs = FakePrefs()
        prefs.raw["playlists"] = "[".repeat(20_000)
        prefs.raw["picked_tracks"] = "{\"a\":".repeat(20_000)
        prefs.raw["last_track"] = "[".repeat(20_000)
        prefs.raw["eq_db"] = "[".repeat(20_000)
        val store = Store(prefs)
        T.expectTrue(store.playlists().isEmpty(), "deep playlists rejected")
        T.expectTrue(store.pickedTracks().isEmpty(), "deep picked rejected")
        T.expectEq(null, store.lastTrack(), "deep last track rejected")
        T.expectTrue(store.eqDb.all { it == 0f }, "deep eq rejected")
    }

    T.test("fuzz: Store save/load round-trip is canonical") {
        val rng = Random(0x5eed_1010)
        val labels = listOf("", " ", "\u200C", "🎵 Song", "علاقه‌مندی‌ها", "x".repeat(200), "a\nb")
        val uris = listOf(
            "content://media/1", "content://media/2", "", " ", "bad\nuri",
            "content://media/3", "x".repeat(9_000),
            // Pass 17: non-content schemes must never persist.
            "https://example.com/song.mp3", "file:///sdcard/song.mp3",
        )
        repeat(300) {
            val prefs = FakePrefs()
            val store = Store(prefs)
            val playlists = (0 until rng.nextInt(5)).map {
                Playlist(
                    id = listOf("dup", "", " id ", "x".repeat(200))[rng.nextInt(4)],
                    name = labels[rng.nextInt(labels.size)],
                    trackUris = (0 until rng.nextInt(8))
                        .map { uris[rng.nextInt(uris.size)] }.toMutableList(),
                )
            }
            store.savePlaylists(playlists)
            val loaded = store.playlists()
            T.expectEq(loaded.map { it.id }.distinct().size, loaded.size, "saved ids unique")
            // Saving what was loaded is a fixed point.
            store.savePlaylists(loaded)
            T.expectEq(loaded, store.playlists(), "playlists fixed point")

            val tracks = (0 until rng.nextInt(8)).map {
                Track(
                    uri = uris[rng.nextInt(uris.size)],
                    title = labels[rng.nextInt(labels.size)],
                    artist = labels[rng.nextInt(labels.size)],
                    durationMs = listOf(-1L, 0L, 123_000L, Long.MAX_VALUE)[rng.nextInt(4)],
                    sizeBytes = rng.nextLong(),
                    dateAdded = rng.nextLong(),
                )
            }
            store.savePickedTracks(tracks)
            val picked = store.pickedTracks()
            store.savePickedTracks(picked)
            T.expectEq(picked, store.pickedTracks(), "picked fixed point")
            for (track in picked) {
                T.expectTrue(track.durationMs in 0..(30L * 24 * 3600 * 1000), "duration capped")
            }
            val favorites = (0 until rng.nextInt(8)).map { uris[rng.nextInt(uris.size)] }.toSet()
            store.saveFavorites(favorites)
            T.expectTrue(store.favorites().all { it in favorites }, "favorites subset")
            // Offline by construction: everything that persisted,
            // in any slot, is a local content:// URI.
            T.expectTrue(
                loaded.all { pl -> pl.trackUris.all { it.startsWith("content://") } } &&
                    picked.all { it.uri.startsWith("content://") } &&
                    store.favorites().all { it.startsWith("content://") },
                "only content:// persists",
            )
            store.eqDb = FloatArray(rng.nextInt(9)) { Float.fromBits(rng.nextInt()) }
            T.expectTrue(store.eqDb.all { it.isFinite() && it in -12f..12f }, "eq canonical")
        }
        // Collection caps: a corrupt/huge prefs value cannot produce
        // an unbounded in-memory library (desktop parity bounds).
        val prefs = FakePrefs()
        val store = Store(prefs)
        store.savePlaylists((0 until 6_000).map { Playlist(id = "p$it", name = "P$it") })
        T.expectTrue(store.playlists().size <= 5_000, "playlist count cap")
    }
}

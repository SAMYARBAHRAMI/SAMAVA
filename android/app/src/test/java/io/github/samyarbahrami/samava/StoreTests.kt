package io.github.samyarbahrami.samava

fun storeTests() {
    T.test("store: defaults on empty prefs") {
        val store = Store(FakePrefs())
        T.expectEq("en", store.language)
        T.expectEq("title", store.sortMode)
        T.expectFalse(store.shuffle, "shuffle")
        T.expectFalse(store.repeat, "repeat")
        T.expectFalse(store.autoEq, "autoEq")
        T.expectEq("balanced", store.autoStrength)
        T.expectFloatArrayEq(FloatArray(5), store.eqDb, "eq")
        T.expectFloatEq(0f, store.bassDb)
        T.expectFloatEq(100f, store.widthPercent)
        T.expectFloatEq(0f, store.reverbPercent)
        T.expectFalse(store.askedPermission, "askedPermission")
        T.expectFalse(store.askedNotificationPermission, "askedNotificationPermission")
        T.expectEq(null, store.openPlaylistId)
        T.expectEq(null, store.lastTrack())
        T.expectEq(0, store.lastPositionMs)
        T.expectTrue(store.favorites().isEmpty(), "favorites")
        T.expectTrue(store.pickedTracks().isEmpty(), "picked")
        T.expectTrue(store.playlists().isEmpty(), "playlists")
    }

    T.test("store: scalar round-trips and clamping") {
        val prefs = FakePrefs()
        val store = Store(prefs)
        store.language = "fa"; store.sortMode = "artist"
        store.shuffle = true; store.repeat = true; store.autoEq = true
        store.autoStrength = "strong"
        store.bassDb = 99f; store.widthPercent = 50f; store.reverbPercent = 999f
        T.expectEq("fa", Store(prefs).language)
        T.expectEq("artist", Store(prefs).sortMode)
        T.expectTrue(Store(prefs).shuffle && Store(prefs).repeat && Store(prefs).autoEq, "bools")
        T.expectEq("strong", Store(prefs).autoStrength)
        T.expectFloatEq(12f, store.bassDb, "bass clamped")
        T.expectFloatEq(100f, store.widthPercent, "width floor")
        T.expectFloatEq(60f, store.reverbPercent, "reverb clamped")
        store.bassDb = Float.NaN
        T.expectFloatEq(0f, store.bassDb, "NaN bass rejected")
        store.widthPercent = Float.POSITIVE_INFINITY
        T.expectFloatEq(100f, store.widthPercent, "infinite width rejected to natural")
        store.autoStrength = "loud"
        T.expectEq("balanced", store.autoStrength, "invalid strength write")
        store.openPlaylistId = "p1"
        T.expectEq("p1", store.openPlaylistId)
        store.openPlaylistId = null
        T.expectEq(null, store.openPlaylistId)
        store.askedPermission = true
        store.askedNotificationPermission = true
        store.pickedAlbumBackfilled = true
        T.expectTrue(store.askedPermission && store.pickedAlbumBackfilled, "flags")
        T.expectTrue(
            Store(prefs).askedNotificationPermission,
            "notification-permission asked flag persists",
        )
    }

    T.test("store: wrong-typed stored values never crash") {
        val prefs = FakePrefs()
        prefs.raw["language"] = 42
        prefs.raw["shuffle"] = "yes"
        prefs.raw["bass_db"] = "loud"
        prefs.raw["auto_strength"] = "deafening"
        prefs.raw["favorites"] = "not-a-set"
        prefs.raw["last_position_ms"] = -50
        prefs.raw["open_playlist"] = "x".repeat(500)
        val store = Store(prefs)
        T.expectEq("en", store.language)
        T.expectFalse(store.shuffle, "shuffle fallback")
        T.expectFloatEq(0f, store.bassDb)
        T.expectEq("balanced", store.autoStrength)
        T.expectTrue(store.favorites().isEmpty(), "favorites fallback")
        T.expectEq(0, store.lastPositionMs, "negative position clamped")
        T.expectEq(null, store.openPlaylistId, "overlong id rejected")
    }

    T.test("store: eqDb round-trip, salvage, canonical write") {
        val prefs = FakePrefs()
        val store = Store(prefs)
        store.eqDb = floatArrayOf(1f, -2f, 3.5f, 0f, 12f)
        T.expectFloatArrayEq(
            floatArrayOf(1f, -2f, 3.5f, 0f, 12f), Store(prefs).eqDb, "round-trip",
        )
        store.eqDb = floatArrayOf(99f, Float.NaN)
        T.expectFloatArrayEq(
            floatArrayOf(12f, 0f, 0f, 0f, 0f), store.eqDb, "clamped/padded/NaN",
        )
        prefs.raw["eq_db"] = "not json"
        T.expectFloatArrayEq(FloatArray(5), store.eqDb, "corrupt")
        prefs.raw["eq_db"] = "[1,2]"
        T.expectFloatArrayEq(floatArrayOf(1f, 2f, 0f, 0f, 0f), store.eqDb, "short")
        prefs.raw["eq_db"] = "[1,2,3,4,5,6,7]"
        T.expectFloatArrayEq(floatArrayOf(1f, 2f, 3f, 4f, 5f), store.eqDb, "long")
        prefs.raw["eq_db"] = "[99,-99,\"2.5\",null,true]"
        T.expectFloatArrayEq(
            floatArrayOf(12f, -12f, 2.5f, 0f, 0f), store.eqDb, "coerce/clamp/null",
        )
        prefs.raw["eq_db"] = "{\"a\":1}"
        T.expectFloatArrayEq(FloatArray(5), store.eqDb, "object not array")
    }

    T.test("store: eqDb cache never serves another curve (pass 19)") {
        // Two Store instances share the prefs (activity + service).
        // Alternating writes must each read back exactly, and
        // mutating a returned array must not poison the cache:
        // the raw/parsed pair is published atomically and callers
        // only ever receive copies.
        val prefs = FakePrefs()
        val a = Store(prefs)
        val b = Store(prefs)
        val curveA = floatArrayOf(1f, 2f, 3f, 4f, 5f)
        val curveB = floatArrayOf(-5f, -4f, -3f, -2f, -1f)
        repeat(20) {
            a.eqDb = curveA
            T.expectFloatArrayEq(curveA, a.eqDb, "a reads its curve")
            T.expectFloatArrayEq(curveA, b.eqDb, "b sees a's write")
            b.eqDb = curveB
            T.expectFloatArrayEq(curveB, b.eqDb, "b reads its curve")
            T.expectFloatArrayEq(curveB, a.eqDb, "a sees b's write")
        }
        val leaked = a.eqDb
        leaked[0] = 99f
        T.expectFloatArrayEq(curveB, a.eqDb, "returned array is a copy")
    }

    T.test("store: favorites round-trip and URI filtering") {
        val prefs = FakePrefs()
        val store = Store(prefs)
        store.saveFavorites(setOf("content://1", "content://2", "", "  ", "bad\nuri"))
        T.expectEq(setOf("content://1", "content://2"), store.favorites())
        // Mutating the returned set or the saved input must not leak.
        val returned = store.favorites()
        returned.add("content://evil")
        T.expectEq(setOf("content://1", "content://2"), store.favorites(), "copy out")
        val input = mutableSetOf("content://3")
        store.saveFavorites(input)
        input.add("content://evil")
        T.expectEq(setOf("content://3"), store.favorites(), "copy in")
        // Corrupt stored set entries are filtered on read too.
        prefs.raw["favorites"] = setOf("content://ok", "", "bad\turi", "x".repeat(9000))
        T.expectEq(setOf("content://ok"), store.favorites(), "read filtering")
    }

    T.test("store: picked tracks round-trip and salvage") {
        val prefs = FakePrefs()
        val store = Store(prefs)
        val tracks = listOf(
            Track("content://1", "One", "A", "Alb", 1000, 2000, 3000, "Album Artist", "Jazz"),
            Track("content://2", "دو", "", "", 0, 0, 0),
        )
        store.savePickedTracks(tracks)
        T.expectEq(tracks, Store(prefs).pickedTracks(), "round-trip")
        // One corrupt entry must not discard the rest.
        prefs.raw["picked_tracks"] =
            """[{"uri":"content://1","title":"One"},42,{"title":"no uri"},""" +
                """{"uri":"content://1","title":"Dupe"},{"uri":"bad\nuri","title":"X"},""" +
                """{"uri":"content://2","title":"  ","duration":-5,"size":-1}]"""
        val salvaged = store.pickedTracks()
        T.expectEq(2, salvaged.size, "salvaged count")
        T.expectEq("One", salvaged[0].title)
        T.expectEq("Unknown", salvaged[1].title, "blank title fallback")
        T.expectEq(0L, salvaged[1].durationMs, "negative duration clamped")
        T.expectEq(0L, salvaged[1].sizeBytes, "negative size clamped")
        prefs.raw["picked_tracks"] = "garbage"
        T.expectTrue(store.pickedTracks().isEmpty(), "corrupt whole")
        // Save canonicalizes duplicates and unusable URIs.
        store.savePickedTracks(
            listOf(
                Track("content://1", "One", ""),
                Track("content://1", "Dupe", ""),
                Track("bad\nuri", "X", ""),
            ),
        )
        T.expectEq(1, store.pickedTracks().size, "canonical save")
    }

    T.test("store: playlists round-trip, salvage, unique ids") {
        val prefs = FakePrefs()
        val store = Store(prefs)
        val playlists = mutableListOf(
            Playlist(id = "p1", name = "Road", trackUris = mutableListOf("content://a", "content://b")),
            Playlist(id = "p2", name = "لیست", trackUris = mutableListOf()),
        )
        store.savePlaylists(playlists)
        val loaded = Store(prefs).playlists()
        T.expectEq(2, loaded.size)
        T.expectEq("Road", loaded[0].name)
        T.expectEq(listOf("content://a", "content://b"), loaded[0].trackUris)
        T.expectEq("لیست", loaded[1].name)
        // Corrupt entries salvage; duplicate ids become unique;
        // blank names and duplicate/control URIs are cleaned.
        prefs.raw["playlists"] =
            """[{"id":"p1","name":"One","tracks":["content://a","content://a","bad\nuri","content://b"]},""" +
                """{"id":"p1","name":"  ","tracks":[]},""" +
                """{"name":"No Id","tracks":["content://c"]},""" +
                """"junk",{"id":"p2","name":"\u200c","tracks":null}]"""
        val salvaged = store.playlists()
        T.expectEq(4, salvaged.size, "salvaged count")
        T.expectEq(listOf("content://a", "content://b"), salvaged[0].trackUris, "uri dedupe/filter")
        T.expectEq("Playlist", salvaged[1].name, "blank name fallback")
        T.expectTrue(salvaged[0].id != salvaged[1].id, "duplicate ids made unique")
        T.expectTrue(salvaged[2].id.isNotBlank(), "missing id generated")
        T.expectEq("Playlist", salvaged[3].name, "zero-width name fallback")
        T.expectTrue(salvaged[3].trackUris.isEmpty(), "null tracks")
        T.expectEq(
            salvaged.size, salvaged.map { it.id }.toSet().size, "all ids unique",
        )
        prefs.raw["playlists"] = "garbage"
        T.expectTrue(store.playlists().isEmpty(), "corrupt whole")
        // Save canonicalizes.
        store.savePlaylists(
            mutableListOf(
                Playlist(
                    id = "p9", name = "x".repeat(200),
                    trackUris = mutableListOf("content://a", "content://a", "bad\nuri"),
                ),
            ),
        )
        val canonical = store.playlists()
        T.expectEq(80, canonical[0].name.length, "name capped on save")
        T.expectEq(listOf("content://a"), canonical[0].trackUris, "uris canonical on save")
    }

    T.test("store: last track and position") {
        val prefs = FakePrefs()
        val store = Store(prefs)
        val track = Track("content://1", "One", "A", "Alb", 5000, 10, 20)
        store.saveLastTrack(track, 1234)
        T.expectEq(track, Store(prefs).lastTrack(), "round-trip")
        T.expectEq(1234, store.lastPositionMs)
        store.saveLastPosition(-10)
        T.expectEq(0, store.lastPositionMs, "negative clamped")
        prefs.raw["last_track"] = "garbage"
        T.expectEq(null, store.lastTrack(), "corrupt")
        prefs.raw["last_track"] = """{"uri":"","title":"X"}"""
        T.expectEq(null, store.lastTrack(), "blank uri")
        store.saveLastTrack(Track("bad\nuri", "X", ""), 0)
        T.expectEq(null, store.lastTrack(), "unusable uri not restored")
    }

    T.test("store: last position is bounded on save and load") {
        val prefs = FakePrefs()
        val store = Store(prefs)
        store.saveLastPosition(Int.MAX_VALUE)
        T.expectEq(
            TransitionLogic.MAX_SEEK_MS, store.lastPositionMs,
            "absurd saved position capped",
        )
        prefs.raw["last_position_ms"] = Int.MAX_VALUE
        T.expectEq(
            TransitionLogic.MAX_SEEK_MS, store.lastPositionMs,
            "corrupt stored position capped on load",
        )
        store.saveLastTrack(Track("content://1", "One", "A"), Int.MAX_VALUE)
        T.expectEq(
            TransitionLogic.MAX_SEEK_MS, store.lastPositionMs,
            "saveLastTrack position capped",
        )
    }

    T.test("store: only content:// URIs persist (offline by construction)") {
        // Pass 17: a corrupt/hand-edited prefs value must never make
        // the player open a remote stream or a raw file path. Every
        // persisted URI slot (favorites, playlists, picked, last
        // track) rejects non-content schemes on read and on write.
        val prefs = FakePrefs()
        val store = Store(prefs)
        val hostile = listOf(
            "https://example.com/song.mp3", "http://example.com/song.mp3",
            "file:///sdcard/Music/song.mp3", "/sdcard/Music/song.mp3",
            "android.resource://io.github.samyarbahrami.samava/1",
            "content:/missing-a-slash", "content://", "javascript:alert(1)",
        )
        store.saveFavorites((hostile + "content://media/1").toSet())
        T.expectEq(setOf("content://media/1"), store.favorites(), "favorites write")
        prefs.raw["favorites"] = (hostile + "content://media/2").toSet()
        T.expectEq(setOf("content://media/2"), store.favorites(), "favorites read")
        store.savePlaylists(
            mutableListOf(
                Playlist(
                    id = "p1", name = "Road",
                    trackUris = (hostile + "content://media/3").toMutableList(),
                ),
            ),
        )
        T.expectEq(
            listOf("content://media/3"), store.playlists()[0].trackUris,
            "playlist write",
        )
        store.savePickedTracks(
            hostile.map { Track(it, "X", "") } + Track("content://media/4", "Ok", ""),
        )
        T.expectEq(
            listOf("content://media/4"), store.pickedTracks().map { it.uri },
            "picked write",
        )
        for (uri in hostile) {
            store.saveLastTrack(Track(uri, "X", ""), 0)
            T.expectEq(null, store.lastTrack(), "last track rejects $uri")
        }
        // Scheme case is not significant; pass 20 canonicalises it
        // to lowercase so it dedupes/matches the library row.
        store.saveFavorites(setOf("CONTENT://media/5"))
        T.expectEq(setOf("content://media/5"), store.favorites(), "scheme case")
    }

    T.test("pass20: persisted URI authority/whitespace/scheme rules") {
        val store = Store(FakePrefs())
        store.saveFavorites(
            setOf(
                "CONTENT://media/1",
                "content:///no-authority",
                "content://?query",
                "content://a@b/2",
                "content://media/has space",
                "content://media/3",
            ),
        )
        T.expectEq(
            setOf("content://media/1", "content://media/3"),
            store.favorites(),
            "scheme canonicalised, malformed dropped",
        )
    }

    T.test("pass21: persisted future date-added is clamped") {
        val store = Store(FakePrefs())
        val farFuture = System.currentTimeMillis() / 1000 + 999_999_999L
        store.savePickedTracks(
            listOf(Track("content://media/9", "Future", "A", dateAdded = farFuture)),
        )
        val picked = store.pickedTracks().single()
        val nowAfter = System.currentTimeMillis() / 1000
        T.expectTrue(
            picked.dateAdded in 1..(nowAfter + 86_400L),
            "picked future date clamped: ${picked.dateAdded}",
        )
        store.saveLastTrack(
            Track("content://media/9", "Future", "A", dateAdded = farFuture), 0,
        )
        val last = store.lastTrack()
        T.expectTrue(
            last != null && last.dateAdded in 1..(nowAfter + 86_400L),
            "last-track future date clamped: ${last?.dateAdded}",
        )
        // A normal past date round-trips untouched.
        store.savePickedTracks(
            listOf(Track("content://media/9", "Past", "A", dateAdded = 1_700_000_000L)),
        )
        T.expectEq(1_700_000_000L, store.pickedTracks().single().dateAdded, "past kept")
    }

    T.test("pass23: comment closers cannot offset JSON depth guard") {
        // org.json skips /* */ comments: closers inside one must
        // not drive the depth counter negative and wave through
        // the deeply nested value after it (recursive parser
        // stack-overflow on startup).
        val prefs = FakePrefs()
        prefs.raw["playlists"] =
            "[/*" + "]".repeat(5_000) + "*/" +
                "[".repeat(5_000) + "]".repeat(5_000) + "]"
        T.expectTrue(Store(prefs).playlists().isEmpty(), "comment-offset deep JSON rejected")
    }

    T.test("pass24: quote in comment/single-quoted string cannot hide JSON depth") {
        // org.json skips //, /* */ and # comments and accepts
        // single-quoted strings. A double quote inside any of
        // those used to flip the depth guard into "in string",
        // hiding the deep nesting after it from the guard while
        // the recursive parser still walked it (stack overflow
        // on startup). Every form must be rejected whole.
        val deep = "[".repeat(5_000) + "]".repeat(5_000)
        for (raw in listOf(
            "[/*\"*/$deep]",
            "[//\"\n$deep]",
            "[#\"\n$deep]",
            "['\"',$deep]",
            "[\"'\",$deep]",
        )) {
            val prefs = FakePrefs()
            prefs.raw["playlists"] = raw
            T.expectTrue(
                Store(prefs).playlists().isEmpty(),
                "deep JSON rejected: ${raw.take(12)}",
            )
        }
        // Brackets and apostrophes inside a real double-quoted
        // string are not nesting: a legitimate playlist whose
        // name contains them still loads.
        val prefs = FakePrefs()
        prefs.raw["playlists"] =
            "[{\"id\":\"1\",\"name\":\"don't [[[[ \\\"x\\\"]]\",\"tracks\":[]}]"
        val loaded = Store(prefs).playlists()
        T.expectEq(1, loaded.size, "brackets in string load")
        T.expectEq("don't [[[[ \"x\"]]", loaded.single().name, "name intact")
    }

    T.test("pass22: persisted URI with bidi override is rejected") {
        val store = Store(FakePrefs())
        store.saveFavorites(setOf("content://media/\u202E1", "content://media/2"))
        T.expectEq(setOf("content://media/2"), store.favorites(), "bidi URI dropped")
    }

}

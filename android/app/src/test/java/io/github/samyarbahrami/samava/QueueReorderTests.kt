package io.github.samyarbahrami.samava

/** Playlist reorder, queue (up-next) view logic, widget state. */
fun queueReorderTests() {
    // ------------------------------------------------------ moved
    T.test("moved swaps neighbours and preserves the rest") {
        T.expectEq(listOf("b", "a", "c"), LibraryLogic.moved(listOf("a", "b", "c"), 0, 1))
        T.expectEq(listOf("a", "c", "b"), LibraryLogic.moved(listOf("a", "b", "c"), 2, -1))
        T.expectEq(listOf("b", "c", "a"), LibraryLogic.moved(listOf("a", "b", "c"), 0, 2))
    }
    T.test("moved rejects edges and invalid input") {
        val list = listOf("a", "b")
        T.expectEq(null, LibraryLogic.moved(list, 0, -1), "already first")
        T.expectEq(null, LibraryLogic.moved(list, 1, 1), "already last")
        T.expectEq(null, LibraryLogic.moved(list, 5, -1), "from out of range")
        T.expectEq(null, LibraryLogic.moved(list, 0, 0), "zero delta")
        T.expectEq(null, LibraryLogic.moved(emptyList<String>(), 0, 1), "empty")
        T.expectEq(listOf("a", "b"), list, "input not mutated")
    }

    // ------------------------------------------- reorderPlaylistUris
    T.test("playlist track move swaps displayed neighbours") {
        val uris = listOf("a", "b", "c")
        T.expectEq(listOf("b", "a", "c"), LibraryLogic.reorderPlaylistUris(uris, uris, 0, 1))
        T.expectEq(listOf("a", "c", "b"), LibraryLogic.reorderPlaylistUris(uris, uris, 2, -1))
    }
    T.test("unavailable tracks keep their slot during reorder") {
        // "gone" is in the playlist but hidden from the UI; moving
        // the visible rows around it must not drop or relocate it.
        val uris = listOf("a", "gone", "b", "c")
        val displayed = listOf("a", "b", "c")
        T.expectEq(
            listOf("b", "gone", "a", "c"),
            LibraryLogic.reorderPlaylistUris(uris, displayed, 1, -1),
        )
        T.expectEq(
            listOf("a", "gone", "c", "b"),
            LibraryLogic.reorderPlaylistUris(uris, displayed, 1, 1),
        )
    }
    T.test("reorder is occurrence-aware for duplicated tracks") {
        val uris = listOf("a", "x", "a", "b")
        T.expectEq(
            listOf("a", "x", "b", "a"),
            LibraryLogic.reorderPlaylistUris(uris, uris, 2, 1),
            "second copy moves, first stays",
        )
    }
    T.test("reorder rejects edges and stale displayed lists") {
        val uris = listOf("a", "b")
        T.expectEq(null, LibraryLogic.reorderPlaylistUris(uris, uris, 0, -1))
        T.expectEq(null, LibraryLogic.reorderPlaylistUris(uris, uris, 1, 1))
        T.expectEq(null, LibraryLogic.reorderPlaylistUris(uris, uris, 0, 0))
        T.expectEq(
            null,
            LibraryLogic.reorderPlaylistUris(uris, listOf("a", "zzz"), 0, 1),
            "displayed not a subsequence",
        )
        T.expectEq(
            null,
            LibraryLogic.reorderPlaylistUris(uris, listOf("b", "a"), 0, 1),
            "displayed order differs from playlist order",
        )
    }

    // ------------------------------------------------- queueUpNext
    T.test("queue view rotates so current is first, then up next") {
        val rows = LibraryLogic.queueUpNext(listOf(0, 1, 2, 3), orderPos = 2, queueSize = 4)
        T.expectEq(listOf(2, 3, 0, 1), rows.map { it.queueIndex })
        T.expectEq(listOf(0, 1, 2, 3), rows.map { it.offset })
        T.expectEq(listOf(2, 3, 0, 1), rows.map { it.orderPos })
    }
    T.test("queue view follows shuffle order, not queue order") {
        // Play order 2,0,3,1 with 0 currently playing (orderPos 1):
        // up next is 3, then 1, then wrap to 2.
        val rows = LibraryLogic.queueUpNext(listOf(2, 0, 3, 1), orderPos = 1, queueSize = 4)
        T.expectEq(listOf(0, 3, 1, 2), rows.map { it.queueIndex })
        T.expectEq(listOf(1, 2, 3, 0), rows.map { it.orderPos }, "jump targets")
    }
    T.test("queue view single track and empty queue") {
        val rows = LibraryLogic.queueUpNext(listOf(0), orderPos = 0, queueSize = 1)
        T.expectEq(1, rows.size)
        T.expectEq(0, rows[0].offset)
        T.expectTrue(
            LibraryLogic.queueUpNext(emptyList(), -1, 0).isEmpty(), "empty queue",
        )
        T.expectTrue(
            LibraryLogic.queueUpNext(listOf(0), 0, 0).isEmpty(), "zero queue size",
        )
    }
    T.test("queue view tolerates corrupt play order") {
        val rows = LibraryLogic.queueUpNext(
            listOf(1, 1, 99, -1, 0), orderPos = 4, queueSize = 2,
        )
        T.expectEq(listOf(0, 1), rows.map { it.queueIndex }, "dupes/invalid dropped")
        val badPos = LibraryLogic.queueUpNext(listOf(0, 1), orderPos = 7, queueSize = 2)
        T.expectEq(listOf(0, 1), badPos.map { it.queueIndex }, "bad orderPos starts at head")
        // orderPos on a dropped duplicate entry: rotate to that
        // entry's track (the one playing), not to the head.
        val dupPos = LibraryLogic.queueUpNext(listOf(0, 1, 1), orderPos = 2, queueSize = 2)
        T.expectEq(listOf(1, 0), dupPos.map { it.queueIndex }, "dup orderPos rotates to its track")
        T.expectEq(0, dupPos[0].offset, "playing track is first")
    }

    // ---------------------------------------------- widget state
    T.test("widget playing flag persists and tolerates corruption") {
        val prefs = FakePrefs()
        val store = Store(prefs)
        T.expectFalse(store.widgetPlaying, "default paused")
        store.widgetPlaying = true
        T.expectTrue(Store(prefs).widgetPlaying, "round-trips")
        prefs.raw["widget_playing"] = "yes"
        T.expectFalse(Store(prefs).widgetPlaying, "wrong type falls back")
        // Waiting flag likewise: a widget re-render that does not go
        // through the live service (placed/resized, language toggle)
        // must keep the "waiting for audio" line, not clear it.
        T.expectFalse(store.widgetWaiting, "default not waiting")
        store.widgetWaiting = true
        T.expectTrue(Store(prefs).widgetWaiting, "waiting round-trips")
        prefs.raw["widget_waiting"] = "yes"
        T.expectFalse(Store(prefs).widgetWaiting, "waiting wrong type falls back")
    }
    T.test("new EN/FA strings are present and distinct") {
        val en = Strings(fa = false)
        val fa = Strings(fa = true)
        listOf(
            en.queue to fa.queue, en.upNext to fa.upNext,
            en.queueEmpty to fa.queueEmpty, en.moveUp to fa.moveUp,
            en.moveDown to fa.moveDown, en.reorderHint to fa.reorderHint,
            en.tracksUnavailable to fa.tracksUnavailable,
        ).forEach { (e, f) ->
            T.expectTrue(e.isNotBlank() && f.isNotBlank(), "non-blank: $e")
            T.expectTrue(e != f, "localized: $e")
        }
    }
}

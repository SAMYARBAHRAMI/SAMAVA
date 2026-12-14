package io.github.samyarbahrami.samava

fun m3uTests() {
    val library = listOf(
        Track("content://media/1", "Blue Sky", "Aria", durationMs = 200_000),
        Track("content://media/2", "Blue Sky", "Boris", durationMs = 180_000),
        Track("content://media/3", "Café del Mar", "Energy", durationMs = 0),
        Track("content://media/4", "آهنگ یک", "خواننده", durationMs = 123_456),
        Track("content://media/5", "Same", "Twin", durationMs = 100_000),
        Track("content://media/6", "Same", "Twin", durationMs = 100_500),
    )
    val byUri = library.associateBy { it.uri }
    fun import(text: String) = LibraryLogic.importM3uUris(text, library, byUri)

    T.test("m3u: export format, rounding, unknown duration") {
        val text = LibraryLogic.m3uExportText(
            listOf("content://media/1", "content://media/3", "content://gone"),
            byUri,
        )
        T.expectEq(
            "\uFEFF#EXTM3U\n" +
                "#EXTINF:200,Aria - Blue Sky\ncontent://media/1\n" +
                "#EXTINF:-1,Energy - Café del Mar\ncontent://media/3\n" +
                "content://gone\n",
            text,
        )
        val rounding = mapOf(
            "a" to Track("a", "A", "", durationMs = 1_499),
            "b" to Track("b", "B", "", durationMs = 1_500),
        )
        val rounded = LibraryLogic.m3uExportText(listOf("a", "b"), rounding)
        T.expectTrue("#EXTINF:1,A\n" in rounded, "1499ms rounds to 1, no dangling dash")
        T.expectTrue("#EXTINF:2,B\n" in rounded, "1500ms rounds to 2")
        T.expectEq("\uFEFF#EXTM3U\n", LibraryLogic.m3uExportText(emptyList(), byUri), "empty, BOM header")
    }

    T.test("m3u: export sanitizes newlines in tags and URIs") {
        val evil = mapOf("u" to Track("u", "Title\n#EXTINF:1,Fake", "Art\r\nist"))
        val text = LibraryLogic.m3uExportText(listOf("u", "x\ny"), evil)
        T.expectEq(
            "\uFEFF#EXTM3U\n#EXTINF:-1,Art ist - Title #EXTINF:1,Fake\nu\nx y\n",
            text,
        )
        T.expectEq("a b", LibraryLogic.sanitizeM3uField("  a\r\n\r\nb  "))
    }

    T.test("m3u: export -> import round-trip by URI") {
        val uris = listOf("content://media/4", "content://media/1", "content://media/3")
        val text = LibraryLogic.m3uExportText(uris, byUri)
        T.expectEq(uris, import(text), "round-trip preserves order")
        // A re-export through another player may percent-encode or
        // quote the URI line; it must still match exactly, not fall
        // through to a same-title heuristic match.
        T.expectEq(
            listOf("content://media/2"),
            import("content%3A%2F%2Fmedia%2F2\n"),
            "percent-encoded URI line",
        )
        T.expectEq(
            listOf("content://media/2"),
            import("\"content://media/2\"\n"),
            "quoted URI line",
        )
    }

    T.test("m3u: import by EXTINF artist-title and title") {
        T.expectEq(
            listOf("content://media/2"),
            import("#EXTM3U\n#EXTINF:180,Boris - Blue Sky\n/music/whatever.mp3\n"),
            "artist disambiguates duplicate titles",
        )
        T.expectEq(
            listOf("content://media/3"),
            import("#EXTINF:-1,Cafe del Mar\nx.mp3\n"),
            "accent-folded title",
        )
        T.expectEq(
            listOf("content://media/4"),
            import("#EXTINF:123,خواننده - اهنگ يك\nx.mp3\n"),
            "Arabic-typed label",
        )
        T.expectEq(
            listOf("content://media/1"),
            import("#EXTINF:-1 tvg-id=\"x\",Aria - Blue Sky\nx.mp3\n"),
            "EXTINF attributes tolerated",
        )
    }

    T.test("m3u: import duplicate titles by duration, both twins kept") {
        // Same title+artist, EXTINF duration picks the nearer one.
        T.expectEq(
            listOf("content://media/2", "content://media/1"),
            import(
                "#EXTINF:181,Blue Sky\na.mp3\n#EXTINF:199,Blue Sky\nb.mp3\n",
            ),
            "duration disambiguation",
        )
        // Two entries for two same-title/same-duration recordings:
        // the second must import the other twin, not be dropped.
        T.expectEq(
            listOf("content://media/5", "content://media/6"),
            import("#EXTINF:100,Twin - Same\na.mp3\n#EXTINF:100,Twin - Same\nb.mp3\n"),
            "both twins",
        )
        // The exact same entry twice de-duplicates to one.
        T.expectEq(
            listOf("content://media/1"),
            import("content://media/1\ncontent://media/1\n"),
            "dedupe",
        )
    }

    T.test("m3u: import plain paths without EXTINF") {
        T.expectEq(
            listOf("content://media/1"),
            import("/music/Aria - Blue Sky.mp3\n"),
            "artist - title filename",
        )
        T.expectEq(
            listOf("content://media/3"),
            import("C:\\Music\\Café del Mar.flac\n"),
            "windows path, title filename",
        )
        T.expectEq(
            listOf("content://media/1"),
            import("file:///music/Aria%20-%20Blue%20Sky.mp3\n"),
            "percent-encoded stem",
        )
        T.expectEq(
            listOf("content://media/4"),
            import("/music/آهنگ یک.mp3\n"),
            "Persian filename",
        )
        T.expectEq(emptyList(), import("/music/Unknown Song.mp3\n"), "no match skipped")
        T.expectEq(emptyList(), import("https://example.com/song.mp3\n"), "remote skipped")
    }

    T.test("m3u: import ignores comments, blanks, junk; CRLF and BOM") {
        val text = "\uFEFF#EXTM3U\r\n\r\n# a comment\r\n" +
            "#EXTINF:200,Aria - Blue Sky\r\n/music/x.mp3\r\n" +
            "#EXTGRP:whatever\r\nnot a song at all\r\n"
        T.expectEq(listOf("content://media/1"), import(text))
        T.expectEq(emptyList(), import(""), "empty file")
        T.expectEq(emptyList(), import("#EXTM3U\n"), "header only")
        // Extension-only line must not match a track whose normalized
        // title is empty.
        val oddLibrary = listOf(Track("odd", "\u0301", "Someone"))
        T.expectEq(
            emptyList(),
            LibraryLogic.importM3uUris(
                "/music/.mp3\n", oddLibrary, oddLibrary.associateBy { it.uri },
            ),
            "empty normalized title is not a match bucket",
        )
        // Over-long lines are skipped, following entries still import.
        val longLine = "x".repeat(9000) + ".mp3"
        T.expectEq(
            listOf("content://media/1"),
            import("$longLine\ncontent://media/1\n"),
            "line length cap",
        )
    }

    T.test("m3u: decode UTF-8/16/32 with and without BOM") {
        val sample = "#EXTM3U\nآهنگ یک\n"
        T.expectEq(sample, LibraryLogic.decodeM3uBytes(sample.toByteArray(Charsets.UTF_8)))
        T.expectEq(
            sample,
            LibraryLogic.decodeM3uBytes(
                byteArrayOf(0xEF.toByte(), 0xBB.toByte(), 0xBF.toByte()) +
                    sample.toByteArray(Charsets.UTF_8),
            ),
            "UTF-8 BOM stripped",
        )
        T.expectEq(
            sample,
            LibraryLogic.decodeM3uBytes(
                byteArrayOf(0xFF.toByte(), 0xFE.toByte()) +
                    sample.toByteArray(Charsets.UTF_16LE),
            ),
            "UTF-16LE BOM",
        )
        T.expectEq(
            sample,
            LibraryLogic.decodeM3uBytes(
                byteArrayOf(0xFE.toByte(), 0xFF.toByte()) +
                    sample.toByteArray(Charsets.UTF_16BE),
            ),
            "UTF-16BE BOM",
        )
        T.expectEq(
            sample,
            LibraryLogic.decodeM3uBytes(
                byteArrayOf(0xFF.toByte(), 0xFE.toByte(), 0, 0) +
                    sample.toByteArray(java.nio.charset.Charset.forName("UTF-32LE")),
            ),
            "UTF-32LE BOM",
        )
        T.expectEq("", LibraryLogic.decodeM3uBytes(ByteArray(0)), "empty")
        // Truncated UTF-16 (odd byte count) must not throw.
        LibraryLogic.decodeM3uBytes(byteArrayOf(0xFF.toByte(), 0xFE.toByte(), 0x41))
    }

    T.test("m3u: sanitizeExportName") {
        fun name(n: String) = LibraryLogic.sanitizeExportName(n, "Playlist")
        T.expectEq("Road Trip", name("Road Trip"))
        T.expectEq("a_b_c_d", name("a/b\\c:d"))
        T.expectEq("what_ _x_", name("what? \"x\""))
        T.expectEq("_CON", name("CON"), "reserved")
        T.expectEq("_con.txt", name("con.txt"), "reserved with extension")
        T.expectEq("_COM1", name("COM1"))
        T.expectEq("_lpt9", name("lpt9"), "reserved, case preserved")
        T.expectEq("COM0", name("COM0"), "COM0 is not reserved")
        T.expectEq("console", name("console"), "prefix is not reserved")
        T.expectEq("Playlist", name(""), "empty fallback")
        T.expectEq("Playlist", name("   "), "blank fallback")
        T.expectEq("Playlist", name("..."), "dots fallback")
        T.expectEq("Playlist", name("\u200C"), "zero-width fallback")
        T.expectEq("name", name("name..."), "trailing dots stripped")
        T.expectEq("a_b", name("a\u007Fb"), "DEL replaced")
        T.expectEq(80, name("x".repeat(200)).length, "cap 80")
        val emoji = name("x".repeat(79) + "\uD83C\uDFB5" + "tail")
        T.expectFalse(emoji.last().isHighSurrogate(), "surrogate-safe cap")
        T.expectEq("لیست من", name("لیست من"), "Persian name kept")
    }

    T.test("pass20: EXTINF title containing ' - ' matches as full label") {
        val lib = listOf(
            Track("content://media/10", "Love - Hate", "", durationMs = 100_000),
            Track("content://media/11", "Hate", "Love", durationMs = 100_000),
        )
        val text = "#EXTM3U\n#EXTINF:100,Love - Hate\n/music/x.mp3\n"
        // Artist-title pair wins when it exists...
        T.expectEq(
            listOf("content://media/11"),
            LibraryLogic.importM3uUris(text, lib, lib.associateBy { it.uri }),
            "pair preferred",
        )
        // ...and with no such pair, the full label is the title.
        val solo = listOf(lib[0])
        T.expectEq(
            listOf("content://media/10"),
            LibraryLogic.importM3uUris(text, solo, solo.associateBy { it.uri }),
            "full-label title",
        )
        T.expectEq(
            "bluesky",
            TextNorm.compact(LibraryLogic.percentDecode("Blue%00Sky")),
            "decoded NUL cannot block a match",
        )
    }

    T.test("pass24: lowercase #extinf and NUL entry lines") {
        // Some players write "#extinf:"; the label must still
        // drive the match (the stem here matches nothing).
        T.expectEq(
            listOf("content://media/2"),
            import("#extm3u\n#extinf:180,Boris - Blue Sky\n/music/whatever.mp3\n"),
            "lowercase extinf label",
        )
        // A corrupt NUL entry drops its EXTINF label instead of
        // attaching it to the next, unrelated track.
        T.expectEq(
            emptyList(),
            import(
                "#EXTINF:180,Boris - Blue Sky\n/music/bad\u0000name.mp3\n" +
                    "/music/whatever.mp3\n",
            ),
            "NUL entry clears pending label",
        )
    }
}

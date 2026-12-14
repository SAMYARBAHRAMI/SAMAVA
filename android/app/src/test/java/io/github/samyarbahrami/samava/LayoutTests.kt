package io.github.samyarbahrami.samava

/**
 * Main-screen layout decisions (LibraryLogic.mainLayout): the
 * header carries title + FA/EN + Donate + GitHub, and Playlists /
 * Sound Studio must stay visible on narrow screens, at large font
 * scales, and in RTL (same sizes, mirrored by start/end margins).
 */
fun layoutTests() {
    fun layout(w: Int, h: Int, f: Float) = LibraryLogic.mainLayout(w, h, f)

    T.test("layout: roomy phone keeps single-row header") {
        val l = layout(412, 915, 1f)
        T.expectFalse(l.compact, "not compact")
        T.expectFalse(l.narrow, "not narrow")
        T.expectFalse(l.headerTwoRows, "single row")
        T.expectEq(16, l.sidePadDp, "side pad")
        T.expectFloatEq(24f, l.titleSp, "title sp")
        T.expectEq(76, l.artDp, "art")
        T.expectFloatEq(17f, l.soundStudioTextSp, "sound studio sp")
    }

    T.test("layout: narrow tall phone is compact, one header row at 320dp") {
        val l = layout(320, 640, 1f)
        T.expectTrue(l.narrow, "narrow")
        T.expectTrue(l.compact, "narrow implies compact even when tall")
        T.expectFalse(l.headerTwoRows, "320dp at font 1.0 fits one row")
        T.expectEq(12, l.sidePadDp, "tighter side pad")
        T.expectEq(10, l.headerPillPadDp, "tighter pill pad")
        T.expectEq(104, l.headerDonateMaxDp, "donate capped")
        T.expectEq(6, l.tabPadDp, "tighter tab pad")
        T.expectFloatEq(13f, l.tabTextSp, "smaller tab text")
        T.expectFloatEq(15f, l.soundStudioTextSp, "smaller sound studio text")
        T.expectEq(20, l.soundStudioIconDp, "smaller sound studio icon")
    }

    T.test("layout: very narrow / fold-cover stacks header pills") {
        T.expectTrue(layout(280, 640, 1f).headerTwoRows, "280dp stacks")
        T.expectTrue(layout(299, 640, 1f).headerTwoRows, "299dp stacks")
        T.expectFalse(layout(300, 640, 1f).headerTwoRows, "300dp is the floor")
    }

    T.test("layout: large font stacks header by effective width") {
        T.expectTrue(layout(360, 800, 1.3f).headerTwoRows, "360/1.3 < 300 stacks")
        T.expectFalse(layout(412, 915, 1.3f).headerTwoRows, "412/1.3 >= 300 one row")
        T.expectTrue(layout(412, 915, 1.6f).headerTwoRows, "412/1.6 < 300 stacks")
        T.expectTrue(layout(360, 800, 2f).headerTwoRows, "font 2.0 stacks")
        val l = layout(360, 800, 2f)
        T.expectTrue(l.compact, "large font compact")
        T.expectFloatEq(18f, l.titleSp, "title steps down past 1.6 font")
        T.expectEq(44, l.artDp, "art steps down past 1.6 font")
    }

    T.test("layout: landscape short height compacts without stacking") {
        val l = layout(800, 360, 1f)
        T.expectTrue(l.compact, "short height compact")
        T.expectFalse(l.narrow, "wide")
        T.expectFalse(l.headerTwoRows, "wide header stays one row")
        T.expectEq(44, l.artDp, "small art keeps Sound Studio visible")
        T.expectEq(56, layout(800, 450, 1f).artDp, "compact art at 450dp height")
    }

    T.test("layout: tablet content column is capped") {
        T.expectEq(16, layout(640, 900, 1f).sidePadDp, "640dp pad")
        T.expectEq(96, layout(800, 1200, 1f).sidePadDp, "800dp pad caps column")
        T.expectFalse(layout(800, 1200, 1f).headerTwoRows, "tablet one row")
    }

    T.test("layout: unknown / invalid config keeps roomy defaults") {
        val l = layout(0, 0, 0f)
        T.expectFalse(l.compact, "unknown not compact")
        T.expectFalse(l.headerTwoRows, "unknown one row")
        T.expectEq(16, l.sidePadDp, "unknown pad")
        T.expectFalse(layout(412, 915, Float.NaN).headerTwoRows, "NaN font = 1.0")
        T.expectTrue(layout(320, 640, 99f).headerTwoRows, "font clamped, still stacks")
    }

    T.test("layout: narrow transport buttons keep 48dp touch width") {
        // Five weighted buttons inside side pads + card pads + gaps;
        // the smallest (non-play) button must stay >=48dp wide at
        // the 300dp floor and at a common 320dp narrow phone.
        for (w in listOf(300, 320, 359)) {
            val l = layout(w, 640, 1f)
            val avail = w - 2 * l.sidePadDp - 2 * l.nowCardPadDp -
                4 * l.transportGapDp
            val smallest = avail / (4f + l.transportPlayWeight)
            T.expectTrue(
                smallest >= 48f,
                "transport width at ${w}dp: $smallest",
            )
        }
        val roomy = layout(412, 915, 1f)
        T.expectEq(16, roomy.nowCardPadDp, "roomy card pad unchanged")
        T.expectEq(6, roomy.transportGapDp, "roomy gap unchanged")
        T.expectFloatEq(1.35f, roomy.transportPlayWeight, "roomy play weight")
    }

    T.test("layout: caps always leave room for title and GitHub") {
        // Single-row worst case at the 300dp effective floor: side
        // pads + lang cap + donate cap + GitHub 48 + margins must
        // leave a positive title slot at font 1.0.
        val l = layout(320, 640, 1f)
        val fixed = 2 * l.sidePadDp + l.headerLangMaxDp +
            l.headerDonateMaxDp + 48 + 8
        T.expectTrue(320 - fixed > 0, "title slot remains: ${320 - fixed}dp")
    }

    T.test("pass28: slider progress round-trips every step") {
        // Every value a Sound Studio slider itself produces must
        // reopen at the same thumb position (truncation put it
        // one step low); ranges are EQ/bass, width and reverb.
        for ((min, max) in listOf(-12f to 12f, 100f to 200f, 0f to 60f)) {
            for (progress in 0..1000) {
                val value = min + (max - min) * progress / 1000f
                T.expectEq(
                    progress,
                    LibraryLogic.sliderProgress(value, min, max),
                    "round-trip $min..$max at $progress",
                )
            }
        }
        T.expectEq(500, LibraryLogic.sliderProgress(0f, -12f, 12f), "centre")
        T.expectEq(0, LibraryLogic.sliderProgress(-99f, -12f, 12f), "clamp low")
        T.expectEq(1000, LibraryLogic.sliderProgress(99f, -12f, 12f), "clamp high")
        T.expectEq(0, LibraryLogic.sliderProgress(Float.NaN, -12f, 12f), "NaN")
        T.expectEq(0, LibraryLogic.sliderProgress(1f, 5f, 5f), "empty range")
    }

    T.test("pass28: sort control disabled only on playlist list") {
        T.expectTrue(LibraryLogic.sortControlEnabled("all", false), "all")
        T.expectTrue(LibraryLogic.sortControlEnabled("favorites", false), "favorites")
        T.expectTrue(
            LibraryLogic.sortControlEnabled("playlists", true),
            "open playlist sorts its songs",
        )
        T.expectFalse(
            LibraryLogic.sortControlEnabled("playlists", false),
            "playlist list itself is not sortable (incl. after delete)",
        )
    }
}

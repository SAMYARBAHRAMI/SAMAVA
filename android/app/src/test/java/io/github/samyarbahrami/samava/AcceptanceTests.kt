package io.github.samyarbahrami.samava

/**
 * Acceptance checks from samyar's standing spec (software delivery
 * verification): EN/FA completeness, removed features stay removed,
 * kept controls stay present. Device-level paths (tap-to-play, toast,
 * pause watchdog) live in MainActivity/PlaybackService and still need
 * his phone retest; these guard the pure-logic half.
 */
fun acceptanceTests() {
    T.test("every UI string has non-empty EN and FA") {
        val en = Strings(false)
        val fa = Strings(true)
        var checked = 0
        for (field in Strings::class.java.declaredFields) {
            if (field.type != String::class.java) continue
            field.isAccessible = true
            val enText = field.get(en) as String
            val faText = field.get(fa) as String
            T.expectTrue(enText.isNotBlank(), "EN blank: ${field.name}")
            T.expectTrue(faText.isNotBlank(), "FA blank: ${field.name}")
            checked++
        }
        T.expectTrue(checked >= 80, "expected >=80 strings, checked $checked")
    }

    T.test("unknown track and channel strings localize at display") {
        val en = Strings(false)
        val fa = Strings(true)
        T.expectEq("Unknown", en.displayTitle("Unknown"), "EN unknown")
        T.expectEq(fa.unknownTrack, fa.displayTitle("Unknown"), "FA unknown")
        T.expectTrue(fa.unknownTrack != "Unknown", "FA unknown localized")
        T.expectEq("Blue Sky", fa.displayTitle("Blue Sky"), "real title untouched")
        T.expectEq("Music playback", en.channelName, "EN channel name")
        T.expectTrue(fa.channelName != en.channelName, "FA channel localized")
        T.expectTrue(
            fa.channelDescription != en.channelDescription,
            "FA channel description localized",
        )
        T.expectTrue(fa.unavailable != en.unavailable, "FA unavailable localized")
    }

    T.test("removed features have no UI strings") {
        val en = Strings(false)
        val all = Strings::class.java.declaredFields
            .filter { it.type == String::class.java }
            .joinToString("\n") { f ->
                f.isAccessible = true
                f.get(en) as String
            }
        for (banned in listOf("Sleep Timer", "Recently Played", "Soundcore", "R50i", "Headphones", "Earbuds")) {
            T.expectFalse(all.contains(banned), "removed feature present: $banned")
        }
    }

    T.test("watchdog never overrides explicit/session/focus pauses") {
        // Genuine pauses (no stale-churn proof from the service)
        // are never overridden. The narrow stale exceptions —
        // focus loss moments after our own granted start with no
        // call active, first session pause moments after the tap —
        // are covered in TransitionTests.
        for (source in listOf(
            TransitionLogic.PauseSource.USER,
            TransitionLogic.PauseSource.SESSION,
            TransitionLogic.PauseSource.FOCUS_LOSS,
        )) {
            T.expectFalse(
                TransitionLogic.spuriousPauseResume(
                    msSinceStart = 500L, source = source,
                    userPaused = false, waitingForFocusGain = false,
                    headsetRoutePresent = true, resumesAlready = 0,
                ),
                "watchdog must not resume $source",
            )
        }
        T.expectTrue(
            TransitionLogic.spuriousPauseResume(
                msSinceStart = 500L,
                source = TransitionLogic.PauseSource.UNKNOWN,
                userPaused = false, waitingForFocusGain = false,
                headsetRoutePresent = true, resumesAlready = 0,
            ),
            "self-pause still recovers",
        )
        T.expectFalse(
            TransitionLogic.spuriousPauseResume(
                msSinceStart = 500L,
                source = TransitionLogic.PauseSource.NOISY,
                userPaused = false, waitingForFocusGain = false,
                headsetRoutePresent = false, resumesAlready = 0,
            ),
            "real unplug never restarts on speaker",
        )
    }

    T.test("kept controls and GitHub attribution present") {
        val en = Strings(false)
        T.expectTrue(en.playlists.isNotBlank(), "playlists label")
        T.expectTrue(en.favorites.isNotBlank(), "favorites label")
        T.expectTrue(en.githubTip.contains("SAMYARBAHRAMI"), "github tip")
        T.expectTrue(en.ownerCredit.contains("SAMYARBAHRAMI"), "owner credit")
    }

    T.test("no preset labels or emoji in UI strings; sound controls kept") {
        // Pass 7 ledger: no Flat/Soundcore/R50i/Earbuds/Headphones
        // preset row and no emoji controls, in either language.
        // "Flat" is checked as a whole string so ordinary prose
        // containing the word elsewhere cannot false-positive.
        for (str in listOf(Strings(false), Strings(true))) {
            for (field in Strings::class.java.declaredFields) {
                if (field.type != String::class.java) continue
                field.isAccessible = true
                val text = field.get(str) as String
                T.expectFalse(text.trim() == "Flat", "Flat preset label: ${field.name}")
                T.expectFalse(
                    text.codePoints().anyMatch { cp ->
                        cp in 0x1F000..0x1FAFF || cp in 0x2600..0x27BF
                    },
                    "emoji in UI string: ${field.name}",
                )
            }
        }
        val en = Strings(false)
        T.expectEq("Equalizer", en.equalizer, "EQ label")
        T.expectEq("Bass", en.bass, "bass label")
        T.expectEq("Width", en.width, "width label")
        T.expectEq("Reverb", en.reverb, "reverb label")
        T.expectEq("Auto EQ", en.autoEq, "auto EQ label")
        T.expectEq("Donate", en.donate, "donate label")
        T.expectEq("Previous", en.previous, "previous label")
        T.expectEq("Next", en.next, "next label")
    }

    T.test("automatic spatial width is gated by Auto EQ") {
        // Spatial widening rides the Auto EQ width offset: with
        // Auto EQ off, every strength adds exactly nothing, so the
        // effective width is the manual slider alone.
        for (strength in listOf("gentle", "balanced", "strong", "unknown")) {
            val off = FxMath.autoOffsets(autoEq = false, strength = strength)
            T.expectFloatEq(0f, off.widthPercent, "spatial width off ($strength)")
            T.expectFloatEq(
                100f,
                FxMath.effectiveWidthPercent(100f, autoEq = false, strength = strength),
                "manual-only width off ($strength)",
            )
            val on = FxMath.autoOffsets(autoEq = true, strength = strength)
            T.expectTrue(on.widthPercent > 0f, "spatial width on ($strength)")
        }
    }
}

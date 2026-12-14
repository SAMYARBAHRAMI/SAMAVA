package io.github.samyarbahrami.samava

/**
 * Pass 11 lifecycle decisions (LifecycleLogic): low-memory trim,
 * permission revocation racing a scan, storage mount/unmount,
 * wall-clock changes, rotation dialog restore, font-scale dialog
 * sizing. The Android wiring (onTrimMemory, receivers, monotonic
 * clock) only executes these decisions.
 */
fun lifecycleTests() {
    val l = LifecycleLogic

    T.test("lifecycle: trim levels map to cache actions") {
        T.expectEq(LifecycleLogic.TrimAction.NONE, l.trimAction(0), "no pressure")
        T.expectEq(LifecycleLogic.TrimAction.NONE, l.trimAction(-1), "unknown level")
        T.expectEq(
            LifecycleLogic.TrimAction.HALF,
            l.trimAction(LifecycleLogic.TRIM_RUNNING_MODERATE), "running moderate",
        )
        T.expectEq(
            LifecycleLogic.TrimAction.HALF,
            l.trimAction(LifecycleLogic.TRIM_RUNNING_LOW), "running low",
        )
        T.expectEq(
            LifecycleLogic.TrimAction.HALF,
            l.trimAction(LifecycleLogic.TRIM_UI_HIDDEN), "ui hidden",
        )
        // Numerically below UI_HIDDEN but the severe foreground signal.
        T.expectEq(
            LifecycleLogic.TrimAction.ALL,
            l.trimAction(LifecycleLogic.TRIM_RUNNING_CRITICAL), "running critical",
        )
        T.expectEq(
            LifecycleLogic.TrimAction.ALL,
            l.trimAction(LifecycleLogic.TRIM_BACKGROUND), "background",
        )
        T.expectEq(
            LifecycleLogic.TrimAction.ALL,
            l.trimAction(LifecycleLogic.TRIM_MODERATE), "moderate",
        )
        T.expectEq(
            LifecycleLogic.TrimAction.ALL,
            l.trimAction(LifecycleLogic.TRIM_COMPLETE), "complete",
        )
        T.expectTrue(l.severeTrim(LifecycleLogic.TRIM_COMPLETE), "severe complete")
        T.expectFalse(l.severeTrim(LifecycleLogic.TRIM_UI_HIDDEN), "ui hidden not severe")
    }

    T.test("lifecycle: scan ending without permission applies picked only") {
        // Revoked in Settings mid-scan, query had already read rows.
        T.expectEq(
            LifecycleLogic.ScanApply.PICKED_ONLY,
            l.scanApply(queryFailed = false, libraryEmpty = false, permissionGrantedNow = false),
            "revoked, query ok",
        )
        T.expectEq(
            LifecycleLogic.ScanApply.PICKED_ONLY,
            l.scanApply(queryFailed = true, libraryEmpty = true, permissionGrantedNow = false),
            "revoked, query failed",
        )
        T.expectEq(
            LifecycleLogic.ScanApply.KEEP_EXISTING,
            l.scanApply(queryFailed = true, libraryEmpty = false, permissionGrantedNow = true),
            "provider failure keeps library",
        )
        T.expectEq(
            LifecycleLogic.ScanApply.FULL,
            l.scanApply(queryFailed = true, libraryEmpty = true, permissionGrantedNow = true),
            "failed first scan applies picked-bearing result",
        )
        T.expectEq(
            LifecycleLogic.ScanApply.FULL,
            l.scanApply(queryFailed = false, libraryEmpty = false, permissionGrantedNow = true),
            "normal scan",
        )
        // Legitimately empty after storage unmount: applies (picked only
        // remain in the result), favorites/playlists are not deleted.
        T.expectEq(
            LifecycleLogic.ScanApply.FULL,
            l.scanApply(queryFailed = false, libraryEmpty = true, permissionGrantedNow = true),
            "empty result applies",
        )
    }

    T.test("lifecycle: failed cover probe never poisons no-art cache") {
        T.expectTrue(l.shouldRememberNoArt(probeThrew = false, hasBitmap = false), "read ok, no art")
        T.expectFalse(l.shouldRememberNoArt(probeThrew = true, hasBitmap = false), "unmounted/revoked/OOM")
        T.expectFalse(l.shouldRememberNoArt(probeThrew = false, hasBitmap = true), "has art")
        T.expectFalse(l.shouldRememberNoArt(probeThrew = true, hasBitmap = true), "threw with bitmap")
    }

    T.test("lifecycle: storage mount/unmount rescans by visibility") {
        for (action in listOf(
            LifecycleLogic.ACTION_MEDIA_MOUNTED,
            LifecycleLogic.ACTION_MEDIA_UNMOUNTED,
            LifecycleLogic.ACTION_MEDIA_EJECT,
            LifecycleLogic.ACTION_MEDIA_REMOVED,
            LifecycleLogic.ACTION_MEDIA_BAD_REMOVAL,
        )) {
            T.expectEq(
                LifecycleLogic.StorageEvent.RESCAN_NOW,
                l.storageEvent(action, resumed = true, hasPermission = true),
                "$action visible",
            )
            T.expectEq(
                LifecycleLogic.StorageEvent.RESCAN_ON_RESUME,
                l.storageEvent(action, resumed = false, hasPermission = true),
                "$action backgrounded",
            )
            T.expectEq(
                LifecycleLogic.StorageEvent.IGNORE,
                l.storageEvent(action, resumed = true, hasPermission = false),
                "$action no permission",
            )
            T.expectTrue(l.storageEventClearsNoArt(action), "$action clears no-art")
        }
        T.expectEq(
            LifecycleLogic.StorageEvent.IGNORE,
            l.storageEvent("android.intent.action.TIME_SET", resumed = true, hasPermission = true),
            "clock change is not a storage event",
        )
        T.expectEq(
            LifecycleLogic.StorageEvent.IGNORE,
            l.storageEvent(null, resumed = true, hasPermission = true),
            "null action",
        )
        T.expectFalse(l.storageEventClearsNoArt(null), "null does not clear")
    }

    T.test("lifecycle: disc elapsed survives clock steps") {
        T.expectEq(5_000L, l.discElapsedMs(2_000, 10_000, 13_000, running = true), "running")
        T.expectEq(2_000L, l.discElapsedMs(2_000, 10_000, 13_000, running = false), "paused")
        // Wall clock set backwards mid-play: never negative, never jumps.
        T.expectEq(2_000L, l.discElapsedMs(2_000, 10_000, 4_000, running = true), "clock back")
        T.expectEq(0L, l.discElapsedMs(-500, 10_000, 4_000, running = true), "negative base")
        T.expectEq(0L, l.discElapsedMs(0, 0, 0, running = true), "never started")
    }

    T.test("lifecycle: future date-added is clamped for recent sort") {
        val now = 1_700_000_000L
        T.expectEq(now - 100, l.clampDateAddedSec(now - 100, now), "past unchanged")
        T.expectEq(now + 3_600, l.clampDateAddedSec(now + 3_600, now), "skew allowed")
        T.expectEq(now + 86_400, l.clampDateAddedSec(now + 999_999_999, now), "far future clamped")
        T.expectEq(0L, l.clampDateAddedSec(0, now), "unknown stays unknown")
        T.expectEq(0L, l.clampDateAddedSec(-5, now), "negative unknown")
        T.expectEq(now, l.clampDateAddedSec(now, 0), "unknown now disables clamp")
    }

    T.test("lifecycle: rotation reopens at most one dialog") {
        T.expectEq(
            LifecycleLogic.DialogRestore.NONE,
            l.dialogRestore(queueOpen = false, soundStudioOpen = false), "none open",
        )
        T.expectEq(
            LifecycleLogic.DialogRestore.QUEUE,
            l.dialogRestore(queueOpen = true, soundStudioOpen = false), "queue",
        )
        T.expectEq(
            LifecycleLogic.DialogRestore.SOUND_STUDIO,
            l.dialogRestore(queueOpen = false, soundStudioOpen = true), "sound studio",
        )
        T.expectEq(
            LifecycleLogic.DialogRestore.SOUND_STUDIO,
            l.dialogRestore(queueOpen = true, soundStudioOpen = true), "never stack",
        )
    }

    T.test("lifecycle: queue dialog height fits short/large-font screens") {
        T.expectEq(420, l.queueDialogHeightDp(0, 1f), "unknown height roomy")
        T.expectEq(420, l.queueDialogHeightDp(915, 1f), "tall phone capped")
        T.expectEq(352, l.queueDialogHeightDp(640, 1f), "55% of 640")
        // Landscape: old 240dp floor + chrome overflowed 360dp.
        val landscape = l.queueDialogHeightDp(360, 1f)
        T.expectTrue(landscape + 120 <= 360, "landscape fits: $landscape")
        // Large font: chrome grows, list shrinks, still fits.
        val largeFont = l.queueDialogHeightDp(640, 2f)
        T.expectTrue(largeFont + 240 <= 640, "font 2.0 fits: $largeFont")
        T.expectTrue(largeFont >= 96, "font 2.0 usable: $largeFont")
        // Split-screen sliver and invalid font scales stay bounded.
        T.expectEq(96, l.queueDialogHeightDp(200, 3f), "sliver floor")
        T.expectEq(352, l.queueDialogHeightDp(640, Float.NaN), "NaN font = 1.0")
        T.expectTrue(l.queueDialogHeightDp(640, 99f) >= 96, "font clamped")
    }

    T.test("lifecycle: extreme font scale layout stays stacked/compact") {
        // Font scale 3.0 (accessibility maximums) on a normal phone:
        // header stacks, art/title step down, nothing relies on width.
        val layout = LibraryLogic.mainLayout(412, 915, 3f)
        T.expectTrue(layout.headerTwoRows, "font 3 stacks header")
        T.expectTrue(layout.compact, "font 3 compact")
        T.expectEq(44, layout.artDp, "font 3 small art")
        val landscape = LibraryLogic.mainLayout(915, 412, 2f)
        T.expectTrue(landscape.compact, "landscape large font compact")
    }

    T.test("lifecycle: seek ticker cadence by playback state") {
        // Playing: position moves, keep the smooth 500 ms cadence.
        T.expectEq(500L, l.tickerDelayMs(true, false, true), "playing")
        T.expectEq(500L, l.tickerDelayMs(true, true, true), "playing wins")
        // Preparing / waiting for focus: duration may still land.
        T.expectEq(1_000L, l.tickerDelayMs(false, true, true), "preparing")
        T.expectEq(1_000L, l.tickerDelayMs(false, true, false), "waiting")
        // Paused track: static position, state pushes sync the UI;
        // the ticker is only a backstop.
        T.expectEq(2_000L, l.tickerDelayMs(false, false, true), "paused")
        // Nothing loaded: no 1 s wakeups for a static 0:00.
        T.expectEq(5_000L, l.tickerDelayMs(false, false, false), "idle")
    }

    T.test("pass21: lifecycle extremes saturate instead of wrapping") {
        T.expectEq(
            Long.MAX_VALUE,
            l.discElapsedMs(Long.MAX_VALUE - 10, 0, 1_000_000, running = true),
            "disc elapsed saturates",
        )
        T.expectEq(
            Long.MAX_VALUE,
            l.clampDateAddedSec(Long.MAX_VALUE, Long.MAX_VALUE),
            "date clamp cap does not wrap",
        )
        T.expectEq(420, l.queueDialogHeightDp(Int.MAX_VALUE, 1f), "huge height capped")
        // Pass 23: the elapsed subtraction itself must not wrap.
        T.expectEq(
            Long.MAX_VALUE,
            l.discElapsedMs(0, Long.MIN_VALUE, Long.MAX_VALUE, running = true),
            "disc elapsed subtraction saturates",
        )
        T.expectEq(
            0L,
            l.discElapsedMs(0, Long.MAX_VALUE, Long.MIN_VALUE, running = true),
            "disc elapsed backwards extremes",
        )
    }

    T.test("pass22: EXIF orientation correction mapping") {
        T.expectEq(0 to false, l.exifTransform(1), "normal")
        T.expectEq(0 to true, l.exifTransform(2), "mirror horizontal")
        T.expectEq(180 to false, l.exifTransform(3), "upside down")
        T.expectEq(180 to true, l.exifTransform(4), "mirror vertical")
        // Pass 23: flip-first order (CoverArt postScale ->
        // postRotate): transpose mirrors across the main
        // diagonal (flip + 270 CW), transverse across the
        // anti-diagonal (flip + 90 CW). These were swapped.
        T.expectEq(270 to true, l.exifTransform(5), "transpose")
        T.expectEq(90 to false, l.exifTransform(6), "rotate 90 CW")
        T.expectEq(90 to true, l.exifTransform(7), "transverse")
        T.expectEq(270 to false, l.exifTransform(8), "rotate 270 CW")
        T.expectEq(0 to false, l.exifTransform(0), "unknown is identity")
        T.expectEq(0 to false, l.exifTransform(99), "out of range identity")
    }


    T.test("pass37: pre-bind taps queue instead of overwriting") {
        val q = PendingServiceActions<String>()
        // Track tap, then Shuffle before binding: both survive,
        // in tap order, and the play's foreground need sticks
        // even though the later toggle did not need it.
        q.enqueue("play", foreground = true)
        q.enqueue("shuffle", foreground = false)
        val (actions, foreground) = q.drain()
        T.expectEq(listOf("play", "shuffle"), actions, "both taps replay in order")
        T.expectTrue(foreground, "foreground need not cleared by toggle")
        // Drained means drained: a reconnect replays nothing.
        val (again, fgAgain) = q.drain()
        T.expectEq(emptyList<String>(), again, "second drain empty")
        T.expectTrue(!fgAgain, "second drain no foreground")
        // Toggle-only queue needs no foreground service.
        q.enqueue("repeat", foreground = false)
        T.expectTrue(!q.drain().second, "toggle only, no foreground")
        // Bounded: a bind that never completes keeps the newest.
        val small = PendingServiceActions<Int>(maxPending = 3)
        for (i in 1..5) small.enqueue(i, foreground = false)
        T.expectEq(listOf(3, 4, 5), small.drain().first, "newest taps kept")
    }
}

package io.github.samyarbahrami.samava

/**
 * Pure lifecycle decisions (pass 11): rotation / font-scale dialog
 * sizing, process-death position snapshots, low-memory trimming,
 * permission revocation racing a library scan, storage
 * mount/unmount, and wall-clock changes. Kept Android-free (the
 * trim levels and broadcast actions are mirrored as plain values)
 * so every branch is unit-tested on the JVM; MainActivity,
 * PlaybackService and CoverArt only execute the decisions.
 */
object LifecycleLogic {

    // ComponentCallbacks2 trim levels (mirrored; the framework
    // values are stable since API 14).
    const val TRIM_RUNNING_MODERATE = 5
    const val TRIM_RUNNING_LOW = 10
    const val TRIM_RUNNING_CRITICAL = 15
    const val TRIM_UI_HIDDEN = 20
    const val TRIM_BACKGROUND = 40
    const val TRIM_MODERATE = 60
    const val TRIM_COMPLETE = 80

    enum class TrimAction { NONE, HALF, ALL }

    /**
     * How much of the cover-art cache to drop at [level]. The cache
     * is the app's largest discretionary allocation (~6 MiB); the
     * library/indexes are the UI itself and are never trimmed.
     * RUNNING_CRITICAL is numerically below UI_HIDDEN but is the
     * more severe foreground signal, so it trims everything, as do
     * the background levels (process death is next). A playing
     * foreground service keeps its current bitmap: eviction never
     * recycles, and the view/notification hold their own reference.
     */
    fun trimAction(level: Int): TrimAction = when {
        level >= TRIM_BACKGROUND || level == TRIM_RUNNING_CRITICAL ->
            TrimAction.ALL
        level >= TRIM_RUNNING_MODERATE -> TrimAction.HALF
        else -> TrimAction.NONE
    }

    /** True when memory pressure also warrants dropping rebuildable
     *  caches / the gapless preload and snapshotting the position. */
    fun severeTrim(level: Int): Boolean = trimAction(level) == TrimAction.ALL

    enum class ScanApply { FULL, PICKED_ONLY, KEEP_EXISTING }

    /**
     * What a finished library scan may apply. Permission can be
     * revoked in Settings while a scan is running: the query may
     * already have read every MediaStore row, and applying it after
     * onResume had fallen back to picked tracks would resurrect the
     * revoked library. A scan that ends without permission applies
     * picked (SAF) tracks only, whatever it read. A failed query
     * (provider restarting, storage unmounting mid-scan) keeps the
     * existing library instead of wiping it, unless there is none.
     */
    fun scanApply(
        queryFailed: Boolean,
        libraryEmpty: Boolean,
        permissionGrantedNow: Boolean,
    ): ScanApply = when {
        !permissionGrantedNow -> ScanApply.PICKED_ONLY
        queryFailed && !libraryEmpty -> ScanApply.KEEP_EXISTING
        else -> ScanApply.FULL
    }

    /**
     * Remember "this track has no embedded art" only when the probe
     * actually read the file and found none. A probe that threw —
     * storage unmounted, permission revoked, file deleted, OOM —
     * says nothing about the art; remembering it left the disc
     * showing forever after the card was remounted / permission
     * re-granted, until process death.
     */
    fun shouldRememberNoArt(probeThrew: Boolean, hasBitmap: Boolean): Boolean =
        !probeThrew && !hasBitmap

    // Storage broadcast actions (mirrored Intent constants).
    const val ACTION_MEDIA_MOUNTED = "android.intent.action.MEDIA_MOUNTED"
    const val ACTION_MEDIA_UNMOUNTED = "android.intent.action.MEDIA_UNMOUNTED"
    const val ACTION_MEDIA_EJECT = "android.intent.action.MEDIA_EJECT"
    const val ACTION_MEDIA_REMOVED = "android.intent.action.MEDIA_REMOVED"
    const val ACTION_MEDIA_BAD_REMOVAL =
        "android.intent.action.MEDIA_BAD_REMOVAL"

    enum class StorageEvent { IGNORE, RESCAN_NOW, RESCAN_ON_RESUME }

    /**
     * A volume mounting/unmounting changes what MediaStore can see
     * but does not reliably fire the MediaStore content observer
     * (and SAF-picked files on the volume are not in MediaStore at
     * all), so it is handled explicitly: rescan now when visible,
     * remember for one catch-up scan on return when not (same rule
     * as the content observer), never scan without permission.
     * Unknown actions are ignored.
     */
    fun storageEvent(
        action: String?,
        resumed: Boolean,
        hasPermission: Boolean,
    ): StorageEvent {
        val known = action == ACTION_MEDIA_MOUNTED ||
            action == ACTION_MEDIA_UNMOUNTED ||
            action == ACTION_MEDIA_EJECT ||
            action == ACTION_MEDIA_REMOVED ||
            action == ACTION_MEDIA_BAD_REMOVAL
        if (!known || !hasPermission) return StorageEvent.IGNORE
        return if (resumed) StorageEvent.RESCAN_NOW
        else StorageEvent.RESCAN_ON_RESUME
    }

    /** Mount/unmount invalidates remembered "no art" results: the
     *  file that could not be read may be readable now (or gone). */
    fun storageEventClearsNoArt(action: String?): Boolean =
        storageEvent(action, resumed = true, hasPermission = true) !=
            StorageEvent.IGNORE

    /**
     * Elapsed disc-rotation time from a monotonic clock. The disc
     * used the wall clock, so a clock/timezone change (manual set,
     * NTP correction, travel) made it jump or run backwards; the
     * caller now passes SystemClock.uptimeMillis, and this clamp
     * keeps even a backwards step from producing negative time.
     */
    fun discElapsedMs(
        baseMs: Long,
        startMs: Long,
        nowMs: Long,
        running: Boolean,
    ): Long {
        val base = baseMs.coerceAtLeast(0L)
        if (!running) return base
        // Pass 21: saturate instead of wrapping negative on absurd
        // (corrupt) inputs; real uptime values never approach this.
        // Pass 23: the subtraction itself can wrap (now near
        // Long.MAX_VALUE, start near Long.MIN_VALUE) before the
        // saturating add ever sees it.
        val elapsed = when {
            nowMs <= startMs -> 0L
            startMs < 0L && nowMs > Long.MAX_VALUE + startMs ->
                Long.MAX_VALUE
            else -> nowMs - startMs
        }
        return if (elapsed > Long.MAX_VALUE - base) Long.MAX_VALUE
        else base + elapsed
    }

    /**
     * A DATE_ADDED from the future (file added while the device
     * clock was set ahead, then corrected) would pin the track to
     * the top of "Recently added" until real time catches up.
     * Clamp to now plus a day of clock/timezone skew; unknown
     * (<= 0) stays unknown, and an unknown "now" disables clamping.
     */
    fun clampDateAddedSec(addedSec: Long, nowSec: Long): Long = when {
        addedSec <= 0L -> 0L
        nowSec <= 0L -> addedSec
        // Pass 21: nowSec near Long.MAX_VALUE must not wrap the cap
        // negative and clamp every date to a negative value.
        nowSec > Long.MAX_VALUE - 86_400L -> addedSec
        else -> addedSec.coerceAtMost(nowSec + 86_400L)
    }

    enum class DialogRestore { NONE, QUEUE, SOUND_STUDIO }

    /**
     * Which dialog a configuration change (rotation, font scale,
     * split-screen) reopens after the UI rebuild. Both dialogs are
     * built with dp/font sizes from the old configuration, so they
     * are dismissed and rebuilt rather than left clipped; the
     * user's place (queue / Sound Studio) survives the rotation.
     * Sound Studio wins if both somehow report open, so dialogs
     * never stack.
     */
    fun dialogRestore(queueOpen: Boolean, soundStudioOpen: Boolean): DialogRestore =
        when {
            soundStudioOpen -> DialogRestore.SOUND_STUDIO
            queueOpen -> DialogRestore.QUEUE
            else -> DialogRestore.NONE
        }

    /**
     * Queue-dialog list height in dp. The old floor of 240 dp
     * overflowed short landscape / split-screen heights at large
     * font scales (title + header + buttons pushed the list off
     * the window). Cap at 55% of the height and always leave room
     * for the dialog chrome, which grows with the font scale.
     * Unknown height keeps the roomy 420 dp.
     */
    fun queueDialogHeightDp(screenHeightDp: Int, fontScale: Float): Int {
        if (screenHeightDp <= 0) return 420
        val font = if (fontScale.isFinite() && fontScale > 0f) {
            fontScale.coerceIn(0.5f, 3f)
        } else {
            1f
        }
        val chromeDp = (120f * font).toInt().coerceIn(96, 240)
        // Pass 21: Long math — Int.MAX_VALUE height overflowed the
        // 55% product negative and collapsed the dialog to the floor.
        val byFraction = (screenHeightDp.toLong() * 55 / 100)
            .coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
        val byChrome = screenHeightDp - chromeDp
        return minOf(420, maxOf(96, minOf(byFraction, byChrome)))
    }

    /**
     * Seek-ticker cadence (pass 15). While playing the position
     * moves continuously, so 500 ms keeps the seek bar smooth.
     * Every other position change (pause, seek from any surface,
     * track change, focus wait, service binding) already pushes
     * through PlaybackService.notifyState -> the UI listener, which
     * syncs time/duration/seek immediately; the ticker is only a
     * backstop there. It therefore slows down when nothing can be
     * moving — preparing/waiting keep 1 s (duration may land),
     * a paused track 2 s, and no track at all 5 s — instead of
     * waking the main thread every second for a static 0:00 for
     * as long as the activity happens to stay resumed. The ticker
     * still only runs while resumed (removed in onPause).
     */
    /**
     * Correction for an EXIF orientation tag (pass 22), as
     * (clockwise rotation degrees, flip horizontally first).
     * Embedded cover JPEGs that came from a camera photo carry
     * the tag, and BitmapFactory ignores it, so such covers
     * showed sideways/upside-down. Values are the EXIF
     * orientation constants 1..8; anything else is identity.
     * The flip-then-rotate order is what CoverArt applies
     * (Matrix.postScale then postRotate). Pass 23: 5/7 were
     * swapped — transpose (5, mirror across the main diagonal)
     * is flip-then-270 CW, transverse (7, anti-diagonal) is
     * flip-then-90 CW; the old pair rendered both mirrored
     * covers across the wrong diagonal.
     */
    fun exifTransform(orientation: Int): Pair<Int, Boolean> = when (orientation) {
        2 -> 0 to true
        3 -> 180 to false
        4 -> 180 to true
        5 -> 270 to true
        6 -> 90 to false
        7 -> 90 to true
        8 -> 270 to false
        else -> 0 to false
    }

    fun tickerDelayMs(
        playing: Boolean,
        preparingOrWaiting: Boolean,
        hasTrack: Boolean,
    ): Long = when {
        playing -> 500L
        preparingOrWaiting -> 1_000L
        hasTrack -> 2_000L
        else -> 5_000L
    }
}

/**
 * Taps that arrive before the playback service finishes binding
 * (pass 37). This was a single slot: tapping a track (queued
 * setQueueAndPlay, "Preparing…" toast shown) and then Shuffle or
 * Repeat before onServiceConnected overwrote the queued play with
 * the toggle, so nothing ever played; the reverse order silently
 * dropped the toggle. Every tap is a real intent, so they queue
 * and replay in tap order on connect, exactly as if the service
 * had been bound. Bounded: if binding never completes, only the
 * most recent taps survive instead of growing without limit.
 */
class PendingServiceActions<T>(private val maxPending: Int = 16) {
    private val actions = mutableListOf<T>()
    private var foregroundNeeded = false

    fun enqueue(action: T, foreground: Boolean) {
        actions.add(action)
        while (actions.size > maxPending.coerceAtLeast(1)) {
            actions.removeAt(0)
        }
        if (foreground) foregroundNeeded = true
    }

    /** All queued actions in tap order + whether any needed FGS. */
    fun drain(): Pair<List<T>, Boolean> {
        val drained = actions.toList() to foregroundNeeded
        actions.clear()
        foregroundNeeded = false
        return drained
    }
}

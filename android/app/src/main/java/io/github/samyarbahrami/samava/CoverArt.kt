package io.github.samyarbahrami.samava

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.RectF
import android.media.ExifInterface
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.LruCache
import android.view.View
import java.io.ByteArrayInputStream
import java.util.concurrent.Executors
import kotlin.math.max
import kotlin.math.min

/**
 * Embedded cover art, lightweight like the rest of Samava (desktop
 * parity with src/cover.rs):
 * - Probed on demand for the playing track only, never for the whole
 *   library, on a single background thread. Rapid skipping cannot
 *   queue stale probes ahead of the current track: CoverRequestQueue
 *   keeps at most one running + the latest waiting probe and cancels
 *   every superseded waiting probe before it opens a file.
 * - Bounded at every stage: encoded bytes, decoded size (sampled
 *   down to <= [MAX_EDGE] px), and a byte-capped LRU cache shared by
 *   the now-playing card, the notification and the media session.
 * - Negative results ("no art") are remembered in a bounded set so
 *   art-less tracks are not re-probed on every refresh.
 * - Fully offline: bytes come from the local file via
 *   [MediaMetadataRetriever.getEmbeddedPicture], never the network.
 */
object CoverArt {
    /** Largest encoded picture decoded (desktop parity: 8 MiB). */
    private const val MAX_ENCODED_BYTES = 8 * 1024 * 1024

    /** Decoded edge cap: crisp at 72dp on xxxhdpi, <= 1 MiB per bitmap. */
    private const val MAX_EDGE = 512

    /** Cache ceiling in KiB (LruCache size unit): ~6 full-size covers. */
    private const val CACHE_KIB = 6 * 1024

    private const val MAX_NEGATIVE = 64

    private val cache = object : LruCache<String, Bitmap>(CACHE_KIB) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            max(1, value.byteCount / 1024)
    }

    // Insertion-ordered set with a hard cap (eldest evicted).
    private val noArt = object : LinkedHashSet<String>() {
        override fun add(element: String): Boolean {
            val added = super.add(element)
            while (size > MAX_NEGATIVE) iterator().let { it.next(); it.remove() }
            return added
        }
    }

    // One caller waiting on a probe. The application context rides
    // along so a promoted waiting probe can extract without the
    // (possibly recreated) activity that asked for it; contexts are
    // application-scoped, so nothing here can leak an activity. The
    // callback itself may capture one, but waiters are capped and
    // superseded ones are dropped (see CoverRequestQueue).
    private class Waiter(
        val appContext: Context,
        val onReady: (Bitmap?) -> Unit,
    )

    // At most one running + one (latest) waiting probe, however fast
    // the user skips: the current track never waits behind stale
    // probes, and no queue of callbacks can grow without bound.
    private val queue = CoverRequestQueue<Waiter>()
    private val executor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "samava-cover").apply { isDaemon = true }
    }
    private val mainHandler = Handler(Looper.getMainLooper())

    /** Cached art for [uri], or null if absent/not probed yet. */
    fun peek(uri: String): Bitmap? = synchronized(cache) { cache.get(uri) }

    /**
     * Low-memory trim (ComponentCallbacks2.onTrimMemory, forwarded
     * by the activity and the playback service): the cache is the
     * largest discretionary allocation in the app and previously
     * was never trimmed, so it held ~6 MiB through exactly the
     * pressure that gets a backgrounded process killed. Eviction
     * never recycles: the view/notification/session keep their own
     * reference to the current cover. Severe trims also forget
     * "no art" results, so a track whose file was unreadable under
     * pressure is re-probed instead of showing the disc forever.
     */
    fun trimMemory(level: Int) {
        synchronized(cache) {
            when (LifecycleLogic.trimAction(level)) {
                LifecycleLogic.TrimAction.NONE -> Unit
                LifecycleLogic.TrimAction.HALF -> cache.trimToSize(CACHE_KIB / 2)
                LifecycleLogic.TrimAction.ALL -> {
                    cache.evictAll()
                    noArt.clear()
                }
            }
        }
    }

    /**
     * Forget remembered "no art" results (storage mounted/unmounted,
     * permission re-granted): a file that could not be read then
     * may be readable now.
     */
    fun clearNegativeCache() {
        synchronized(cache) { noArt.clear() }
    }

    /**
     * True when [uri] was probed, read successfully, and had no
     * art. Callers that re-ask on every refresh must check this:
     * [load] returns without invoking its callback for a known
     * miss, so without this guard every state refresh re-asked
     * (and the UI retry logic never settled) for art-less tracks.
     */
    fun isKnownNoArt(uri: String): Boolean =
        synchronized(cache) { uri in noArt }

    /**
     * Forget one track's cached art and "no art" result (pass 21):
     * MediaStore can reuse a deleted row's id for a different file,
     * and a file's embedded art can be replaced in place — either
     * way the URI now names different art, and the cache otherwise
     * showed the old cover (or the disc) for the new song until
     * process death. Driven by the MediaStore item-change URI.
     */
    fun invalidate(uri: String) {
        synchronized(cache) {
            cache.remove(uri)
            noArt.remove(uri)
        }
    }

    /**
     * Forget every cached cover (pass 21, storage mount/unmount):
     * a swapped card can present different files under the same
     * URIs, so remembered bitmaps are as stale as the "no art"
     * results [clearNegativeCache] already dropped. Eviction never
     * recycles; surfaces keep their own reference until refresh.
     */
    fun clearAll() {
        synchronized(cache) {
            cache.evictAll()
            noArt.clear()
        }
    }

    /**
     * Record [uri] as the current track (null: none) even when no
     * probe is needed because its art is cached. Cancels a waiting
     * probe for a track the user has already skipped away from, so
     * it never opens a file for art nobody will see. Cheap and
     * idempotent: safe on every UI/service refresh.
     */
    fun prioritize(uri: String?) {
        queue.prioritize(uri)
    }

    /**
     * Ensure art for [uri] is loaded; [onReady] runs on the main
     * thread with the bitmap (or null for "no art") if this call
     * started or joined the probe and [uri] is still the current
     * track when it lands. A probe superseded by a newer track
     * never invokes its waiters (callers re-ask for the new current
     * track on refresh, and guard by URI before applying art).
     * Cache hits return immediately without invoking [onReady] —
     * callers read [peek] first — but still record [uri] as current
     * so a stale waiting probe is cancelled. Safe to call on every
     * refresh: duplicates are coalesced and waiters capped.
     */
    fun load(context: Context, uri: String, onReady: (Bitmap?) -> Unit) {
        val waiter = Waiter(context.applicationContext, onReady)
        // Cache check and queue request under one lock (lock order
        // cache -> queue everywhere; the probe thread never holds
        // both), so a probe landing concurrently is either joined
        // while running or seen in the cache — never re-probed.
        val outcome = synchronized(cache) {
            if (cache.get(uri) != null || uri in noArt) {
                queue.prioritize(uri)
                return
            }
            queue.request(uri, waiter)
        }
        if (outcome.startNow) {
            submitProbe(uri, waiter.appContext)
        }
    }

    /**
     * Hand a probe to the executor without ever wedging the queue
     * (pass 19): if the hand-off itself fails (thread creation
     * under memory pressure), the running slot must still be
     * completed — waiters get "no art" for now and a waiting track
     * is promoted and submitted — instead of [queue] believing a
     * probe is running forever, which silently disabled cover art
     * for the rest of the process. Iterative, not recursive: each
     * failed hand-off consumes one tracked track.
     */
    private fun submitProbe(firstUri: String, firstContext: Context) {
        var uri: String? = firstUri
        var appContext = firstContext
        while (uri != null) {
            val currentUri = uri
            try {
                executor.execute { probeLoop(currentUri, appContext) }
                return
            } catch (_: Throwable) {
                val completion = queue.complete(currentUri)
                if (completion.deliverTo.isNotEmpty()) {
                    val deliverTo = completion.deliverTo
                    mainHandler.post {
                        deliverTo.forEach { waiter ->
                            try { waiter.onReady(null) } catch (_: Throwable) {}
                        }
                    }
                }
                uri = completion.nextUri
                completion.nextWaiters.firstOrNull()?.let { appContext = it.appContext }
            }
        }
    }

    /**
     * Probe [firstUri], then keep going with each promoted waiting
     * track on this same thread. The loop only ever moves to the
     * latest requested track, so it cannot churn through a backlog:
     * while one probe extracts, every newer request merely replaces
     * the single waiting slot.
     */
    private fun probeLoop(firstUri: String, firstContext: Context) {
        var uri: String? = firstUri
        var appContext = firstContext
        while (uri != null) {
            val currentUri = uri
            if (queue.shouldSkip(currentUri)) {
                // Submitted but superseded before extracting (skip
                // burst during the executor hand-off): do not even
                // open the file, and do not mark it art-less.
                val skipped = queue.finishSkipped(currentUri)
                uri = skipped.nextUri
                skipped.nextWaiters.firstOrNull()?.let { appContext = it.appContext }
                continue
            }
            var probeThrew = false
            val bitmap = try {
                extract(appContext, currentUri)
            } catch (_: OutOfMemoryError) {
                probeThrew = true
                // Free the cache that may have caused the pressure;
                // the next probe then decodes into a smaller heap.
                trimMemory(LifecycleLogic.TRIM_COMPLETE)
                null
            } catch (_: Throwable) {
                // Pass 19: not just Exception — an Error from the
                // retriever/decoder (linkage, stack) used to kill
                // this thread with the queue still believing the
                // probe was running, so no cover ever probed again.
                // Any probe failure is "unknown", never "no art".
                probeThrew = true
                null
            }
            // Cache even a superseded result: skipping back to this
            // track then shows its art instantly. Negative results
            // are remembered only when the file was actually read
            // and had no art (LifecycleLogic.shouldRememberNoArt):
            // an unmounted card / revoked permission / OOM must not
            // brand the track art-less until process death.
            try {
                synchronized(cache) {
                    if (bitmap != null) {
                        cache.put(currentUri, bitmap)
                    } else if (LifecycleLogic.shouldRememberNoArt(probeThrew, false)) {
                        noArt.add(currentUri)
                    }
                }
            } catch (_: Throwable) {
                // Caching is best-effort: a failure here (pass 19)
                // must not skip queue.complete() below and wedge
                // every later probe behind this one.
            }
            val completion = queue.complete(currentUri)
            if (completion.deliverTo.isNotEmpty()) {
                val deliverTo = completion.deliverTo
                mainHandler.post {
                    // One waiter's callback throwing must neither
                    // crash the main thread nor starve the others.
                    deliverTo.forEach { waiter ->
                        try { waiter.onReady(bitmap) } catch (_: Throwable) {}
                    }
                }
            }
            uri = completion.nextUri
            completion.nextWaiters.firstOrNull()?.let { appContext = it.appContext }
        }
    }

    /**
     * Blocking extraction; call only off the main thread. Returns
     * null only when the file was read and has no (usable) art;
     * an unreadable file (unmounted, revoked, deleted) throws, so
     * the caller does not remember it as art-less.
     */
    private fun extract(context: Context, uri: String): Bitmap? {
        val retriever = MediaMetadataRetriever()
        val bytes = try {
            retriever.setDataSource(context, Uri.parse(uri))
            retriever.embeddedPicture
        } finally {
            try {
                retriever.release()
            } catch (_: Exception) {
            }
        } ?: return null
        if (bytes.isEmpty() || bytes.size > MAX_ENCODED_BYTES) return null
        return decodeBounded(bytes)
    }

    /**
     * Decode with power-of-two sampling so a 4000x4000 embedded JPEG
     * never materialises at full size: bounds first, then a sampled
     * decode at <= [MAX_EDGE] on the long edge.
     */
    internal fun decodeBounded(bytes: ByteArray): Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
        var sample = 1
        while (max(bounds.outWidth, bounds.outHeight) / (sample * 2) >= MAX_EDGE) {
            sample *= 2
        }
        val options = BitmapFactory.Options().apply {
            inSampleSize = sample
            inPreferredConfig = Bitmap.Config.ARGB_8888
        }
        val decoded = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
            ?: return null
        // Sampling lands within 2x of the cap; trim the remainder
        // exactly so the cache byte bound above always holds.
        val longEdge = max(decoded.width, decoded.height)
        if (longEdge <= MAX_EDGE) return applyExifOrientation(bytes, decoded)
        val scale = MAX_EDGE.toFloat() / longEdge
        val scaled = Bitmap.createScaledBitmap(
            decoded,
            max(1, (decoded.width * scale).toInt()),
            max(1, (decoded.height * scale).toInt()),
            true,
        )
        if (scaled !== decoded) decoded.recycle()
        return applyExifOrientation(bytes, scaled)
    }

    /**
     * Rotate/flip per the EXIF orientation tag (pass 22):
     * BitmapFactory ignores it, so a cover embedded from a
     * camera photo showed sideways. Best-effort — any failure
     * keeps the unrotated bitmap rather than losing the art.
     * Runs after the size cap, so the result is still bounded.
     */
    private fun applyExifOrientation(bytes: ByteArray, bitmap: Bitmap): Bitmap {
        val orientation = try {
            ExifInterface(ByteArrayInputStream(bytes)).getAttributeInt(
                ExifInterface.TAG_ORIENTATION,
                ExifInterface.ORIENTATION_NORMAL,
            )
        } catch (_: Exception) {
            return bitmap
        }
        val (degrees, flip) = LifecycleLogic.exifTransform(orientation)
        if (degrees == 0 && !flip) return bitmap
        return try {
            val matrix = Matrix()
            if (flip) matrix.postScale(-1f, 1f)
            if (degrees != 0) matrix.postRotate(degrees.toFloat())
            val rotated = Bitmap.createBitmap(
                bitmap, 0, 0, bitmap.width, bitmap.height, matrix, true,
            )
            if (rotated !== bitmap) bitmap.recycle()
            rotated
        } catch (_: Throwable) {
            bitmap
        }
    }
}

/**
 * Now-playing artwork: the embedded cover centre-cropped into a
 * rounded square with an accent ring, or — when the track has no
 * art — Samava's fallback disc (grooves, accent label, music note),
 * which slowly rotates while playing. All sizes derive from the
 * view's measured size, so it is correct at every density; the
 * caller sizes it in dp.
 */
class CoverView(context: Context) : View(context) {
    private var bitmap: Bitmap? = null
    private var playing = false
    private var rotationBaseMs = 0L
    private var rotationStartMs = 0L
    private var rotationRunning = false

    // Monotonic clock: the disc previously ran on the wall clock,
    // so a clock/timezone change made it jump or run backwards.
    private fun startRotationClock() {
        rotationStartMs = SystemClock.uptimeMillis()
        rotationRunning = true
    }

    private fun freezeRotationClock() {
        rotationBaseMs = LifecycleLogic.discElapsedMs(
            rotationBaseMs, rotationStartMs,
            SystemClock.uptimeMillis(), rotationRunning,
        )
        rotationRunning = false
    }

    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val clipPath = Path()
    private val flagPath = Path()
    private val rect = RectF()
    private val srcRect = Rect()

    private val tileColor = Color.rgb(30, 28, 46)
    private val discColor = Color.rgb(38, 35, 56)
    private val grooveColor = Color.rgb(58, 54, 82)
    private val accent = Color.rgb(167, 139, 250)
    private val accentStrong = Color.rgb(154, 122, 245)
    private val mint = Color.rgb(120, 219, 198)
    private val noteColor = Color.rgb(36, 29, 57)

    fun setArt(newBitmap: Bitmap?) {
        if (bitmap === newBitmap) return
        bitmap = newBitmap
        invalidate()
    }

    fun setPlaying(isPlaying: Boolean) {
        if (playing == isPlaying) return
        playing = isPlaying
        if (isPlaying) {
            // A not-yet-attached view (UI rebuild) starts its clock
            // in onAttachedToWindow instead of accumulating the
            // detached interval.
            if (isAttachedToWindow) startRotationClock()
        } else {
            freezeRotationClock()
        }
        invalidate()
    }

    override fun onDetachedFromWindow() {
        // Stop the rotation ticker and freeze the angle: time
        // spent detached (rotation rebuild, background) must
        // not make the disc jump when the view comes back.
        removeCallbacks(rotateRunnable)
        freezeRotationClock()
        super.onDetachedFromWindow()
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        if (playing) {
            startRotationClock()
            invalidate()
        }
    }

    private val rotateRunnable = Runnable { invalidate() }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val size = min(width, height).toFloat()
        if (size <= 0f) return
        val cx = width / 2f
        val cy = height / 2f
        val corner = size * 0.16f
        rect.set(cx - size / 2f, cy - size / 2f, cx + size / 2f, cy + size / 2f)

        val art = bitmap
        if (art != null && !art.isRecycled) {
            // Centre-crop: square window out of the bitmap, no stretch.
            val side = min(art.width, art.height)
            val left = (art.width - side) / 2
            val top = (art.height - side) / 2
            srcRect.set(left, top, left + side, top + side)
            clipPath.reset()
            clipPath.addRoundRect(rect, corner, corner, Path.Direction.CW)
            canvas.save()
            canvas.clipPath(clipPath)
            paint.style = Paint.Style.FILL
            canvas.drawBitmap(art, srcRect, rect, paint)
            canvas.restore()
            paint.style = Paint.Style.STROKE
            paint.strokeWidth = max(1f, size * 0.012f)
            paint.color = Color.argb(64, 255, 255, 255)
            canvas.drawRoundRect(rect, corner, corner, paint)
            return
        }

        // Fallback disc on a soft rounded tile. This redraws at
        // ~20 fps while playing, so it allocates nothing: groove
        // fractions and the note-flag path are hoisted/reused
        // instead of a fresh FloatArray + Path per frame.
        paint.style = Paint.Style.FILL
        paint.color = tileColor
        canvas.drawRoundRect(rect, corner, corner, paint)
        val radius = size * 0.40f
        paint.color = discColor
        canvas.drawCircle(cx, cy, radius, paint)
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = max(1f, size * 0.01f)
        paint.color = grooveColor
        for (frac in GROOVE_FRACTIONS) {
            canvas.drawCircle(cx, cy, radius * frac, paint)
        }
        // Orbiting groove marker: one revolution per 12 s of playing
        // time (desktop parity), frozen while paused.
        val elapsedMs = LifecycleLogic.discElapsedMs(
            rotationBaseMs, rotationStartMs,
            SystemClock.uptimeMillis(), playing && rotationRunning,
        )
        val angle = (elapsedMs % 12_000L) / 12_000.0 * 2.0 * Math.PI
        paint.style = Paint.Style.FILL
        paint.color = mint
        canvas.drawCircle(
            cx + (radius * 0.79f * kotlin.math.cos(angle)).toFloat(),
            cy + (radius * 0.79f * kotlin.math.sin(angle)).toFloat(),
            max(2f, size * 0.025f),
            paint,
        )
        paint.color = accentStrong
        canvas.drawCircle(cx, cy, radius * 0.46f, paint)
        paint.style = Paint.Style.STROKE
        paint.color = accent
        canvas.drawCircle(cx, cy, radius * 0.46f, paint)
        drawMusicNote(canvas, cx, cy, radius * 0.26f)
        if (playing) {
            // ~20 fps is plenty for a slow disc and costs almost
            // nothing; only this small view invalidates.
            removeCallbacks(rotateRunnable)
            postDelayed(rotateRunnable, 50L)
        }
    }

    /** Note head + stem + flag, mirroring the desktop disc. */
    private fun drawMusicNote(canvas: Canvas, cx: Float, cy: Float, s: Float) {
        paint.style = Paint.Style.FILL
        paint.color = noteColor
        canvas.drawCircle(cx - s * 0.38f, cy + s * 0.52f, s * 0.42f, paint)
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = max(1.5f, s * 0.16f)
        canvas.drawLine(cx + s * 0.04f, cy + s * 0.52f, cx + s * 0.04f, cy - s * 0.95f, paint)
        paint.style = Paint.Style.FILL
        flagPath.reset()
        flagPath.moveTo(cx + s * 0.04f, cy - s * 0.95f)
        flagPath.lineTo(cx + s * 0.78f, cy - s * 0.62f)
        flagPath.lineTo(cx + s * 0.78f, cy - s * 0.08f)
        flagPath.lineTo(cx + s * 0.04f, cy - s * 0.42f)
        flagPath.close()
        canvas.drawPath(flagPath, paint)
    }

    private companion object {
        val GROOVE_FRACTIONS = floatArrayOf(0.86f, 0.72f, 0.58f)
    }
}

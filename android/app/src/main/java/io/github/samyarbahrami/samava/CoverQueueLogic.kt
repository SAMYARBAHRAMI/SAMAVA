package io.github.samyarbahrami.samava

/**
 * Pure scheduling for embedded-cover probes, kept Android-free so it
 * is covered by the JVM unit tests (see CoverQueueTests). CoverArt
 * owns the single probe thread, the cache and the extraction; this
 * class only decides *which* track may probe next.
 *
 * Why not a FIFO executor queue: rapid Next/Next/Next used to enqueue
 * a probe per skipped track, so the cover of the track the user
 * finally landed on waited behind every stale probe (each one a
 * MediaMetadataRetriever open + decode). Only the current track's art
 * is ever shown (now-playing card, notification, media session), so:
 *
 * - At most one probe runs and at most one waits: the latest
 *   requested track. A newer request replaces the waiting one; the
 *   replaced track is cancelled before it ever opens a file.
 * - Skipping back to the running track cancels the waiting one and
 *   joins the running probe instead of queueing a duplicate.
 * - [prioritize] records the current track even when its art is
 *   already cached (no probe requested), so a waiting probe for a
 *   track the user has already left is cancelled, not run for
 *   nothing.
 * - A probe that was submitted but has not started extracting yet
 *   (executor hand-off race) can still be skipped via [shouldSkip]
 *   when a newer track is waiting.
 * - A probe already extracting cannot be interrupted safely
 *   (MediaMetadataRetriever has no cancel), so it finishes and its
 *   result is still cached — skipping back to it is then instant —
 *   but its waiters are dropped if a newer track superseded it:
 *   every caller re-checks the current track before applying art,
 *   and firing stale callbacks only churned the notification/UI.
 *   (Firing them with null would be worse: a late null could clear
 *   art that a skip-back had just restored from cache.)
 * - Waiters per track are capped: the service re-asks on every state
 *   refresh, and an uncapped list grew for as long as a slow probe
 *   ran (seek/FX refresh spam retained every callback). The first
 *   few waiters (UI + service) are enough; their completion refresh
 *   re-reads the cache on every surface.
 *
 * Bounded by construction: <= 2 tracks tracked, <= [MAX_WAITERS]
 * waiters each, no queue growth under any tap pattern. All methods
 * are synchronized; callers may ask from any thread.
 */
class CoverRequestQueue<W> {

    /** Outcome of [request]. */
    data class RequestOutcome(
        /** Caller must submit the probe task for this track now. */
        val startNow: Boolean,
        /** This waiter was recorded (false when the cap was hit). */
        val waiterAccepted: Boolean,
        /** Waiting track cancelled by this request, if any. */
        val cancelledUri: String?,
    )

    /** Outcome of [complete] / [finishSkipped]. */
    data class Completion<W>(
        /** Waiters to notify; empty when superseded (dropped). */
        val deliverTo: List<W>,
        /** Waiting track promoted to running; probe it next. */
        val nextUri: String?,
        /** Waiters of the promoted track (its first carries context). */
        val nextWaiters: List<W>,
    )

    private var latestUri: String? = null
    private var runningUri: String? = null
    private var runningWaiters = mutableListOf<W>()
    private var pendingUri: String? = null
    private var pendingWaiters = mutableListOf<W>()

    /** Tracks currently tracked (0, 1 or 2); for tests/diagnostics. */
    val trackedCount: Int
        @Synchronized get() =
            (if (runningUri != null) 1 else 0) + (if (pendingUri != null) 1 else 0)

    /**
     * Ask for [uri]'s art on behalf of [waiter]. The most recent
     * request defines the current track: any waiting probe for a
     * different track is cancelled.
     */
    @Synchronized
    fun request(uri: String, waiter: W): RequestOutcome {
        val cancelled = cancelPendingUnless(uri)
        latestUri = uri
        return when {
            runningUri == uri -> RequestOutcome(
                startNow = false,
                waiterAccepted = addWaiter(runningWaiters, waiter),
                cancelledUri = cancelled,
            )
            pendingUri == uri -> RequestOutcome(
                startNow = false,
                waiterAccepted = addWaiter(pendingWaiters, waiter),
                cancelledUri = cancelled,
            )
            runningUri == null -> {
                runningUri = uri
                runningWaiters = mutableListOf(waiter)
                RequestOutcome(startNow = true, waiterAccepted = true, cancelledUri = cancelled)
            }
            else -> {
                pendingUri = uri
                pendingWaiters = mutableListOf(waiter)
                RequestOutcome(startNow = false, waiterAccepted = true, cancelledUri = cancelled)
            }
        }
    }

    /**
     * Record [uri] as the current track without requesting a probe
     * (its art is cached, or there is no current track when null).
     * Cancels a waiting probe for any other track; a running probe
     * finishes into the cache but its waiters are dropped unless
     * [uri] is that same track. Returns the cancelled track, if any.
     */
    @Synchronized
    fun prioritize(uri: String?): String? {
        latestUri = uri
        return cancelPendingUnless(uri)
    }

    /**
     * True when the probe task for [uri] was submitted but a newer
     * track is already waiting, so extraction can be skipped
     * entirely. Checked by the probe thread just before extracting;
     * once extraction has started this is never re-asked.
     */
    @Synchronized
    fun shouldSkip(uri: String): Boolean =
        runningUri == uri && pendingUri != null && latestUri != uri

    /**
     * The probe for [uri] finished extracting. Its waiters are
     * delivered only if it is still the current track; the waiting
     * track (if any) is promoted to running.
     */
    @Synchronized
    fun complete(uri: String): Completion<W> {
        if (runningUri != uri) return Completion(emptyList(), null, emptyList())
        val deliver = if (latestUri == uri && pendingUri == null) {
            runningWaiters.toList()
        } else {
            emptyList()
        }
        return promote(deliver)
    }

    /**
     * The probe for [uri] was skipped before extracting (see
     * [shouldSkip]): nothing is cached for it, its waiters are
     * dropped, and the waiting track is promoted. Re-requesting
     * [uri] later probes it normally.
     */
    @Synchronized
    fun finishSkipped(uri: String): Completion<W> {
        if (runningUri != uri) return Completion(emptyList(), null, emptyList())
        return promote(emptyList())
    }

    private fun promote(deliver: List<W>): Completion<W> {
        val nextUri = pendingUri
        val nextWaiters = if (nextUri != null) pendingWaiters.toList() else emptyList()
        runningUri = nextUri
        runningWaiters = pendingWaiters
        pendingUri = null
        pendingWaiters = mutableListOf()
        return Completion(deliver, nextUri, nextWaiters)
    }

    private fun cancelPendingUnless(uri: String?): String? {
        val pending = pendingUri ?: return null
        if (pending == uri) return null
        pendingUri = null
        pendingWaiters = mutableListOf()
        return pending
    }

    private fun addWaiter(waiters: MutableList<W>, waiter: W): Boolean {
        if (waiters.size >= MAX_WAITERS) return false
        waiters.add(waiter)
        return true
    }

    companion object {
        /**
         * UI + service ask for the same track; a couple of spares
         * cover a recreated activity joining mid-probe. Beyond that
         * the completion refresh reaches every surface anyway.
         */
        const val MAX_WAITERS = 4
    }
}

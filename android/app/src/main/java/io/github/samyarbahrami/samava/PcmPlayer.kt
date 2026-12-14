package io.github.samyarbahrami.samava

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.media.MediaCodec
import android.media.MediaExtractor
import android.media.MediaFormat
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.Process
import android.os.SystemClock
import android.util.Log
import java.io.File
import java.io.FileInputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Framework-only local playback pipeline:
 *
 *   MediaExtractor -> MediaCodec -> interleaved stereo PCM -> DspEngine -> AudioTrack
 *
 * This deliberately avoids MediaPlayer and android.media.audiofx. Those effects are
 * routed through vendor audio HALs and proved unreliable across OEM devices: on some
 * phones they silently do nothing, on others attaching them disturbs playback. Here
 * every sample passes through [DspEngine] in-process before it reaches [AudioTrack],
 * so EQ / bass / width / reverb / Auto EQ / volume behave identically on every
 * device and every output route (speaker, wired, Bluetooth, USB). Routing itself is
 * left entirely to the platform via USAGE_MEDIA / CONTENT_TYPE_MUSIC; there are no
 * route- or OEM-specific hacks anywhere in this file.
 *
 * Threading model
 * ---------------
 * One worker thread per player instance owns the extractor, codec and track for the
 * current source and is reused across sources, so two codecs never coexist. Control
 * methods ([play], [pause], [seekTo], [stop], [setDataSource], [release]) are safe
 * to call from any thread; they only flip state under [lock], notify the worker and,
 * for immediate audible effect, pause/flush/play the current [AudioTrack] (which is
 * thread-safe). All listener callbacks are posted to the main looper.
 *
 * A monotonically increasing generation counter identifies the current source. Every
 * [setDataSource] / [stop] / [release] bumps it; the worker checks it in every loop
 * and callbacks re-check it on the main thread before firing, so a stale thread or
 * queued callback from a previous track can never fire into the new one.
 *
 * Pause / seek
 * ------------
 * Pause pauses the track immediately (audible at once) and the worker then blocks on
 * [lock] (wait/notify, no spinning) holding any half-written buffer, so resume
 * continues sample-exactly where it stopped. Writes use WRITE_NON_BLOCKING with
 * short timed waits, which means a seek/stop/pause is never stuck behind a blocking
 * write into a full, paused track buffer.
 *
 * Compatibility fallbacks (API 24..35+, all OEMs)
 * ------------------------------------------------
 *  - Extractor: setDataSource(context, uri) -> openFileDescriptor -> plain file path.
 *  - Codec: float PCM output requested first (KEY_PCM_ENCODING, API 24+), retrying
 *    with a fresh codec as PCM16, then without a max-input-size hint, if configure
 *    or start is rejected. Whatever encoding actually comes out (float / 16 / 8 /
 *    24 / 32-bit) is converted by inspecting the output format.
 *  - Raw PCM (WAV) with no usable raw decoder: samples are passed through directly.
 *  - AudioTrack: Builder on API 26+, legacy constructor on API 24-25. Float track
 *    first, PCM16 track if float is rejected at creation or on first write. A
 *    hi-res source above the device native output rate is resampled with a
 *    high-quality windowed-sinc resampler instead of trusting a hi-res track
 *    some HALs accept but play silently.
 *  - Declared float codec output is validated against the actual samples;
 *    a vendor decoder that claims float but emits integer PCM (the FLAC
 *    silence failure) is renegotiated as PCM16.
 *  - Channels: mono is duplicated, stereo passes through, >2 channels (5.1, 7.1,
 *    quad, ...) are downmixed to stereo using the channel mask when present.
 *  - Mid-stream format changes recreate track + DSP, draining the old track first
 *    when playing so no audio is dropped, preserving params and position.
 */
class PcmPlayer(private val context: Context) {

    interface Listener {
        fun onPrepared(durationMs: Long)
        fun onCompletion()
        fun onError(message: String)
    }

    @Volatile
    var listener: Listener? = null

    private val appContext: Context = context.applicationContext ?: context
    private val mainHandler = Handler(Looper.getMainLooper())

    /** Guards every piece of shared state below; also the worker's wait/notify monitor. */
    private val lock = Object()

    // ---- shared state (all guarded by lock unless @Volatile) ----
    private var generation = 0
    private var released = false
    private var workerThread: Thread? = null
    private var pendingRequest: Request? = null
    private var activeGeneration = 0
    private var playWhenReadyFlag = false
    private var preparingFlag = false
    private var preparedFlag = false
    private var completedFlag = false
    private var errorFlag = false
    private var pendingSeekMs: Long? = null
    private var pendingSeekGeneration = 0

    @Volatile private var durationMsState = 0L
    @Volatile private var sampleRateState = 0
    @Volatile private var dspEngineRef: DspEngine? = null
    private var storedParams: DspParams = defaultParams()

    // Position bookkeeping. position = positionBaseMs + playedFrames / trackRate.
    private var currentTrack: AudioTrack? = null
    private var trackRate = 0
    private var trackStarted = false
    private var positionBaseMs = 0L
    private var writtenFrames = 0L
    private var playedFrames = 0L
    private var lastHeadRaw = 0L
    private var lastReportedPositionMs = 0L

    private class Request(
        val generation: Int,
        val uri: Uri,
        val startPositionMs: Long,
        val requestedAtMs: Long,
    )

    private class PlayerException(message: String) : Exception(message)

    /** Declared codec output encoding proved false; restart as PCM16. */
    private class RenegotiateException : Exception()

    // ------------------------------------------------------------------ public API

    val isPlaying: Boolean
        get() = synchronized(lock) {
            playWhenReadyFlag && preparedFlag && !completedFlag && !errorFlag &&
                activeGeneration == generation && activeGeneration != 0
        }

    val isPreparing: Boolean
        get() = synchronized(lock) { preparingFlag }

    val durationMs: Long
        get() = durationMsState

    val sampleRate: Int
        get() = sampleRateState

    /** For effective (post-Auto-EQ) values; null before prepare / after stop / error. */
    val dspEngine: DspEngine?
        get() = dspEngineRef

    val positionMs: Long
        get() = synchronized(lock) {
            if (pendingSeekGeneration == generation) {
                pendingSeekMs?.let { return@synchronized clampToDurationLocked(it) }
            }
            if (completedFlag && durationMsState > 0) return@synchronized durationMsState
            pollHeadLocked()
            computePositionLocked()
        }

    var playWhenReady: Boolean
        get() = synchronized(lock) { playWhenReadyFlag }
        set(value) {
            if (value) play() else pause()
        }

    /** Async prepare; playback starts automatically once ready if [playWhenReady]. */
    fun setDataSource(uri: Uri, startPositionMs: Long = 0) {
        val oldTrack: AudioTrack?
        synchronized(lock) {
            if (released) return
            generation++
            pendingRequest = Request(
                generation, uri, max(0L, startPositionMs), SystemClock.elapsedRealtime(),
            )
            pendingSeekMs = null
            preparingFlag = true
            preparedFlag = false
            completedFlag = false
            errorFlag = false
            durationMsState = 0L
            sampleRateState = 0
            dspEngineRef = null
            positionBaseMs = max(0L, startPositionMs)
            lastReportedPositionMs = positionBaseMs
            writtenFrames = 0L
            playedFrames = 0L
            trackStarted = false
            oldTrack = currentTrack
            ensureWorkerLocked()
            lock.notifyAll()
        }
        // Silence the previous track at once; the worker frees it during cleanup.
        pauseAndFlushQuietly(oldTrack)
    }

    fun play() {
        val track: AudioTrack?
        synchronized(lock) {
            if (released) return
            playWhenReadyFlag = true
            if (completedFlag && pendingSeekMs == null) {
                // Replay a finished track from the start, MediaPlayer-style.
                pendingSeekMs = 0L
                pendingSeekGeneration = generation
            }
            track = if (preparedFlag && !completedFlag) currentTrack else null
            if (track != null) trackStarted = true
            lock.notifyAll()
        }
        try {
            track?.play()
        } catch (_: IllegalStateException) {
            // Track was released concurrently; the worker will start the new one.
        }
    }

    fun pause() {
        val track: AudioTrack?
        synchronized(lock) {
            if (released) return
            playWhenReadyFlag = false
            track = currentTrack
            lock.notifyAll()
        }
        try {
            track?.pause()
        } catch (_: IllegalStateException) {
        }
    }

    fun seekTo(ms: Long) {
        val track: AudioTrack?
        synchronized(lock) {
            if (released) return
            if (activeGeneration == 0 && pendingRequest == null) return
            if (errorFlag) return
            pendingSeekMs = max(0L, ms)
            pendingSeekGeneration = generation
            trackStarted = false
            track = currentTrack
            lock.notifyAll()
        }
        // Drop already-queued audio now so the old position stops being heard
        // immediately; the worker flushes again when it performs the seek, which
        // also discards any chunk that landed after this flush.
        pauseAndFlushQuietly(track)
    }

    fun stop() {
        val track: AudioTrack?
        synchronized(lock) {
            if (released) return
            generation++
            pendingRequest = null
            pendingSeekMs = null
            // playWhenReady is the user's intent and survives stop(), so a
            // following setDataSource autoplays exactly as it would after
            // completion; the service sets it false explicitly to preload.
            preparingFlag = false
            preparedFlag = false
            completedFlag = false
            errorFlag = false
            durationMsState = 0L
            sampleRateState = 0
            dspEngineRef = null
            positionBaseMs = 0L
            lastReportedPositionMs = 0L
            writtenFrames = 0L
            playedFrames = 0L
            trackStarted = false
            track = currentTrack
            lock.notifyAll()
        }
        pauseAndFlushQuietly(track)
    }

    fun release() {
        val track: AudioTrack?
        val thread: Thread?
        synchronized(lock) {
            if (released) return
            released = true
            generation++
            pendingRequest = null
            pendingSeekMs = null
            playWhenReadyFlag = false
            preparingFlag = false
            preparedFlag = false
            dspEngineRef = null
            track = currentTrack
            thread = workerThread
            lock.notifyAll()
        }
        pauseAndFlushQuietly(track)
        try {
            track?.stop()
        } catch (_: IllegalStateException) {
        }
        listener = null
        if (thread != null && thread !== Thread.currentThread()) {
            thread.interrupt()
            try {
                thread.join(RELEASE_JOIN_TIMEOUT_MS)
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
            }
            if (thread.isAlive) {
                // Daemon thread: a codec stuck in a vendor call must not hang release.
                Log.w(TAG, "decode thread did not exit within ${RELEASE_JOIN_TIMEOUT_MS}ms")
            }
        }
    }

    /** Stored and applied to the current and any future [DspEngine]. Volume lives here. */
    fun setDspParams(p: DspParams) {
        synchronized(lock) {
            storedParams = p
            dspEngineRef?.params = p
        }
    }

    // ------------------------------------------------------------------ helpers

    private fun defaultParams(): DspParams = DspParams(
        eqDb = FloatArray(5),
        bassDb = 0f,
        widthPercent = 100f,
        reverbPercent = 0f,
        autoEq = false,
        autoStrength = "balanced",
        volume = 1f,
    )

    private fun ensureWorkerLocked() {
        val existing = workerThread
        if (existing != null && existing.isAlive) return
        val thread = Thread({ workerLoop() }, "SamavaPcmPlayer")
        thread.isDaemon = true
        workerThread = thread
        thread.start()
    }

    private fun pauseAndFlushQuietly(track: AudioTrack?) {
        if (track == null) return
        try {
            track.pause()
        } catch (_: IllegalStateException) {
        }
        try {
            track.flush()
        } catch (_: IllegalStateException) {
        }
    }

    private fun isCurrent(gen: Int): Boolean = synchronized(lock) {
        !released && gen == generation
    }

    /** Caller must hold [lock]. Only the session the seek was issued for may take it. */
    private fun takePendingSeekLocked(gen: Int): Long? {
        if (pendingSeekGeneration != gen) return null
        val seek = pendingSeekMs
        if (seek != null) pendingSeekMs = null
        return seek
    }

    /** Caller must hold [lock]. */
    private fun hasPendingSeekLocked(gen: Int): Boolean =
        pendingSeekGeneration == gen && pendingSeekMs != null

    private fun clampToDurationLocked(ms: Long): Long {
        val duration = durationMsState
        return if (duration > 0) ms.coerceIn(0L, duration) else max(0L, ms)
    }

    /**
     * Accumulate AudioTrack's 32-bit playback head into a 64-bit frame count.
     * Caller must hold [lock]. Guards against the head resetting after a flush on
     * some OEM builds: a jump larger than what was ever written is treated as a
     * resync rather than as played audio.
     */
    private fun pollHeadLocked() {
        val track = currentTrack ?: return
        if (trackRate <= 0) return
        val raw = try {
            track.playbackHeadPosition.toLong() and 0xFFFF_FFFFL
        } catch (_: IllegalStateException) {
            return
        }
        var delta = (raw - lastHeadRaw) and 0xFFFF_FFFFL
        val maxPlausible = max(0L, writtenFrames - playedFrames) + trackRate / 2
        if (delta > maxPlausible) {
            delta = 0L
        }
        playedFrames += delta
        lastHeadRaw = raw
    }

    /** Caller must hold [lock]. Monotonic within a seek epoch. */
    private fun computePositionLocked(): Long {
        var position = positionBaseMs
        if (trackRate > 0 && playedFrames > 0) {
            position += playedFrames * 1000L / trackRate
        }
        if (position < lastReportedPositionMs) position = lastReportedPositionMs
        position = clampToDurationLocked(position)
        lastReportedPositionMs = position
        return position
    }

    private fun postPrepared(gen: Int, duration: Long) {
        mainHandler.post {
            val shouldFire = synchronized(lock) {
                !released && gen == generation && preparedFlag
            }
            if (shouldFire) listener?.onPrepared(duration)
        }
    }

    private fun postCompletion(gen: Int) {
        mainHandler.post {
            val shouldFire = synchronized(lock) {
                !released && gen == generation && completedFlag
            }
            if (shouldFire) listener?.onCompletion()
        }
    }

    private fun postError(gen: Int, message: String) {
        mainHandler.post {
            val shouldFire = synchronized(lock) {
                !released && gen == generation && errorFlag
            }
            if (shouldFire) listener?.onError(message)
        }
    }

    // ------------------------------------------------------------------ worker

    /** Everything the worker owns for one source. Only touched on the worker thread. */
    private inner class Session(val request: Request) {
        val gen: Int = request.generation
        var extractor: MediaExtractor? = null
        var fileDescriptor: ParcelFileDescriptor? = null
        var fileStream: FileInputStream? = null
        var codec: MediaCodec? = null
        var rawPassthrough = false
        var audioTrackIndex = -1
        var mime: String = ""
        var trackFormat: MediaFormat? = null

        var track: AudioTrack? = null
        var trackEncoding = AudioFormat.ENCODING_PCM_FLOAT
        var engine: DspEngine? = null
        var sourceRate = 0
        var sourceChannels = 0
        var sourceEncoding = AudioFormat.ENCODING_PCM_16BIT
        var channelMask = 0
        var leftCoef = FloatArray(0)
        var rightCoef = FloatArray(0)
        var downmixGain = 1f
        var preparedFired = false
        var framesWrittenToTrack = 0L

        // Scratch buffers, grown as needed and reused for the life of the source.
        var stereoBuffer = FloatArray(0)
        var resampleBuffer = FloatArray(0)
        var shortBuffer = ShortArray(0)
        var rawBuffer: ByteBuffer = ByteBuffer.allocateDirect(RAW_BUFFER_BYTES)
        val resampler = StereoResampler()

        // Seek / start position refinement from the first decoded buffer's PTS.
        var seekTargetMs = request.startPositionMs
        var awaitingFirstPts = true

        // Codec-output negotiation: some vendor FLAC decoders claim
        // float output but emit PCM16 bytes (silence/garbage if
        // trusted). First float buffers are validated against the
        // actual samples; a misdeclared stream renegotiates as PCM16.
        var forcePcm16 = false
        var encodingValidated = false
        var validationBuffers = 0
        var validationScratch = FloatArray(0)
    }

    private fun workerLoop() {
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
        } catch (_: Exception) {
        }
        while (true) {
            val request: Request
            synchronized(lock) {
                while (pendingRequest == null && !released) {
                    try {
                        lock.wait()
                    } catch (_: InterruptedException) {
                        if (released) return
                    }
                }
                if (released) return
                request = pendingRequest!!
                pendingRequest = null
                activeGeneration = request.generation
            }
            processSource(request)
            synchronized(lock) {
                if (activeGeneration == request.generation) activeGeneration = 0
            }
        }
    }

    private fun processSource(request: Request) {
        val session = Session(request)
        var errorMessage: String? = null
        try {
            openExtractor(session)
            selectAudioTrack(session)
            if (!isCurrent(session.gen)) return
            val startMs = synchronized(lock) {
                // A seek that arrived during the (possibly slow) open wins.
                takePendingSeekLocked(session.gen) ?: request.startPositionMs
            }
            session.seekTargetMs = startMs
            synchronized(lock) {
                if (session.gen == generation) {
                    positionBaseMs = startMs
                    lastReportedPositionMs = startMs
                }
            }
            if (startMs > 0) {
                seekExtractor(session, startMs)
            }
            startCodecOrPassthrough(session)
            if (session.rawPassthrough) {
                runRawLoop(session)
            } else {
                try {
                    runCodecLoop(session)
                } catch (e: RenegotiateException) {
                    if (!isCurrent(session.gen)) return
                    // Restart the decoder requesting PCM16 explicitly,
                    // rewound to where this source was supposed to be
                    // (validation happens on the first buffers, before
                    // anything audible was written in practice).
                    Log.w(TAG, "codec output misdeclared; renegotiating as PCM16")
                    session.forcePcm16 = true
                    session.encodingValidated = false
                    session.validationBuffers = 0
                    try { session.codec?.stop() } catch (_: Exception) {}
                    try { session.codec?.release() } catch (_: Exception) {}
                    session.codec = null
                    pauseAndFlushQuietly(session.track)
                    session.engine?.reset()
                    session.resampler.reset()
                    session.framesWrittenToTrack = 0L
                    val rewindMs = if (session.preparedFired) {
                        synchronized(lock) {
                            pollHeadLocked()
                            computePositionLocked()
                        }
                    } else {
                        session.seekTargetMs
                    }
                    seekExtractor(session, rewindMs)
                    session.seekTargetMs = rewindMs
                    session.awaitingFirstPts = true
                    synchronized(lock) {
                        positionBaseMs = rewindMs
                        lastReportedPositionMs = rewindMs
                        writtenFrames = 0L
                        playedFrames = 0L
                        trackStarted = false
                        lastHeadRaw = headRawQuietly(session.track)
                    }
                    startCodecOrPassthrough(session)
                    runCodecLoop(session)
                }
            }
        } catch (e: PlayerException) {
            errorMessage = e.message ?: "Could not play this file"
            Log.w(TAG, "playback error: $errorMessage")
        } catch (e: Exception) {
            // Codec / extractor vendor exceptions land here. Never crash the app
            // for one bad file; report a clean error instead.
            errorMessage = "Could not play this file"
            Log.w(TAG, "playback error: ${e.javaClass.simpleName}: ${e.message}")
        } finally {
            cleanupSession(session)
        }
        if (errorMessage != null) {
            val shouldFire = synchronized(lock) {
                if (!released && session.gen == generation) {
                    errorFlag = true
                    preparingFlag = false
                    preparedFlag = false
                    completedFlag = false
                    dspEngineRef = null
                    true
                } else {
                    false
                }
            }
            if (shouldFire) postError(session.gen, errorMessage)
        }
    }

    private fun cleanupSession(session: Session) {
        val track = session.track
        session.track = null
        synchronized(lock) {
            if (currentTrack === track) {
                currentTrack = null
                trackStarted = false
            }
            if (session.gen == generation) {
                preparingFlag = false
                if (!completedFlag) {
                    // Normal stop / superseded source. On completion the engine is
                    // kept readable until the next source replaces it.
                    if (dspEngineRef === session.engine) dspEngineRef = null
                }
            }
        }
        if (track != null) {
            pauseAndFlushQuietly(track)
            try {
                track.stop()
            } catch (_: IllegalStateException) {
            }
            try {
                track.release()
            } catch (_: Exception) {
            }
        }
        session.codec?.let { codec ->
            try {
                codec.stop()
            } catch (_: Exception) {
            }
            try {
                codec.release()
            } catch (_: Exception) {
            }
        }
        session.codec = null
        try {
            session.extractor?.release()
        } catch (_: Exception) {
        }
        session.extractor = null
        try {
            session.fileDescriptor?.close()
        } catch (_: Exception) {
        }
        try {
            session.fileStream?.close()
        } catch (_: Exception) {
        }
    }

    // ------------------------------------------------------------------ opening

    private fun openExtractor(session: Session) {
        val uri = session.request.uri
        // 1) Preferred: lets the platform resolve content://, file://, etc.
        var extractor: MediaExtractor? = null
        try {
            extractor = MediaExtractor()
            extractor.setDataSource(appContext, uri, null)
            session.extractor = extractor
            return
        } catch (e: Exception) {
            try { extractor?.release() } catch (_: Exception) {}
            Log.w(TAG, "extractor setDataSource(context) failed: ${e.javaClass.simpleName}")
        }
        // 2) File-descriptor fallback: some OEM content providers / document
        //    pickers only behave through an open descriptor.
        var pfd: android.os.ParcelFileDescriptor? = null
        extractor = null
        try {
            pfd = appContext.contentResolver.openFileDescriptor(uri, "r")
            if (pfd != null) {
                extractor = MediaExtractor()
                extractor.setDataSource(pfd.fileDescriptor)
                session.extractor = extractor
                session.fileDescriptor = pfd
                return
            }
        } catch (e: Exception) {
            try { extractor?.release() } catch (_: Exception) {}
            try { pfd?.close() } catch (_: Exception) {}
            Log.w(TAG, "extractor fd fallback failed: ${e.javaClass.simpleName}")
        }
        // 3) Plain path fallback for file:// URIs the resolver would not open.
        var stream: FileInputStream? = null
        extractor = null
        try {
            val path = uri.path
            if (!path.isNullOrEmpty() && (uri.scheme == null || uri.scheme == "file")) {
                stream = FileInputStream(File(path))
                extractor = MediaExtractor()
                extractor.setDataSource(stream.fd)
                session.extractor = extractor
                session.fileStream = stream
                return
            }
        } catch (e: Exception) {
            try { extractor?.release() } catch (_: Exception) {}
            try { stream?.close() } catch (_: Exception) {}
            Log.w(TAG, "extractor path fallback failed: ${e.javaClass.simpleName}")
        }
        throw PlayerException("Could not open audio file")
    }

    private fun selectAudioTrack(session: Session) {
        val extractor = session.extractor!!
        // Some extractors expose the same FLAC/WAV content as two
        // tracks (normal PCM + float PCM, same track-id). Prefer a
        // compressed track over raw, and the non-float variant over
        // the float one: float is exactly where vendor decoders lie.
        var best = -1
        var bestFormat: MediaFormat? = null
        var bestScore = Int.MIN_VALUE
        for (i in 0 until extractor.trackCount) {
            val format = try {
                extractor.getTrackFormat(i)
            } catch (_: Exception) {
                continue
            }
            val mime = format.getString(MediaFormat.KEY_MIME)?.lowercase() ?: continue
            if (!mime.startsWith("audio/")) continue
            var score = 0
            if (mime != "audio/raw") score += 4
            val enc = optInt(format, "pcm-encoding", AudioFormat.ENCODING_PCM_16BIT)
            if (enc != AudioFormat.ENCODING_PCM_FLOAT) score += 2
            if (score > bestScore) {
                bestScore = score
                best = i
                bestFormat = format
                session.mime = mime
            }
        }
        if (best < 0 || bestFormat == null) {
            throw PlayerException("No audio track found")
        }
        session.audioTrackIndex = best
        session.trackFormat = bestFormat
        extractor.selectTrack(best)
        Log.i(
            TAG,
            "selected track $best/${extractor.trackCount} ${session.mime} " +
                "rate=${optInt(bestFormat, MediaFormat.KEY_SAMPLE_RATE, 0)} " +
                "ch=${optInt(bestFormat, MediaFormat.KEY_CHANNEL_COUNT, 0)} " +
                "enc=${optInt(bestFormat, "pcm-encoding", -1)}",
        )

        val durationUs = optLong(bestFormat, MediaFormat.KEY_DURATION, 0L)
        if (durationUs > 0) {
            synchronized(lock) {
                if (session.gen == generation) durationMsState = durationUs / 1000L
            }
        }
        if (bestFormat.containsKey("crypto-mode") || bestFormat.containsKey("crypto-default-size")) {
            throw PlayerException("Protected audio is not supported")
        }
    }

    private fun seekExtractor(session: Session, targetMs: Long) {
        val extractor = session.extractor ?: return
        try {
            // SEEK_TO_CLOSEST_SYNC was added in API 26; on API 24-25 the
            // native extractor does not understand mode 2, so use the
            // previous sync sample there instead of a seek that silently fails.
            val mode = if (Build.VERSION.SDK_INT >= 26) {
                MediaExtractor.SEEK_TO_CLOSEST_SYNC
            } else {
                MediaExtractor.SEEK_TO_PREVIOUS_SYNC
            }
            extractor.seekTo(targetMs * 1000L, mode)
        } catch (_: Exception) {
            try {
                extractor.seekTo(targetMs * 1000L, MediaExtractor.SEEK_TO_PREVIOUS_SYNC)
            } catch (_: Exception) {
            }
        }
    }

    /**
     * Create + configure + start the decoder, with graceful retries. Some vendor
     * codecs reject a float-output request or a large max-input-size even though
     * they decode the stream fine as PCM16; each retry uses a fresh codec instance
     * because a failed configure leaves the old one in an undefined state.
     */
    private fun startCodecOrPassthrough(session: Session) {
        val trackFormat = session.trackFormat!!
        // Raw PCM (WAV, or FLAC exposed as raw by some extractors):
        // samples already are PCM in the format's declared encoding.
        // Sending them through a decoder whose pcm-encoding we
        // overwrite (float/16) misinterprets 24-bit samples as
        // near-zero/NaN. Pass through and convert ourselves, which
        // handles 8/16/24-packed/32/float exactly.
        if (session.mime == "audio/raw") {
            session.rawPassthrough = true
            Log.i(TAG, "raw PCM passthrough")
            return
        }
        // (requestFloat, maxInputSize or 0 for "leave the format as-is")
        val attempts = if (session.forcePcm16) {
            listOf(false to MAX_INPUT_SIZE_BYTES, false to 0)
        } else {
            listOf(
                true to MAX_INPUT_SIZE_BYTES,
                false to MAX_INPUT_SIZE_BYTES,
                false to 0,
            )
        }
        var lastFailure: Exception? = null
        for ((requestFloat, maxInputSize) in attempts) {
            if (!isCurrent(session.gen)) return
            var codec: MediaCodec? = null
            try {
                codec = MediaCodec.createDecoderByType(session.mime)
                val format = MediaFormat()
                copyFormat(trackFormat, format)
                if (Build.VERSION.SDK_INT >= 24) {
                    // KEY_PCM_ENCODING was added in API 24; the literal key also
                    // avoids any field-reference issue on the oldest devices.
                    format.setInteger(
                        "pcm-encoding",
                        if (requestFloat) {
                            AudioFormat.ENCODING_PCM_FLOAT
                        } else {
                            AudioFormat.ENCODING_PCM_16BIT
                        },
                    )
                }
                if (maxInputSize > 0) {
                    val existing = optInt(trackFormat, MediaFormat.KEY_MAX_INPUT_SIZE, 0)
                    format.setInteger(
                        MediaFormat.KEY_MAX_INPUT_SIZE,
                        max(existing, maxInputSize),
                    )
                }
                codec.configure(format, null, null, 0)
                codec.start()
                session.codec = codec
                return
            } catch (e: Exception) {
                lastFailure = e
                Log.w(
                    TAG,
                    "codec attempt float=$requestFloat maxInput=$maxInputSize failed " +
                        "for ${session.mime}: ${e.javaClass.simpleName}",
                )
                try {
                    codec?.release()
                } catch (_: Exception) {
                }
            }
        }
        // WAV / raw PCM on a device without a usable raw decoder: the extractor
        // samples already are PCM, so play them directly.
        if (session.mime == "audio/raw") {
            session.rawPassthrough = true
            Log.i(TAG, "using raw PCM passthrough (no raw decoder)")
            return
        }
        Log.w(TAG, "no decoder for ${session.mime}: ${lastFailure?.javaClass?.simpleName}")
        throw PlayerException("Unsupported audio format")
    }

    private fun copyFormat(from: MediaFormat, to: MediaFormat) {
        // MediaFormat has no public copy constructor, and key enumeration
        // (getKeys) only exists on API 29+, so copy the known keys a decoder
        // needs by name. This covers csd-0/1/2 (AAC/Opus/Vorbis/FLAC setup
        // data) and the format-specific hints vendor codecs look for.
        for (key in STRING_FORMAT_KEYS) {
            try {
                if (from.containsKey(key)) from.getString(key)?.let { to.setString(key, it) }
            } catch (_: Exception) {
            }
        }
        for (key in INT_FORMAT_KEYS) {
            try {
                if (from.containsKey(key)) to.setInteger(key, from.getInteger(key))
            } catch (_: Exception) {
            }
        }
        for (key in LONG_FORMAT_KEYS) {
            try {
                if (from.containsKey(key)) to.setLong(key, from.getLong(key))
            } catch (_: Exception) {
            }
        }
        for (key in BUFFER_FORMAT_KEYS) {
            try {
                if (from.containsKey(key)) {
                    from.getByteBuffer(key)?.let { to.setByteBuffer(key, it.duplicate()) }
                }
            } catch (_: Exception) {
            }
        }
    }

    // ------------------------------------------------------------------ decode loops

    /**
     * Common gate checked between decode steps: handles a pending seek, blocks
     * while paused (once prepared), and reports when this source is finished
     * (superseded / stopped / released). Returns true if decoding should proceed.
     */
    private fun gateBeforeDecode(session: Session): Boolean {
        while (true) {
            if (!isCurrent(session.gen)) return false
            val seekTarget: Long?
            val shouldWait: Boolean
            synchronized(lock) {
                seekTarget = takePendingSeekLocked(session.gen)
                shouldWait = seekTarget == null && session.preparedFired &&
                    !playWhenReadyFlag && !completedFlag
                if (shouldWait) {
                    try {
                        lock.wait()
                    } catch (_: InterruptedException) {
                        if (released) return false
                    }
                }
            }
            if (seekTarget != null) {
                if (performSeek(session, seekTarget)) {
                    // Seek landed on/past the end: completion already fired and
                    // the session is parked in the completed state.
                    return waitInCompletedState(session)
                }
                continue
            }
            if (!shouldWait) return isCurrent(session.gen)
            // Woke from the paused wait: re-check seek / play / generation.
        }
    }

    /**
     * Perform a seek on the worker thread. Returns true when the target is at or
     * past the end and the completion path was taken instead.
     */
    private fun performSeek(session: Session, rawTargetMs: Long): Boolean {
        val duration = durationMsState
        val target = if (duration > 0) rawTargetMs.coerceIn(0L, duration) else max(0L, rawTargetMs)
        if (duration > 0 && target >= duration) {
            pauseAndFlushQuietly(session.track)
            synchronized(lock) {
                positionBaseMs = duration
                lastReportedPositionMs = duration
                writtenFrames = 0L
                playedFrames = 0L
                trackStarted = false
            }
            session.framesWrittenToTrack = 0L
            fireCompletionOnce(session)
            return true
        }
        seekExtractor(session, target)
        try {
            session.codec?.flush()
        } catch (e: Exception) {
            throw PlayerException("Could not seek in this file")
        }
        pauseAndFlushQuietly(session.track)
        session.engine?.reset()
        session.resampler.reset()
        session.seekTargetMs = target
        session.awaitingFirstPts = true
        session.framesWrittenToTrack = 0L
        synchronized(lock) {
            completedFlag = false
            positionBaseMs = target
            lastReportedPositionMs = target
            writtenFrames = 0L
            playedFrames = 0L
            trackStarted = false
            // Snapshot the head after the flush so later deltas count only audio
            // played after the seek, whatever the OEM does with the head value.
            lastHeadRaw = headRawQuietly(session.track)
        }
        Log.i(TAG, "seek to ${target}ms")
        return false
    }

    private fun headRawQuietly(track: AudioTrack?): Long = try {
        (track?.playbackHeadPosition?.toLong() ?: 0L) and 0xFFFF_FFFFL
    } catch (_: IllegalStateException) {
        0L
    }

    private fun fireCompletionOnce(session: Session) {
        val shouldFire = synchronized(lock) {
            if (!released && session.gen == generation && !completedFlag) {
                completedFlag = true
                preparingFlag = false
                trackStarted = false
                true
            } else {
                false
            }
        }
        if (shouldFire) {
            Log.i(TAG, "playback completed")
            postCompletion(session.gen)
        }
    }

    /**
     * After completion the codec/track are kept so seek-back and replay work
     * without reopening the file. Parks until seek / play-restart / new source /
     * stop / release. Returns true if decoding should resume (a seek happened).
     */
    private fun waitInCompletedState(session: Session): Boolean {
        while (true) {
            if (!isCurrent(session.gen)) return false
            val seekTarget: Long?
            synchronized(lock) {
                seekTarget = takePendingSeekLocked(session.gen)
                if (seekTarget == null) {
                    try {
                        lock.wait()
                    } catch (_: InterruptedException) {
                        if (released) return false
                    }
                }
            }
            if (seekTarget != null) {
                return !performSeek(session, seekTarget)
            }
        }
    }

    private fun runCodecLoop(session: Session) {
        val codec = session.codec!!
        val extractor = session.extractor!!
        val info = MediaCodec.BufferInfo()
        var inputEos = false
        var outputEos = false
        var lastProgressMs = SystemClock.elapsedRealtime()
        var inputEosAtMs = 0L

        while (isCurrent(session.gen)) {
            if (!gateBeforeDecode(session)) return
            // gateBeforeDecode may have seeked: reset EOS bookkeeping if the
            // extractor was rewound under us. performSeek clears completedFlag;
            // detect a fresh seek via awaitingFirstPts after EOS.
            if ((inputEos || outputEos) && session.awaitingFirstPts &&
                !synchronized(lock) { completedFlag }
            ) {
                inputEos = false
                outputEos = false
                lastProgressMs = SystemClock.elapsedRealtime()
            }
            if (outputEos) {
                if (drainTrackToCompletion(session)) {
                    // Seeked back from the completed state: decode again.
                    inputEos = false
                    outputEos = false
                    lastProgressMs = SystemClock.elapsedRealtime()
                    continue
                }
                return
            }

            // ---- feed one input buffer if the codec wants one ----
            if (!inputEos) {
                val inputIndex = try {
                    codec.dequeueInputBuffer(0)
                } catch (e: Exception) {
                    throw PlayerException("Could not decode audio")
                }
                if (inputIndex >= 0) {
                    val inputBuffer = codec.getInputBuffer(inputIndex)
                        ?: throw PlayerException("Could not decode audio")
                    inputBuffer.clear()
                    val sampleSize = try {
                        extractor.readSampleData(inputBuffer, 0)
                    } catch (e: Exception) {
                        // Typically a sample larger than the codec input buffer.
                        Log.w(TAG, "readSampleData failed: ${e.javaClass.simpleName}")
                        throw PlayerException("Could not decode audio")
                    }
                    if (sampleSize < 0) {
                        codec.queueInputBuffer(
                            inputIndex, 0, 0, 0L, MediaCodec.BUFFER_FLAG_END_OF_STREAM,
                        )
                        inputEos = true
                        inputEosAtMs = SystemClock.elapsedRealtime()
                    } else {
                        if (extractor.sampleFlags and MediaExtractor.SAMPLE_FLAG_ENCRYPTED != 0) {
                            throw PlayerException("Protected audio is not supported")
                        }
                        val ptsUs = max(0L, extractor.sampleTime)
                        codec.queueInputBuffer(inputIndex, 0, sampleSize, ptsUs, 0)
                        extractor.advance()
                    }
                    lastProgressMs = SystemClock.elapsedRealtime()
                }
            }

            // ---- take one output buffer (short timeout keeps seek/pause snappy) ----
            val outputIndex = try {
                codec.dequeueOutputBuffer(info, DEQUEUE_TIMEOUT_US)
            } catch (e: Exception) {
                throw PlayerException("Could not decode audio")
            }
            when {
                outputIndex == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> {
                    onOutputFormat(session, codec.outputFormat)
                    lastProgressMs = SystemClock.elapsedRealtime()
                }
                outputIndex == MediaCodec.INFO_TRY_AGAIN_LATER -> {
                    val now = SystemClock.elapsedRealtime()
                    if (inputEos && now - inputEosAtMs > EOS_OUTPUT_TIMEOUT_MS) {
                        // Truncated file / codec never signals EOS: finish with
                        // what was decoded instead of hanging forever.
                        Log.w(TAG, "codec EOS timeout; completing with decoded audio")
                        outputEos = true
                    } else if (!inputEos && now - lastProgressMs > NO_PROGRESS_TIMEOUT_MS) {
                        throw PlayerException("Could not decode audio")
                    }
                }
                outputIndex >= 0 -> {
                    lastProgressMs = SystemClock.elapsedRealtime()
                    val isEos = info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0
                    val isConfig = info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0
                    try {
                        if (info.size > 0 && !isConfig) {
                            if (session.track == null) {
                                // Some codecs deliver audio without a preceding
                                // format-changed event; use the current format.
                                onOutputFormat(session, codec.outputFormat)
                            }
                            val buffer = codec.getOutputBuffer(outputIndex)
                                ?: throw PlayerException("Could not decode audio")
                            buffer.position(info.offset)
                            buffer.limit(info.offset + info.size)
                            refinePositionFromPts(session, info.presentationTimeUs)
                            validateDeclaredEncoding(session, buffer, info.size)
                            val frames = convertToStereo(session, buffer, info.size)
                            if (frames > 0) {
                                writeStereo(session, frames)
                            }
                        }
                    } finally {
                        try {
                            codec.releaseOutputBuffer(outputIndex, false)
                        } catch (_: Exception) {
                        }
                    }
                    if (isEos) {
                        outputEos = true
                        inputEosAtMs = SystemClock.elapsedRealtime()
                    }
                }
                else -> {
                    // INFO_OUTPUT_BUFFERS_CHANGED (deprecated) and anything else: ignore.
                }
            }
        }
    }

    /**
     * Trust samples, not declarations. While a float-declared stream
     * is unvalidated, inspect each buffer: implausible float data
     * (huge/NaN/denormal-dominated — integer bytes in disguise)
     * triggers a PCM16 renegotiation; plausible signal validates the
     * stream; silence just keeps validating the next buffer, bounded
     * so a silent intro cannot stall playback.
     */
    private fun validateDeclaredEncoding(session: Session, buffer: ByteBuffer, byteCount: Int) {
        if (session.encodingValidated) return
        if (session.sourceEncoding != AudioFormat.ENCODING_PCM_FLOAT) {
            session.encodingValidated = true
            return
        }
        val count = byteCount / 4
        if (count <= 0) return
        if (session.validationScratch.size < count) {
            session.validationScratch = FloatArray(count)
        }
        val view = buffer.duplicate()
        view.order(ByteOrder.nativeOrder())
        view.asFloatBuffer().get(session.validationScratch, 0, count)
        val stats = PcmNegotiation.floatStats(session.validationScratch, 0, count)
        if (!PcmNegotiation.floatPlausible(stats)) {
            if (session.forcePcm16) {
                // Already renegotiated once; do not loop forever.
                session.encodingValidated = true
                Log.w(TAG, "float output still implausible after PCM16 renegotiation")
                return
            }
            throw RenegotiateException()
        }
        session.validationBuffers++
        if (!PcmNegotiation.needsMoreEvidence(stats) ||
            session.validationBuffers >= MAX_VALIDATION_BUFFERS
        ) {
            session.encodingValidated = true
            Log.i(TAG, "codec float output validated (${session.validationBuffers} buffers)")
        }
    }

    private fun runRawLoop(session: Session) {
        val extractor = session.extractor!!
        val format = session.trackFormat!!
        // Raw format describes the PCM directly.
        onOutputFormat(session, format)
        while (isCurrent(session.gen)) {
            if (!gateBeforeDecode(session)) return
            if (Build.VERSION.SDK_INT >= 26) {
                try {
                    val sampleBytes = extractor.sampleSize
                    if (sampleBytes > session.rawBuffer.capacity()) {
                        session.rawBuffer =
                            ByteBuffer.allocateDirect(sampleBytes.toInt())
                    }
                } catch (_: Throwable) {
                    // getSampleSize is only a sizing hint; the fixed buffer
                    // below still handles ordinary WAV chunks.
                }
            }
            session.rawBuffer.clear()
            val sampleSize = try {
                extractor.readSampleData(session.rawBuffer, 0)
            } catch (e: Exception) {
                throw PlayerException("Could not decode audio")
            }
            if (sampleSize < 0) {
                if (drainTrackToCompletion(session)) continue
                return
            }
            if (extractor.sampleFlags and MediaExtractor.SAMPLE_FLAG_ENCRYPTED != 0) {
                throw PlayerException("Protected audio is not supported")
            }
            refinePositionFromPts(session, extractor.sampleTime)
            extractor.advance()
            session.rawBuffer.position(0)
            session.rawBuffer.limit(sampleSize)
            val frames = convertToStereo(session, session.rawBuffer, sampleSize)
            if (frames > 0) writeStereo(session, frames)
        }
    }

    /**
     * The first decoded buffer after a start/seek carries the true position of
     * the sync sample we landed on, which can be a little before the requested
     * target. Adopt it when it is plausibly close; ignore wild container PTS
     * offsets (e.g. MPEG-TS) that would corrupt the position.
     */
    private fun refinePositionFromPts(session: Session, ptsUs: Long) {
        if (!session.awaitingFirstPts) return
        session.awaitingFirstPts = false
        if (ptsUs < 0) return
        val ptsMs = ptsUs / 1000L
        if (abs(ptsMs - session.seekTargetMs) <= PTS_REFINE_WINDOW_MS) {
            synchronized(lock) {
                if (session.gen == generation && writtenFrames == 0L) {
                    positionBaseMs = ptsMs
                    lastReportedPositionMs = ptsMs
                }
            }
        }
    }

    /**
     * EOS: everything decoded has been written; wait until the track has
     * actually played it (head reaches written frames) before completing, so
     * the tail is never cut off. Returns true if a seek restarted decoding.
     */
    private fun drainTrackToCompletion(session: Session): Boolean {
        var lastHeadAdvanceAtMs = SystemClock.elapsedRealtime()
        var lastPlayed = -1L
        while (isCurrent(session.gen)) {
            val seekTarget: Long?
            val playing: Boolean
            val played: Long
            val written: Long
            synchronized(lock) {
                seekTarget = takePendingSeekLocked(session.gen)
                playing = playWhenReadyFlag
                pollHeadLocked()
                played = playedFrames
                written = writtenFrames
                if (seekTarget == null && (!playing || played < written)) {
                    try {
                        lock.wait(if (playing) 10L else 0L)
                    } catch (_: InterruptedException) {
                        if (released) return false
                    }
                }
            }
            if (seekTarget != null) {
                // Seek back into the track resumes decoding; seek to the end
                // parks in the completed state so a later seek-back still works.
                return if (performSeek(session, seekTarget)) {
                    waitInCompletedState(session)
                } else {
                    true
                }
            }
            if (!playing) {
                lastHeadAdvanceAtMs = SystemClock.elapsedRealtime()
                continue
            }
            ensureTrackPlaying(session)
            if (written == 0L || played >= written) break
            if (played != lastPlayed) {
                lastPlayed = played
                lastHeadAdvanceAtMs = SystemClock.elapsedRealtime()
            } else if (SystemClock.elapsedRealtime() - lastHeadAdvanceAtMs > HEAD_STALL_TIMEOUT_MS) {
                // A few OEM tracks stop the head a handful of frames short at
                // EOS; completing beats hanging in "playing" forever.
                Log.w(TAG, "playback head stalled at EOS ($played/$written); completing")
                break
            }
        }
        if (!isCurrent(session.gen)) return false
        pauseAndFlushQuietly(session.track)
        synchronized(lock) {
            if (durationMsState > 0) {
                positionBaseMs = durationMsState
                lastReportedPositionMs = durationMsState
            }
        }
        fireCompletionOnce(session)
        return waitInCompletedState(session)
    }

    // ------------------------------------------------------------------ output format / track

    /**
     * First output format: create DSP + track and fire onPrepared (fast start:
     * before the first write). Later format changes with a different rate /
     * channel count / encoding recreate track + DSP, draining the old track
     * first when playing so queued audio is not dropped, and preserving params
     * and the current position as the new base.
     */
    private fun onOutputFormat(session: Session, format: MediaFormat) {
        val rate = optInt(format, MediaFormat.KEY_SAMPLE_RATE, session.sourceRate)
        val channels = optInt(format, MediaFormat.KEY_CHANNEL_COUNT, session.sourceChannels)
        val encoding = optInt(format, "pcm-encoding", AudioFormat.ENCODING_PCM_16BIT)
        val mask = optInt(format, "channel-mask", 0)
        if (rate !in MIN_SAMPLE_RATE..MAX_SAMPLE_RATE || channels !in 1..MAX_CHANNELS) {
            throw PlayerException("Unsupported audio format")
        }
        val unchanged = session.track != null && rate == session.sourceRate &&
            channels == session.sourceChannels && encoding == session.sourceEncoding &&
            mask == session.channelMask
        if (unchanged) return

        val isFirst = session.track == null
        if (!isFirst) {
            Log.i(
                TAG,
                "output format changed: ${session.sourceRate}Hz/${session.sourceChannels}ch" +
                    " -> ${rate}Hz/${channels}ch enc=$encoding",
            )
            drainOldTrack(session)
            if (!isCurrent(session.gen)) return
        }

        // Snapshot the position on the OLD track/rate before swapping anything.
        val positionSnapshotMs = if (isFirst) {
            null
        } else {
            synchronized(lock) {
                pollHeadLocked()
                computePositionLocked()
            }
        }

        session.sourceRate = rate
        session.sourceChannels = channels
        session.sourceEncoding = encoding
        session.channelMask = mask
        computeDownmix(session)

        val created = createTrackWithFallbacks(rate)
        // DSP runs at the track rate (after any fallback resample), so its
        // filter tunings are always correct for the samples it processes.
        val engine = DspEngine(created.rate)
        val track = created.track
        val oldTrack = session.track
        session.track = track
        session.trackEncoding = created.encoding
        session.engine = engine
        session.framesWrittenToTrack = 0L
        session.resampler.reset()
        synchronized(lock) {
            engine.params = storedParams
            if (session.gen == generation) {
                dspEngineRef = engine
                sampleRateState = rate
                currentTrack = track
                trackRate = created.rate
                trackStarted = false
                if (positionSnapshotMs != null) {
                    // Position continues from where the old track had played to.
                    positionBaseMs = positionSnapshotMs
                    lastReportedPositionMs = positionSnapshotMs
                }
                writtenFrames = 0L
                playedFrames = 0L
                lastHeadRaw = headRawQuietly(track)
            }
        }
        if (oldTrack != null && oldTrack !== track) {
            pauseAndFlushQuietly(oldTrack)
            try {
                oldTrack.stop()
            } catch (_: IllegalStateException) {
            }
            try {
                oldTrack.release()
            } catch (_: Exception) {
            }
        }

        if (!session.preparedFired) {
            session.preparedFired = true
            val duration: Long
            synchronized(lock) {
                if (session.gen == generation) {
                    preparedFlag = true
                    preparingFlag = false
                }
                duration = durationMsState
            }
            val prepareMs = SystemClock.elapsedRealtime() - session.request.requestedAtMs
            Log.i(
                TAG,
                "prepared in ${prepareMs}ms: ${session.mime} ${rate}Hz ${channels}ch " +
                    "enc=$encoding trackEnc=${session.trackEncoding} " +
                    "trackRate=${created.rate} duration=${duration}ms",
            )
            postPrepared(session.gen, duration)
        }
    }

    /** Wait for the old track to play out its queue before a format-change swap. */
    private fun drainOldTrack(session: Session) {
        val deadline = SystemClock.elapsedRealtime() + FORMAT_DRAIN_TIMEOUT_MS
        while (isCurrent(session.gen) && SystemClock.elapsedRealtime() < deadline) {
            val playing: Boolean
            val played: Long
            val written: Long
            val seekPending: Boolean
            synchronized(lock) {
                playing = playWhenReadyFlag
                seekPending = hasPendingSeekLocked(session.gen)
                pollHeadLocked()
                played = playedFrames
                written = writtenFrames
                if (playing && !seekPending && played < written) {
                    try {
                        lock.wait(10L)
                    } catch (_: InterruptedException) {
                        if (released) return
                    }
                }
            }
            if (!playing || seekPending || played >= written) return
        }
    }

    /**
     * Track creation with ordered fallbacks: float at the source rate, PCM16 at
     * the source rate, then float / PCM16 resampled to 48 kHz for devices that
     * reject an unusual source rate outright. The caller publishes the
     * successful rate/encoding atomically with the track swap.
     */
    private class CreatedTrack(val track: AudioTrack, val rate: Int, val encoding: Int)

    private fun createTrackWithFallbacks(sourceRate: Int): CreatedTrack {
        // Never hand a hi-res rate to a slower mixer: some OEM HALs
        // accept a 96/192 kHz float track, advance the head, and
        // output silence. Above the native output rate we resample
        // ourselves (windowed-sinc) to the native rate / 48 kHz.
        val nativeRate = try {
            AudioTrack.getNativeOutputSampleRate(AudioManager.STREAM_MUSIC)
        } catch (_: Exception) {
            0
        }
        val chosenRate = PcmNegotiation.chooseTrackRate(sourceRate, nativeRate)
            .coerceIn(MIN_DSP_SAMPLE_RATE, MAX_DSP_SAMPLE_RATE)
        if (chosenRate != sourceRate) {
            Log.i(
                TAG,
                "hi-res source ${sourceRate}Hz -> track ${chosenRate}Hz " +
                    "(native=$nativeRate, HQ resample)",
            )
        }
        val attempts = mutableListOf<Pair<Int, Int>>()
        attempts += chosenRate to AudioFormat.ENCODING_PCM_FLOAT
        attempts += chosenRate to AudioFormat.ENCODING_PCM_16BIT
        if (chosenRate != FALLBACK_SAMPLE_RATE) {
            attempts += FALLBACK_SAMPLE_RATE to AudioFormat.ENCODING_PCM_FLOAT
            attempts += FALLBACK_SAMPLE_RATE to AudioFormat.ENCODING_PCM_16BIT
        }
        for ((rate, encoding) in attempts) {
            val track = tryCreateTrack(rate, encoding)
            if (track != null) {
                if (rate != sourceRate || encoding != AudioFormat.ENCODING_PCM_FLOAT) {
                    Log.i(TAG, "AudioTrack fallback: ${rate}Hz enc=$encoding (source ${sourceRate}Hz)")
                }
                return CreatedTrack(track, rate, encoding)
            }
        }
        throw PlayerException("Could not start audio output")
    }

    private fun tryCreateTrack(rate: Int, encoding: Int): AudioTrack? {
        val bytesPerFrame = 2 * if (encoding == AudioFormat.ENCODING_PCM_FLOAT) 4 else 2
        val minBufferBytes = try {
            AudioTrack.getMinBufferSize(rate, AudioFormat.CHANNEL_OUT_STEREO, encoding)
        } catch (_: Exception) {
            return null
        }
        if (minBufferBytes <= 0) return null
        val minFrames = minBufferBytes / bytesPerFrame
        // ~200ms of headroom, at least twice the minimum, at most one second:
        // enough to ride out decode jitter without adding audible seek latency.
        val bufferFrames = max(minFrames, min(max(minFrames * 2, rate / 5), rate))
        val bufferBytes = bufferFrames * bytesPerFrame
        var track: AudioTrack? = null
        try {
            track = if (Build.VERSION.SDK_INT >= 26) {
                AudioTrack.Builder()
                    .setAudioAttributes(
                        AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                            .build(),
                    )
                    .setAudioFormat(
                        AudioFormat.Builder()
                            .setEncoding(encoding)
                            .setSampleRate(rate)
                            .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                            .build(),
                    )
                    .setBufferSizeInBytes(bufferBytes)
                    .setTransferMode(AudioTrack.MODE_STREAM)
                    .build()
            } else {
                @Suppress("DEPRECATION")
                AudioTrack(
                    AudioManager.STREAM_MUSIC,
                    rate,
                    AudioFormat.CHANNEL_OUT_STEREO,
                    encoding,
                    bufferBytes,
                    AudioTrack.MODE_STREAM,
                )
            }
            if (track.state != AudioTrack.STATE_INITIALIZED) {
                track.release()
                return null
            }
            return track
        } catch (e: Exception) {
            Log.w(TAG, "AudioTrack create ${rate}Hz enc=$encoding failed: ${e.javaClass.simpleName}")
            try {
                track?.release()
            } catch (_: Exception) {
            }
            return null
        }
    }

    private fun ensureTrackPlaying(session: Session) {
        val track = session.track ?: return
        val shouldPlay = synchronized(lock) {
            if (playWhenReadyFlag && session.gen == generation && !trackStarted) {
                trackStarted = true
                true
            } else {
                false
            }
        }
        if (shouldPlay) {
            try {
                track.play()
            } catch (_: IllegalStateException) {
            }
        }
    }

    // ------------------------------------------------------------------ PCM conversion

    private fun computeDownmix(session: Session) {
        val channels = session.sourceChannels
        val left = FloatArray(channels)
        val right = FloatArray(channels)
        val mask = session.channelMask
        val maskBits = (0 until 31).filter { mask and (1 shl it) != 0 }
        if (channels > 2 && mask != 0 && maskBits.size == channels) {
            // PCM channel order follows ascending mask bits on Android.
            for ((index, bit) in maskBits.withIndex()) {
                val (l, r) = channelCoefficients(1 shl bit)
                left[index] = l
                right[index] = r
            }
        } else {
            // Conventional layouts when no (usable) mask is reported.
            val layout: List<Pair<Float, Float>> = when (channels) {
                1 -> listOf(1f to 1f)
                2 -> listOf(1f to 0f, 0f to 1f)
                3 -> listOf(1f to 0f, 0f to 1f, CENTER to CENTER)
                4 -> listOf(1f to 0f, 0f to 1f, SURROUND to 0f, 0f to SURROUND)
                5 -> listOf(
                    1f to 0f, 0f to 1f, CENTER to CENTER,
                    SURROUND to 0f, 0f to SURROUND,
                )
                6 -> listOf(
                    1f to 0f, 0f to 1f, CENTER to CENTER, LFE to LFE,
                    SURROUND to 0f, 0f to SURROUND,
                )
                7 -> listOf(
                    1f to 0f, 0f to 1f, CENTER to CENTER, LFE to LFE,
                    CENTER to CENTER, SURROUND to 0f, 0f to SURROUND,
                )
                8 -> listOf(
                    1f to 0f, 0f to 1f, CENTER to CENTER, LFE to LFE,
                    SURROUND to 0f, 0f to SURROUND, SURROUND to 0f, 0f to SURROUND,
                )
                else -> List(channels) { i ->
                    when (i) {
                        0 -> 1f to 0f
                        1 -> 0f to 1f
                        else -> 0.5f to 0.5f
                    }
                }
            }
            for (i in 0 until channels) {
                left[i] = layout[i].first
                right[i] = layout[i].second
            }
        }
        session.leftCoef = left
        session.rightCoef = right
        // Headroom so a loud 5.1 mix does not clip before the DSP limiter.
        session.downmixGain = if (channels > 2) 0.7f else 1f
    }

    private fun channelCoefficients(channelBit: Int): Pair<Float, Float> = when (channelBit) {
        AudioFormat.CHANNEL_OUT_FRONT_LEFT,
        AudioFormat.CHANNEL_OUT_BACK_LEFT,
        AudioFormat.CHANNEL_OUT_SIDE_LEFT,
        AudioFormat.CHANNEL_OUT_TOP_FRONT_LEFT,
        AudioFormat.CHANNEL_OUT_TOP_BACK_LEFT,
        -> if (channelBit == AudioFormat.CHANNEL_OUT_FRONT_LEFT) 1f to 0f else SURROUND to 0f
        AudioFormat.CHANNEL_OUT_FRONT_RIGHT,
        AudioFormat.CHANNEL_OUT_BACK_RIGHT,
        AudioFormat.CHANNEL_OUT_SIDE_RIGHT,
        AudioFormat.CHANNEL_OUT_TOP_FRONT_RIGHT,
        AudioFormat.CHANNEL_OUT_TOP_BACK_RIGHT,
        -> if (channelBit == AudioFormat.CHANNEL_OUT_FRONT_RIGHT) 0f to 1f else 0f to SURROUND
        AudioFormat.CHANNEL_OUT_FRONT_CENTER,
        AudioFormat.CHANNEL_OUT_BACK_CENTER,
        AudioFormat.CHANNEL_OUT_TOP_CENTER,
        -> CENTER to CENTER
        AudioFormat.CHANNEL_OUT_LOW_FREQUENCY -> LFE to LFE
        AudioFormat.CHANNEL_OUT_FRONT_LEFT_OF_CENTER -> 0.85f to 0.3f
        AudioFormat.CHANNEL_OUT_FRONT_RIGHT_OF_CENTER -> 0.3f to 0.85f
        else -> 0.5f to 0.5f
    }

    /**
     * Convert one decoded buffer (any channel count, float/16/8/24/32-bit PCM)
     * into interleaved stereo float in [Session.stereoBuffer]. Returns frames.
     * [buffer] position/limit must already bracket the PCM bytes.
     */
    private fun convertToStereo(session: Session, buffer: ByteBuffer, byteCount: Int): Int {
        val channels = session.sourceChannels
        val bytesPerSample = PcmNegotiation.bytesPerSample(session.sourceEncoding)
        val frames = byteCount / (channels * bytesPerSample)
        if (frames <= 0) return 0
        if (session.stereoBuffer.size < frames * 2) {
            session.stereoBuffer = FloatArray(frames * 2)
        }
        val out = session.stereoBuffer
        // MediaCodec output is native byte order; ByteBuffer defaults to
        // big-endian, which would turn every sample into noise if not set.
        buffer.order(ByteOrder.nativeOrder())

        if (channels == 2 && session.sourceEncoding == AudioFormat.ENCODING_PCM_FLOAT) {
            buffer.asFloatBuffer().get(out, 0, frames * 2)
            return frames
        }
        if (channels == 2 && bytesPerSample == 2) {
            val shorts = buffer.asShortBuffer()
            for (i in 0 until frames * 2) {
                out[i] = shorts.get(i) / 32768f
            }
            return frames
        }
        if (channels == 1 && session.sourceEncoding == AudioFormat.ENCODING_PCM_FLOAT) {
            val floats = buffer.asFloatBuffer()
            for (frame in 0 until frames) {
                val sample = floats.get(frame)
                out[frame * 2] = sample
                out[frame * 2 + 1] = sample
            }
            return frames
        }
        if (channels == 1 && bytesPerSample == 2) {
            val shorts = buffer.asShortBuffer()
            for (frame in 0 until frames) {
                val sample = shorts.get(frame) / 32768f
                out[frame * 2] = sample
                out[frame * 2 + 1] = sample
            }
            return frames
        }

        // Generic path: read every channel as float, then downmix.
        val leftCoef = session.leftCoef
        val rightCoef = session.rightCoef
        val gain = session.downmixGain
        val start = buffer.position()
        for (frame in 0 until frames) {
            var left = 0f
            var right = 0f
            val frameOffset = start + frame * channels * bytesPerSample
            for (channel in 0 until channels) {
                val sample = readSample(
                    buffer,
                    frameOffset + channel * bytesPerSample,
                    session.sourceEncoding,
                    bytesPerSample,
                )
                left += sample * leftCoef[channel]
                right += sample * rightCoef[channel]
            }
            out[frame * 2] = left * gain
            out[frame * 2 + 1] = right * gain
        }
        return frames
    }

    private fun readSample(
        buffer: ByteBuffer,
        offset: Int,
        encoding: Int,
        bytesPerSample: Int,
    ): Float {
        return when (bytesPerSample) {
            1 -> ((buffer.get(offset).toInt() and 0xFF) - 128) / 128f
            2 -> buffer.getShort(offset) / 32768f
            3 -> {
                // 24-bit packed, little-endian (native order on all Android ABIs).
                val value = (buffer.get(offset).toInt() and 0xFF) or
                    ((buffer.get(offset + 1).toInt() and 0xFF) shl 8) or
                    (buffer.get(offset + 2).toInt() shl 16)
                value / 8388608f
            }
            else -> if (encoding == AudioFormat.ENCODING_PCM_FLOAT) {
                buffer.getFloat(offset)
            } else {
                // 32-bit integer PCM.
                buffer.getInt(offset) / 2147483648f
            }
        }
    }

    // ------------------------------------------------------------------ writing

    /**
     * Run DSP over [frames] stereo frames in [Session.stereoBuffer] and write
     * them to the track. Blocks (via wait/notify) while paused, abandons the
     * remainder on seek/stop/new source, and never uses a blocking track write,
     * so control operations stay prompt even with a full track buffer.
     */
    private fun writeStereo(session: Session, frames: Int) {
        val engine = session.engine ?: return
        var data = session.stereoBuffer
        var frameCount = frames
        val rate = synchronized(lock) { trackRate }
        if (rate > 0 && rate != session.sourceRate) {
            // Device rejected the source rate (or it is outside the DSP
            // range): resample first so DSP runs at the track rate.
            val needed = session.resampler.outputFrames(frames, session.sourceRate, rate)
            if (session.resampleBuffer.size < needed * 2) {
                session.resampleBuffer = FloatArray(needed * 2)
            }
            frameCount = session.resampler.process(
                session.stereoBuffer, frames, session.sourceRate, rate, session.resampleBuffer,
            )
            data = session.resampleBuffer
            if (frameCount <= 0) return
        }
        engine.process(data, frameCount)

        // Clamp before the track: float values beyond +-1 clip unpredictably in
        // some vendor mixers, and PCM16 conversion needs the clamp anyway.
        for (i in 0 until frameCount * 2) {
            val sample = data[i]
            data[i] = when {
                sample > 1f -> 1f
                sample < -1f -> -1f
                sample.isNaN() -> 0f
                else -> sample
            }
        }

        var offsetFrames = 0
        var retriedAsPcm16 = false
        while (offsetFrames < frameCount) {
            // State gate: pause waits here holding the buffer offset, so resume
            // continues exactly; seek/stop/new source abandon the remainder.
            synchronized(lock) {
                while (isCurrentLocked(session.gen) && !hasPendingSeekLocked(session.gen) &&
                    !playWhenReadyFlag
                ) {
                    try {
                        lock.wait()
                    } catch (_: InterruptedException) {
                        if (released) return
                    }
                }
                if (!isCurrentLocked(session.gen) || hasPendingSeekLocked(session.gen)) return
            }
            val track = session.track ?: return
            val remainingFrames = frameCount - offsetFrames
            val writtenNow: Int = try {
                if (session.trackEncoding == AudioFormat.ENCODING_PCM_FLOAT) {
                    val floatsWritten = track.write(
                        data, offsetFrames * 2, remainingFrames * 2,
                        AudioTrack.WRITE_NON_BLOCKING,
                    )
                    if (floatsWritten < 0) floatsWritten else floatsWritten / 2
                } else {
                    if (session.shortBuffer.size < frameCount * 2) {
                        session.shortBuffer = ShortArray(frameCount * 2)
                    }
                    for (i in 0 until remainingFrames * 2) {
                        session.shortBuffer[i] =
                            (data[offsetFrames * 2 + i] * 32767f).roundToInt()
                                .coerceIn(-32768, 32767).toShort()
                    }
                    val shortsWritten = track.write(
                        session.shortBuffer, 0, remainingFrames * 2,
                        AudioTrack.WRITE_NON_BLOCKING,
                    )
                    if (shortsWritten < 0) shortsWritten else shortsWritten / 2
                }
            } catch (e: IllegalStateException) {
                if (!isCurrent(session.gen)) return
                throw PlayerException("Could not start audio output")
            }
            when {
                writtenNow > 0 -> {
                    offsetFrames += writtenNow
                    session.framesWrittenToTrack += writtenNow
                    synchronized(lock) {
                        writtenFrames += writtenNow
                        pollHeadLocked()
                    }
                    // Fast start: begin playback as soon as the first frames
                    // are queued instead of waiting to fill the whole buffer.
                    ensureTrackPlaying(session)
                }
                writtenNow == 0 -> {
                    // Track buffer full: wait briefly for it to drain. Any
                    // control operation notifies and is re-checked above.
                    synchronized(lock) {
                        try {
                            lock.wait(WRITE_WAIT_MS)
                        } catch (_: InterruptedException) {
                            if (released) return
                        }
                    }
                }
                else -> {
                    // Negative AudioTrack error code. A float track that fails
                    // before a single frame was accepted gets one PCM16 retry
                    // with a fresh track; anything else is a clean error.
                    if (!retriedAsPcm16 &&
                        session.trackEncoding == AudioFormat.ENCODING_PCM_FLOAT &&
                        session.framesWrittenToTrack == 0L
                    ) {
                        retriedAsPcm16 = true
                        Log.w(TAG, "float AudioTrack write failed ($writtenNow); retrying PCM16")
                        recreateTrackAsPcm16(session)
                    } else {
                        Log.w(TAG, "AudioTrack write failed: $writtenNow")
                        throw PlayerException("Could not start audio output")
                    }
                }
            }
        }
    }

    private fun isCurrentLocked(gen: Int): Boolean = !released && gen == generation

    private fun recreateTrackAsPcm16(session: Session) {
        val rate = synchronized(lock) { trackRate }
        val newTrack = tryCreateTrack(rate, AudioFormat.ENCODING_PCM_16BIT)
            ?: throw PlayerException("Could not start audio output")
        val oldTrack = session.track
        session.track = newTrack
        session.trackEncoding = AudioFormat.ENCODING_PCM_16BIT
        session.framesWrittenToTrack = 0L
        synchronized(lock) {
            if (session.gen == generation) {
                currentTrack = newTrack
                trackStarted = false
                writtenFrames = 0L
                playedFrames = 0L
                lastHeadRaw = headRawQuietly(newTrack)
            }
        }
        if (oldTrack != null) {
            pauseAndFlushQuietly(oldTrack)
            try {
                oldTrack.stop()
            } catch (_: IllegalStateException) {
            }
            try {
                oldTrack.release()
            } catch (_: Exception) {
            }
        }
    }

    // ------------------------------------------------------------------ format helpers

    private fun optInt(format: MediaFormat, key: String, fallback: Int): Int = try {
        if (format.containsKey(key)) format.getInteger(key) else fallback
    } catch (_: Exception) {
        fallback
    }

    private fun optLong(format: MediaFormat, key: String, fallback: Long): Long = try {
        if (!format.containsKey(key)) {
            fallback
        } else {
            try {
                format.getLong(key)
            } catch (_: Exception) {
                format.getInteger(key).toLong()
            }
        }
    } catch (_: Exception) {
        fallback
    }

    private companion object {
        private const val TAG = "SamavaPlayback"
        private const val DEQUEUE_TIMEOUT_US = 10_000L
        private const val WRITE_WAIT_MS = 5L
        private const val RELEASE_JOIN_TIMEOUT_MS = 1000L
        private const val MAX_INPUT_SIZE_BYTES = 256 * 1024
        private const val RAW_BUFFER_BYTES = 256 * 1024
        private const val FALLBACK_SAMPLE_RATE = 48_000
        private const val MIN_SAMPLE_RATE = 4_000
        private const val MAX_SAMPLE_RATE = 384_000
        private const val MIN_DSP_SAMPLE_RATE = 8_000
        private const val MAX_DSP_SAMPLE_RATE = 192_000
        private const val MAX_CHANNELS = 32
        private const val PTS_REFINE_WINDOW_MS = 2_000L
        private const val EOS_OUTPUT_TIMEOUT_MS = 5_000L
        private const val NO_PROGRESS_TIMEOUT_MS = 15_000L
        private const val HEAD_STALL_TIMEOUT_MS = 1_000L
        private const val FORMAT_DRAIN_TIMEOUT_MS = 1_500L
        private const val MAX_VALIDATION_BUFFERS = 24
        private const val CENTER = 0.7071f
        private const val SURROUND = 0.7071f
        private const val LFE = 0.5f

        private val STRING_FORMAT_KEYS = arrayOf("mime", "language")
        private val INT_FORMAT_KEYS = arrayOf(
            "sample-rate", "channel-count", "channel-mask", "bitrate",
            "max-input-size", "aac-profile", "is-adts",
            "encoder-delay", "encoder-padding", "profile", "level",
            "max-bitrate", "sample-size",
        )
        private val LONG_FORMAT_KEYS = emptyArray<String>()
        private val BUFFER_FORMAT_KEYS = arrayOf("csd-0", "csd-1", "csd-2")
    }
}

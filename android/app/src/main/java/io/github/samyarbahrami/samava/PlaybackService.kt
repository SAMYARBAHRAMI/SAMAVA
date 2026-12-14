package io.github.samyarbahrami.samava

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.net.Uri
import android.os.Binder
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import kotlin.random.Random

/**
 * Foreground playback service — own decode + own DSP architecture.
 *
 * Repeat-failure history (owner's phone, many builds): the previous
 * MediaPlayer + session audiofx chain (Equalizer / BassBoost /
 * Virtualizer / EnvironmentalReverb / DynamicsProcessing) kept
 * pausing by itself after tap-to-play and Sound Studio was inaudible,
 * despite staged attach, poisoned-stage blame, watchdogs and
 * automatic Play presses. That architecture depended on each OEM's
 * audiofx implementation for both audibility and stability.
 *
 * This rewrite removes that dependency entirely, for every phone:
 * [PcmPlayer] decodes with MediaExtractor + MediaCodec (framework
 * codecs, broad format support), runs Samava's own [DspEngine]
 * (5-band EQ 60/250/1k/4k/12k, Bass, Width, Reverb, Auto EQ with
 * automatic spatial only while Auto EQ is on, limiter) on the PCM,
 * and writes to AudioTrack with USAGE_MEDIA so the platform routes
 * to speaker / wired / Bluetooth / USB identically. No audiofx, no
 * MODIFY_AUDIO_SETTINGS, no staged attach, no pause watchdog, no
 * route-specific FX scaling: the same arithmetic runs everywhere.
 *
 * Kept behavior: foreground service + MediaSession + MediaStyle
 * notification, audio focus with ducking and delayed-grant wait,
 * pause on ACTION_AUDIO_BECOMING_NOISY (never auto-play on
 * reconnect), wrap-around queue, previous-restarts-after-3s,
 * mutually exclusive shuffle/repeat, invalid tracks skipped on
 * auto-advance (a manually tapped bad track stops with one named
 * error, never silently jumps), restore last track paused at its
 * saved position, EN/FA notification strings, widget sync.
 */
class PlaybackService : Service() {

    interface Listener {
        fun onStateChanged()
        fun onError(message: String)
    }

    inner class LocalBinder : Binder() {
        val service: PlaybackService get() = this@PlaybackService
    }

    private val binder = LocalBinder()
    var listener: Listener? = null

    private lateinit var store: Store
    private var player: PcmPlayer? = null
    private var session: MediaSession? = null
    private var audioManager: AudioManager? = null
    private var focusRequest: AudioFocusRequest? = null
    private var hasFocus = false
    private var ducked = false
    private var resumeOnFocusGain = false
    private val handler = Handler(Looper.getMainLooper())

    var queue: List<Track> = emptyList()
        private set
    var queueIndex: Int = -1
        private set
    var shuffle: Boolean = false
        private set
    var repeat: Boolean = false
        private set
    private var shuffleSeed: Long = Random.nextLong()
    private var playOrder: List<Int> = emptyList()
    private var orderPos: Int = -1
    private var consecutiveErrors = 0

    /** User intent: playback should be audible (or become audible). */
    var playWhenPrepared: Boolean = false
        private set
    private var stopped = false
    private var pendingSeekMs: Int? = null
    private var startedAtMs = 0L
    private var playGeneration = 0
    private var manualTap = false
    private var sourceLoaded = false
    private var wakeLock: PowerManager.WakeLock? = null
    private var seekCounter = 0

    val currentTrack: Track? get() = queue.getOrNull(queueIndex)
    val orderPosition: Int get() = orderPos
    val playOrderSnapshot: List<Int> get() = playOrder
    val isPlaying: Boolean get() = player?.isPlaying == true
    val isPreparing: Boolean get() = player?.isPreparing == true
    val hasPlayer: Boolean get() = player != null && sourceLoaded
    val durationMs: Int
        get() = (player?.durationMs ?: 0L)
            .coerceIn(0L, Int.MAX_VALUE.toLong()).toInt()
    val positionMs: Int
        get() = (player?.positionMs ?: 0L)
            .coerceIn(0L, Int.MAX_VALUE.toLong()).toInt()
    var restorePositionMs: Int = 0
        private set
    private var restoreUri: String? = null
    private var lastSavedUri: String? = null
    val displayPositionMs: Int
        get() = TransitionLogic.displayPositionMs(
            hasPlayer, isPreparing, pendingSeekMs, positionMs, restorePositionMs,
        )
    val msSinceStart: Long
        get() = if (startedAtMs > 0L) {
            SystemClock.elapsedRealtime() - startedAtMs
        } else {
            Long.MAX_VALUE
        }
    val isWaitingForAudioFocus: Boolean
        get() = TransitionLogic.isWaitingForFocus(
            resumeOnFocusGain, isPlaying, isPreparing, playWhenPrepared,
        )
    private val wantsPlaying: Boolean
        get() = TransitionLogic.wantsPlaying(
            isPlaying, isPreparing, playWhenPrepared, resumeOnFocusGain,
        )

    /** Own DSP is always available — no device effect to fail. */
    val fxAvailable: Boolean get() = true

    // Effective (manual + automatic) values actually running in the
    // DSP, for the Sound Studio label. Before a player exists these
    // fall back to the static FxMath estimate.
    val effectiveEqDb: FloatArray
        get() = player?.dspEngine?.effectiveEqDb
            ?: FxMath.effectiveEqDb(store.eqDb, store.autoEq, store.autoStrength)
    val effectiveBassDb: Float
        get() = player?.dspEngine?.effectiveBassDb
            ?: FxMath.effectiveBassDb(store.bassDb, store.autoEq, store.autoStrength)
    val effectiveWidthPercent: Float
        get() = player?.dspEngine?.effectiveWidthPercent
            ?: FxMath.effectiveWidthPercent(
                store.widthPercent, store.autoEq, store.autoStrength,
            )
    val effectiveReverbPercent: Float
        get() = player?.dspEngine?.effectiveReverbPercent
            ?: FxMath.effectiveReverbPercent(
                store.reverbPercent, store.autoEq, store.autoStrength,
            )

    private var notificationActive = false
    private var startedForeground = false
    val isStartedForeground: Boolean get() = startedForeground && notificationActive
    private var lastNotifyKey: String? = null
    private var lastWidgetKey: String? = null
    private var widgetUpdateRunnable: Runnable? = null

    private val focusListener = AudioManager.OnAudioFocusChangeListener { change ->
        handler.post { onFocusChange(change) }
    }

    private val noisyReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            if (intent?.action != AudioManager.ACTION_AUDIO_BECOMING_NOISY) return
            // Headphones unplugged / Bluetooth disconnected: pause and
            // cancel any pending resume, so music never restarts
            // through the speaker. Reconnect never auto-plays.
            if (wantsPlaying || resumeOnFocusGain || playWhenPrepared) {
                pause(TransitionLogic.PauseSource.NOISY)
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        store = Store(this)
        shuffle = store.shuffle
        repeat = store.repeat && !shuffle
        store.lastTrack()?.let { last ->
            queue = listOf(last)
            queueIndex = 0
            playOrder = listOf(0)
            orderPos = 0
            restorePositionMs = store.lastPositionMs
            restoreUri = last.uri
            lastSavedUri = last.uri
        }
        audioManager = getSystemService(AUDIO_SERVICE) as? AudioManager
        createChannel()
        setupSession()
        val noisyFilter = IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY)
        try {
            if (Build.VERSION.SDK_INT >= 33) {
                registerReceiver(noisyReceiver, noisyFilter, Context.RECEIVER_NOT_EXPORTED)
            } else {
                registerReceiver(noisyReceiver, noisyFilter)
            }
        } catch (e: Exception) {
            Log.w(TAG, "registerReceiver(noisy) failed", e)
        }
    }

    override fun onBind(intent: Intent?): IBinder = binder

    /**
     * Partial wake lock while playback is intended: a foreground
     * service alone does not keep the CPU awake, and on some OEMs
     * screen-off suspend starves the decode worker feeding the
     * ~200 ms AudioTrack buffer (gaps that look like self-pauses).
     * Held only while playing/preparing/waiting, released on pause,
     * stop, error and destroy. WAKE_LOCK is already declared.
     */
    private fun updateWakeLock() {
        val want = wantsPlaying && !stopped
        try {
            if (want) {
                val lock = wakeLock ?: (getSystemService(POWER_SERVICE)
                    as? PowerManager)?.newWakeLock(
                    PowerManager.PARTIAL_WAKE_LOCK, "Samava:playback",
                )?.apply { setReferenceCounted(false) }
                    .also { wakeLock = it }
                if (lock != null && !lock.isHeld) lock.acquire(12 * 60 * 60 * 1000L)
            } else if (wakeLock?.isHeld == true) {
                wakeLock?.release()
            }
        } catch (e: Exception) {
            Log.w(TAG, "wake lock update failed", e)
        }
    }

    fun savePositionSnapshot() {
        if (!::store.isInitialized) return
        if (hasPlayer && currentTrack != null) {
            savePositionForCurrent(displayPositionMs)
        }
    }

    private fun savePositionForCurrent(positionMs: Int) {
        val track = currentTrack ?: return
        if (track.uri == lastSavedUri) {
            store.saveLastPosition(positionMs)
        } else {
            store.saveLastTrack(track, positionMs)
            lastSavedUri = track.uri
        }
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        CoverArt.trimMemory(level)
        if (LifecycleLogic.severeTrim(level)) savePositionSnapshot()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        startedForeground = true
        val hadNotification = notificationActive
        if (!(intent?.action == ACTION_ENSURE_FOREGROUND && notificationActive)) {
            startForegroundWithNotification()
        }
        val coldSingleTrackSkip =
            (intent?.action == ACTION_NEXT || intent?.action == ACTION_PREV) &&
                !hadNotification && !hasPlayer && queue.size <= 1 &&
                !isPlaying && !isPreparing
        if (!coldSingleTrackSkip) {
            when (intent?.action) {
                ACTION_PLAY_PAUSE -> togglePlayPause()
                ACTION_NEXT -> next(auto = false)
                ACTION_PREV -> previous()
                ACTION_STOP -> stopPlayback()
            }
        }
        if (queue.isEmpty() || coldSingleTrackSkip) {
            notificationActive = false
            startedForeground = false
            lastNotifyKey = null
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        playGeneration++
        handler.removeCallbacksAndMessages(null)
        try { unregisterReceiver(noisyReceiver) } catch (_: Exception) {}
        try {
            if (::store.isInitialized) {
                if (hasPlayer && currentTrack != null) {
                    savePositionForCurrent(displayPositionMs)
                }
                store.widgetPlaying = false
                store.widgetWaiting = false
            }
            lastWidgetKey = null
            SamavaWidget.updateAll(this)
        } catch (e: Exception) {
            Log.w(TAG, "onDestroy persistence failed", e)
        } finally {
            try { if (wakeLock?.isHeld == true) wakeLock?.release() } catch (_: Exception) {}
            wakeLock = null
            player?.release()
            player = null
            sourceLoaded = false
            try { session?.release() } catch (_: Exception) {}
            session = null
            abandonFocus()
        }
        super.onDestroy()
    }

    // ---- queue / transport -------------------------------------------

    fun setQueueAndPlay(tracks: List<Track>, startIndex: Int, shufflePlay: Boolean = false) {
        if (tracks.isEmpty()) return
        consecutiveErrors = 0
        stopped = false
        restoreUri = null
        restorePositionMs = 0
        queue = tracks
        queueIndex = -1
        if (shufflePlay) {
            shuffle = true
            repeat = false
            store.shuffle = true
            store.repeat = false
            shuffleSeed = Random.nextLong()
        }
        rebuildOrder()
        val start = startIndex.coerceIn(0, tracks.lastIndex)
        orderPos = if (shuffle) playOrder.indexOf(start).coerceAtLeast(0) else start
        playAt(orderPos, manual = true)
    }

    fun setShuffle(on: Boolean) {
        shuffle = on
        if (on) repeat = false
        store.shuffle = shuffle
        store.repeat = repeat
        if (on) shuffleSeed = Random.nextLong()
        rebuildOrder()
        notifyState()
    }

    fun setRepeat(on: Boolean) {
        repeat = on
        if (on) shuffle = false
        store.shuffle = shuffle
        store.repeat = repeat
        rebuildOrder()
        notifyState()
    }

    private fun rebuildOrder() {
        playOrder = if (shuffle && queue.isNotEmpty()) {
            val rest = queue.indices.shuffled(Random(shuffleSeed)).toMutableList()
            if (queueIndex in queue.indices) {
                rest.remove(queueIndex)
                rest.add(0, queueIndex)
            }
            rest
        } else {
            queue.indices.toList()
        }
        orderPos = playOrder.indexOf(queueIndex).let { if (it < 0) 0 else it }
    }

    fun togglePlayPause() {
        if (wantsPlaying) pause(TransitionLogic.PauseSource.USER) else resume()
    }

    fun pause(
        source: TransitionLogic.PauseSource = TransitionLogic.PauseSource.USER,
        fromFocusLoss: Boolean = false,
    ) {
        Log.i(TAG, "pause source=$source msSinceStart=" +
            "${if (startedAtMs > 0) SystemClock.elapsedRealtime() - startedAtMs else -1}")
        playWhenPrepared = false
        if (!fromFocusLoss) resumeOnFocusGain = false
        player?.playWhenReady = false
        player?.pause()
        if (hasPlayer && currentTrack != null) {
            savePositionForCurrent(displayPositionMs)
        }
        notifyState()
    }

    fun resume(origin: TransitionLogic.ResumeOrigin = TransitionLogic.ResumeOrigin.USER) {
        stopped = false
        if (queue.isEmpty()) return
        if (!hasPlayer) {
            val seek = if (currentTrack?.uri == restoreUri) restorePositionMs else 0
            if (orderPos !in playOrder.indices) rebuildOrder()
            playAt(
                orderPos,
                manual = origin == TransitionLogic.ResumeOrigin.USER,
                seekMs = seek,
            )
            return
        }
        when (requestFocus()) {
            TransitionLogic.FocusRequestOutcome.GRANTED -> {
                resumeOnFocusGain = false
                playWhenPrepared = true
                player?.playWhenReady = true
                player?.play()
                startedAtMs = SystemClock.elapsedRealtime()
            }
            TransitionLogic.FocusRequestOutcome.DELAYED -> {
                resumeOnFocusGain = true
                playWhenPrepared = true
                player?.playWhenReady = false
                if (!origin.automatic) listener?.onError("focus_delayed")
            }
            TransitionLogic.FocusRequestOutcome.FAILED -> {
                playWhenPrepared = false
                if (!origin.automatic) listener?.onError("focus")
            }
        }
        notifyState()
    }

    fun next(auto: Boolean, fromErrorSkip: Boolean = false) {
        if (queue.isEmpty() || playOrder.isEmpty()) return
        if (auto && repeat && !fromErrorSkip) {
            seekTo(0)
            if (!isPlaying) resume(TransitionLogic.ResumeOrigin.AUTOMATIC)
            return
        }
        var targetPos = orderPos + 1
        if (targetPos >= playOrder.size) {
            targetPos = 0
            if (shuffle && queue.size > 2) {
                val finished = queueIndex
                shuffleSeed = Random.nextLong()
                val fresh = queue.indices.shuffled(Random(shuffleSeed)).toMutableList()
                if (fresh.firstOrNull() == finished) {
                    val swapWith = 1 + Random.nextInt(fresh.lastIndex)
                    val tmp = fresh[0]; fresh[0] = fresh[swapWith]; fresh[swapWith] = tmp
                }
                playOrder = fresh
            }
        }
        val keepPlaying = wantsPlaying || auto
        playAt(targetPos, manual = !auto, startPaused = !keepPlaying)
    }

    fun previous() {
        if (queue.isEmpty() || playOrder.isEmpty()) return
        if (hasPlayer && displayPositionMs > 3_000) {
            seekTo(0)
            return
        }
        val targetPos = if (orderPos <= 0) playOrder.lastIndex else orderPos - 1
        playAt(targetPos, manual = true, startPaused = !wantsPlaying)
    }

    fun jumpToOrderPosition(pos: Int) {
        if (pos !in playOrder.indices) return
        consecutiveErrors = 0
        stopped = false
        playAt(pos, manual = true, startPaused = !wantsPlaying)
    }

    fun seekTo(ms: Int) {
        seekCounter++
        var target = TransitionLogic.seekTargetMs(
            ms, durationMs, currentTrack?.durationMs ?: 0L,
        )
        // Scrubbing to 100% while paused must not start the next
        // track audibly; land just before the end instead.
        if (!wantsPlaying && durationMs > 1000 && target >= durationMs) {
            target = durationMs - 500
        }
        if (hasPlayer) {
            pendingSeekMs = target
            player?.seekTo(target.toLong())
            handler.postDelayed({
                if (pendingSeekMs == target) pendingSeekMs = null
            }, 600L)
        } else {
            restorePositionMs = target
            restoreUri = currentTrack?.uri
        }
        if (currentTrack != null) savePositionForCurrent(target)
        notifyState()
    }

    fun stopPlayback() {
        if (hasPlayer && currentTrack != null) {
            savePositionForCurrent(displayPositionMs)
            restorePositionMs = displayPositionMs
            restoreUri = currentTrack?.uri
        }
        try { session?.isActive = false } catch (_: Exception) {}
        playGeneration++
        playWhenPrepared = false
        resumeOnFocusGain = false
        stopped = true
        player?.stop()
        sourceLoaded = false
        abandonFocus()
        notificationActive = false
        startedForeground = false
        lastNotifyKey = null
        try { stopForeground(STOP_FOREGROUND_REMOVE) } catch (_: Exception) {}
        notifyState()
        stopSelf()
    }

    // ---- playback core -------------------------------------------------

    private fun ensurePlayer(): PcmPlayer {
        player?.let { return it }
        val created = PcmPlayer(this)
        created.setDspParams(currentDspParams())
        created.listener = object : PcmPlayer.Listener {
            override fun onPrepared(durationMs: Long) {
                startedAtMs = SystemClock.elapsedRealtime()
                // Error budget resets only after sustained playback,
                // not at prepare: files that prepare then die
                // mid-decode must not skip-loop forever.
                val gen = playGeneration
                handler.postDelayed({
                    if (gen == playGeneration && isPlaying) consecutiveErrors = 0
                }, 8_000L)
                pendingSeekMs = null
                Log.i(TAG, "prepared durationMs=$durationMs")
                notifyState()
            }

            override fun onCompletion() {
                Log.i(TAG, "completion")
                if (!playWhenPrepared) {
                    // Explicit pause/seek-back raced the queued
                    // completion: the user wins, do not advance.
                    notifyState()
                    return
                }
                if (currentTrack != null) savePositionForCurrent(0)
                next(auto = true)
            }

            override fun onError(message: String) {
                onPlaybackError(message)
            }
        }
        player = created
        return created
    }

    private fun playAt(
        pos: Int,
        manual: Boolean,
        startPaused: Boolean = false,
        seekMs: Int = 0,
    ) {
        if (pos !in playOrder.indices) return
        orderPos = pos
        queueIndex = playOrder[pos]
        val track = currentTrack ?: return
        manualTap = manual
        stopped = false
        val generation = ++playGeneration
        pendingSeekMs = if (seekMs > 0) seekMs else null
        startedAtMs = 0L
        val p = ensurePlayer()
        p.setDspParams(currentDspParams())
        if (startPaused) {
            playWhenPrepared = false
            resumeOnFocusGain = false
            p.playWhenReady = false
            sourceLoaded = true
            p.setDataSource(Uri.parse(track.uri), seekMs.toLong())
            savePositionForCurrent(seekMs)
            notifyState()
            return
        }
        when (requestFocus()) {
            TransitionLogic.FocusRequestOutcome.GRANTED -> {
                resumeOnFocusGain = false
                playWhenPrepared = true
                p.playWhenReady = true
            }
            TransitionLogic.FocusRequestOutcome.DELAYED -> {
                resumeOnFocusGain = true
                playWhenPrepared = true
                p.playWhenReady = false
                if (manual) listener?.onError("focus_delayed")
            }
            TransitionLogic.FocusRequestOutcome.FAILED -> {
                playWhenPrepared = false
                p.playWhenReady = false
                if (manual) listener?.onError("focus")
            }
        }
        sourceLoaded = true
        try { session?.isActive = true } catch (_: Exception) {}
        // Prepare watchdog: a hung extractor/codec on one OEM must
        // surface as an error, not "Preparing…" forever. The stuck
        // player is abandoned on a background thread (its worker may
        // be wedged in a native call) and the next tap gets a fresh
        // PcmPlayer/worker.
        handler.postDelayed({
            if (generation == playGeneration && isPreparing && playWhenPrepared) {
                Log.w(TAG, "prepare timeout")
                val stuck = player
                player = null
                sourceLoaded = false
                Thread { try { stuck?.release() } catch (_: Exception) {} }
                    .apply { isDaemon = true }.start()
                onPlaybackError("prepare timeout")
            }
        }, 10_000L)
        // Fast path: decode starts immediately; first PCM is written
        // to AudioTrack as soon as it exists. Nothing (cover probe,
        // notification rebuild, FX attach) sits in front of it.
        p.setDataSource(Uri.parse(track.uri), seekMs.toLong())
        if (generation == playGeneration) {
            savePositionForCurrent(seekMs)
            notifyState()
        }
    }

    private fun onPlaybackError(message: String) {
        val track = currentTrack
        Log.w(TAG, "playback error: $message manual=$manualTap errors=$consecutiveErrors")
        if (track != null && displayPositionMs > 0) {
            restorePositionMs = displayPositionMs
            restoreUri = track.uri
        }
        sourceLoaded = false
        val wasIntended = playWhenPrepared
        playWhenPrepared = false
        resumeOnFocusGain = false
        consecutiveErrors++
        val canSkip = wasIntended && !manualTap && queue.size > 1 && consecutiveErrors <= 3
        if (canSkip) {
            next(auto = true, fromErrorSkip = true)
        } else {
            if (track != null) listener?.onError("unplayable:${track.title}")
            notifyState()
        }
    }

    // ---- Sound Studio (own DSP) ----------------------------------------

    private fun currentDspParams(): DspParams = DspParams(
        eqDb = store.eqDb.copyOf(),
        bassDb = store.bassDb,
        widthPercent = store.widthPercent,
        reverbPercent = store.reverbPercent,
        autoEq = store.autoEq,
        autoStrength = store.autoStrength,
        volume = TransitionLogic.playbackVolume(1f, ducked),
    )

    /**
     * Publish the current Sound Studio settings to the DSP: a single
     * volatile reference swap, audible on the next PCM block, on
     * every output, with no device effect to attach or fail.
     */
    fun applyFx() {
        if (!::store.isInitialized) return
        player?.setDspParams(currentDspParams())
        notifyState()
    }

    /** Stages the current settings need (banner semantics kept). */
    fun fxStagesNeeded(): Set<TransitionLogic.FxStage> {
        if (!::store.isInitialized) return emptySet()
        val needed = mutableSetOf<TransitionLogic.FxStage>()
        if (store.autoEq || store.eqDb.any { it != 0f }) {
            needed += TransitionLogic.FxStage.EQ
        }
        if (store.autoEq || store.bassDb != 0f) {
            needed += TransitionLogic.FxStage.BASS
        }
        if (store.autoEq || store.widthPercent != 100f) {
            needed += TransitionLogic.FxStage.VIRTUALIZER
        }
        if (store.autoEq) needed += TransitionLogic.FxStage.DYNAMICS
        if (store.autoEq || store.reverbPercent > 0f) {
            needed += TransitionLogic.FxStage.REVERB_AUX
        }
        return needed
    }

    /** Own DSP: every stage is always present and controlled. */
    fun fxStageStates(): Map<TransitionLogic.FxStage, Boolean> =
        TransitionLogic.FxStage.values().associateWith { true }

    // ---- audio focus -----------------------------------------------------

    private fun requestFocus(): TransitionLogic.FocusRequestOutcome {
        val am = audioManager
            ?: return TransitionLogic.FocusRequestOutcome.GRANTED
        if (hasFocus) {
            // Already holding focus (possibly ducked by a prompt):
            // a fresh GAIN request would steal focus from the
            // ducking app on every track change. The gain callback
            // that ends the duck un-ducks us.
            return TransitionLogic.FocusRequestOutcome.GRANTED
        }
        val result = try {
            if (Build.VERSION.SDK_INT >= 26) {
                val req = focusRequest ?: AudioFocusRequest.Builder(
                    AudioManager.AUDIOFOCUS_GAIN,
                )
                    .setAudioAttributes(
                        AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                            .build(),
                    )
                    .setWillPauseWhenDucked(false)
                    .setOnAudioFocusChangeListener(focusListener, handler)
                    .build()
                    .also { focusRequest = it }
                am.requestAudioFocus(req)
            } else {
                @Suppress("DEPRECATION")
                am.requestAudioFocus(
                    focusListener,
                    AudioManager.STREAM_MUSIC,
                    AudioManager.AUDIOFOCUS_GAIN,
                )
            }
        } catch (e: Exception) {
            Log.w(TAG, "requestAudioFocus failed", e)
            AudioManager.AUDIOFOCUS_REQUEST_FAILED
        }
        val outcome = TransitionLogic.focusRequestOutcome(result)
        if (outcome == TransitionLogic.FocusRequestOutcome.GRANTED) {
            hasFocus = true
        }
        return outcome
    }

    private fun abandonFocus() {
        val am = audioManager ?: return
        try {
            if (Build.VERSION.SDK_INT >= 26) {
                focusRequest?.let { am.abandonAudioFocusRequest(it) }
            } else {
                @Suppress("DEPRECATION")
                am.abandonAudioFocus(focusListener)
            }
        } catch (_: Exception) {}
        hasFocus = false
        ducked = false
    }

    private fun onFocusChange(change: Int) {
        Log.i(TAG, "audio focus change=$change")
        val decision = TransitionLogic.focusDecision(
            change, wantsPlaying, ducked, resumeOnFocusGain,
        )
        decision.hasFocus?.let { hasFocus = it }
        decision.setResumeOnGain?.let { resumeOnFocusGain = it }
        decision.setDucked?.let { target ->
            if (target != ducked) {
                ducked = target
                player?.setDspParams(currentDspParams())
            }
        }
        if (decision.pause) {
            pause(
                TransitionLogic.PauseSource.FOCUS_LOSS,
                fromFocusLoss = !decision.pauseCancelsResume,
            )
            // Transient loss arms resume-on-gain AFTER the pause
            // (pause() above must not clear it).
            if (change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT &&
                decision.setResumeOnGain == true
            ) {
                resumeOnFocusGain = true
                playWhenPrepared = true
                notifyState()
            }
        }
        if (decision.resume) resume(TransitionLogic.ResumeOrigin.AUTOMATIC)
    }

    // ---- media session / notification / widget ---------------------------

    private fun setupSession() {
        session = try {
            MediaSession(this, "Samava")
        } catch (e: Exception) {
            Log.w(TAG, "MediaSession creation failed", e)
            null
        }?.apply {
            setCallback(object : MediaSession.Callback() {
                override fun onPlay() = resume()
                override fun onPause() = pause(TransitionLogic.PauseSource.SESSION)
                override fun onSkipToNext() = next(auto = false)
                override fun onSkipToPrevious() = previous()
                override fun onSeekTo(pos: Long) =
                    seekTo(pos.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt())
                override fun onStop() = stopPlayback()
            }, handler)
            isActive = true
        }
        updateSessionMetadata(allowCoverProbe = false)
        updateSessionState()
    }

    private fun updateSessionMetadata(allowCoverProbe: Boolean = true) {
        val t = currentTrack
        if (t == null) {
            CoverArt.prioritize(null)
            return
        }
        CoverArt.prioritize(t.uri)
        val duration = if (durationMs > 0) durationMs.toLong() else t.durationMs
        val art = CoverArt.peek(t.uri)
        // Cover probe only once prepared: it must never compete with
        // the tap-to-first-sound path. Cached art shows instantly;
        // onPrepared's notifyState re-enters here and probes then.
        if (allowCoverProbe && art == null && !isPreparing &&
            !CoverArt.isKnownNoArt(t.uri)
        ) {
            val uri = t.uri
            CoverArt.load(this, uri) { bitmap ->
                if (bitmap != null && currentTrack?.uri == uri) notifyState()
            }
        }
        session?.setMetadata(
            MediaMetadata.Builder()
                .putString(
                    MediaMetadata.METADATA_KEY_TITLE,
                    Strings(::store.isInitialized && store.language == "fa")
                        .displayTitle(t.title),
                )
                .putString(MediaMetadata.METADATA_KEY_ARTIST, t.artist)
                .putString(MediaMetadata.METADATA_KEY_ALBUM, t.album)
                .apply {
                    if (art != null) {
                        putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, art)
                        putBitmap(MediaMetadata.METADATA_KEY_ART, art)
                    }
                }
                .putLong(MediaMetadata.METADATA_KEY_DURATION, duration)
                .putLong(MediaMetadata.METADATA_KEY_TRACK_NUMBER, (orderPos + 1).toLong())
                .putLong(MediaMetadata.METADATA_KEY_NUM_TRACKS, queue.size.toLong())
                .build(),
        )
    }

    private fun updateSessionState() {
        val state = when {
            isPreparing -> PlaybackState.STATE_BUFFERING
            isPlaying -> PlaybackState.STATE_PLAYING
            stopped && currentTrack != null -> PlaybackState.STATE_STOPPED
            currentTrack != null -> PlaybackState.STATE_PAUSED
            else -> PlaybackState.STATE_NONE
        }
        session?.setPlaybackState(
            PlaybackState.Builder()
                .setState(state, displayPositionMs.toLong(), if (isPlaying) 1f else 0f)
                .setActions(
                    PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or
                        PlaybackState.ACTION_PLAY_PAUSE or
                        PlaybackState.ACTION_SKIP_TO_NEXT or
                        PlaybackState.ACTION_SKIP_TO_PREVIOUS or
                        PlaybackState.ACTION_SEEK_TO or PlaybackState.ACTION_STOP,
                )
                .build(),
        )
    }

    private fun createChannel() {
        if (Build.VERSION.SDK_INT >= 26) {
            val str = Strings(::store.isInitialized && store.language == "fa")
            val channel = NotificationChannel(
                CHANNEL_ID, str.channelName, NotificationManager.IMPORTANCE_LOW,
            ).apply { description = str.channelDescription }
            try {
                (getSystemService(NOTIFICATION_SERVICE) as? NotificationManager)
                    ?.createNotificationChannel(channel)
            } catch (e: Exception) {
                Log.w(TAG, "createNotificationChannel failed", e)
            }
        }
    }

    private fun actionIntent(action: String, requestCode: Int): PendingIntent {
        val intent = Intent(this, PlaybackService::class.java).setAction(action)
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        return if (Build.VERSION.SDK_INT >= 26) {
            PendingIntent.getForegroundService(this, requestCode, intent, flags)
        } else {
            PendingIntent.getService(this, requestCode, intent, flags)
        }
    }

    private fun buildNotification(): Notification {
        val t = currentTrack
        val str = Strings(store.language == "fa")
        val contentIntent = PendingIntent.getActivity(
            this, 0,
            Intent(this, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val builder = if (Build.VERSION.SDK_INT >= 26) {
            Notification.Builder(this, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION") Notification.Builder(this)
        }
        val showPause = wantsPlaying
        val waiting = isWaitingForAudioFocus
        return builder
            .setSmallIcon(R.drawable.ic_play)
            .setContentTitle(t?.let { str.displayTitle(it.title) } ?: "Samava")
            .setContentText(
                if (waiting) str.waitingForAudio
                else t?.artist?.takeIf { it.isNotBlank() }
                    ?: t?.album?.takeIf { it.isNotBlank() }
                    ?: str.nowPlaying,
            )
            .apply { if (!t?.album.isNullOrBlank()) setSubText(t?.album) }
            .setContentIntent(contentIntent)
            .setDeleteIntent(actionIntent(ACTION_STOP, 4))
            .apply {
                t?.uri?.let { CoverArt.peek(it) }?.let { setLargeIcon(it) }
            }
            .setOngoing(wantsPlaying)
            .setOnlyAlertOnce(true)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .addAction(
                android.R.drawable.ic_media_previous, str.previous,
                actionIntent(ACTION_PREV, 1),
            )
            .addAction(
                if (showPause) {
                    android.R.drawable.ic_media_pause
                } else {
                    android.R.drawable.ic_media_play
                },
                if (showPause) str.pause else str.play,
                actionIntent(ACTION_PLAY_PAUSE, 2),
            )
            .addAction(
                android.R.drawable.ic_media_next, str.next,
                actionIntent(ACTION_NEXT, 3),
            )
            .setStyle(
                Notification.MediaStyle()
                    .setMediaSession(session?.sessionToken)
                    .setShowActionsInCompactView(0, 1, 2),
            )
            .build()
    }

    private fun startForegroundWithNotification() {
        try {
            val notification = buildNotification()
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(
                    NOTIF_ID, notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK,
                )
            } else {
                startForeground(NOTIF_ID, notification)
            }
            notificationActive = true
        } catch (e: Exception) {
            notificationActive = false
            Log.e(TAG, "startForeground failed", e)
        }
    }

    private fun updateNotification() {
        if (currentTrack == null || stopped) return
        if (!notificationActive && !wantsPlaying) return
        if (wantsPlaying) {
            startForegroundWithNotification()
        } else {
            try {
                (getSystemService(NOTIFICATION_SERVICE) as NotificationManager)
                    .notify(NOTIF_ID, buildNotification())
            } catch (e: Exception) {
                Log.e(TAG, "notify failed", e)
            }
        }
    }

    /** Single refresh point for session, notification, widget, UI. */
    private fun notifyState() {
        updateWakeLock()
        val t = currentTrack
        val key = listOf(
            t?.uri, t?.title, t?.artist, t?.album,
            isPreparing, isPlaying, playWhenPrepared, stopped,
            isWaitingForAudioFocus, wantsPlaying,
            if (isPlaying) seekCounter else displayPositionMs,
            if (durationMs > 0) durationMs else t?.durationMs,
            orderPos, queue.size,
            t?.uri?.let { CoverArt.peek(it) != null },
            if (::store.isInitialized) store.language else "",
            notificationActive,
        ).joinToString("|")
        if (key != lastNotifyKey) {
            var surfacesOk = true
            try { updateSessionMetadata() } catch (e: Exception) {
                surfacesOk = false
                Log.w(TAG, "updateSessionMetadata failed", e)
            }
            try { updateSessionState() } catch (e: Exception) {
                surfacesOk = false
                Log.w(TAG, "updateSessionState failed", e)
            }
            try { updateNotification() } catch (e: Exception) {
                surfacesOk = false
                Log.w(TAG, "updateNotification failed", e)
            }
            lastNotifyKey = if (surfacesOk) key else null
        }
        updateWidget()
        try {
            listener?.onStateChanged()
        } catch (e: Exception) {
            Log.w(TAG, "listener onStateChanged failed", e)
        }
    }

    private fun updateWidget() {
        if (!::store.isInitialized) return
        val playing = wantsPlaying && !stopped
        val waiting = isWaitingForAudioFocus && !stopped
        val t = currentTrack
        val key = "${t?.uri}|${t?.title}|${t?.artist}|${t?.album}|$playing|$waiting|${store.language}"
        if (key == lastWidgetKey) return
        lastWidgetKey = key
        store.widgetPlaying = playing
        store.widgetWaiting = waiting
        widgetUpdateRunnable?.let { handler.removeCallbacks(it) }
        val runnable = Runnable {
            widgetUpdateRunnable = null
            val cur = currentTrack
            if (!SamavaWidget.updateAll(
                    this, cur,
                    wantsPlaying && !stopped,
                    isWaitingForAudioFocus && !stopped,
                )
            ) {
                lastWidgetKey = null
            }
        }
        widgetUpdateRunnable = runnable
        handler.postDelayed(runnable, 500L)
    }

    /** Rebuild the notification/session strings (language toggle). */
    fun refreshNotification() {
        createChannel()
        lastNotifyKey = null
        notifyState()
    }

    companion object {
        private const val CHANNEL_ID = "samava_playback"
        private const val NOTIF_ID = 1001
        const val ACTION_PLAY_PAUSE = "io.github.samyarbahrami.samava.PLAY_PAUSE"
        const val ACTION_NEXT = "io.github.samyarbahrami.samava.NEXT"
        const val ACTION_PREV = "io.github.samyarbahrami.samava.PREV"
        const val ACTION_STOP = "io.github.samyarbahrami.samava.STOP"
        const val ACTION_ENSURE_FOREGROUND =
            "io.github.samyarbahrami.samava.ENSURE_FOREGROUND"
        // Log privacy: event codes and timings only — never titles,
        // artists or URIs.
        private const val TAG = "SamavaPlayback"
    }
}

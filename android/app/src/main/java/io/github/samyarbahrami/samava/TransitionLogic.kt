package io.github.samyarbahrami.samava

/**
 * Pure decision logic for track transitions and audio-focus /
 * Bluetooth-disconnect handling, kept Android-free so it is covered
 * by the JVM unit tests (see TransitionTests). PlaybackService owns
 * the MediaPlayers and executes these decisions; this file only
 * decides *what* should happen.
 *
 * Gapless, not crossfade (deliberate, "keep it light"): the next
 * track is pre-prepared near the end of the current one and handed
 * to MediaPlayer.setNextMediaPlayer(), so the framework starts it
 * the moment the current track completes — no prepare-latency gap,
 * and gapless albums stay gapless. A crossfade was rejected: it
 * needs both players audible at once with volume ramps, doubles the
 * error/focus/pause edge cases, holds a second codec for the whole
 * fade on every transition, and audibly smears exactly the album
 * transitions gapless playback preserves. The preloaded player
 * shares the current player's audio session, so the Sound Studio
 * effects (EQ/bass/width/dynamics) and the reverb tail carry across
 * the transition with no effect teardown/rebuild click.
 */
object TransitionLogic {

    /**
     * Start preparing the next track this long before the current
     * one ends. Local prepareAsync is usually well under a second,
     * but a slow SAF provider can take several; 12 s is generous
     * headroom while the second (idle, prepared) codec is held only
     * for the tail of each track, never for the whole song.
     */
    const val PRELOAD_LEAD_MS = 12_000

    /**
     * Below this much remaining time, arming a preload is pointless:
     * prepare would race the completion callback and setNextMediaPlayer
     * behaviour with an unprepared player varies by OEM. The normal
     * completion path (prepare on advance) handles it instead. A
     * short track still preloads: it is armed at track start, when
     * the full duration remains.
     */
    const val PRELOAD_MIN_REMAINING_MS = 750

    /** What the service should do about the next-track preload. */
    sealed interface PreloadPlan {
        /** No preload (and any armed one is stale): release it. */
        data object None : PreloadPlan

        /**
         * Preload play-order position [nextOrderPos]; [delayMs] > 0
         * means "wake up then and re-plan", 0 means prepare now.
         */
        data class Arm(val nextOrderPos: Int, val delayMs: Long) : PreloadPlan
    }

    /**
     * Decide the preload for the track now playing. Mirrors the
     * desktop preload rules (src/main.rs `maybe_preload_next`) plus
     * Android's wrap-around queue:
     * - repeat-one restarts in place (seek 0): nothing to preload;
     * - a single-track queue likewise;
     * - shuffle at the end of the order reshuffles for the new cycle
     *   at advance time, so the next track is not yet decided —
     *   preloading a guess would either be wasted or would have to
     *   freeze the reshuffle early; that one transition keeps the
     *   old prepare-on-advance gap;
     * - unknown duration: no reliable "near the end" moment;
     * - not actually playing (paused/preparing): no preload is held
     *   while paused; resume re-plans from the real position.
     */
    fun preloadPlan(
        queueSize: Int,
        orderSize: Int,
        orderPos: Int,
        shuffle: Boolean,
        repeat: Boolean,
        playing: Boolean,
        durationMs: Int,
        positionMs: Int,
    ): PreloadPlan {
        if (!playing || repeat) return PreloadPlan.None
        if (queueSize < 2 || orderSize < 2) return PreloadPlan.None
        if (orderPos !in 0 until orderSize) return PreloadPlan.None
        if (shuffle && orderPos >= orderSize - 1) return PreloadPlan.None
        if (durationMs <= 0) return PreloadPlan.None
        val remainingMs = durationMs - positionMs.coerceAtLeast(0)
        if (remainingMs < PRELOAD_MIN_REMAINING_MS) return PreloadPlan.None
        val nextOrderPos = (orderPos + 1) % orderSize
        val delayMs = (remainingMs - PRELOAD_LEAD_MS).coerceAtLeast(0).toLong()
        return PreloadPlan.Arm(nextOrderPos, delayMs)
    }

    /**
     * Where an fd-retry after a playback error should land. A
     * mid-track error (codec/provider died at 2:31) must resume at
     * 2:31, not restart the song; a prepare error keeps its pending
     * seek/restore point. Clamped just inside a known duration so
     * the retry does not seek past the end and instantly complete;
     * unknown duration keeps the position as-is.
     */
    fun retrySeekMs(positionMs: Int, durationMs: Long): Int {
        val pos = positionMs.coerceAtLeast(0)
        if (durationMs <= 0L) return pos
        val cap = (durationMs - 500L).coerceIn(0L, Int.MAX_VALUE.toLong()).toInt()
        return minOf(pos, cap)
    }

    // Longest seek/restore point ever honoured with no known
    // duration: 24 h (a full-day single file), far inside Int range
    // — 30 days in ms would overflow Int, which is how the old
    // unbounded value reached the player in the first place.
    const val MAX_SEEK_MS = 24 * 3600 * 1000

    /**
     * Clamp a user/session seek request. The player's real duration
     * wins, then the library duration; with neither known the
     * request is still bounded — a media-session seek to
     * Int.MAX_VALUE on an unknown-duration SAF track used to become
     * the pending/restore position verbatim, so the next play
     * seeked past the end and instantly completed/skipped instead
     * of playing the track the user asked for.
     */
    fun seekTargetMs(
        requestedMs: Int,
        playerDurationMs: Int,
        trackDurationMs: Long,
    ): Int {
        val duration = when {
            playerDurationMs > 0 -> playerDurationMs.toLong()
            trackDurationMs > 0L -> trackDurationMs
            else -> MAX_SEEK_MS.toLong()
        }
        return requestedMs.coerceIn(
            0, minOf(duration, MAX_SEEK_MS.toLong()).toInt(),
        )
    }

    /**
     * Position every surface should show (pass 36). While a player
     * is preparing its own position still reads 0, so the UI seek
     * bar/time label jumped to 0:00 for the whole Preparing window
     * even when playback was about to land on the restore point or
     * a scrub target — while the media session (which already used
     * the pending seek) showed the real landing position. The
     * pending seek wins only while preparing; once prepared the
     * player's real position is authoritative again, and with no
     * player the restore point shows. Never negative.
     */
    fun displayPositionMs(
        hasPlayer: Boolean,
        isPreparing: Boolean,
        pendingSeekMs: Int?,
        playerPositionMs: Int,
        restorePositionMs: Int,
    ): Int = when {
        !hasPlayer -> restorePositionMs
        isPreparing && pendingSeekMs != null -> pendingSeekMs
        else -> playerPositionMs
    }.coerceAtLeast(0)

    /** One silent retry step after a failed play attempt. */
    data class RetryPlan(
        val nextAttempt: Int,
        val forceFd: Boolean,
        val attachFx: Boolean,
        val delayMs: Long,
    )

    /**
     * Silent retry chain before any "could not play" message.
     *
     * Real-device report: tapping a track showed "could not play",
     * yet pressing Play a moment later played the same track. A tap
     * tears down the old player (and any gapless preload codec) and
     * immediately creates a new one; on some OEMs the codec/provider
     * resources are not yet freed, so both instant attempts (URI,
     * then fd) fail prepare even though the file is fine — and by
     * the time the user presses Play, they succeed. The chain
     * therefore escalates beyond the instant fd retry:
     * 0 (URI) -> 1 (fd, instant) -> 2 (fd, after a short delay so
     * released codecs settle) -> 3 (URI, longer delay). Effects are
     * never attached before prepare any more (see PlaybackService:
     * FX attach is deferred until after start(), so an OEM effect
     * chain cannot fail prepare at all); [RetryPlan.attachFx] now
     * only decides whether FX attach right after start or a few
     * seconds into stable playback. If even step 3 fails, the
     * service does not toast yet: it automatically performs the
     * exact Play-button press the user would make
     * ([autoPlayPressDelayMs]), because on the reporting phone
     * that press reliably started the track. Only when those
     * automatic presses are exhausted may the named toast appear.
     */
    fun retryPlan(failedAttempt: Int): RetryPlan? = when (failedAttempt) {
        0 -> RetryPlan(nextAttempt = 1, forceFd = true, attachFx = true, delayMs = 0L)
        // Settle delays trimmed (450/900 -> 250/500, 2026-12-14
        // report: "Preparing takes a bit long"): the two instant
        // attempts already gave released codecs their chance, and
        // every extra 100 ms here is 100 ms of visible Preparing
        // on a tap that is going to succeed anyway.
        1 -> RetryPlan(nextAttempt = 2, forceFd = true, attachFx = false, delayMs = 250L)
        2 -> RetryPlan(nextAttempt = 3, forceFd = false, attachFx = false, delayMs = 500L)
        else -> null
    }

    /**
     * Prepare deadline per attempt. Local MediaStore/SAF prepare
     * normally lands well under a second; the old flat 9 s meant a
     * hung provider/codec held the tap on "Preparing…" for 9 s
     * before the (historically successful) fd retry even started.
     * Early attempts fail over fast; the last attempts get more
     * time so a genuinely slow provider still gets its chance
     * before any toast.
     */
    /** Bad tracks skipped silently on automatic advance. */
    const val MAX_CONSECUTIVE_ERRORS = 3

    /**
     * Whether an automatic-advance failure (the whole retry chain
     * exhausted on a track nobody tapped) skips to the next track
     * or stops with one named toast. [consecutiveErrors] counts
     * failures since the last stable playback (the service resets
     * it only after seconds of actually playing, pass 22 — it
     * used to reset on every onPrepared, so a queue of files that
     * prepare fine and then error skipped around the wrap forever,
     * never reaching this cap). A single-track queue has nowhere
     * to skip to.
     */
    fun autoSkipAfterError(consecutiveErrors: Int, queueSize: Int): Boolean =
        queueSize > 1 && consecutiveErrors in 1 until MAX_CONSECUTIVE_ERRORS

    /**
     * Whether next(auto = true) restarts the current track for
     * repeat-one (pass 34). Completion and the completed-stall
     * advance restart; an error-skip must not. The error path
     * called the same next(auto = true), so with repeat on a
     * track whose whole retry chain had just failed was seeked
     * to 0 and resumed instead of skipped — start() on the
     * errored player fell into playAt(manual = true), replaying
     * the full retry/auto-Play chain and ending in the named
     * toast the skip exists to avoid, while the good next track
     * never played.
     */
    fun repeatRestartOnNext(
        auto: Boolean,
        repeat: Boolean,
        fromErrorSkip: Boolean,
    ): Boolean = auto && repeat && !fromErrorSkip

    fun prepareTimeoutMs(attempt: Int): Long = when (attempt) {
        0 -> 4_000L
        1 -> 3_500L
        else -> 6_000L
    }

    /**
     * Delay before automatically pressing Play for the user after
     * the whole [retryPlan] chain failed on a manually tapped
     * track, or null when no more automatic presses are allowed.
     *
     * Real-device report (twice): tap -> "Could not play", then
     * the user's own Play press starts the same track. Whatever
     * the OEM-specific cause is (codec/provider/effect resources
     * settling), the Play press is the proven-working path, so the
     * tap path now ends by literally executing it — same
     * togglePlayPause()/resume()/start() code, same player state —
     * instead of asking the user to. Presses are spaced out so
     * whatever needs to settle gets progressively more time, and
     * capped so a genuinely corrupt file still ends in one named
     * toast instead of looping forever. A user Pause during the
     * wait cancels the pending press (handled in the service).
     */
    fun autoPlayPressDelayMs(pressesAlreadyDone: Int): Long? =
        when (pressesAlreadyDone) {
            // Trimmed with the retry delays (2026-12-14 Preparing
            // report); still progressively spaced so whatever
            // needs to settle gets more time on each press.
            0 -> 350L
            1 -> 900L
            2 -> 1_800L
            else -> null
        }

    // AudioManager.AUDIOFOCUS_REQUEST_* values, mirrored like the
    // focus-change values below.
    const val FOCUS_REQUEST_FAILED = 0
    const val FOCUS_REQUEST_GRANTED = 1
    const val FOCUS_REQUEST_DELAYED = 2

    /** What one audio-focus request actually granted. */
    enum class FocusRequestOutcome { GRANTED, DELAYED, FAILED }

    /**
     * DELAYED is not a grant: the system will deliver
     * AUDIOFOCUS_GAIN when the current holder (a call) releases, and
     * playback must wait for it instead of starting over the call.
     * Unknown values fail closed.
     */
    fun focusRequestOutcome(result: Int): FocusRequestOutcome = when (result) {
        FOCUS_REQUEST_GRANTED -> FocusRequestOutcome.GRANTED
        FOCUS_REQUEST_DELAYED -> FocusRequestOutcome.DELAYED
        else -> FocusRequestOutcome.FAILED
    }

    /**
     * True while playback is armed but silent, waiting for an
     * AUDIOFOCUS_GAIN grant: either a delayed-focus request (play
     * pressed during a call) or a transient-loss pause (a call
     * interrupted playing). Both arm resumeOnGain and nothing is
     * audible, so every surface shows the same clear
     * "waiting for audio" state instead of looking plain paused —
     * and the transport button reads Pause, because tapping it
     * cancels the wait (an explicit pause clears resumeOnGain).
     * Preparing-with-play-intent is not waiting: it is about to be
     * audible and already shows Preparing/Pause.
     */
    fun isWaitingForFocus(
        resumeOnGain: Boolean,
        isPlaying: Boolean,
        isPreparing: Boolean,
        playWhenPrepared: Boolean,
    ): Boolean =
        resumeOnGain && !isPlaying && !(isPreparing && playWhenPrepared)

    /**
     * Play intent in any form: audible, preparing to be audible, or
     * waiting for focus. Drives the Pause icon, next/previous
     * staying in play mode (a skip while waiting waits for the new
     * track instead of landing paused), and the widget state.
     */
    fun wantsPlaying(
        isPlaying: Boolean,
        isPreparing: Boolean,
        playWhenPrepared: Boolean,
        resumeOnGain: Boolean,
    ): Boolean =
        isPlaying || (isPreparing && playWhenPrepared) ||
            isWaitingForFocus(resumeOnGain, isPlaying, isPreparing, playWhenPrepared)

    // AudioManager focus-change values, mirrored so this file needs
    // no Android import; PlaybackService passes the raw change int.
    const val FOCUS_GAIN = 1 // AudioManager.AUDIOFOCUS_GAIN
    const val FOCUS_LOSS = -1 // AudioManager.AUDIOFOCUS_LOSS
    const val FOCUS_LOSS_TRANSIENT = -2 // AudioManager.AUDIOFOCUS_LOSS_TRANSIENT
    const val FOCUS_LOSS_TRANSIENT_CAN_DUCK = -3 // ..._CAN_DUCK

    /**
     * The state changes one focus event must cause. Null fields mean
     * "leave unchanged" (an unknown change value, or the noisy
     * receiver, which says nothing about focus ownership).
     */
    data class FocusDecision(
        val hasFocus: Boolean?,
        val pause: Boolean,
        val pauseCancelsResume: Boolean,
        val setResumeOnGain: Boolean?,
        val setDucked: Boolean?,
        val resume: Boolean,
    )

    /**
     * Audio-focus policy (calls, navigation prompts, other players,
     * Bluetooth headset buttons all funnel through here):
     * - permanent loss: pause, never auto-resume, un-duck (a ducked
     *   volume must not survive into the next manual play);
     * - transient loss (call): pause and resume on gain, but only
     *   if playback was actually wanted — a track the user had
     *   already paused must not start after the call;
     * - can-duck (prompt): keep playing at duck volume; focus is
     *   still ours, so [FocusDecision.hasFocus] stays true and a
     *   manual resume during the duck does not re-request focus;
     * - gain: un-duck, and resume only a transient-loss pause or a
     *   delayed-focus request that has been waiting for this grant
     *   (both arm resumeOnGain; a user pause/noisy disconnect in the
     *   meantime cancels it, so the grant then only records focus).
     * Unknown change values change nothing.
     */
    fun focusDecision(
        change: Int,
        wantsPlaying: Boolean,
        ducked: Boolean,
        resumeOnGain: Boolean,
    ): FocusDecision = when (change) {
        FOCUS_LOSS -> FocusDecision(
            hasFocus = false,
            pause = true,
            pauseCancelsResume = true,
            setResumeOnGain = false,
            setDucked = if (ducked) false else null,
            resume = false,
        )
        FOCUS_LOSS_TRANSIENT -> FocusDecision(
            hasFocus = false,
            pause = true,
            // The pause must not cancel the resume it is arming.
            pauseCancelsResume = false,
            setResumeOnGain = wantsPlaying,
            setDucked = null,
            resume = false,
        )
        FOCUS_LOSS_TRANSIENT_CAN_DUCK -> FocusDecision(
            hasFocus = true,
            pause = false,
            pauseCancelsResume = false,
            setResumeOnGain = null,
            setDucked = true,
            resume = false,
        )
        FOCUS_GAIN -> FocusDecision(
            hasFocus = true,
            pause = false,
            pauseCancelsResume = false,
            setResumeOnGain = if (resumeOnGain) false else null,
            setDucked = if (ducked) false else null,
            resume = resumeOnGain,
        )
        else -> FocusDecision(
            hasFocus = null,
            pause = false,
            pauseCancelsResume = false,
            setResumeOnGain = null,
            setDucked = null,
            resume = false,
        )
    }

    /**
     * ACTION_AUDIO_BECOMING_NOISY (wired unplug / Bluetooth
     * disconnect): always pause and cancel any pending
     * resume-on-focus-gain, even if already paused for a call —
     * otherwise the end of the call would restart music through the
     * phone speaker after the headset went away. Reconnecting a
     * headset never auto-plays; the user (or its play button, via
     * the media session) resumes explicitly.
     */
    fun noisyDecision(): FocusDecision = FocusDecision(
        hasFocus = null,
        pause = true,
        pauseCancelsResume = true,
        setResumeOnGain = false,
        setDucked = null,
        resume = false,
    )

    /**
     * Whether an AudioDeviceInfo type (mirrored values; the
     * framework constants are stable) is a private/external route
     * rather than the phone speaker/earpiece. Pass 35: USB-C
     * headphones and DACs commonly enumerate as TYPE_USB_DEVICE
     * (11), not TYPE_USB_HEADSET (22), and wired amps/receivers as
     * TYPE_LINE_ANALOG (5) / TYPE_AUX_LINE (19) — none were
     * recognised, so on those routes the speaker-reduced
     * bass/width/reverb law applied (FX audibly weaker) and a
     * NOISY churn pause was never watchdog-resumed because no
     * "headset" was seen. Speaker-like external routes (HDMI,
     * dock, BLE speaker) stay excluded: after a real unplug the
     * watchdog must not restart music into a room speaker.
     */
    fun isHeadsetRouteType(type: Int): Boolean = when (type) {
        3, // TYPE_WIRED_HEADSET
        4, // TYPE_WIRED_HEADPHONES
        5, // TYPE_LINE_ANALOG
        7, // TYPE_BLUETOOTH_SCO
        8, // TYPE_BLUETOOTH_A2DP
        11, // TYPE_USB_DEVICE (USB-C headphones / DAC)
        19, // TYPE_AUX_LINE
        22, // TYPE_USB_HEADSET
        23, // TYPE_HEARING_AID
        26, // TYPE_BLE_HEADSET
        -> true
        else -> false
    }

    // ------------------------------------------------ spurious pause
    //
    // Real-device report (third in this series): after FX attach was
    // deferred until after start(), tapping a track played ~0.5 s
    // and then paused; pressing Play resumed it. Something in the
    // seconds right after a tap-start pauses playback without the
    // user asking — prime suspects are the deferred effect-chain
    // attach reconfiguring the audio route (which can surface as a
    // BECOMING_NOISY broadcast or a focus loss on some OEM stacks),
    // a stale focus-loss callback, or a media-session pause from
    // the headset stack. The exact trigger is unprovable without
    // the device, so the defence is layered and source-agnostic:
    //
    // 1. Effects attach one stage at a time, spaced out
    //    ([fxStageDelayMs]), never all five in the same instant as
    //    start(), and a stage that is followed by a pause is
    //    poisoned (skipped for the rest of the session) instead of
    //    being re-attached on every track.
    // 2. A watchdog re-checks the first seconds after every start:
    //    if playback paused itself while the user's play intent is
    //    still armed, it resumes automatically
    //    ([spuriousPauseResume]) — literally pressing Play for him,
    //    which is the proven-working recovery.
    //
    // Legitimate pauses are never fought: an explicit user pause,
    // waiting for a call to end (delayed/transient focus), and a
    // real headphone unplug (no headset route left) all stay
    // paused. Resumes are capped so a genuinely contested focus
    // cannot ping-pong forever.

    /** Who asked for the most recent pause. */
    enum class PauseSource { USER, FOCUS_LOSS, NOISY, SESSION, UNKNOWN }

    /** One deferred Sound Studio effect-attach step. */
    enum class FxStage { EQ, BASS, VIRTUALIZER, DYNAMICS, REVERB_AUX }

    /**
     * When each effect stage attaches, relative to start(). Spaced
     * so no single instant reconfigures the whole chain, and so a
     * pause can be blamed on (and poison) exactly one stage. The
     * late silent-retry attempts ([immediate] = false) keep their
     * extra plain-playback settle time before the first stage.
     */
    fun fxStageDelayMs(stage: FxStage, immediate: Boolean): Long {
        // Slightly compressed (was 500..2400 / +2500 late): Sound
        // Studio becomes fully audible sooner, stages stay spaced
        // >=400 ms apart for blame attribution, and the watchdog
        // checks below land just after each attach.
        val base = if (immediate) 0L else 1_600L
        return base + when (stage) {
            FxStage.EQ -> 400L
            FxStage.BASS -> 800L
            FxStage.VIRTUALIZER -> 1_200L
            FxStage.DYNAMICS -> 1_600L
            FxStage.REVERB_AUX -> 2_100L
        }
    }

    /**
     * Watchdog check times after a start, ms. Dense early (just
     * after each FX stage attach at 400/800/1200/1600/2100 and the
     * deferred cover probe) so a self-pause is resumed within a
     * few hundred ms — invisibly — instead of after the old gaps
     * of up to 4 s (9 s -> 13 s), during which the user saw a
     * sudden pause and rescued it by hand. Sparse tail checks to
     * 30 s cover late route/FX churn; each check is one isPlaying
     * query on the main handler, so the cost is negligible.
     */
    // Pass 3 (2026-12-14 "plays, then suddenly pauses"): checks
    // land ~150 ms AFTER each staged FX attach (400/800/1200/
    // 1600/2100 -> 550/950/1350/1750/2250) and after the deferred
    // cover probe (~4100 -> 4600). The old schedule (350/700/…/
    // 3800/5200) left a pause right after the EQ attach or the
    // cover probe visible for 300 ms-1.1 s before recovery —
    // exactly the sudden pause the user kept rescuing by hand.
    val SPURIOUS_PAUSE_CHECK_MS = longArrayOf(
        300L, 550L, 950L, 1_350L, 1_750L, 2_250L, 2_900L, 3_800L,
        4_600L, 5_800L, 6_600L, 7_500L, 11_000L, 15_000L, 21_000L,
        30_000L,
    )

    /** Only pauses inside this window after a start are spurious. */
    const val SPURIOUS_PAUSE_WINDOW_MS = 32_000L

    /**
     * A permanent focus loss landing this soon after our own
     * granted request + start, with no call active, is treated as
     * a stale callback from the previous request/abandon cycle
     * rather than another app genuinely taking audio (2026-12-14
     * report: plays, then suddenly pauses, Play by hand works).
     * The watchdog re-requests focus via resume(); a loss later
     * than this is respected like any other.
     */
    const val STALE_FOCUS_LOSS_WINDOW_MS = 2_500L

    /**
     * A media-session pause this soon after a tap-start (and only
     * the first one) is treated as headset-stack churn (e.g. an
     * AVRCP pause emitted while Bluetooth connects), not the user
     * pausing via headset a fraction of a second after tapping
     * the phone. A second session pause is always respected.
     */
    const val EARLY_SESSION_PAUSE_WINDOW_MS = 1_500L

    /** Cap on automatic resumes per start. */
    const val MAX_SPURIOUS_RESUMES = 6

    /**
     * Should the watchdog automatically press Play again?
     *
     * @param msSinceStart time since this track actually started.
     * @param source who paused (UNKNOWN = the player paused itself
     *   with no pause() call at all).
     * @param userPaused the user explicitly paused since the start.
     * @param waitingForFocusGain a call/delayed grant is pending;
     *   the AUDIOFOCUS_GAIN handler owns that resume.
     * @param headsetRoutePresent a wired/Bluetooth headset output
     *   still exists (a NOISY pause with one present is route
     *   churn, not an unplug). Evaluated at check time, so a
     *   headset that re-routed after the NOISY pause still resumes.
     * @param resumesAlready automatic resumes already spent.
     * @param staleFocusLoss service judged this FOCUS_LOSS a stale
     *   callback (see [STALE_FOCUS_LOSS_WINDOW_MS], no call active);
     *   only then may the watchdog re-request focus and resume.
     * @param earlySessionPause service judged this SESSION pause
     *   headset churn (see [EARLY_SESSION_PAUSE_WINDOW_MS], first
     *   resume only).
     */
    fun spuriousPauseResume(
        msSinceStart: Long,
        source: PauseSource,
        userPaused: Boolean,
        waitingForFocusGain: Boolean,
        headsetRoutePresent: Boolean,
        resumesAlready: Int,
        staleFocusLoss: Boolean = false,
        earlySessionPause: Boolean = false,
    ): Boolean {
        if (userPaused) return false
        // Explicit pauses are never overridden: user pauses always,
        // session/focus pauses unless the service proved them stale
        // churn in the first moments after the user's own tap.
        if (source == PauseSource.USER) return false
        if (source == PauseSource.SESSION && !earlySessionPause) return false
        if (source == PauseSource.FOCUS_LOSS && !staleFocusLoss) return false
        if (waitingForFocusGain) return false
        if (msSinceStart < 0L || msSinceStart > SPURIOUS_PAUSE_WINDOW_MS) return false
        if (resumesAlready >= MAX_SPURIOUS_RESUMES) return false
        // Real unplug: never restart through the phone speaker.
        if (source == PauseSource.NOISY && !headsetRoutePresent) return false
        return true
    }

    /**
     * A pause landing this soon after an effect stage attached
     * blames that stage: it is released and skipped for the rest
     * of the session, so the next track cannot repeat the cycle.
     */
    fun fxStageBlamed(msSinceStageAttach: Long): Boolean =
        msSinceStageAttach in 0L..800L

    /**
     * Which pause source a watchdog/stall check may blame for the
     * player currently not playing (pass 25). A pause record is
     * consumed by the resume that answered it: the watchdog
     * resume deliberately keeps the original startedAtMs (the
     * 32 s window is anchored to the tap), so a stale early
     * FOCUS_LOSS/SESSION record still read as "the" pause source
     * when the player later stopped itself with no pause() call
     * at all — and both the watchdog and the late-stall check
     * refuse those explicit sources, stranding a fake "playing"
     * state for the rest of the track. A record older than the
     * last successful start/resume (or than this start episode)
     * is therefore UNKNOWN, which is exactly what a silent
     * self-pause is. A pause at/after the last resume still
     * counts in full, so a real unplug/focus loss landing in the
     * same millisecond as a resume is never overridden.
     */
    fun pauseSourceForCheck(
        source: PauseSource,
        lastPauseAtMs: Long,
        startedAtMs: Long,
        lastResumeAtMs: Long,
    ): PauseSource =
        if (lastPauseAtMs > 0L && lastPauseAtMs >= startedAtMs &&
            lastPauseAtMs >= lastResumeAtMs
        ) {
            source
        } else {
            PauseSource.UNKNOWN
        }

    /**
     * Ms from an FX stage attach to the pause it may have caused
     * (pass 25). An explicit pause() records its own time, but a
     * silent self-pause (UNKNOWN — the prime FX-attach suspect)
     * records nothing, so blaming by lastPauseAtMs measured from
     * a stale/zero timestamp and the stage was never poisoned:
     * every later route repair / re-attach could repeat the
     * sudden pause. For UNKNOWN the detection time is the only
     * honest bound (watchdog checks land ~150 ms after each
     * staged attach, so it stays inside [fxStageBlamed]'s
     * window exactly when the attach is the suspect).
     */
    fun fxBlameMsSinceAttach(
        source: PauseSource,
        lastPauseAtMs: Long,
        detectedAtMs: Long,
        lastFxAttachAtMs: Long,
    ): Long =
        (if (source == PauseSource.UNKNOWN) detectedAtMs
        else lastPauseAtMs) - lastFxAttachAtMs

    /**
     * A manually tapped track whose whole retry chain failed
     * normally ends in one named toast — but not when the user
     * already cancelled the tap (pause during the final
     * attempt's prepare: the delayed-retry waits already land
     * silently, the exhausted chain did not), and not while a
     * call holds focus (the focus-gain resume re-enters playAt
     * and gets a fresh chain; a "could not play" toast over the
     * call was both wrong and unactionable). Pass 25.
     */
    fun suppressManualErrorToast(
        userPaused: Boolean,
        waitingForFocusGain: Boolean,
    ): Boolean = userPaused || waitingForFocusGain

    /**
     * Error code a resume() may surface as a toast, or null for
     * silence (pass 26). A manual Play press that cannot get
     * focus must explain itself, but an AUTOMATIC resume — the
     * spurious-pause watchdog, the late-stall check, or the
     * pause-during-prepare recovery pressing Play for the user —
     * must never toast: the user asked for nothing, the waiting
     * state already shows on every surface, and the stall check
     * keeps re-requesting until focus frees. Toasting there put
     * a "focus unavailable / waiting" popup over a tap that was
     * recovering by itself.
     */
    fun focusResumeError(
        automatic: Boolean,
        outcome: FocusRequestOutcome,
    ): String? = if (automatic) {
        null
    } else {
        when (outcome) {
            FocusRequestOutcome.FAILED -> "focus"
            FocusRequestOutcome.DELAYED -> "focus_delayed"
            FocusRequestOutcome.GRANTED -> null
        }
    }

    /**
     * Who asked for a resume (pass 33). The service used to pass
     * a single fromWatchdog flag that meant both "automatic"
     * (no toast, keep intent on a focus refusal) and "light"
     * (do not re-arm the watchdog / rewrite FX). The focus-wait
     * re-requests in the watchdog and the stall check are
     * automatic but must still re-arm on success, so they called
     * resume() as if manual: a FAILED re-request toasted "focus"
     * over a recovering tap and cleared play intent, stranding
     * exactly the sudden-pause recovery. AUTOMATIC separates
     * the two meanings; WATCHDOG is automatic and light.
     */
    enum class ResumeOrigin {
        USER, AUTOMATIC, WATCHDOG;

        val automatic: Boolean get() = this != USER
        val light: Boolean get() = this == WATCHDOG
    }

    /**
     * Whether the DynamicsProcessing stage will actually run
     * (pass 33): Auto EQ always, manual-only only when a boost
     * is large enough to need the limiter. One law for stage
     * creation, the engine enable, and the volume-headroom
     * fallback below — they used to be three copies.
     */
    fun dynamicsWillEnable(
        autoEq: Boolean,
        manualMaxDb: Float,
        targetBassDb: Float,
    ): Boolean {
        fun finiteOr0(v: Float) = if (v.isFinite()) v else 0f
        return autoEq ||
            maxOf(finiteOr0(manualMaxDb), finiteOr0(targetBassDb)) > 1f
    }

    /**
     * Whether player-volume headroom must cover the boosts
     * (pass 33). Headroom used to apply only when no usable
     * DynamicsProcessing existed — but a usable engine that
     * stays DISABLED (Auto off, manual boost <= 1 dB) runs no
     * limiter and no input-gain pull-down either, so a +1 dB EQ
     * band stacked with +1 dB bass had neither limiter nor
     * headroom. A failed dynamics write is the same hole until
     * the next apply retries it.
     */
    fun volumeHeadroomNeeded(
        dynamicsUsable: Boolean,
        dynamicsWillEnable: Boolean,
        dynamicsApplied: Boolean = true,
    ): Boolean =
        !dynamicsUsable || !dynamicsWillEnable || !dynamicsApplied

    /**
     * Whether an applyFx() hardware write may be recorded in the
     * fingerprint cache (pass 26). The key used to be stored
     * BEFORE the writes, so one throwing EQ/dynamics/bass-width-
     * reverb write stranded that stage at its old (or OEM
     * default) values: every later applyFx saw the unchanged key
     * and skipped the rewrite, and Sound Studio stayed inaudible
     * until an unrelated setting/route change. Only a fully
     * successful write is cacheable; a failure leaves the key
     * unset so the next resume/slider/route apply retries it.
     * Absent/uncontrolled stages count as applied here — their
     * fallbacks are part of the write and regained control
     * invalidates the key through the control listener.
     */
    fun fxApplyKeyRecordable(
        eqApplied: Boolean,
        dynamicsApplied: Boolean,
        bassWidthReverbApplied: Boolean,
    ): Boolean = eqApplied && dynamicsApplied && bassWidthReverbApplied

    /**
     * Player volume from headroom factor + ducking (pass 26).
     * One law for the playing player, the tap path, and the
     * preloaded next player (which is set directly, without
     * rewriting the playing player's volume at preload arm).
     * A non-finite factor reads as unity, never as a NaN volume.
     */
    fun playbackVolume(volumeFactor: Float, ducked: Boolean): Float {
        val factor = if (volumeFactor.isFinite()) {
            volumeFactor.coerceIn(0f, 1f)
        } else {
            1f
        }
        return factor * if (ducked) 0.25f else 1f
    }

    /**
     * Duck state after a focus request (pass 27). Ducking is only
     * cleared by the AUDIOFOCUS_GAIN that ends the prompt — but a
     * transient loss after the duck (call arrives while a prompt
     * is ducking us) leaves ducked=true with hasFocus=false, and
     * a manual resume/tap then takes focus back with a FRESH
     * grant: no gain callback follows a granted request, so the
     * 0.25 duck volume stuck for the rest of the track (music
     * suddenly quiet, FX seemingly dead). A fresh grant means we
     * displaced whoever held focus, so the duck is obsolete.
     * Already holding focus (hadFocus) keeps the duck: the
     * prompt may still be speaking. DELAYED/FAILED keep it too:
     * the eventual gain un-ducks, and a later fresh grant clears
     * it here.
     */
    fun duckAfterFocusRequest(
        ducked: Boolean,
        hadFocus: Boolean,
        outcome: FocusRequestOutcome,
    ): Boolean =
        ducked && (hadFocus || outcome != FocusRequestOutcome.GRANTED)

    /**
     * Play intent after a tap's focus request did not grant
     * (pass 27). DELAYED arms a real wait: intent must be true
     * even when the tap came from a plain-paused state, or the
     * stall check guarding a lost AUDIOFOCUS_GAIN grant saw
     * "no intent" on its first tick and disarmed itself,
     * stranding the waiting state forever. FAILED is a plain
     * paused landing (toast shown): intent must be false even
     * when the previous track was playing, or route repair /
     * stall logic kept treating the dead tap as armed.
     */
    fun playIntentAfterFocusOutcome(
        outcome: FocusRequestOutcome,
    ): Boolean = outcome != FocusRequestOutcome.FAILED

    /**
     * Play intent after resume()'s focus request FAILED
     * (pass 27). A manual Play press that was refused lands
     * plain paused (toast explains it); leaving intent armed
     * made route changes repair FX over a paused player and
     * kept stall logic judging a state nobody asked to start.
     * An automatic resume (watchdog/stall/prepare recovery)
     * keeps intent: its whole job is to keep trying until the
     * sudden pause recovers, and clearing intent would strand
     * exactly that recovery.
     */
    fun playIntentAfterResumeFocusFailure(automatic: Boolean): Boolean =
        automatic

    /**
     * Play intent after the error chain gives up (pass 27):
     * plain paused, unless a focus-gain wait is still armed —
     * that wait's gain resume re-enters playback and its stall
     * guard needs intent alive until then.
     */
    fun playIntentAfterGiveUp(waitingForFocusGain: Boolean): Boolean =
        waitingForFocusGain

    /**
     * Duration for preload planning (pass 27): the player's real
     * duration wins, but some containers report unknown (<= 0)
     * while playing even though the library knows the length.
     * Planning on 0 meant no gapless preload for the whole
     * track, so its boundary always paid a full prepare
     * (visible Preparing / gap at every transition). A stale
     * library value only shifts the arm moment; the re-plan on
     * wake and the completion path stay authoritative.
     */
    fun effectiveDurationMs(
        playerDurationMs: Int,
        trackDurationMs: Long,
    ): Int = if (playerDurationMs > 0) {
        playerDurationMs
    } else {
        trackDurationMs.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt()
    }

    /**
     * Watchdog budget exhausted but playback is still not actually
     * running and nobody legitimately paused it: hand over to the
     * silent-retry / automatic-Play-press chain instead of leaving
     * a fake "playing" state the user must rescue by hand. The
     * window is wider than [SPURIOUS_PAUSE_WINDOW_MS] because the
     * verification check after the last resume lands after it.
     */
    fun spuriousPauseGiveUp(
        msSinceStart: Long,
        source: PauseSource,
        userPaused: Boolean,
        waitingForFocusGain: Boolean,
        headsetRoutePresent: Boolean,
        resumesAlready: Int,
    ): Boolean {
        if (userPaused || waitingForFocusGain) return false
        if (source == PauseSource.USER || source == PauseSource.SESSION ||
            source == PauseSource.FOCUS_LOSS
        ) return false
        if (source == PauseSource.NOISY && !headsetRoutePresent) return false
        // Pass 31: this was a hard-coded 20 s left over from when
        // the watchdog window was shorter. Checks now run to
        // 30 s, resumes are allowed to 32 s, and the verification
        // check after a 30 s resume lands at ~31.2 s — so a
        // budget exhausted late in the window never handed over
        // and stranded a fake "playing" state, exactly what the
        // comment above says must not happen. Window + verify
        // delay + slack, still bounded well before 60 s.
        if (msSinceStart < 0L ||
            msSinceStart > SPURIOUS_PAUSE_WINDOW_MS + 2_000L
        ) return false
        return resumesAlready >= MAX_SPURIOUS_RESUMES
    }

    // ------------------------------------------------ late stall
    //
    // Pass 16: the watchdog above only covers the first
    // [SPURIOUS_PAUSE_WINDOW_MS]. Churn that can pause playback
    // also happens later — the gapless preload arm
    // (duration-12 s), a route repair, an FX slider attach — and
    // a player that stops itself at 1:00 with no pause() call at
    // all left isPlaying=true in the UI with nobody ever
    // recovering it (the user had to tap Pause, then Play). A
    // sparse stall check (one isPlaying query every
    // [STALL_CHECK_INTERVAL_MS] while play intent is armed)
    // closes that hole without extending the fragile-window
    // logic: only pauses nobody asked for recover, ever.

    /** Cadence of the late-stall check while intent is armed.
     * Pass 26: 5 s, not 10 s — a self-pause just after the 32 s
     * watchdog window sat silent for up to ~9 s before recovery,
     * long enough for the user to rescue it by hand (the exact
     * sudden-pause report). One isPlaying query per tick is
     * negligible next to playback itself. */
    const val STALL_CHECK_INTERVAL_MS = 5_000L

    /**
     * Should the late-stall check press Play again, at any point
     * in the track? Only for a pause nobody requested: UNKNOWN
     * (the player stopped itself; no pause() call since the
     * start) or NOISY with a headset route still present (route
     * churn, not an unplug). USER / SESSION / FOCUS_LOSS are
     * explicit and never overridden here — the early watchdog's
     * stale-callback exceptions stay early-only. Near the end,
     * completion owns the transition (resuming a completed
     * player would restart the track). Capped like the watchdog
     * so a player that keeps dying cannot ping-pong forever;
     * the service resets the count whenever it observes real
     * playback, so spaced-out stalls each recover.
     */
    fun lateStallResume(
        source: PauseSource,
        userPaused: Boolean,
        waitingForFocusGain: Boolean,
        headsetRoutePresent: Boolean,
        nearEnd: Boolean,
        resumesAlready: Int,
        // Service still claims playing: a self-pause. UNKNOWN
        // with the flag down is the error chain's give-up state
        // (toast shown, intent stale) — resuming there would
        // re-run the whole retry chain and re-toast on a loop.
        // NOISY went through pause(), so its flag is down by
        // design and does not need this.
        claimedPlaying: Boolean,
    ): Boolean {
        if (userPaused || waitingForFocusGain || nearEnd) return false
        if (resumesAlready >= MAX_SPURIOUS_RESUMES) return false
        return when (source) {
            PauseSource.UNKNOWN -> claimedPlaying
            PauseSource.NOISY -> headsetRoutePresent
            PauseSource.USER, PauseSource.SESSION,
            PauseSource.FOCUS_LOSS -> false
        }
    }

    /**
     * Late-stall budget exhausted but playback is still not
     * actually running and nobody legitimately paused it
     * (pass 31). The early watchdog hands this state to the
     * silent-retry / automatic-Play-press chain
     * ([spuriousPauseGiveUp]); the late stall check had no
     * equivalent — it kept ticking every 5 s, [lateStallResume]
     * kept refusing on the spent budget, and the fake
     * "playing" state stranded until the user rescued it by
     * hand. Same eligibility as a late-stall resume, with the
     * budget spent instead of remaining: explicit pauses, a
     * real unplug, a focus wait and the track end never hand
     * over, and UNKNOWN still requires the claimed-playing
     * flag so the error chain's own give-up state cannot
     * re-enter it in a loop.
     */
    fun lateStallGiveUp(
        source: PauseSource,
        userPaused: Boolean,
        waitingForFocusGain: Boolean,
        headsetRoutePresent: Boolean,
        nearEnd: Boolean,
        resumesAlready: Int,
        claimedPlaying: Boolean,
    ): Boolean {
        if (userPaused || waitingForFocusGain || nearEnd) return false
        if (resumesAlready < MAX_SPURIOUS_RESUMES) return false
        return when (source) {
            PauseSource.UNKNOWN -> claimedPlaying
            PauseSource.NOISY -> headsetRoutePresent
            PauseSource.USER, PauseSource.SESSION,
            PauseSource.FOCUS_LOSS -> false
        }
    }

    /**
     * A focus-gain wait (delayed grant, or transient-loss pause)
     * whose grant never arrives strands playback silent forever:
     * the early watchdog re-requests after 2.5 s, but only inside
     * its 32 s window, and a delayed-focus tap arms no watchdog
     * at all. The stall check re-requests on the same terms at
     * any age — only with no call active, so a genuine holder
     * still wins (the re-request then returns DELAYED again).
     */
    /**
     * Playback reached the exact end but no advance happened:
     * a NOISY churn pause landing in the completion window
     * cleared playWhenPrepared, so the completion listener
     * (correctly, for a real pause) refused to start the next
     * track, and [lateStallResume] refuses near the end. With
     * play intent still armed and nobody's explicit pause on
     * record, the stall check advances instead of stranding
     * the queue on a finished track. Explicit pauses at the
     * end (user/session/focus, real unplug) never advance.
     */
    fun completedStallAdvance(
        source: PauseSource,
        userPaused: Boolean,
        headsetRoutePresent: Boolean,
        atEnd: Boolean,
    ): Boolean {
        if (userPaused || !atEnd) return false
        return when (source) {
            PauseSource.UNKNOWN -> true
            PauseSource.NOISY -> headsetRoutePresent
            PauseSource.USER, PauseSource.SESSION,
            PauseSource.FOCUS_LOSS -> false
        }
    }

    fun staleFocusWaitExpired(
        waitingForFocusGain: Boolean,
        msWaiting: Long,
        callActive: Boolean,
    ): Boolean =
        waitingForFocusGain && !callActive && msWaiting > 2_500L

    /**
     * How long the current focus-gain wait has actually lasted
     * (pass 30). The watchdog measured it from the track start,
     * so a transient loss 20 s into a song (a voice prompt, not
     * a call — mode stays NORMAL) read as a 20 s wait and the
     * next watchdog check re-requested AUDIOFOCUS_GAIN over the
     * prompt holder almost immediately instead of letting the
     * grant arrive. The wait starts when it is armed
     * ([waitSinceMs], stamped by the service at both arming
     * sites); the pause/start stamps are only a fallback for a
     * wait armed without one, and the latest stamp wins so a
     * re-request that returns DELAYED restarts the 2.5 s grace
     * instead of re-firing on every check.
     */
    fun focusWaitMs(
        nowMs: Long,
        waitSinceMs: Long,
        lastPauseAtMs: Long,
        startedAtMs: Long,
    ): Long = (nowMs - maxOf(waitSinceMs, lastPauseAtMs, startedAtMs))
        .coerceAtLeast(0L)

    /**
     * Embedded-cover probing (MediaMetadataRetriever open of the
     * same URI) must never race MediaPlayer.prepareAsync or the
     * first moments after start() on OEM stacks — the UI path used
     * to probe immediately on tap while only the service deferred,
     * which kept the tap-fails contention alive. Cached art is
     * always fine; this gates only a fresh probe.
     */
    fun coverProbeAllowed(
        isPreparing: Boolean,
        isPlaying: Boolean,
        msSinceStart: Long,
    ): Boolean = !isPreparing && (!isPlaying || msSinceStart >= 4_000L)
    // 4 s, not 1.5 s: at 1.5 s the probe (a second open of the
    // same file) landed amid the staged FX attaches
    // (400..2100 ms) — one more contender in exactly the window
    // where the sudden-pause reports cluster. Cached art still
    // shows instantly; only a fresh probe waits for stable play.

    /**
     * Route changes used to clear poisoned FX stages immediately,
     * so Bluetooth flapping in the first seconds could resurrect
     * the very stage blamed for pausing the tap, repeatedly.
     * Poisoned stages only clear once playback is stable (or
     * plain paused, when re-attach cannot pause anything).
     * Preparing is NOT plain paused (pass 6): it is about to be
     * audible, and route churn during prepare is exactly the
     * tap-time Bluetooth connect — clearing there resurrected
     * the blamed stage for the very next start. The same gate
     * covers failed stages in the service.
     */
    fun shouldClearPoisonedFx(
        isPlaying: Boolean,
        isPreparing: Boolean = false,
        msSinceStart: Long,
    ): Boolean =
        !isPreparing &&
            (!isPlaying || msSinceStart >= SPURIOUS_PAUSE_WINDOW_MS)

    /**
     * Which effect stages the current settings actually need.
     * Creating all five on every first tap — including a
     * DynamicsProcessing insert and an aux reverb — when every
     * slider is neutral and Auto EQ is off is pure pause/inaudible
     * risk with zero audible benefit, and is a prime suspect in
     * the tap-plays-0.5 s-then-pauses report. Stages are created
     * on demand (staged, after start) when a setting first needs
     * them, and merely disabled when they stop being needed.
     *
     * @param manualEqDb manual 5-band sliders (the base)
     * @param effectiveBassDb manual + automatic bass
     * @param effectiveWidthPercent manual + automatic width
     * @param effectiveReverbPercent manual + automatic reverb
     * @param sdkInt device API level (DynamicsProcessing needs 28+;
     *   below that the Auto EQ curve folds into the Equalizer)
     */
    fun fxStagesNeeded(
        autoEq: Boolean,
        manualEqDb: FloatArray,
        effectiveBassDb: Float,
        effectiveWidthPercent: Float,
        effectiveReverbPercent: Float,
        sdkInt: Int,
    ): Set<FxStage> {
        val needed = mutableSetOf<FxStage>()
        // Pass 20: NaN must read as neutral, never as "no stage
        // needed" for a value FxMath would treat as 0/100/0, and
        // only the five real bands count (a stray sixth value the
        // EQ never applies must not conjure the dynamics insert).
        // Pass 21: infinities clamp to the range ends exactly as
        // FxMath clamps them, instead of also reading as neutral —
        // a +inf bass/width/reverb/band is a maximum request, and
        // its stage must be created.
        fun clamped(value: Float, fallback: Float, min: Float, max: Float): Float =
            if (value.isNaN()) fallback else value.coerceIn(min, max)
        val bass = clamped(effectiveBassDb, 0f, -12f, 12f)
        val width = clamped(effectiveWidthPercent, 100f, 100f, 200f)
        val reverb = clamped(effectiveReverbPercent, 0f, 0f, 60f)
        val bands = manualEqDb.take(5).map { clamped(it, 0f, -12f, 12f) }
        val manualMax = bands.maxOrNull() ?: 0f
        val manualAudible = bands.any { kotlin.math.abs(it) > 0.05f }
        // EQ carries the manual sliders, the negative-bass shelf,
        // and (pre-API-28) the folded Auto EQ curve.
        if (manualAudible || bass < -0.05f ||
            (autoEq && sdkInt < 28)
        ) {
            needed += FxStage.EQ
        }
        if (bass > 0.05f) needed += FxStage.BASS
        if (width > 100.5f) needed += FxStage.VIRTUALIZER
        // Dynamics carries the Auto EQ curve + adaptive compression
        // + limiter; manual-only boosts over 1 dB still want the
        // limiter, smaller ones do not justify the insert.
        if (sdkInt >= 28 &&
            dynamicsWillEnable(autoEq, manualMax, bass)
        ) {
            needed += FxStage.DYNAMICS
        }
        if (reverb > 0.5f) needed += FxStage.REVERB_AUX
        return needed
    }

    /** What one effect-stage attach attempt should do. */
    enum class FxAttachAction { SKIP, CREATE, RECREATE }

    /**
     * Duplicate-attach guard. Staged attaches are scheduled from
     * several paths (start, resume, route repair, slider change);
     * without this, a second scheduled attach released and
     * recreated a live, working effect mid-playback — exactly the
     * churn that can pause music or lose effect control. A stage
     * that exists and is controlled is never recreated; only a
     * control-less instance is replaced (an equal-priority
     * duplicate would never gain control). Failed/poisoned stages
     * are not retried until a route change clears them.
     */
    fun fxAttachAction(
        needed: Boolean,
        present: Boolean,
        controlled: Boolean,
        scheduled: Boolean,
        poisonedOrFailed: Boolean,
    ): FxAttachAction = when {
        !needed || poisonedOrFailed || scheduled -> FxAttachAction.SKIP
        present && controlled -> FxAttachAction.SKIP
        present -> FxAttachAction.RECREATE
        else -> FxAttachAction.CREATE
    }

    // ------------------------------------------------ pass 6 audit
    //
    // Fresh-eyes trace of tap -> Preparing -> sudden pause found
    // timer/state interactions the earlier passes had not covered:
    // duplicate watchdog arms multiplying checks and burning the
    // resume budget, FX stage schedules leaking across track
    // generations, and the transport toggle misreading the
    // waiting-for-focus state when no player existed.

    /** What one transport Play/Pause tap must do. */
    enum class ToggleAction { PAUSE, RESUME, PLAY_FROM_QUEUE, NONE }

    /**
     * Transport toggle state machine. Waiting for audio focus
     * reads Pause on every surface, so a tap there must CANCEL
     * the wait — checked first, before both other branches:
     * - with no player (a tap whose focus request was DELAYED
     *   released the old player), the old order fell into
     *   "no player -> play from queue" and re-requested focus
     *   instead of cancelling, so the wait could not be cancelled
     *   from the button that showed Pause;
     * - while preparing with playWhenPrepared=false (transient
     *   focus loss during prepare), the old order read it as
     *   "paused while preparing -> resume" and re-requested
     *   focus over the holder.
     * Preparing with play intent is not waiting (see
     * [isWaitingForFocus]) and still pauses; preparing paused
     * without a focus wait still resumes.
     */
    fun toggleAction(
        isPreparing: Boolean,
        playWhenPrepared: Boolean,
        waitingForFocusGain: Boolean,
        hasPlayer: Boolean,
        isPlaying: Boolean,
        hasQueue: Boolean,
    ): ToggleAction = when {
        waitingForFocusGain -> ToggleAction.PAUSE
        isPreparing ->
            if (playWhenPrepared) ToggleAction.PAUSE else ToggleAction.RESUME
        !hasPlayer ->
            if (hasQueue) ToggleAction.PLAY_FROM_QUEUE else ToggleAction.NONE
        isPlaying -> ToggleAction.PAUSE
        else -> ToggleAction.RESUME
    }

    /**
     * One watchdog arm = one episode. Arming used to only post
     * 16 more checks: a user/focus-gain resume on the same
     * player+generation left the previous arm's checks live
     * alongside the new set, and every watchdog verification
     * re-armed a full set of 16 — checks multiplied, duplicate
     * checks for one pause burned the resume budget several
     * times, and the give-up/auto-Play chain (visible Preparing
     * again) arrived early. Now each arm supersedes the last:
     * checks capture their episode and only the current
     * episode's checks may act, and a verification is a single
     * check in the same episode, never a re-arm.
     */
    fun watchdogEpisodeCurrent(checkEpisode: Int, currentEpisode: Int): Boolean =
        checkEpisode == currentEpisode

    /** Delay before the single verification check after a resume. */
    const val WATCHDOG_VERIFY_DELAY_MS = 1_200L

    /**
     * A staged FX attach scheduled for an older track generation
     * must not suppress scheduling for the current one. The
     * scheduled set used to be generation-blind: tap track B
     * before track A's stage delay elapsed and B's ensure saw
     * "already scheduled", skipped, then A's runnable fired,
     * saw the generation mismatch and did nothing — that stage
     * was simply never attached for B (inaudible Sound Studio
     * for the whole track). Only a schedule for THIS generation
     * dedupes.
     */
    fun fxStageScheduledForGeneration(
        scheduledGeneration: Int?,
        generation: Int,
    ): Boolean = scheduledGeneration != null && scheduledGeneration == generation

    /**
     * Fingerprint of everything one full applyFx() hardware write
     * depends on. Effects live on ONE fixed audio session for the
     * service lifetime, so tapping a new track with unchanged
     * settings and the same attached/controlled stages needs NO
     * parameter rewrite at all — yet applyFx used to rewrite every
     * EQ band, dynamics parameter and bass/width/reverb value
     * synchronously in onPrepared, right after start(). That
     * route-reconfigure burst at t=0 is a prime sudden-pause
     * suspect (and main-thread work delaying the watchdog).
     * PlaybackService skips the rewrite when this key is unchanged
     * and the effective-value ramp has settled; any settings,
     * stage, control, fallback or route change changes the key.
     * Per-player state (volume, aux send) is applied separately
     * and is deliberately not part of the key.
     */
    fun fxApplyKey(
        autoEq: Boolean,
        autoStrength: String,
        manualEqDb: FloatArray,
        bassDb: Float,
        widthPercent: Float,
        reverbPercent: Float,
        targetBassDb: Float,
        targetWidthPercent: Float,
        targetReverbPercent: Float,
        neededStages: Set<FxStage>,
        presentStages: Set<FxStage>,
        controlledStages: Set<FxStage>,
        dynamicsUsable: Boolean,
        bassBoostCarriesBass: Boolean,
        routeToken: Int,
        onSpeakerRoute: Boolean,
        sdkInt: Int,
    ): String = listOf(
        autoEq, autoStrength,
        manualEqDb.joinToString(","),
        bassDb, widthPercent, reverbPercent,
        targetBassDb, targetWidthPercent, targetReverbPercent,
        // Needed/present/controlled as independent bits: a stage
        // released while its control flag is stale must still
        // change the key.
        FxStage.values().joinToString("") { stage ->
            (if (stage in neededStages) "n" else "-") +
                (if (stage in presentStages) "p" else "-") +
                (if (stage in controlledStages) "c" else "-")
        },
        dynamicsUsable, bassBoostCarriesBass, routeToken,
        // Speaker vs headphone scaling is part of the write, and
        // the media output switcher can move playback between
        // already-connected devices without any device added/
        // removed event (no routeToken change): without this bit
        // the fingerprint skip kept speaker-reduced bass/width/
        // reverb on earbuds (or headphone strength on speaker)
        // until some unrelated setting changed.
        onSpeakerRoute, sdkInt,
    ).joinToString("|")
}

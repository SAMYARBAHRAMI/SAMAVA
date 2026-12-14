package io.github.samyarbahrami.samava

import io.github.samyarbahrami.samava.TransitionLogic.PreloadPlan

/** Gapless next-track preload planning, audio focus, noisy/Bluetooth. */
fun transitionTests() {
    fun plan(
        queueSize: Int = 5,
        orderSize: Int = 5,
        orderPos: Int = 1,
        shuffle: Boolean = false,
        repeat: Boolean = false,
        playing: Boolean = true,
        durationMs: Int = 180_000,
        positionMs: Int = 0,
    ) = TransitionLogic.preloadPlan(
        queueSize, orderSize, orderPos, shuffle, repeat, playing, durationMs, positionMs,
    )

    // ---------------------------------------------------- preloadPlan
    T.test("preload wakes up one lead-time before the end") {
        // 180 s track at 0: prepare at 168 s, i.e. after 168 s.
        T.expectEq(PreloadPlan.Arm(2, 168_000L), plan())
        // Exactly at the lead boundary: prepare now.
        T.expectEq(PreloadPlan.Arm(2, 0L), plan(positionMs = 168_000))
        // Inside the lead window (slow provider still gets seconds).
        T.expectEq(PreloadPlan.Arm(2, 0L), plan(positionMs = 175_000))
    }
    T.test("short track preloads from its start") {
        T.expectEq(
            PreloadPlan.Arm(2, 0L),
            plan(durationMs = 8_000, positionMs = 0),
        )
    }
    T.test("seeking into the last instants does not race completion") {
        T.expectEq(PreloadPlan.None, plan(positionMs = 179_500))
        T.expectEq(PreloadPlan.None, plan(positionMs = 180_000))
        T.expectEq(PreloadPlan.None, plan(positionMs = 999_999))
        // Just above the floor it still arms.
        T.expectEq(PreloadPlan.Arm(2, 0L), plan(positionMs = 179_000))
    }
    T.test("wrap-around preloads the first track again") {
        T.expectEq(PreloadPlan.Arm(0, 168_000L), plan(orderPos = 4))
    }
    T.test("shuffle preloads within the order but not across reshuffle") {
        T.expectEq(PreloadPlan.Arm(2, 168_000L), plan(shuffle = true))
        // Last shuffled track: next cycle is reshuffled at advance,
        // so there is no decided next track to prepare.
        T.expectEq(PreloadPlan.None, plan(shuffle = true, orderPos = 4))
    }
    T.test("repeat, single track and paused never preload") {
        T.expectEq(PreloadPlan.None, plan(repeat = true))
        T.expectEq(PreloadPlan.None, plan(queueSize = 1, orderSize = 1, orderPos = 0))
        T.expectEq(PreloadPlan.None, plan(playing = false))
        T.expectEq(PreloadPlan.None, plan(playing = false, positionMs = 175_000))
    }
    T.test("unknown duration and broken order never preload") {
        T.expectEq(PreloadPlan.None, plan(durationMs = 0))
        T.expectEq(PreloadPlan.None, plan(durationMs = -1))
        T.expectEq(PreloadPlan.None, plan(queueSize = 0, orderSize = 0, orderPos = 0))
        T.expectEq(PreloadPlan.None, plan(orderPos = 5))
        T.expectEq(PreloadPlan.None, plan(orderPos = -1))
        // Negative position (player glitch) clamps, does not crash.
        T.expectEq(PreloadPlan.Arm(2, 168_000L), plan(positionMs = -5_000))
    }

    // -------------------------------------------------- focusDecision
    T.test("focus constants match AudioManager") {
        T.expectEq(1, TransitionLogic.FOCUS_GAIN)
        T.expectEq(-1, TransitionLogic.FOCUS_LOSS)
        T.expectEq(-2, TransitionLogic.FOCUS_LOSS_TRANSIENT)
        T.expectEq(-3, TransitionLogic.FOCUS_LOSS_TRANSIENT_CAN_DUCK)
    }
    T.test("permanent focus loss pauses and never auto-resumes") {
        val d = TransitionLogic.focusDecision(
            TransitionLogic.FOCUS_LOSS, wantsPlaying = true, ducked = true, resumeOnGain = true,
        )
        T.expectEq(false, d.hasFocus)
        T.expectTrue(d.pause, "pauses")
        T.expectTrue(d.pauseCancelsResume, "explicit-pause semantics")
        T.expectEq(false, d.setResumeOnGain)
        T.expectEq(false, d.setDucked, "ducked volume must not survive")
        T.expectFalse(d.resume, "no resume")
    }
    T.test("transient loss resumes on gain only if it was playing") {
        val playing = TransitionLogic.focusDecision(
            TransitionLogic.FOCUS_LOSS_TRANSIENT,
            wantsPlaying = true, ducked = false, resumeOnGain = false,
        )
        T.expectEq(false, playing.hasFocus, "focus gone until gain")
        T.expectTrue(playing.pause, "pauses for the call")
        T.expectFalse(playing.pauseCancelsResume, "pause must not cancel its own resume")
        T.expectEq(true, playing.setResumeOnGain)

        val paused = TransitionLogic.focusDecision(
            TransitionLogic.FOCUS_LOSS_TRANSIENT,
            wantsPlaying = false, ducked = false, resumeOnGain = false,
        )
        T.expectEq(false, paused.setResumeOnGain, "user-paused track stays paused after call")
    }
    T.test("can-duck keeps playing ducked and keeps focus") {
        val d = TransitionLogic.focusDecision(
            TransitionLogic.FOCUS_LOSS_TRANSIENT_CAN_DUCK,
            wantsPlaying = true, ducked = false, resumeOnGain = false,
        )
        T.expectEq(true, d.hasFocus)
        T.expectFalse(d.pause, "ducking is not pausing")
        T.expectEq(true, d.setDucked)
        T.expectEq(null, d.setResumeOnGain)
    }
    T.test("focus gain un-ducks and resumes only a transient pause") {
        val afterCall = TransitionLogic.focusDecision(
            TransitionLogic.FOCUS_GAIN, wantsPlaying = false, ducked = true, resumeOnGain = true,
        )
        T.expectEq(true, afterCall.hasFocus)
        T.expectEq(false, afterCall.setDucked)
        T.expectTrue(afterCall.resume, "resumes")
        T.expectEq(false, afterCall.setResumeOnGain, "resume consumed")

        // Delayed-focus grant while already playing, or after the
        // user paused meanwhile: record focus, change nothing else.
        val delayed = TransitionLogic.focusDecision(
            TransitionLogic.FOCUS_GAIN, wantsPlaying = true, ducked = false, resumeOnGain = false,
        )
        T.expectEq(true, delayed.hasFocus)
        T.expectFalse(delayed.resume, "no double start")
        T.expectEq(null, delayed.setDucked)
        T.expectEq(null, delayed.setResumeOnGain)
    }
    T.test("unknown focus change is a no-op") {
        val d = TransitionLogic.focusDecision(99, wantsPlaying = true, ducked = true, resumeOnGain = true)
        T.expectEq(null, d.hasFocus)
        T.expectFalse(d.pause, "no pause")
        T.expectFalse(d.resume, "no resume")
        T.expectEq(null, d.setDucked)
        T.expectEq(null, d.setResumeOnGain)
    }

    T.test("focus request: delayed is a wait, not a grant") {
        T.expectEq(
            TransitionLogic.FocusRequestOutcome.GRANTED,
            TransitionLogic.focusRequestOutcome(1),
        )
        T.expectEq(
            TransitionLogic.FocusRequestOutcome.DELAYED,
            TransitionLogic.focusRequestOutcome(2),
        )
        T.expectEq(
            TransitionLogic.FocusRequestOutcome.FAILED,
            TransitionLogic.focusRequestOutcome(0),
        )
        T.expectEq(
            TransitionLogic.FocusRequestOutcome.FAILED,
            TransitionLogic.focusRequestOutcome(99), "unknown fails closed",
        )
        T.expectEq(1, TransitionLogic.FOCUS_REQUEST_GRANTED)
        T.expectEq(2, TransitionLogic.FOCUS_REQUEST_DELAYED)
        T.expectEq(0, TransitionLogic.FOCUS_REQUEST_FAILED)
    }

    T.test("error retry resumes at the failure position") {
        T.expectEq(151_000, TransitionLogic.retrySeekMs(151_000, 180_000), "mid-track")
        T.expectEq(0, TransitionLogic.retrySeekMs(0, 180_000), "prepare error at start")
        T.expectEq(0, TransitionLogic.retrySeekMs(-5, 180_000), "negative clamps")
        T.expectEq(179_500, TransitionLogic.retrySeekMs(180_000, 180_000), "inside the end")
        T.expectEq(179_500, TransitionLogic.retrySeekMs(999_999, 180_000), "past end clamps")
        T.expectEq(42_000, TransitionLogic.retrySeekMs(42_000, 0), "unknown duration keeps pos")
        T.expectEq(0, TransitionLogic.retrySeekMs(42_000, 300), "tiny duration floors at 0")
    }

    T.test("tap failure retries silently before any toast") {
        // Regression (real phone): tap showed "could not play" but
        // pressing Play moments later worked. The chain must not
        // give up after the two instant attempts: it escalates to
        // delayed no-FX attempts, and only then may a toast show.
        T.expectEq(
            TransitionLogic.RetryPlan(1, forceFd = true, attachFx = true, delayMs = 0L),
            TransitionLogic.retryPlan(0),
        )
        T.expectEq(
            TransitionLogic.RetryPlan(2, forceFd = true, attachFx = false, delayMs = 250L),
            TransitionLogic.retryPlan(1),
        )
        T.expectEq(
            TransitionLogic.RetryPlan(3, forceFd = false, attachFx = false, delayMs = 500L),
            TransitionLogic.retryPlan(2),
        )
        T.expectEq(null, TransitionLogic.retryPlan(3), "toast only after all retries")
        T.expectEq(null, TransitionLogic.retryPlan(99), "unknown attempt gives up")
    }

    T.test("exhausted tap chain auto-presses Play instead of toasting") {
        // Regression (real phone, twice): tap -> "Could not play",
        // then the user's own Play press started the same track.
        // After the retry chain, the service must perform that
        // exact press itself, spaced out and capped, before any
        // toast may appear.
        T.expectEq(350L, TransitionLogic.autoPlayPressDelayMs(0), "first auto press")
        T.expectEq(900L, TransitionLogic.autoPlayPressDelayMs(1), "second auto press")
        T.expectEq(1_800L, TransitionLogic.autoPlayPressDelayMs(2), "third auto press")
        T.expectEq(null, TransitionLogic.autoPlayPressDelayMs(3), "capped: toast allowed")
        T.expectEq(null, TransitionLogic.autoPlayPressDelayMs(99), "unknown count gives up")
    }

    // --------------------------------------------------------- noisy
    T.test("headset/Bluetooth disconnect pauses and cancels resume") {
        val d = TransitionLogic.noisyDecision()
        T.expectTrue(d.pause, "pauses")
        T.expectTrue(d.pauseCancelsResume, "no speaker blast after a call")
        T.expectEq(false, d.setResumeOnGain)
        T.expectEq(null, d.hasFocus, "focus ownership untouched")
        T.expectFalse(d.resume, "reconnect never auto-plays")
    }

    // ------------------------------------------------- waiting state
    T.test("waiting for focus: armed but silent, not plain paused") {
        // Delayed-focus request during a call: resume armed, silent.
        T.expectTrue(
            TransitionLogic.isWaitingForFocus(
                resumeOnGain = true, isPlaying = false,
                isPreparing = false, playWhenPrepared = false,
            ), "delayed request waits",
        )
        // Transient-loss pause mid-song: same waiting state.
        T.expectTrue(
            TransitionLogic.isWaitingForFocus(
                resumeOnGain = true, isPlaying = false,
                isPreparing = true, playWhenPrepared = false,
            ), "call interruption waits",
        )
        // Plain user pause: nothing armed, not waiting.
        T.expectFalse(
            TransitionLogic.isWaitingForFocus(
                resumeOnGain = false, isPlaying = false,
                isPreparing = false, playWhenPrepared = false,
            ), "user pause is not waiting",
        )
        // Audible or about to be: not waiting even if a stale arm
        // somehow survived.
        T.expectFalse(
            TransitionLogic.isWaitingForFocus(
                resumeOnGain = true, isPlaying = true,
                isPreparing = false, playWhenPrepared = true,
            ), "playing is not waiting",
        )
        T.expectFalse(
            TransitionLogic.isWaitingForFocus(
                resumeOnGain = true, isPlaying = false,
                isPreparing = true, playWhenPrepared = true,
            ), "preparing to play is not waiting",
        )
    }
    T.test("wantsPlaying includes waiting so skips stay in play mode") {
        T.expectTrue(
            TransitionLogic.wantsPlaying(
                isPlaying = false, isPreparing = false,
                playWhenPrepared = false, resumeOnGain = true,
            ), "waiting counts as play intent",
        )
        T.expectTrue(
            TransitionLogic.wantsPlaying(
                isPlaying = true, isPreparing = false,
                playWhenPrepared = true, resumeOnGain = false,
            ), "playing",
        )
        T.expectTrue(
            TransitionLogic.wantsPlaying(
                isPlaying = false, isPreparing = true,
                playWhenPrepared = true, resumeOnGain = false,
            ), "preparing with play intent",
        )
        T.expectFalse(
            TransitionLogic.wantsPlaying(
                isPlaying = false, isPreparing = true,
                playWhenPrepared = false, resumeOnGain = false,
            ), "paused while preparing",
        )
        T.expectFalse(
            TransitionLogic.wantsPlaying(
                isPlaying = false, isPreparing = false,
                playWhenPrepared = false, resumeOnGain = false,
            ), "plain paused",
        )
    }

    // ------------------------------------------ spurious early pause
    T.test("watchdog resumes a pause the user never asked for") {
        // The 0.5 s report: self-pause inside the window recovers.
        // SESSION (headset/lock-screen) and permanent FOCUS_LOSS are
        // explicit and must NOT be overridden (AcceptanceTests).
        for (src in listOf(
            TransitionLogic.PauseSource.UNKNOWN,
        )) {
            T.expectTrue(
                TransitionLogic.spuriousPauseResume(
                    msSinceStart = 500, source = src, userPaused = false,
                    waitingForFocusGain = false, headsetRoutePresent = true,
                    resumesAlready = 0,
                ), "resume after $src",
            )
        }
        // NOISY with the headset still routed = churn, resume.
        T.expectTrue(
            TransitionLogic.spuriousPauseResume(
                msSinceStart = 500, source = TransitionLogic.PauseSource.NOISY,
                userPaused = false, waitingForFocusGain = false,
                headsetRoutePresent = true, resumesAlready = 0,
            ), "noisy churn resumes",
        )
    }
    T.test("watchdog never fights a legitimate pause") {
        fun resume(
            ms: Long = 500,
            src: TransitionLogic.PauseSource = TransitionLogic.PauseSource.UNKNOWN,
            user: Boolean = false,
            waiting: Boolean = false,
            headset: Boolean = true,
            done: Int = 0,
        ) = TransitionLogic.spuriousPauseResume(ms, src, user, waiting, headset, done)
        T.expectFalse(resume(src = TransitionLogic.PauseSource.USER), "user pause")
        T.expectFalse(resume(user = true), "user paused since start")
        T.expectFalse(resume(waiting = true), "call owns the resume")
        T.expectFalse(
            resume(src = TransitionLogic.PauseSource.NOISY, headset = false),
            "real unplug stays paused",
        )
        T.expectFalse(resume(ms = 60_000), "late pause is not spurious")
        T.expectFalse(resume(done = 6), "resume budget exhausted")
    }
    T.test("effect stages attach spaced out, one at a time") {
        val stages = TransitionLogic.FxStage.values()
        val delays = stages.map { TransitionLogic.fxStageDelayMs(it, immediate = true) }
        T.expectTrue(delays.zipWithNext().all { (a, b) -> b > a }, "strictly increasing")
        T.expectTrue(delays.first() >= 400L, "nothing attaches in the start instant")
        // Late retry attempts settle plain first.
        T.expectTrue(
            TransitionLogic.fxStageDelayMs(stages.first(), immediate = false) >=
                TransitionLogic.fxStageDelayMs(stages.first(), immediate = true) + 1_500L,
            "retry path delays every stage",
        )
        T.expectTrue(delays.last() <= 2_100L, "full FX audible by ~2.1 s")
    }
    T.test("a pause right after a stage attach blames that stage") {
        T.expectTrue(TransitionLogic.fxStageBlamed(0), "same instant")
        T.expectTrue(TransitionLogic.fxStageBlamed(500), "the reported 0.5 s")
        T.expectFalse(TransitionLogic.fxStageBlamed(10_000), "much later")
        T.expectFalse(TransitionLogic.fxStageBlamed(-1), "before attach")
    }

    // ------------------------------------- need-based FX creation
    T.test("neutral settings create no effect stages at all") {
        // Regression: all five effects (incl. DynamicsProcessing
        // insert + aux reverb) were created on the first tap even
        // with neutral sliders and Auto EQ off — pure churn that
        // can pause a tap for zero audible benefit.
        val needed = TransitionLogic.fxStagesNeeded(
            autoEq = false, manualEqDb = FloatArray(5),
            effectiveBassDb = 0f, effectiveWidthPercent = 100f,
            effectiveReverbPercent = 0f, sdkInt = 35,
        )
        T.expectEq(emptySet<TransitionLogic.FxStage>(), needed, "neutral = none")
    }
    T.test("each setting needs exactly its stage") {
        fun needed(
            auto: Boolean = false,
            eq: FloatArray = FloatArray(5),
            bass: Float = 0f, width: Float = 100f, reverb: Float = 0f,
            sdk: Int = 35,
        ) = TransitionLogic.fxStagesNeeded(auto, eq, bass, width, reverb, sdk)
        val st = TransitionLogic.FxStage.values().toSet()
        T.expectEq(
            setOf(TransitionLogic.FxStage.EQ),
            needed(eq = floatArrayOf(0f, 0f, -3f, 0f, 0f)), "manual EQ cut only",
        )
        T.expectEq(
            setOf(
                TransitionLogic.FxStage.EQ,
                TransitionLogic.FxStage.DYNAMICS,
            ),
            needed(eq = floatArrayOf(0f, 0f, 3f, 0f, 0f)),
            "manual EQ boost wants limiter",
        )
        T.expectEq(
            setOf(TransitionLogic.FxStage.EQ),
            needed(bass = -4f), "bass cut rides EQ shelf",
        )
        T.expectEq(
            setOf(TransitionLogic.FxStage.BASS),
            needed(bass = 0.8f), "small bass boost, no limiter insert",
        )
        T.expectTrue(
            TransitionLogic.FxStage.DYNAMICS in needed(bass = 6f),
            "large boost wants limiter",
        )
        T.expectEq(
            setOf(TransitionLogic.FxStage.VIRTUALIZER),
            needed(width = 150f), "width only",
        )
        T.expectEq(
            setOf(TransitionLogic.FxStage.REVERB_AUX),
            needed(reverb = 20f), "reverb only",
        )
        // Auto EQ balanced on a modern device: dynamics curve +
        // automatic bass/width/reverb, no separate EQ stage.
        val auto = needed(
            auto = true,
            bass = FxMath.effectiveBassDb(0f, true, "balanced"),
            width = FxMath.effectiveWidthPercent(100f, true, "balanced"),
            reverb = FxMath.effectiveReverbPercent(0f, true, "balanced"),
        )
        T.expectEq(
            setOf(
                TransitionLogic.FxStage.BASS,
                TransitionLogic.FxStage.VIRTUALIZER,
                TransitionLogic.FxStage.DYNAMICS,
                TransitionLogic.FxStage.REVERB_AUX,
            ), auto, "auto balanced stages",
        )
        // Pre-API-28: no DynamicsProcessing exists; curve folds
        // into the Equalizer instead.
        val legacy = needed(auto = true, bass = 1.2f, width = 130f,
            reverb = 6f, sdk = 27)
        T.expectTrue(TransitionLogic.FxStage.EQ in legacy, "legacy EQ fold")
        T.expectFalse(
            TransitionLogic.FxStage.DYNAMICS in legacy, "legacy no DP",
        )
        T.expectTrue(st.containsAll(legacy), "subset of stages")
    }
    T.test("a working effect stage is never recreated") {
        // Regression: resume/route/slider paths re-scheduled staged
        // attaches; the duplicate released+recreated a live effect.
        fun action(
            needed: Boolean = true, present: Boolean = false,
            controlled: Boolean = false, scheduled: Boolean = false,
            bad: Boolean = false,
        ) = TransitionLogic.fxAttachAction(
            needed, present, controlled, scheduled, bad,
        )
        val skip = TransitionLogic.FxAttachAction.SKIP
        T.expectEq(skip, action(present = true, controlled = true), "working")
        T.expectEq(skip, action(scheduled = true), "already queued")
        T.expectEq(skip, action(needed = false), "not needed")
        T.expectEq(skip, action(bad = true), "poisoned/failed")
        T.expectEq(
            TransitionLogic.FxAttachAction.CREATE, action(), "missing",
        )
        T.expectEq(
            TransitionLogic.FxAttachAction.RECREATE,
            action(present = true, controlled = false), "control-less",
        )
    }
    T.test("cover probe never races prepare or fresh start") {
        // Regression: the UI probed cover art immediately on tap
        // while only the service deferred its probe.
        T.expectFalse(
            TransitionLogic.coverProbeAllowed(
                isPreparing = true, isPlaying = false, msSinceStart = 0,
            ), "preparing",
        )
        T.expectFalse(
            TransitionLogic.coverProbeAllowed(
                isPreparing = false, isPlaying = true, msSinceStart = 500,
            ), "just started (the 0.5 s window)",
        )
        T.expectFalse(
            TransitionLogic.coverProbeAllowed(
                isPreparing = false, isPlaying = true, msSinceStart = 2_000,
            ), "still amid staged FX attaches",
        )
        T.expectTrue(
            TransitionLogic.coverProbeAllowed(
                isPreparing = false, isPlaying = true, msSinceStart = 4_500,
            ), "stable playback",
        )
        T.expectTrue(
            TransitionLogic.coverProbeAllowed(
                isPreparing = false, isPlaying = false, msSinceStart = 0,
            ), "paused prepared",
        )
    }
    T.test("watchdog checks cover the whole fragile window") {
        val checks = TransitionLogic.SPURIOUS_PAUSE_CHECK_MS
        T.expectTrue(
            checks.toList().zipWithNext().all { (a, b) -> b > a }, "ascending",
        )
        T.expectTrue(
            checks.last() <= TransitionLogic.SPURIOUS_PAUSE_WINDOW_MS,
            "last check inside window",
        )
        T.expectTrue(
            TransitionLogic.SPURIOUS_PAUSE_WINDOW_MS >= 10_000L,
            "window covers late staged attaches + route churn",
        )
    }
    T.test("exhausted watchdog hands over instead of stranding") {
        fun giveUp(
            ms: Long = 8_000,
            src: TransitionLogic.PauseSource =
                TransitionLogic.PauseSource.UNKNOWN,
            user: Boolean = false, waiting: Boolean = false,
            headset: Boolean = true, done: Int = 6,
        ) = TransitionLogic.spuriousPauseGiveUp(
            ms, src, user, waiting, headset, done,
        )
        T.expectTrue(giveUp(), "still not playing, budget spent")
        T.expectFalse(giveUp(done = 2), "budget remains: resume instead")
        T.expectFalse(
            giveUp(src = TransitionLogic.PauseSource.USER), "user pause",
        )
        T.expectFalse(
            giveUp(src = TransitionLogic.PauseSource.SESSION), "session",
        )
        T.expectFalse(
            giveUp(src = TransitionLogic.PauseSource.FOCUS_LOSS), "focus",
        )
        T.expectFalse(
            giveUp(
                src = TransitionLogic.PauseSource.NOISY, headset = false,
            ), "real unplug",
        )
        T.expectFalse(giveUp(waiting = true), "call owns resume")
        // Pass 31: checks run to 30 s and the verification after
        // a 30 s resume lands ~31.2 s; the old hard-coded 20 s
        // cap stranded a late-exhausted budget.
        T.expectTrue(giveUp(ms = 31_200), "late verification hands over")
        T.expectFalse(giveUp(ms = 60_000), "long after start")
    }

    // --------------------------------- 2026-12-14 tap latency/pause
    T.test("prepare deadline fails over fast, last attempts patient") {
        // Regression: flat 9 s deadline held a hung tap on
        // Preparing before the fd retry even started.
        T.expectEq(4_000L, TransitionLogic.prepareTimeoutMs(0), "first attempt")
        T.expectEq(3_500L, TransitionLogic.prepareTimeoutMs(1), "fd attempt")
        T.expectTrue(
            TransitionLogic.prepareTimeoutMs(3) > TransitionLogic.prepareTimeoutMs(0),
            "last attempts get more time",
        )
        T.expectTrue(
            TransitionLogic.prepareTimeoutMs(0) < 9_000L, "no 9 s Preparing",
        )
    }
    T.test("watchdog checks are dense early, cover 30 s") {
        // Regression: gaps up to 4 s let the user see (and hand-
        // rescue) a sudden pause before the watchdog fired, and
        // pauses after 14 s were never recovered.
        val checks = TransitionLogic.SPURIOUS_PAUSE_CHECK_MS
        T.expectTrue(checks.first() <= 400L, "first check fast")
        val earlyGaps = checks.toList().zipWithNext()
            .filter { it.first < 4_000L }.map { it.second - it.first }
        T.expectTrue(earlyGaps.all { it <= 1_500L }, "early gaps small: $earlyGaps")
        T.expectTrue(checks.last() >= 30_000L, "tail coverage")
        T.expectTrue(
            TransitionLogic.spuriousPauseResume(
                msSinceStart = 20_000,
                source = TransitionLogic.PauseSource.UNKNOWN,
                userPaused = false, waitingForFocusGain = false,
                headsetRoutePresent = true, resumesAlready = 0,
            ), "self-pause at 20 s still recovers",
        )
    }
    T.test("stale focus/session churn resumes, genuine pauses do not") {
        fun resume(
            src: TransitionLogic.PauseSource,
            stale: Boolean = false,
            early: Boolean = false,
            ms: Long = 600,
        ) = TransitionLogic.spuriousPauseResume(
            ms, src, userPaused = false, waitingForFocusGain = false,
            headsetRoutePresent = true, resumesAlready = 0,
            staleFocusLoss = stale, earlySessionPause = early,
        )
        // Default (genuine) focus/session pauses: never overridden.
        T.expectFalse(
            resume(TransitionLogic.PauseSource.FOCUS_LOSS), "genuine focus loss",
        )
        T.expectFalse(
            resume(TransitionLogic.PauseSource.SESSION), "genuine session pause",
        )
        // Service-proved stale churn right after the tap: resume.
        T.expectTrue(
            resume(TransitionLogic.PauseSource.FOCUS_LOSS, stale = true),
            "stale focus callback",
        )
        T.expectTrue(
            resume(TransitionLogic.PauseSource.SESSION, early = true),
            "AVRCP churn pause",
        )
        // Flags do not leak across sources.
        T.expectFalse(
            resume(TransitionLogic.PauseSource.SESSION, stale = true),
            "stale flag does not excuse session",
        )
        T.expectFalse(
            resume(TransitionLogic.PauseSource.FOCUS_LOSS, early = true),
            "early flag does not excuse focus",
        )
        T.expectFalse(
            resume(TransitionLogic.PauseSource.USER, stale = true, early = true),
            "user pause never overridden",
        )
    }
    T.test("poisoned FX survives route flapping while fragile") {
        T.expectFalse(
            TransitionLogic.shouldClearPoisonedFx(isPlaying = true, msSinceStart = 1_000),
            "BT flap in first seconds keeps poison",
        )
        T.expectTrue(
            TransitionLogic.shouldClearPoisonedFx(isPlaying = true, msSinceStart = 60_000),
            "stable playback: new route retries",
        )
        T.expectTrue(
            TransitionLogic.shouldClearPoisonedFx(isPlaying = false, msSinceStart = 1_000),
            "paused: re-attach cannot pause anything",
        )
    }

    // --------------------------------- pass 3: tap latency / pause
    T.test("watchdog checks land just after each FX attach + cover probe") {
        // Regression: checks at 350/700/.../3800/5200 left a pause
        // right after the EQ attach (400 ms) or the deferred cover
        // probe (~4100 ms) visible for up to ~1.1 s.
        val checks = TransitionLogic.SPURIOUS_PAUSE_CHECK_MS.toList()
        for (stage in TransitionLogic.FxStage.values()) {
            val attach = TransitionLogic.fxStageDelayMs(stage, immediate = true)
            T.expectTrue(
                checks.any { it in (attach + 1)..(attach + 400) },
                "check within 400 ms after $stage attach at $attach: $checks",
            )
        }
        T.expectTrue(
            checks.any { it in 4_101L..4_700L },
            "check shortly after cover probe gate opens: $checks",
        )
        val earlyGaps = checks.zipWithNext()
            .filter { it.first < 6_000L }.map { it.second - it.first }
        T.expectTrue(earlyGaps.all { it <= 1_300L }, "early gaps: $earlyGaps")
    }
    T.test("fxApplyKey stable when nothing changed, sensitive to changes") {
        // Regression: applyFx rewrote every hardware parameter
        // synchronously after start() on every tap, even with the
        // fixed-session effects already carrying identical values.
        fun key(
            auto: Boolean = true,
            strength: String = "balanced",
            eq: FloatArray = floatArrayOf(1f, 0f, 0f, 0f, 2f),
            bass: Float = 3f,
            needed: Set<TransitionLogic.FxStage> =
                setOf(TransitionLogic.FxStage.EQ, TransitionLogic.FxStage.BASS),
            present: Set<TransitionLogic.FxStage> =
                setOf(TransitionLogic.FxStage.EQ, TransitionLogic.FxStage.BASS),
            controlled: Set<TransitionLogic.FxStage> =
                setOf(TransitionLogic.FxStage.EQ, TransitionLogic.FxStage.BASS),
            dynamicsUsable: Boolean = true,
            carries: Boolean = true,
            route: Int = 7,
            speaker: Boolean = false,
        ) = TransitionLogic.fxApplyKey(
            autoEq = auto, autoStrength = strength, manualEqDb = eq,
            bassDb = bass, widthPercent = 120f, reverbPercent = 10f,
            targetBassDb = bass, targetWidthPercent = 120f,
            targetReverbPercent = 10f,
            neededStages = needed, presentStages = present,
            controlledStages = controlled,
            dynamicsUsable = dynamicsUsable,
            bassBoostCarriesBass = carries,
            routeToken = route, onSpeakerRoute = speaker, sdkInt = 34,
        )
        T.expectEq(key(), key(), "identical inputs, identical key (skip)")
        T.expectTrue(key() != key(auto = false), "auto toggle reapplies")
        T.expectTrue(key() != key(strength = "strong"), "strength reapplies")
        T.expectTrue(
            key() != key(eq = floatArrayOf(2f, 0f, 0f, 0f, 2f)),
            "EQ slider reapplies",
        )
        T.expectTrue(key() != key(bass = 4f), "bass slider reapplies")
        T.expectTrue(
            key() != key(controlled = setOf(TransitionLogic.FxStage.EQ)),
            "lost stage control reapplies (fallback engages)",
        )
        T.expectTrue(
            key() != key(present = setOf(TransitionLogic.FxStage.EQ)),
            "stage released reapplies",
        )
        T.expectTrue(
            key() != key(
                needed = setOf(
                    TransitionLogic.FxStage.EQ,
                    TransitionLogic.FxStage.BASS,
                    TransitionLogic.FxStage.REVERB_AUX,
                ),
            ),
            "newly needed stage reapplies",
        )
        T.expectTrue(key() != key(dynamicsUsable = false), "dynamics loss")
        T.expectTrue(key() != key(carries = false), "bass fallback flip")
        T.expectTrue(key() != key(route = 8), "route change reapplies")
        // Output switcher speaker<->earbuds: no device added/removed
        // event, same route token — the speaker bit alone must
        // force the route-scaled bass/width/reverb rewrite.
        T.expectTrue(key() != key(speaker = true), "speaker flip reapplies")
    }

    T.test("seek target clamps to player, then library, then a bound") {
        // Player duration wins over the library value.
        T.expectEq(5_000, TransitionLogic.seekTargetMs(9_000, 5_000, 8_000))
        T.expectEq(3_000, TransitionLogic.seekTargetMs(3_000, 5_000, 8_000))
        // No player duration yet (restored/preparing): library wins.
        T.expectEq(8_000, TransitionLogic.seekTargetMs(9_000, 0, 8_000))
        T.expectEq(0, TransitionLogic.seekTargetMs(-5, 0, 8_000))
        // Neither known (unknown-duration SAF track): still bounded,
        // so a session seek to Int.MAX_VALUE cannot become the
        // restore point and skip the track on the next play.
        T.expectEq(
            TransitionLogic.MAX_SEEK_MS,
            TransitionLogic.seekTargetMs(Int.MAX_VALUE, 0, 0),
        )
        T.expectEq(
            TransitionLogic.MAX_SEEK_MS,
            TransitionLogic.seekTargetMs(Int.MAX_VALUE, -1, -1),
        )
        T.expectEq(60_000, TransitionLogic.seekTargetMs(60_000, 0, 0))
        // A corrupt over-long library duration is bounded too.
        T.expectEq(
            TransitionLogic.MAX_SEEK_MS,
            TransitionLogic.seekTargetMs(Int.MAX_VALUE, 0, Long.MAX_VALUE),
        )
    }

    // --------------------------------- pass 6: fresh-eyes audit
    T.test("toggle cancels a focus wait before any other branch") {
        fun toggle(
            preparing: Boolean = false, playWhen: Boolean = false,
            waiting: Boolean = false, player: Boolean = true,
            playing: Boolean = false, queue: Boolean = true,
        ) = TransitionLogic.toggleAction(
            preparing, playWhen, waiting, player, playing, queue,
        )
        val pause = TransitionLogic.ToggleAction.PAUSE
        val resume = TransitionLogic.ToggleAction.RESUME
        // Regression: delayed-focus tap released the player, so the
        // Pause-reading button fell into "no player -> play" and
        // re-requested focus instead of cancelling the wait.
        T.expectEq(pause, toggle(waiting = true, player = false), "waiting, no player")
        // Regression: transient loss during prepare (preparing,
        // playWhenPrepared=false, waiting) read as resume.
        T.expectEq(
            pause,
            toggle(preparing = true, playWhen = false, waiting = true),
            "waiting while preparing paused",
        )
        T.expectEq(
            pause, toggle(preparing = true, playWhen = true),
            "preparing with intent pauses",
        )
        T.expectEq(
            resume, toggle(preparing = true, playWhen = false),
            "preparing paused by user resumes",
        )
        T.expectEq(
            TransitionLogic.ToggleAction.PLAY_FROM_QUEUE,
            toggle(player = false), "no player plays queue",
        )
        T.expectEq(
            TransitionLogic.ToggleAction.NONE,
            toggle(player = false, queue = false), "nothing queued",
        )
        T.expectEq(pause, toggle(playing = true), "playing pauses")
        T.expectEq(resume, toggle(), "paused resumes")
    }
    T.test("watchdog episodes supersede, verification is one check") {
        // Regression: re-arming on the same player left the old
        // 16 checks live beside the new 16, and each verification
        // re-armed 16 more — duplicate checks burned the resume
        // budget and multiplied main-handler timers.
        T.expectTrue(
            TransitionLogic.watchdogEpisodeCurrent(3, 3), "current arm acts",
        )
        T.expectFalse(
            TransitionLogic.watchdogEpisodeCurrent(2, 3), "superseded arm inert",
        )
        T.expectFalse(
            TransitionLogic.watchdogEpisodeCurrent(4, 3), "future arm inert",
        )
        T.expectTrue(
            TransitionLogic.WATCHDOG_VERIFY_DELAY_MS in 500L..2_000L,
            "verification soon after a resume, not a re-arm schedule",
        )
    }
    T.test("fx schedule from a skipped track does not suppress attach") {
        // Regression: generation-blind scheduled set — tap B before
        // A's stage delay elapsed, B skipped scheduling, A's
        // runnable then did nothing, stage never attached for B.
        T.expectTrue(
            TransitionLogic.fxStageScheduledForGeneration(7, 7),
            "same generation dedupes",
        )
        T.expectFalse(
            TransitionLogic.fxStageScheduledForGeneration(6, 7),
            "older generation does not suppress",
        )
        T.expectFalse(
            TransitionLogic.fxStageScheduledForGeneration(null, 7),
            "nothing scheduled",
        )
    }
    T.test("poisoned/failed FX probation survives Preparing route churn") {
        // Regression: Preparing read as "not playing", so a route
        // flap during prepare cleared poisoned (and failed) stages
        // and resurrected them for the imminent start.
        T.expectFalse(
            TransitionLogic.shouldClearPoisonedFx(
                isPlaying = false, isPreparing = true, msSinceStart = 60_000,
            ), "preparing never clears, however stale the start time",
        )
        T.expectTrue(
            TransitionLogic.shouldClearPoisonedFx(
                isPlaying = false, isPreparing = false, msSinceStart = 1_000,
            ), "plain paused still retries on a new route",
        )
        T.expectTrue(
            TransitionLogic.shouldClearPoisonedFx(
                isPlaying = true, isPreparing = false, msSinceStart = 60_000,
            ), "stable playback still retries",
        )
        T.expectFalse(
            TransitionLogic.shouldClearPoisonedFx(
                isPlaying = true, isPreparing = false, msSinceStart = 1_000,
            ), "fragile playback keeps probation",
        )
    }

    // --------------------------------- pass 16: late stall
    T.test("late self-pause recovers, explicit pauses never do") {
        // Regression: watchdog coverage ended at 32 s, so a
        // self-pause at the preload arm (duration-12 s), a route
        // repair or any later churn stranded a fake "playing"
        // state until the user tapped Pause, then Play.
        fun stall(
            src: TransitionLogic.PauseSource =
                TransitionLogic.PauseSource.UNKNOWN,
            user: Boolean = false, waiting: Boolean = false,
            headset: Boolean = true, nearEnd: Boolean = false,
            done: Int = 0, claimed: Boolean = true,
        ) = TransitionLogic.lateStallResume(
            src, user, waiting, headset, nearEnd, done, claimed,
        )
        T.expectTrue(stall(), "player stopped itself: resume")
        T.expectTrue(
            stall(src = TransitionLogic.PauseSource.NOISY),
            "noisy churn with headset routed: resume",
        )
        T.expectFalse(
            stall(
                src = TransitionLogic.PauseSource.NOISY,
                headset = false,
            ), "real unplug never restarts through speaker",
        )
        for (src in listOf(
            TransitionLogic.PauseSource.USER,
            TransitionLogic.PauseSource.SESSION,
            TransitionLogic.PauseSource.FOCUS_LOSS,
        )) {
            T.expectFalse(stall(src = src), "explicit $src respected")
        }
        T.expectFalse(stall(user = true), "user paused since start")
        T.expectFalse(stall(waiting = true), "focus wait owns resume")
        T.expectFalse(stall(nearEnd = true), "completion owns the end")
        T.expectFalse(stall(done = 6), "consecutive cap")
        T.expectFalse(
            stall(claimed = false),
            "error give-up state must not re-run the retry chain",
        )
        T.expectTrue(
            stall(
                src = TransitionLogic.PauseSource.NOISY,
                claimed = false,
            ), "noisy pause() cleared the flag by design",
        )
        T.expectTrue(
            TransitionLogic.STALL_CHECK_INTERVAL_MS in 5_000L..15_000L,
            "sparse: negligible wakeups, bounded stall",
        )
    }
    T.test("pass31: exhausted late stall hands over, explicit pauses do not") {
        // Regression: after the 32 s watchdog window, six
        // consecutive stall resumes that each paused again left
        // the stall check ticking forever over a fake "playing"
        // state — no retry chain, no toast, user rescue only.
        fun giveUp(
            src: TransitionLogic.PauseSource =
                TransitionLogic.PauseSource.UNKNOWN,
            user: Boolean = false, waiting: Boolean = false,
            headset: Boolean = true, nearEnd: Boolean = false,
            done: Int = 6, claimed: Boolean = true,
        ) = TransitionLogic.lateStallGiveUp(
            src, user, waiting, headset, nearEnd, done, claimed,
        )
        T.expectTrue(giveUp(), "budget spent, still not playing")
        T.expectTrue(
            giveUp(
                src = TransitionLogic.PauseSource.NOISY,
                claimed = false,
            ), "noisy churn budget spent",
        )
        T.expectFalse(giveUp(done = 5), "budget remains: resume instead")
        T.expectFalse(
            giveUp(src = TransitionLogic.PauseSource.NOISY, headset = false),
            "real unplug never hands over",
        )
        for (src in listOf(
            TransitionLogic.PauseSource.USER,
            TransitionLogic.PauseSource.SESSION,
            TransitionLogic.PauseSource.FOCUS_LOSS,
        )) {
            T.expectFalse(giveUp(src = src), "explicit $src respected")
        }
        T.expectFalse(giveUp(user = true), "user paused")
        T.expectFalse(giveUp(waiting = true), "focus wait owns resume")
        T.expectFalse(giveUp(nearEnd = true), "completion owns the end")
        T.expectFalse(
            giveUp(claimed = false),
            "error give-up state must not re-enter the chain",
        )
    }
    T.test("finished track stranded by churn advances, paused end does not") {
        fun advance(
            src: TransitionLogic.PauseSource =
                TransitionLogic.PauseSource.NOISY,
            user: Boolean = false, headset: Boolean = true,
            atEnd: Boolean = true,
        ) = TransitionLogic.completedStallAdvance(
            src, user, headset, atEnd,
        )
        T.expectTrue(advance(), "noisy churn in completion window")
        T.expectTrue(
            advance(src = TransitionLogic.PauseSource.UNKNOWN),
            "missed completion advance",
        )
        T.expectFalse(advance(headset = false), "real unplug at end")
        T.expectFalse(advance(atEnd = false), "not finished yet")
        T.expectFalse(advance(user = true), "user paused")
        for (src in listOf(
            TransitionLogic.PauseSource.USER,
            TransitionLogic.PauseSource.SESSION,
            TransitionLogic.PauseSource.FOCUS_LOSS,
        )) {
            T.expectFalse(advance(src = src), "explicit $src at end")
        }
    }
    T.test("stale focus-gain wait expires only with no call active") {
        T.expectTrue(
            TransitionLogic.staleFocusWaitExpired(
                waitingForFocusGain = true, msWaiting = 10_000,
                callActive = false,
            ), "lost grant: re-request",
        )
        T.expectFalse(
            TransitionLogic.staleFocusWaitExpired(
                waitingForFocusGain = true, msWaiting = 10_000,
                callActive = true,
            ), "call still owns audio",
        )
        T.expectFalse(
            TransitionLogic.staleFocusWaitExpired(
                waitingForFocusGain = true, msWaiting = 1_000,
                callActive = false,
            ), "grant may still be in flight",
        )
        T.expectFalse(
            TransitionLogic.staleFocusWaitExpired(
                waitingForFocusGain = false, msWaiting = 60_000,
                callActive = false,
            ), "not waiting",
        )
    }

    T.test("pass30: focus wait runs from arming, not track start") {
        // Transient loss 20 s into the track, checked 1 s later:
        // a 1 s wait, not 21 s — the grant gets its grace instead
        // of an immediate re-request over the prompt holder.
        T.expectEq(
            1_000L,
            TransitionLogic.focusWaitMs(
                nowMs = 21_000, waitSinceMs = 20_000,
                lastPauseAtMs = 20_000, startedAtMs = 0,
            ),
            "late transient loss",
        )
        T.expectFalse(
            TransitionLogic.staleFocusWaitExpired(
                waitingForFocusGain = true,
                msWaiting = TransitionLogic.focusWaitMs(
                    21_000, 20_000, 20_000, 0,
                ),
                callActive = false,
            ),
            "prompt holder keeps its grace",
        )
        // A DELAYED re-request re-stamps the wait: grace restarts.
        T.expectEq(
            500L,
            TransitionLogic.focusWaitMs(30_500, 30_000, 20_000, 0),
            "re-request restarts grace",
        )
        // No stamp (fallback): latest of pause/start wins, and a
        // clock reading before every stamp never goes negative.
        T.expectEq(
            3_000L,
            TransitionLogic.focusWaitMs(10_000, 0, 7_000, 2_000),
            "fallback to pause stamp",
        )
        T.expectEq(
            0L,
            TransitionLogic.focusWaitMs(1_000, 5_000, 0, 0),
            "never negative",
        )
    }

    T.test("pass20: fxStagesNeeded NaN reads neutral, sixth band ignored") {
        T.expectEq(
            emptySet<TransitionLogic.FxStage>(),
            TransitionLogic.fxStagesNeeded(
                autoEq = false,
                manualEqDb = floatArrayOf(Float.NaN, 0f, 0f, 0f, 0f, 12f),
                effectiveBassDb = Float.NaN,
                effectiveWidthPercent = Float.NaN,
                effectiveReverbPercent = Float.NaN,
                sdkInt = 35,
            ),
            "NaN neutral, stray sixth band conjures nothing",
        )
        T.expectTrue(
            TransitionLogic.FxStage.DYNAMICS in TransitionLogic.fxStagesNeeded(
                autoEq = true, manualEqDb = FloatArray(5) { Float.NaN },
                effectiveBassDb = Float.NaN, effectiveWidthPercent = Float.NaN,
                effectiveReverbPercent = Float.NaN, sdkInt = 35,
            ),
            "Auto EQ still needs dynamics with NaN sliders",
        )
    }

    T.test("pass21: fxStagesNeeded infinities clamp to range ends") {
        val stages = TransitionLogic.fxStagesNeeded(
            autoEq = false,
            manualEqDb = floatArrayOf(Float.POSITIVE_INFINITY, 0f, 0f, 0f, 0f),
            effectiveBassDb = Float.POSITIVE_INFINITY,
            effectiveWidthPercent = Float.POSITIVE_INFINITY,
            effectiveReverbPercent = Float.POSITIVE_INFINITY,
            sdkInt = 35,
        )
        T.expectTrue(TransitionLogic.FxStage.EQ in stages, "inf band needs EQ")
        T.expectTrue(TransitionLogic.FxStage.BASS in stages, "inf bass needs BassBoost")
        T.expectTrue(TransitionLogic.FxStage.VIRTUALIZER in stages, "inf width needs Virtualizer")
        T.expectTrue(TransitionLogic.FxStage.REVERB_AUX in stages, "inf reverb needs aux")
        T.expectTrue(TransitionLogic.FxStage.DYNAMICS in stages, "inf boost needs limiter")
        // Negative infinities clamp to the low ends: bass cut rides
        // the EQ shelf, width/reverb floors need no stage.
        val low = TransitionLogic.fxStagesNeeded(
            autoEq = false, manualEqDb = FloatArray(5),
            effectiveBassDb = Float.NEGATIVE_INFINITY,
            effectiveWidthPercent = Float.NEGATIVE_INFINITY,
            effectiveReverbPercent = Float.NEGATIVE_INFINITY,
            sdkInt = 35,
        )
        T.expectEq(setOf(TransitionLogic.FxStage.EQ), low, "negative inf clamps low")
    }

    T.test("pass22: auto-skip after error is capped, needs a next track") {
        // Failures since stable playback: skip twice, stop on the
        // third instead of wrapping the queue forever.
        T.expectTrue(TransitionLogic.autoSkipAfterError(1, 10), "first bad track skips")
        T.expectTrue(TransitionLogic.autoSkipAfterError(2, 10), "second skips")
        T.expectFalse(TransitionLogic.autoSkipAfterError(3, 10), "third stops")
        T.expectFalse(TransitionLogic.autoSkipAfterError(99, 10), "cap holds")
        T.expectFalse(TransitionLogic.autoSkipAfterError(1, 1), "single track")
        T.expectFalse(TransitionLogic.autoSkipAfterError(1, 0), "empty queue")
        T.expectFalse(TransitionLogic.autoSkipAfterError(0, 10), "no failure yet")
    }

    T.test("pass34: repeat-one restarts on completion, never on error-skip") {
        // Completion / completed-stall advance: restart.
        T.expectTrue(
            TransitionLogic.repeatRestartOnNext(
                auto = true, repeat = true, fromErrorSkip = false,
            ), "completion restarts",
        )
        // The retry chain just failed on this track: skip it for
        // real instead of seek-0 + resume into a manual replay.
        T.expectFalse(
            TransitionLogic.repeatRestartOnNext(
                auto = true, repeat = true, fromErrorSkip = true,
            ), "error-skip skips",
        )
        T.expectFalse(
            TransitionLogic.repeatRestartOnNext(
                auto = false, repeat = true, fromErrorSkip = false,
            ), "manual next never restarts",
        )
        T.expectFalse(
            TransitionLogic.repeatRestartOnNext(
                auto = true, repeat = false, fromErrorSkip = false,
            ), "repeat off advances",
        )
    }

    T.test("pass25: pause record consumed by a resume is not blamed later") {
        // Early stale FOCUS_LOSS at 1.5 s, watchdog resumed at
        // 1.6 s (startedAtMs stays at the tap), player stops
        // itself silently at 60 s: source must read UNKNOWN or
        // the stall check refuses the explicit source forever.
        fun src(
            source: TransitionLogic.PauseSource,
            pauseAt: Long, startedAt: Long, resumedAt: Long,
        ) = TransitionLogic.pauseSourceForCheck(
            source, pauseAt, startedAt, resumedAt,
        )
        T.expectEq(
            TransitionLogic.PauseSource.UNKNOWN,
            src(TransitionLogic.PauseSource.FOCUS_LOSS, 1_500, 0, 1_600),
            "consumed focus loss does not strand a late self-pause",
        )
        T.expectEq(
            TransitionLogic.PauseSource.UNKNOWN,
            src(TransitionLogic.PauseSource.SESSION, 800, 0, 900),
            "consumed early session pause likewise",
        )
        // A pause after the last resume counts in full, even in
        // the same millisecond: a real unplug is never overridden.
        T.expectEq(
            TransitionLogic.PauseSource.NOISY,
            src(TransitionLogic.PauseSource.NOISY, 60_000, 0, 1_600),
            "fresh noisy pause counts",
        )
        T.expectEq(
            TransitionLogic.PauseSource.NOISY,
            src(TransitionLogic.PauseSource.NOISY, 1_600, 0, 1_600),
            "same-ms pause after resume counts",
        )
        T.expectEq(
            TransitionLogic.PauseSource.UNKNOWN,
            src(TransitionLogic.PauseSource.USER, 0, 5_000, 0),
            "no pause record reads unknown",
        )
        T.expectEq(
            TransitionLogic.PauseSource.UNKNOWN,
            src(TransitionLogic.PauseSource.USER, 4_000, 5_000, 0),
            "previous track's pause does not cross the tap",
        )
        // And the recovered source actually resumes in the stall
        // check, where the stale explicit source did not.
        T.expectTrue(
            TransitionLogic.lateStallResume(
                src(TransitionLogic.PauseSource.FOCUS_LOSS, 1_500, 0, 1_600),
                userPaused = false, waitingForFocusGain = false,
                headsetRoutePresent = true, nearEnd = false,
                resumesAlready = 0, claimedPlaying = true,
            ), "late silent self-pause recovers after consumed record",
        )
    }

    T.test("pass25: silent self-pause blames the FX stage by detection time") {
        // UNKNOWN records no pause time: measuring from the
        // stale/zero lastPauseAtMs never blamed the stage whose
        // attach paused the tap.
        T.expectTrue(
            TransitionLogic.fxStageBlamed(
                TransitionLogic.fxBlameMsSinceAttach(
                    TransitionLogic.PauseSource.UNKNOWN,
                    lastPauseAtMs = 0, detectedAtMs = 10_550,
                    lastFxAttachAtMs = 10_400,
                ),
            ), "attach 150 ms before detection is blamed",
        )
        T.expectFalse(
            TransitionLogic.fxStageBlamed(
                TransitionLogic.fxBlameMsSinceAttach(
                    TransitionLogic.PauseSource.UNKNOWN,
                    lastPauseAtMs = 0, detectedAtMs = 20_000,
                    lastFxAttachAtMs = 10_400,
                ),
            ), "old attach is not blamed for a much later pause",
        )
        // Explicit pauses keep their own recorded time, even if
        // detection lands later.
        T.expectTrue(
            TransitionLogic.fxStageBlamed(
                TransitionLogic.fxBlameMsSinceAttach(
                    TransitionLogic.PauseSource.NOISY,
                    lastPauseAtMs = 10_500, detectedAtMs = 30_000,
                    lastFxAttachAtMs = 10_400,
                ),
            ), "explicit pause time wins over detection time",
        )
        T.expectFalse(
            TransitionLogic.fxStageBlamed(
                TransitionLogic.fxBlameMsSinceAttach(
                    TransitionLogic.PauseSource.NOISY,
                    lastPauseAtMs = 9_000, detectedAtMs = 10_550,
                    lastFxAttachAtMs = 10_400,
                ),
            ), "pause before the attach cannot blame it",
        )
    }

    T.test("pass25: no unplayable toast over a cancelled tap or a call") {
        T.expectTrue(
            TransitionLogic.suppressManualErrorToast(
                userPaused = true, waitingForFocusGain = false,
            ), "user cancelled during final attempt",
        )
        T.expectTrue(
            TransitionLogic.suppressManualErrorToast(
                userPaused = false, waitingForFocusGain = true,
            ), "call holds focus; gain resume retries fresh",
        )
        T.expectFalse(
            TransitionLogic.suppressManualErrorToast(
                userPaused = false, waitingForFocusGain = false,
            ), "genuine manual failure still toasts once",
        )
    }

    T.test("pass26: automatic resume never toasts a focus error") {
        // Watchdog/stall/prepare-recovery pressing Play for the
        // user must recover silently; only a manual press explains
        // a focus refusal/wait with a toast.
        for (outcome in TransitionLogic.FocusRequestOutcome.values()) {
            T.expectEq(
                null,
                TransitionLogic.focusResumeError(
                    automatic = true, outcome = outcome,
                ), "automatic $outcome is silent",
            )
        }
        T.expectEq(
            "focus",
            TransitionLogic.focusResumeError(
                automatic = false,
                outcome = TransitionLogic.FocusRequestOutcome.FAILED,
            ), "manual refusal explains itself",
        )
        T.expectEq(
            "focus_delayed",
            TransitionLogic.focusResumeError(
                automatic = false,
                outcome = TransitionLogic.FocusRequestOutcome.DELAYED,
            ), "manual wait explains itself",
        )
        T.expectEq(
            null,
            TransitionLogic.focusResumeError(
                automatic = false,
                outcome = TransitionLogic.FocusRequestOutcome.GRANTED,
            ), "granted manual resume is silent",
        )
    }

    T.test("pass26: failed FX write is not fingerprint-cached") {
        // One throwing stage write used to be cached as applied,
        // so every later applyFx skipped the rewrite and that
        // stage stayed at OEM-default values (inaudible FX).
        T.expectTrue(
            TransitionLogic.fxApplyKeyRecordable(
                eqApplied = true, dynamicsApplied = true,
                bassWidthReverbApplied = true,
            ), "full write caches",
        )
        T.expectFalse(
            TransitionLogic.fxApplyKeyRecordable(
                eqApplied = false, dynamicsApplied = true,
                bassWidthReverbApplied = true,
            ), "EQ failure retries",
        )
        T.expectFalse(
            TransitionLogic.fxApplyKeyRecordable(
                eqApplied = true, dynamicsApplied = false,
                bassWidthReverbApplied = true,
            ), "dynamics failure retries",
        )
        T.expectFalse(
            TransitionLogic.fxApplyKeyRecordable(
                eqApplied = true, dynamicsApplied = true,
                bassWidthReverbApplied = false,
            ), "bass/width/reverb failure retries",
        )
    }

    T.test("pass26: playback volume law for player and preload") {
        T.expectFloatEq(
            1f, TransitionLogic.playbackVolume(1f, ducked = false),
            "unity",
        )
        T.expectFloatEq(
            0.25f, TransitionLogic.playbackVolume(1f, ducked = true),
            "ducked",
        )
        T.expectFloatEq(
            0.125f, TransitionLogic.playbackVolume(0.5f, ducked = true),
            "headroom and duck stack",
        )
        T.expectFloatEq(
            1f, TransitionLogic.playbackVolume(Float.NaN, ducked = false),
            "NaN factor reads as unity, never a NaN volume",
        )
        T.expectFloatEq(
            1f,
            TransitionLogic.playbackVolume(
                Float.POSITIVE_INFINITY, ducked = false,
            ), "infinite factor clamps to unity",
        )
        T.expectFloatEq(
            0f, TransitionLogic.playbackVolume(-1f, ducked = false),
            "negative factor clamps to silence floor",
        )
        // Sudden-pause recovery bound: the late-stall tick must
        // land soon after the watchdog window, not ~9 s later.
        T.expectEq(
            5_000L, TransitionLogic.STALL_CHECK_INTERVAL_MS,
            "stall recovery within 5 s at any point in the track",
        )
    }

    T.test("pass27: fresh focus grant clears a leftover duck") {
        // Duck, then transient loss, then manual resume/tap takes
        // focus back with a fresh grant: no gain callback follows,
        // so the 0.25 duck must clear here or it sticks all track.
        T.expectFalse(
            TransitionLogic.duckAfterFocusRequest(
                ducked = true, hadFocus = false,
                TransitionLogic.FocusRequestOutcome.GRANTED,
            ), "fresh grant un-ducks",
        )
        T.expectTrue(
            TransitionLogic.duckAfterFocusRequest(
                ducked = true, hadFocus = true,
                TransitionLogic.FocusRequestOutcome.GRANTED,
            ), "already holding focus: prompt may still speak",
        )
        T.expectTrue(
            TransitionLogic.duckAfterFocusRequest(
                ducked = true, hadFocus = false,
                TransitionLogic.FocusRequestOutcome.DELAYED,
            ), "delayed wait keeps duck until the gain",
        )
        T.expectTrue(
            TransitionLogic.duckAfterFocusRequest(
                ducked = true, hadFocus = false,
                TransitionLogic.FocusRequestOutcome.FAILED,
            ), "refusal keeps duck for the next fresh grant",
        )
        T.expectFalse(
            TransitionLogic.duckAfterFocusRequest(
                ducked = false, hadFocus = false,
                TransitionLogic.FocusRequestOutcome.GRANTED,
            ), "no duck stays no duck",
        )
    }

    T.test("pass27: play intent follows focus outcome, not stale state") {
        // DELAYED tap from paused arms intent (lost-grant stall
        // guard); FAILED tap from playing lands plain paused.
        T.expectTrue(
            TransitionLogic.playIntentAfterFocusOutcome(
                TransitionLogic.FocusRequestOutcome.DELAYED,
            ), "delayed tap is armed",
        )
        T.expectTrue(
            TransitionLogic.playIntentAfterFocusOutcome(
                TransitionLogic.FocusRequestOutcome.GRANTED,
            ), "granted tap is armed",
        )
        T.expectFalse(
            TransitionLogic.playIntentAfterFocusOutcome(
                TransitionLogic.FocusRequestOutcome.FAILED,
            ), "refused tap is plain paused",
        )
        T.expectFalse(
            TransitionLogic.playIntentAfterResumeFocusFailure(
                automatic = false,
            ), "refused manual Play lands plain paused",
        )
        T.expectTrue(
            TransitionLogic.playIntentAfterResumeFocusFailure(
                automatic = true,
            ), "automatic recovery keeps trying",
        )
        T.expectFalse(
            TransitionLogic.playIntentAfterGiveUp(
                waitingForFocusGain = false,
            ), "error give-up ends intent",
        )
        T.expectTrue(
            TransitionLogic.playIntentAfterGiveUp(
                waitingForFocusGain = true,
            ), "focus wait still owns the restart after give-up",
        )
    }

    T.test("pass27: preload duration falls back to library value") {
        T.expectEq(
            200_000,
            TransitionLogic.effectiveDurationMs(200_000, 180_000L),
            "player duration wins",
        )
        T.expectEq(
            180_000,
            TransitionLogic.effectiveDurationMs(0, 180_000L),
            "unknown player duration uses library",
        )
        T.expectEq(
            180_000,
            TransitionLogic.effectiveDurationMs(-1, 180_000L),
            "negative unknown uses library",
        )
        T.expectEq(
            0,
            TransitionLogic.effectiveDurationMs(0, 0L),
            "both unknown stays unknown (no preload)",
        )
        T.expectEq(
            Int.MAX_VALUE,
            TransitionLogic.effectiveDurationMs(0, Long.MAX_VALUE),
            "library value clamps into Int range",
        )
        // And the plan actually arms for such a track near its end.
        val plan = TransitionLogic.preloadPlan(
            queueSize = 3, orderSize = 3, orderPos = 0,
            shuffle = false, repeat = false, playing = true,
            durationMs = TransitionLogic.effectiveDurationMs(0, 180_000L),
            positionMs = 175_000,
        )
        T.expectTrue(
            plan is TransitionLogic.PreloadPlan.Arm && plan.delayMs == 0L,
            "unknown-duration track preloads gaplessly: $plan",
        )
    }

    T.test("pass33: automatic focus-wait resume is not a manual press") {
        // The watchdog/stall focus re-requests used to call
        // resume() as manual: FAILED toasted and cleared intent.
        // AUTOMATIC is silent + intent-keeping but still re-arms
        // fully; only WATCHDOG is light.
        val user = TransitionLogic.ResumeOrigin.USER
        val auto = TransitionLogic.ResumeOrigin.AUTOMATIC
        val watchdog = TransitionLogic.ResumeOrigin.WATCHDOG
        T.expectFalse(user.automatic, "user press is manual")
        T.expectFalse(user.light, "user press re-arms fully")
        T.expectTrue(auto.automatic, "focus re-request is automatic")
        T.expectFalse(auto.light, "focus re-request re-arms fully")
        T.expectTrue(watchdog.automatic, "watchdog resume is automatic")
        T.expectTrue(watchdog.light, "watchdog resume stays light")
        for (origin in listOf(auto, watchdog)) {
            T.expectEq(
                null,
                TransitionLogic.focusResumeError(
                    origin.automatic,
                    TransitionLogic.FocusRequestOutcome.FAILED,
                ), "$origin refusal is silent",
            )
            T.expectTrue(
                TransitionLogic.playIntentAfterResumeFocusFailure(
                    origin.automatic,
                ), "$origin refusal keeps intent for the retry tick",
            )
        }
    }

    T.test("pass33: volume headroom when the limiter will not run") {
        // A usable-but-disabled dynamics engine (Auto off, small
        // manual boost) runs no limiter/input gain, so volume
        // headroom must cover the boost like the no-engine case.
        T.expectFalse(
            TransitionLogic.dynamicsWillEnable(
                autoEq = false, manualMaxDb = 1f, targetBassDb = 1f,
            ), "small manual boost keeps dynamics disabled",
        )
        T.expectTrue(
            TransitionLogic.dynamicsWillEnable(
                autoEq = false, manualMaxDb = 1.1f, targetBassDb = 0f,
            ), "larger manual boost enables the limiter",
        )
        T.expectTrue(
            TransitionLogic.dynamicsWillEnable(
                autoEq = true, manualMaxDb = 0f, targetBassDb = 0f,
            ), "Auto EQ always enables dynamics",
        )
        T.expectFalse(
            TransitionLogic.dynamicsWillEnable(
                autoEq = false,
                manualMaxDb = Float.NaN, targetBassDb = Float.NaN,
            ), "NaN boosts read as neutral, never enable",
        )
        T.expectTrue(
            TransitionLogic.volumeHeadroomNeeded(
                dynamicsUsable = true, dynamicsWillEnable = false,
            ), "disabled engine: headroom covers the boost",
        )
        T.expectTrue(
            TransitionLogic.volumeHeadroomNeeded(
                dynamicsUsable = false, dynamicsWillEnable = true,
            ), "no usable engine: headroom covers the boost",
        )
        T.expectTrue(
            TransitionLogic.volumeHeadroomNeeded(
                dynamicsUsable = true, dynamicsWillEnable = true,
                dynamicsApplied = false,
            ), "failed dynamics write: headroom until retry lands",
        )
        T.expectFalse(
            TransitionLogic.volumeHeadroomNeeded(
                dynamicsUsable = true, dynamicsWillEnable = true,
                dynamicsApplied = true,
            ), "running limiter: input gain owns headroom",
        )
        // Stage creation and the enable law agree (one law).
        T.expectFalse(
            TransitionLogic.FxStage.DYNAMICS in
                TransitionLogic.fxStagesNeeded(
                    autoEq = false,
                    manualEqDb = floatArrayOf(1f, 0f, 0f, 0f, 0f),
                    effectiveBassDb = 1f,
                    effectiveWidthPercent = 100f,
                    effectiveReverbPercent = 0f,
                    sdkInt = 34,
                ), "small boost creates no dynamics stage",
        )
    }

    T.test("headset route types include USB-C DAC and line routes") {
        // AudioDeviceInfo mirrored values (pass 35): USB-C
        // headphones/DACs enumerate as TYPE_USB_DEVICE, wired
        // amps as line/aux — all private routes, full FX.
        for (type in listOf(3, 4, 5, 7, 8, 11, 19, 22, 23, 26)) {
            T.expectTrue(
                TransitionLogic.isHeadsetRouteType(type),
                "private route type $type",
            )
        }
        // Phone speaker/earpiece and room-speaker routes never
        // count: a real unplug must not resume into them.
        for (type in listOf(0, 1, 2, 6, 9, 10, 12, 13, 20, 24, 25, 27, 29)) {
            T.expectFalse(
                TransitionLogic.isHeadsetRouteType(type),
                "non-headset route type $type",
            )
        }
    }

    T.test("pass36: display position during Preparing") {
        // Preparing toward a restore/scrub landing point: show it,
        // not the preparing player's 0 (session already did).
        T.expectEq(151_000, TransitionLogic.displayPositionMs(
            hasPlayer = true, isPreparing = true,
            pendingSeekMs = 151_000, playerPositionMs = 0,
            restorePositionMs = 0,
        ), "pending seek wins while preparing")
        T.expectEq(0, TransitionLogic.displayPositionMs(
            hasPlayer = true, isPreparing = true,
            pendingSeekMs = null, playerPositionMs = 0,
            restorePositionMs = 151_000,
        ), "fresh preparing track starts at 0, restore is stale")
        // Prepared: real player position wins even if a pending
        // seek somehow survived (both listeners consume it).
        T.expectEq(42_000, TransitionLogic.displayPositionMs(
            hasPlayer = true, isPreparing = false,
            pendingSeekMs = 151_000, playerPositionMs = 42_000,
            restorePositionMs = 0,
        ), "player position authoritative once prepared")
        T.expectEq(151_000, TransitionLogic.displayPositionMs(
            hasPlayer = false, isPreparing = false,
            pendingSeekMs = null, playerPositionMs = 0,
            restorePositionMs = 151_000,
        ), "no player shows restore point")
        T.expectEq(0, TransitionLogic.displayPositionMs(
            hasPlayer = true, isPreparing = false,
            pendingSeekMs = null, playerPositionMs = -5,
            restorePositionMs = -9,
        ), "never negative")
    }

}

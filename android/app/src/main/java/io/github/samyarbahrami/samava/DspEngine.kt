package io.github.samyarbahrami.samava

import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.log10
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.sin
import kotlin.math.sqrt

/**
 * Parameters for [DspEngine]. A fresh instance is handed to the engine
 * whenever a setting changes; the engine reads it once per audio block
 * through a @Volatile reference, so the UI thread never locks against
 * the audio thread.
 *
 * Ranges (values outside are clamped by the engine, NaN falls back to
 * the neutral value): [eqDb] five bands 60/250/1000/4000/12000 Hz,
 * each -12..+12 dB; [bassDb] -12..+12 dB; [widthPercent] 0..200
 * (100 = natural stereo, 0 = mono); [reverbPercent] 0..60;
 * [autoStrength] "gentle" / "balanced" / "strong" (anything else is
 * treated as balanced); [volume] 0..2, 1 = unity.
 */
class DspParams(
    val eqDb: FloatArray = FloatArray(5),
    val bassDb: Float = 0f,
    val widthPercent: Float = 100f,
    val reverbPercent: Float = 0f,
    val autoEq: Boolean = false,
    val autoStrength: String = "balanced",
    val volume: Float = 1f,
)

/**
 * Samava's in-app DSP chain: pure PCM in, pure PCM out.
 *
 * This replaces the Android MediaPlayer + audiofx route (Equalizer /
 * BassBoost / Virtualizer / EnvironmentalReverb / DynamicsProcessing),
 * which silently did nothing or paused playback on some OEM builds.
 * Because every effect here is arithmetic on the decoded samples, the
 * result is identical on every phone and every output route (speaker,
 * wired, Bluetooth): there is deliberately no route-specific scaling
 * and no platform effect to be missing, rounded, or broken.
 *
 * Chain: sanitize -> Auto EQ analysis (pre-EQ tap) -> headroom gain ->
 * 5-band RBJ biquad EQ + bass shelf -> mid/side width -> automatic
 * spatial (Auto EQ only) -> Freeverb-style reverb -> volume -> limiter.
 *
 * Real-time safety: [process] allocates nothing in steady state (all
 * buffers, filter states and coefficient arrays are preallocated),
 * takes no locks, and reads [params] once per block. Parameter changes
 * are smoothed (gains/coefficients ramp over ~30 ms, width/wet/volume
 * per sample) so dragging a slider never clicks.
 *
 * Exact bypass: when everything is flat (EQ/bass 0, width 100, reverb
 * 0, Auto EQ off, volume 1) and the smoothing has settled, samples pass
 * through bit-exact (only NaN/Inf sanitized, beyond-+-1 clamped), so a
 * hi-res file is never degraded by processing the user did not ask for.
 *
 * Sample rates from 22050 to 96000 (and beyond, clamped internally to
 * 8000..192000) are supported: filter frequencies clamp below Nyquist
 * and reverb/delay tunings scale with the rate.
 */
class DspEngine(val sampleRate: Int) {

    /** Current parameters; replace the whole instance to change them. */
    @Volatile
    var params: DspParams = DspParams()

    private val sr: Int = sampleRate.coerceIn(8000, 192000)
    private val srD: Double = sr.toDouble()

    // ---- Effective values for the UI -------------------------------------
    // Manual base plus whatever Auto EQ is currently adding. When Auto
    // EQ is off these are exactly the (clamped) manual values and the
    // correction is exactly zero, even while the audible correction is
    // still ramping out click-free over the next ~100 ms.

    /** Effective EQ gains (manual + Auto EQ correction), dB per band. */
    val effectiveEqDb: FloatArray
        get() {
            val p = params
            val out = FloatArray(5)
            for (i in 0 until 5) {
                val manual = clampDb(manualEq(p, i), 12f)
                val auto = if (p.autoEq) correctionSmooth[i] else 0f
                out[i] = clampDb(manual + auto, EFFECTIVE_EQ_CAP_DB)
            }
            return out
        }

    /** Effective bass shelf gain, dB (manual + automatic offset). */
    val effectiveBassDb: Float
        get() {
            val p = params
            val auto = if (p.autoEq) autoBassSmooth else 0f
            return clampDb(clampDb(p.bassDb.nanOr(0f), 12f) + auto, 12f)
        }

    /** Effective stereo width, percent (manual + automatic offset). */
    val effectiveWidthPercent: Float
        get() {
            val p = params
            val auto = if (p.autoEq) autoWidthSmooth else 0f
            return (p.widthPercent.nanOr(100f).coerceIn(0f, 200f) + auto)
                .coerceIn(0f, 200f)
        }

    /** Effective reverb amount, percent (manual + automatic offset). */
    val effectiveReverbPercent: Float
        get() {
            val p = params
            val auto = if (p.autoEq) autoReverbSmooth else 0f
            return (p.reverbPercent.nanOr(0f).coerceIn(0f, 60f) + auto)
                .coerceIn(0f, 60f)
        }

    /** Auto EQ correction per band, dB; all zero while Auto EQ is off. */
    val autoCorrectionDb: FloatArray
        get() {
            val out = FloatArray(5)
            if (params.autoEq) {
                for (i in 0 until 5) out[i] = correctionSmooth[i]
            }
            return out
        }

    // ---- Manual snapshot (refreshed once per process() call) -------------
    private val manEq = FloatArray(5)
    private var manBass = 0f
    private var manWidth = 100f
    private var manReverb = 0f
    private var manVolume = 1f
    private var autoOn = false
    private var strengthScale = 0.75f   // correction amount multiplier
    private var baseBassOffset = 1.2f   // automatic offsets at full presence
    private var baseWidthOffset = 30f
    private var baseReverbOffset = 6f
    private var spatialBase = 0.6f      // automatic spatial amount

    // ---- Smoothed (audible) state ----------------------------------------
    private val eqGainSmooth = FloatArray(5)      // manual + correction
    private var bassGainSmooth = 0f
    private var widthSmooth = 100f                // percent
    private var wetGainSmooth = 0f
    private var dryGainSmooth = 1f
    private var volumeSmooth = 1f
    private var headroomSmooth = 1f
    private var spatialSmooth = 0f

    // Targets refreshed every TICK_FRAMES frames from manual + auto state.
    private var widthTarget = 100f
    private var wetGainTarget = 0f
    private var dryGainTarget = 1f
    private var volumeTarget = 1f
    private var headroomTarget = 1f
    private var spatialTarget = 0f
    private var framesSinceTick = TICK_FRAMES // force a tick on first block

    // ---- EQ / bass biquads ------------------------------------------------
    // Filters 0..4 = EQ bands, 5 = bass shelf. Coefficients are stored
    // normalized (a0 divided out) as [b0, b1, b2, a1, a2]; states are
    // [x1, x2, y1, y2] per filter per channel. Double precision keeps
    // the 60 Hz shelf stable and click-free at 96 kHz.
    private val coeffs = DoubleArray(6 * 5)
    private val coeffGain = FloatArray(6) // gain the coefficients encode
    private val biquadState = DoubleArray(6 * 2 * 4)

    // ---- Auto EQ analysis --------------------------------------------------
    // Five RBJ bandpass energy estimators (constant 0 dB peak gain,
    // Q = 0.8) on the mono sum of the pre-EQ input. With bandwidth
    // proportional to centre frequency, pink-ish music measures roughly
    // flat across the bands, so the correction can aim at a musical
    // target curve instead of fighting the natural spectral slope.
    private val analysisCoeffs = DoubleArray(5 * 5)
    private val analysisState = DoubleArray(5 * 4)
    private val bandEnergy = DoubleArray(5)
    private var totalEnergy = 0.0
    private var midEnergy = 0.0
    private var sideEnergy = 0.0
    private var presenceSmooth = 0f // 0 in silence .. 1 at normal level
    private var framesSinceAnalysis = 0

    private val correctionDesired = FloatArray(5)
    private val correctionSmooth = FloatArray(5)
    private var autoBassDesired = 0f
    private var autoWidthDesired = 0f
    private var autoReverbDesired = 0f
    private var autoBassSmooth = 0f
    private var autoWidthSmooth = 0f
    private var autoReverbSmooth = 0f

    // ---- Automatic spatial -------------------------------------------------
    // Feedforward only (crossfeed + early reflections from a delay ring),
    // so it can never oscillate. Active only while Auto EQ is on.
    private val delayRing = FloatArray(DELAY_RING_FRAMES * 2)
    private var delayWrite = 0
    private var sideLowState = 0f
    private var crossfeedLpL = 0f
    private var crossfeedLpR = 0f
    private val crossfeedDelayL: Int = max(1, (0.00031f * sr).toInt())
    private val crossfeedDelayR: Int = max(1, (0.00037f * sr).toInt())
    private val earlyDelayA: Int = max(1, (0.0071f * sr).toInt())
    private val earlyDelayB: Int = max(1, (0.0127f * sr).toInt())
    private val sideLowAlpha: Float = (1.0 - exp(-2.0 * PI * 300.0 / srD)).toFloat()
    private val crossfeedLpAlpha: Float = (1.0 - exp(-2.0 * PI * 4000.0 / srD)).toFloat()

    // ---- Reverb (Freeverb-style Schroeder) ---------------------------------
    // 8 feedback combs with lowpass damping into 4 series allpasses per
    // channel; the right channel's tunings are offset (stereo spread) so
    // the tail decorrelates. Tunings scale with sample rate.
    private val combBuffers: Array<FloatArray>
    private val combIndex = IntArray(16)
    private val combFilter = FloatArray(16)
    private val allpassBuffers: Array<FloatArray>
    private val allpassIndex = IntArray(8)
    private var reverbCleared = true
    // Rate-compensated comb damping: a fixed per-sample coefficient
    // would make the tail far brighter/more metallic at 96/192 kHz.
    private val combDamp: Float =
        COMB_DAMP.toDouble().pow(44100.0 / srD).toFloat()

    // ---- Limiter -------------------------------------------------------------
    private var limiterGain = 1f
    private var statePoisoned = false

    // Smoothing coefficients (one-pole, per sample unless noted).
    private val alphaWidth = onePoleAlpha(0.030)
    private val alphaWet = onePoleAlpha(0.050)
    private val alphaVolume = onePoleAlpha(0.015)
    private val alphaHeadroom = onePoleAlpha(0.050)
    private val alphaSpatial = onePoleAlpha(0.080)
    private val alphaLimiterRelease = onePoleAlpha(0.090)
    private val alphaBandEnergy = 1.0 - exp(-1.0 / (0.9 * srD))
    private val alphaTotalEnergy = 1.0 - exp(-1.0 / (0.25 * srD))
    private val alphaMidSideEnergy = 1.0 - exp(-1.0 / (0.9 * srD))

    init {
        val scale = sr / 44100.0
        val spread = max(1, (STEREO_SPREAD * scale).toInt())
        combBuffers = Array(16) { i ->
            val tuning = COMB_TUNINGS[i % 8] + if (i >= 8) spread else 0
            FloatArray(max(8, (tuning * scale).toInt()))
        }
        allpassBuffers = Array(8) { i ->
            val tuning = ALLPASS_TUNINGS[i % 4] + if (i >= 4) spread else 0
            FloatArray(max(8, (tuning * scale).toInt()))
        }
        for (f in 0 until 6) setIdentityCoeffs(f)
        for (band in 0 until 5) {
            computeBandpassCoeffs(band, ANALYSIS_FREQS[band])
        }
    }

    private fun onePoleAlpha(tauSeconds: Double): Float =
        (1.0 - exp(-1.0 / (tauSeconds * srD))).toFloat()

    /**
     * Clears all tails, filter state and Auto EQ analysis (track change /
     * seek) and snaps the smoothed controls to the current [params], so
     * the next block starts clean instead of ramping from the old song.
     */
    fun reset() {
        clearAudioState()
        snapshotParams()
        for (i in 0 until 5) {
            correctionDesired[i] = 0f
            correctionSmooth[i] = 0f
            eqGainSmooth[i] = clampDb(manEq[i], 12f)
        }
        autoBassDesired = 0f; autoWidthDesired = 0f; autoReverbDesired = 0f
        autoBassSmooth = 0f; autoWidthSmooth = 0f; autoReverbSmooth = 0f
        presenceSmooth = 0f
        bassGainSmooth = clampDb(manBass, 12f)
        widthSmooth = manWidth
        volumeSmooth = manVolume
        spatialSmooth = 0f
        limiterGain = 1f
        framesSinceTick = TICK_FRAMES
        framesSinceAnalysis = 0
        tick() // refresh targets + coefficients from the snapped state
        wetGainSmooth = wetGainTarget
        dryGainSmooth = dryGainTarget
        headroomSmooth = headroomTarget
        widthSmooth = widthTarget
        volumeSmooth = volumeTarget
        spatialSmooth = 0f
    }

    private fun clearAudioState() {
        biquadState.fill(0.0)
        analysisState.fill(0.0)
        bandEnergy.fill(0.0)
        totalEnergy = 0.0; midEnergy = 0.0; sideEnergy = 0.0
        delayRing.fill(0f)
        delayWrite = 0
        sideLowState = 0f
        crossfeedLpL = 0f; crossfeedLpR = 0f
        for (b in combBuffers) b.fill(0f)
        for (b in allpassBuffers) b.fill(0f)
        combIndex.fill(0); combFilter.fill(0f); allpassIndex.fill(0)
        reverbCleared = true
        statePoisoned = false
    }

    /**
     * Processes [frames] interleaved stereo frames in place in [buf]
     * (L, R, L, R, ...). No allocation, no locking; safe on the audio
     * thread. Frames beyond the buffer length are ignored.
     */
    fun process(buf: FloatArray, frames: Int) {
        if (frames <= 0) return
        val count = min(frames, buf.size / 2)
        if (count <= 0) return
        snapshotParams()

        if (isSettledBypass()) {
            processBypass(buf, count)
            return
        }

        var i = 0
        while (i < count) {
            if (framesSinceTick >= TICK_FRAMES) {
                tick()
                framesSinceTick = 0
            }
            framesSinceTick++

            val idx = i * 2
            var l = sanitize(buf[idx])
            var r = sanitize(buf[idx + 1])

            // Analysis always runs (cheap, mono) so Auto EQ already
            // knows the spectrum the moment it is switched on; the
            // correction itself is only applied while Auto EQ is on.
            analyze(l, r)
            if (++framesSinceAnalysis >= ANALYSIS_FRAMES) {
                framesSinceAnalysis = 0
                updateAutoTargets()
            }

            // Headroom compensation: pull the input down a little when
            // boosts are active so the limiter rarely has to work, but
            // only 12% of the largest boost (max 2 dB) — the old 60%
            // law made boosted/Auto sound quieter than flat, which
            // reads as "not better". The limiter catches the rest.
            headroomSmooth += (headroomTarget - headroomSmooth) * alphaHeadroom
            if (abs(headroomTarget - headroomSmooth) < 0.0005f) {
                headroomSmooth = headroomTarget
            }
            l *= headroomSmooth
            r *= headroomSmooth

            // EQ + bass shelf (skipped per-filter while exactly flat).
            for (f in 0 until 6) {
                if (coeffGain[f] == 0f) {
                    trackIdentityState(f, l, r)
                } else {
                    l = runBiquad(f, 0, l)
                    r = runBiquad(f, 1, r)
                }
            }

            // Width: mid/side. 0% => L == R exactly, 100% identity,
            // 200% doubles the side signal.
            widthSmooth += (widthTarget - widthSmooth) * alphaWidth
            if (abs(widthTarget - widthSmooth) < 0.02f) widthSmooth = widthTarget
            val mid = (l + r) * 0.5f
            var side = (l - r) * 0.5f
            side *= widthSmooth * 0.01f

            // Automatic spatial (Auto EQ only): frequency-dependent
            // side widening — highs widen, bass stays centred/tight.
            spatialSmooth += (spatialTarget - spatialSmooth) * alphaSpatial
            if (spatialTarget == 0f && spatialSmooth < 0.0005f) spatialSmooth = 0f
            if (spatialSmooth > 0f) {
                sideLowState += (side - sideLowState) * sideLowAlpha
                val sideHigh = side - sideLowState
                side = sideLowState * (1f - 0.15f * spatialSmooth) +
                    sideHigh * (1f + 0.7f * spatialSmooth)
            } else {
                sideLowState = side
            }
            l = mid + side
            r = mid - side

            // Crossfeed + early reflections from the delay ring
            // (feedforward, decorrelates even mono input). The ring is
            // always written so engaging spatial never replays stale
            // audio; the taps are only mixed in while spatial > 0.
            val wIdx = delayWrite * 2
            delayRing[wIdx] = l
            delayRing[wIdx + 1] = r
            if (spatialSmooth > 0f) {
                val xfR = delayRead(crossfeedDelayL, 1)
                val xfL = delayRead(crossfeedDelayR, 0)
                crossfeedLpL += (xfR - crossfeedLpL) * crossfeedLpAlpha
                crossfeedLpR += (xfL - crossfeedLpR) * crossfeedLpAlpha
                val earlyR = delayRead(earlyDelayA, 1)
                val earlyL = delayRead(earlyDelayB, 0)
                val s = spatialSmooth
                l += s * (0.16f * crossfeedLpL + 0.07f * earlyR)
                r += s * (0.16f * crossfeedLpR + 0.05f * earlyL)
            }
            delayWrite = (delayWrite + 1) and (DELAY_RING_FRAMES - 1)

            // Reverb: wet added to a slightly pulled-back dry so 60%
            // is clearly spacious without washing out the vocal.
            wetGainSmooth += (wetGainTarget - wetGainSmooth) * alphaWet
            dryGainSmooth += (dryGainTarget - dryGainSmooth) * alphaWet
            if (wetGainTarget == 0f && wetGainSmooth < 0.0005f) {
                wetGainSmooth = 0f
                if (!reverbCleared) {
                    clearReverb()
                }
            }
            if (wetGainSmooth > 0f) {
                reverbCleared = false
                val wetL = runReverbChannel(0, l)
                val wetR = runReverbChannel(1, r)
                l = l * dryGainSmooth + wetL * wetGainSmooth
                r = r * dryGainSmooth + wetR * wetGainSmooth
            } else if (!reverbCleared) {
                // Keep the tail decaying inaudibly is pointless; the
                // state was cleared when the wet gain reached zero.
                reverbCleared = true
            }

            volumeSmooth += (volumeTarget - volumeSmooth) * alphaVolume
            if (abs(volumeTarget - volumeSmooth) < 0.0005f) volumeSmooth = volumeTarget
            l *= volumeSmooth
            r *= volumeSmooth

            // Limiter: instant attack to the ceiling, ~90 ms release.
            // Below the ceiling the gain is exactly 1 (identity).
            limiterGain += (1f - limiterGain) * alphaLimiterRelease
            if (limiterGain > 0.9995f) limiterGain = 1f
            val peak = max(abs(l), abs(r))
            if (peak * limiterGain > CEILING) {
                limiterGain = CEILING / peak
            }
            l = clampSample(l * limiterGain)
            r = clampSample(r * limiterGain)

            buf[idx] = l
            buf[idx + 1] = r
            i++
        }

        if (statePoisoned) {
            // A non-finite sample reached the output (should be
            // impossible with sanitized input and stable filters):
            // drop all state so the next block starts clean instead of
            // emitting NaN forever.
            clearAudioState()
            limiterGain = 1f
        }
    }

    /**
     * Bit-exact pass-through. When the user asked for no processing
     * (flat EQ, Auto EQ off, volume 1) the samples must reach the
     * track unchanged — in particular a hi-res FLAC mastered near
     * 0 dBFS must not be ducked by a -1 dBFS limiter, which reads
     * as the player ruining the quality. Only non-finite samples
     * are sanitized and values beyond +-1 are clamped, neither of
     * which occurs in real decoded audio.
     */
    private fun processBypass(buf: FloatArray, count: Int) {
        var i = 0
        while (i < count) {
            val idx = i * 2
            val l = sanitize(buf[idx])
            val r = sanitize(buf[idx + 1])
            // Keep the analysis warm even in bypass so switching Auto
            // EQ on mid-song starts from the real spectrum.
            analyze(l, r)
            if (++framesSinceAnalysis >= ANALYSIS_FRAMES) {
                framesSinceAnalysis = 0
                updateAutoTargets()
            }
            buf[idx] = l.coerceIn(-1f, 1f)
            buf[idx + 1] = r.coerceIn(-1f, 1f)
            i++
        }
        limiterGain = 1f
    }

    private fun isSettledBypass(): Boolean {
        if (autoOn || manBass != 0f || manWidth != 100f ||
            manReverb != 0f || manVolume != 1f
        ) return false
        for (i in 0 until 5) if (manEq[i] != 0f) return false
        // Smoothed state must also have settled, otherwise a ramp-out
        // (e.g. reverb tail, EQ returning to flat) would be cut off.
        if (bassGainSmooth != 0f || widthSmooth != 100f ||
            wetGainSmooth != 0f || dryGainSmooth != 1f || volumeSmooth != 1f ||
            spatialSmooth != 0f || headroomSmooth != 1f
        ) return false
        for (i in 0 until 5) if (eqGainSmooth[i] != 0f) return false
        return true
    }

    private fun snapshotParams() {
        val p = params
        for (i in 0 until 5) manEq[i] = clampDb(manualEq(p, i), 12f)
        manBass = clampDb(p.bassDb.nanOr(0f), 12f)
        manWidth = p.widthPercent.nanOr(100f).coerceIn(0f, 200f)
        manReverb = p.reverbPercent.nanOr(0f).coerceIn(0f, 60f)
        manVolume = p.volume.nanOr(1f).coerceIn(0f, 2f)
        autoOn = p.autoEq
        when (p.autoStrength) {
            "gentle" -> {
                strengthScale = 0.55f; baseBassOffset = 0.9f
                baseWidthOffset = 16f; baseReverbOffset = 4f; spatialBase = 0.45f
            }
            "strong" -> {
                strengthScale = 1.25f; baseBassOffset = 2.6f
                baseWidthOffset = 55f; baseReverbOffset = 14f; spatialBase = 1.0f
            }
            else -> {
                strengthScale = 0.9f; baseBassOffset = 1.7f
                baseWidthOffset = 38f; baseReverbOffset = 8f; spatialBase = 0.75f
            }
        }
    }

    /**
     * Every [TICK_FRAMES] frames: chase the auto/manual targets with
     * the smoothed gains and refresh biquad coefficients whose gain has
     * moved. Coefficient recomputation (a few trig calls) at this
     * cadence is negligible and keeps per-sample work allocation-free.
     */
    private fun tick() {
        val corrAlpha = tickAlpha(if (autoOn) 0.22 else 0.18)
        val offsetAlpha = tickAlpha(if (autoOn) 0.6 else 0.25)
        val gainAlpha = tickAlpha(0.030)

        for (i in 0 until 5) {
            // Before the analyzer has signal (song start, quiet intro)
            // the static voicing alone is the target, so toggling
            // Auto EQ is audible immediately instead of after seconds
            // of adaptation.
            val corrTarget = when {
                !autoOn -> 0f
                correctionDesired[i] != 0f -> correctionDesired[i]
                presenceSmooth > 0.02f -> STATIC_VOICING_DB[i] * strengthScale
                else -> 0f
            }
            correctionSmooth[i] += (corrTarget - correctionSmooth[i]) * corrAlpha
            if (abs(correctionSmooth[i]) < 0.005f && corrTarget == 0f) {
                correctionSmooth[i] = 0f
            }
            val eqTarget = clampDb(manEq[i] + correctionSmooth[i], EFFECTIVE_EQ_CAP_DB)
            eqGainSmooth[i] += (eqTarget - eqGainSmooth[i]) * gainAlpha
            if (abs(eqTarget - eqGainSmooth[i]) < 0.01f) eqGainSmooth[i] = eqTarget
        }
        autoBassSmooth += ((if (autoOn) autoBassDesired else 0f) - autoBassSmooth) * offsetAlpha
        autoWidthSmooth += ((if (autoOn) autoWidthDesired else 0f) - autoWidthSmooth) * offsetAlpha
        autoReverbSmooth += ((if (autoOn) autoReverbDesired else 0f) - autoReverbSmooth) * offsetAlpha
        if (!autoOn) {
            if (abs(autoBassSmooth) < 0.005f) autoBassSmooth = 0f
            if (abs(autoWidthSmooth) < 0.05f) autoWidthSmooth = 0f
            if (abs(autoReverbSmooth) < 0.05f) autoReverbSmooth = 0f
        }

        val bassTarget = clampDb(manBass + autoBassSmooth, 12f)
        bassGainSmooth += (bassTarget - bassGainSmooth) * gainAlpha
        if (abs(bassTarget - bassGainSmooth) < 0.01f) bassGainSmooth = bassTarget

        widthTarget = (manWidth + autoWidthSmooth).coerceIn(0f, 200f)
        val reverbTarget = (manReverb + autoReverbSmooth).coerceIn(0f, 60f)
        val wetNorm = reverbTarget / 60f
        wetGainTarget = if (wetNorm <= 0f) 0f else WET_GAIN_MAX * wetNorm.pow(0.75f)
        dryGainTarget = 1f - 0.15f * wetNorm
        volumeTarget = manVolume
        spatialTarget = if (autoOn) spatialBase * presenceSmooth else 0f

        var maxBoost = max(0f, bassTarget)
        for (i in 0 until 5) maxBoost = max(maxBoost, eqGainSmooth[i])
        val headroomDb = min(0.10f * maxBoost, 1.6f)
        // Makeup gain while Auto EQ is on: the voicing must read as
        // "better and more alive", never quieter than off. The
        // limiter (0.98 ceiling) keeps peaks clean.
        val makeupDb = if (autoOn) 0.9f * strengthScale * presenceSmooth else 0f
        headroomTarget = 10f.pow((makeupDb - headroomDb) / 20f)

        for (f in 0 until 6) {
            val gain = if (f < 5) eqGainSmooth[f] else bassGainSmooth
            if (abs(gain - coeffGain[f]) > 0.002f) {
                if (gain == 0f) setIdentityCoeffs(f) else computeCoeffs(f, gain)
                coeffGain[f] = gain
            }
        }
    }

    private fun tickAlpha(tauSeconds: Double): Float =
        (1.0 - exp(-TICK_FRAMES / (tauSeconds * srD))).toFloat()

    // ---- Analysis ------------------------------------------------------------

    private fun analyze(l: Float, r: Float) {
        val mono = (l + r) * 0.5
        val mid = mono
        val side = (l - r) * 0.5
        totalEnergy += alphaTotalEnergy * (mono * mono - totalEnergy)
        midEnergy += alphaMidSideEnergy * (mid * mid - midEnergy)
        sideEnergy += alphaMidSideEnergy * (side * side - sideEnergy)
        for (band in 0 until 5) {
            val y = runAnalysisBiquad(band, mono.toFloat())
            bandEnergy[band] += alphaBandEnergy * (y * y - bandEnergy[band])
        }
    }

    /**
     * Every [ANALYSIS_FRAMES] frames: turn the long-term band energies
     * into a correction toward the musical target plus automatic
     * bass/width/reverb offsets. A silence gate freezes the correction
     * (it must never chase silence or boost hiss between songs) while
     * the presence factor fades the automatic additions out.
     */
    private fun updateAutoTargets() {
        val rms = sqrt(totalEnergy)
        val rmsDb = 20.0 * log10(rms + 1e-9)
        val presenceTarget = ((rmsDb + 52.0) / 24.0).coerceIn(0.0, 1.0).toFloat()
        val presenceAlpha = (1.0 - exp(-ANALYSIS_FRAMES / (0.4 * srD))).toFloat()
        presenceSmooth += (presenceTarget - presenceSmooth) * presenceAlpha
        if (presenceTarget == 0f && presenceSmooth < 0.001f) presenceSmooth = 0f

        if (!autoOn) return
        if (rms < SILENCE_GATE_RMS) return // hold last correction

        // Relative band levels (dB vs the mean band), floored so a band
        // with no content at all asks for a bounded boost, not infinity.
        var meanDb = 0.0
        val levelDb = scratchLevelDb
        for (i in 0 until 5) {
            levelDb[i] = 10.0 * log10(bandEnergy[i] + 1e-12)
            meanDb += levelDb[i]
        }
        meanDb /= 5.0
        val rel = scratchRelDb
        for (i in 0 until 5) {
            rel[i] = (levelDb[i] - meanDb).coerceIn(-18.0, 18.0).toFloat()
        }

        // Desired correction = static musical voicing (audible the
        // moment Auto EQ is switched on, on every song) + adaptive
        // correction toward the target for this song's spectrum.
        // The previous mean-removed adaptive-only law could converge
        // to a near-flat nudge on already-balanced music, which made
        // Auto EQ on/off sound the same. The voicing is deliberately
        // warm/present (bass weight, vocal presence, air) and the
        // adaptive part is mean-removed so it only rebalances.
        var adaptiveMean = 0f
        val adaptive = scratchAdaptiveDb
        for (i in 0 until 5) {
            adaptive[i] =
                (TARGET_REL_DB[i] - rel[i]) * CORRECTION_FACTOR * strengthScale
            adaptiveMean += adaptive[i]
        }
        adaptiveMean /= 5f
        for (i in 0 until 5) {
            correctionDesired[i] = clampDb(
                STATIC_VOICING_DB[i] * strengthScale + (adaptive[i] - adaptiveMean),
                8f,
            )
        }

        // Automatic offsets, derived from the analysis so they help
        // this song instead of blindly stacking: already bass-heavy
        // music gets less (or negative) automatic bass, narrow/mono
        // music gets more widening, dull music gets less reverb wash.
        val presence = presenceSmooth
        val excessBass = rel[0] - TARGET_REL_DB[0]
        autoBassDesired = (baseBassOffset - 0.22f * excessBass)
            .coerceIn(-3f, 3.5f) * presence
        val sideRatio = sqrt(
            (sideEnergy / (midEnergy + sideEnergy + 1e-12)).coerceIn(0.0, 1.0),
        ).toFloat()
        autoWidthDesired = (baseWidthOffset * (1.25f - 0.9f * sideRatio))
            .coerceIn(2f, 60f) * presence
        val trebleRel = rel[4].coerceIn(-10f, 10f)
        autoReverbDesired = (baseReverbOffset * (0.85f + 0.04f * trebleRel))
            .coerceIn(1.5f, 18f) * presence
    }

    // Preallocated scratch for updateAutoTargets (no per-call allocation).
    private val scratchLevelDb = DoubleArray(5)
    private val scratchRelDb = FloatArray(5)
    private val scratchAdaptiveDb = FloatArray(5)

    // ---- Biquads ---------------------------------------------------------------

    private fun setIdentityCoeffs(filter: Int) {
        val o = filter * 5
        coeffs[o] = 1.0; coeffs[o + 1] = 0.0; coeffs[o + 2] = 0.0
        coeffs[o + 3] = 0.0; coeffs[o + 4] = 0.0
    }

    /**
     * RBJ Audio EQ Cookbook coefficients. The 60 Hz and 12 kHz bands
     * are shelves whose corners sit at 110 Hz / 8.5 kHz: a shelf only
     * delivers half its dB at its corner, so a literal 60 Hz corner
     * would give +6 dB at 60 Hz for a +12 dB slider and almost nothing
     * an earbud can reproduce. Voicing the corner inward (the same
     * reasoning as FxMath's DynamicsProcessing band edges) makes the
     * named frequency receive near-full gain.
     */
    private fun computeCoeffs(filter: Int, gainDb: Float) {
        val freq: Double
        val kind: Int // 0 lowshelf, 1 peaking, 2 highshelf
        when (filter) {
            0 -> { freq = 110.0; kind = 0 }
            1 -> { freq = 250.0; kind = 1 }
            2 -> { freq = 1000.0; kind = 1 }
            3 -> { freq = 4000.0; kind = 1 }
            4 -> { freq = 8500.0; kind = 2 }
            else -> { freq = 115.0; kind = 0 } // bass shelf
        }
        val f = min(freq, 0.45 * srD).coerceAtLeast(20.0)
        val a = 10.0.pow(gainDb / 40.0)
        val w = 2.0 * PI * f / srD
        val cosW = cos(w)
        val sinW = sin(w)
        val o = filter * 5
        if (kind == 1) {
            val alpha = sinW / (2.0 * 1.0) // Q = 1
            val a0 = 1.0 + alpha / a
            coeffs[o] = (1.0 + alpha * a) / a0
            coeffs[o + 1] = -2.0 * cosW / a0
            coeffs[o + 2] = (1.0 - alpha * a) / a0
            coeffs[o + 3] = -2.0 * cosW / a0
            coeffs[o + 4] = (1.0 - alpha / a) / a0
        } else {
            val shelfSlope = 0.9
            val alpha = sinW / 2.0 *
                sqrt((a + 1.0 / a) * (1.0 / shelfSlope - 1.0) + 2.0)
            val twoSqrtAAlpha = 2.0 * sqrt(a) * alpha
            if (kind == 0) {
                val a0 = (a + 1.0) + (a - 1.0) * cosW + twoSqrtAAlpha
                coeffs[o] = a * ((a + 1.0) - (a - 1.0) * cosW + twoSqrtAAlpha) / a0
                coeffs[o + 1] = 2.0 * a * ((a - 1.0) - (a + 1.0) * cosW) / a0
                coeffs[o + 2] = a * ((a + 1.0) - (a - 1.0) * cosW - twoSqrtAAlpha) / a0
                coeffs[o + 3] = -2.0 * ((a - 1.0) + (a + 1.0) * cosW) / a0
                coeffs[o + 4] = ((a + 1.0) + (a - 1.0) * cosW - twoSqrtAAlpha) / a0
            } else {
                val a0 = (a + 1.0) - (a - 1.0) * cosW + twoSqrtAAlpha
                coeffs[o] = a * ((a + 1.0) + (a - 1.0) * cosW + twoSqrtAAlpha) / a0
                coeffs[o + 1] = -2.0 * a * ((a - 1.0) + (a + 1.0) * cosW) / a0
                coeffs[o + 2] = a * ((a + 1.0) + (a - 1.0) * cosW - twoSqrtAAlpha) / a0
                coeffs[o + 3] = 2.0 * ((a - 1.0) - (a + 1.0) * cosW) / a0
                coeffs[o + 4] = ((a + 1.0) - (a - 1.0) * cosW - twoSqrtAAlpha) / a0
            }
        }
    }

    private fun computeBandpassCoeffs(band: Int, freqHz: Double) {
        val f = min(freqHz, 0.42 * srD).coerceAtLeast(20.0)
        val w = 2.0 * PI * f / srD
        val alpha = sin(w) / (2.0 * 0.8) // Q = 0.8, broad musical bands
        val a0 = 1.0 + alpha
        val o = band * 5
        analysisCoeffs[o] = alpha / a0
        analysisCoeffs[o + 1] = 0.0
        analysisCoeffs[o + 2] = -alpha / a0
        analysisCoeffs[o + 3] = -2.0 * cos(w) / a0
        analysisCoeffs[o + 4] = (1.0 - alpha) / a0
    }

    private fun runBiquad(filter: Int, channel: Int, input: Float): Float {
        val co = filter * 5
        val so = ((filter * 2) + channel) * 4
        val x = input.toDouble()
        val y = coeffs[co] * x +
            coeffs[co + 1] * biquadState[so] +
            coeffs[co + 2] * biquadState[so + 1] -
            coeffs[co + 3] * biquadState[so + 2] -
            coeffs[co + 4] * biquadState[so + 3]
        biquadState[so + 1] = biquadState[so]
        biquadState[so] = x
        biquadState[so + 3] = biquadState[so + 2]
        biquadState[so + 2] = y
        return y.toFloat()
    }

    /** Keeps a flat (skipped) filter's history current so engaging it
     *  later starts from the real signal instead of stale state. */
    private fun trackIdentityState(filter: Int, l: Float, r: Float) {
        for (channel in 0 until 2) {
            val so = ((filter * 2) + channel) * 4
            val x = (if (channel == 0) l else r).toDouble()
            biquadState[so + 1] = biquadState[so]
            biquadState[so] = x
            biquadState[so + 3] = biquadState[so + 2]
            biquadState[so + 2] = x
        }
    }

    private fun runAnalysisBiquad(band: Int, input: Float): Double {
        val co = band * 5
        val so = band * 4
        val x = input.toDouble()
        val y = analysisCoeffs[co] * x +
            analysisCoeffs[co + 1] * analysisState[so] +
            analysisCoeffs[co + 2] * analysisState[so + 1] -
            analysisCoeffs[co + 3] * analysisState[so + 2] -
            analysisCoeffs[co + 4] * analysisState[so + 3]
        analysisState[so + 1] = analysisState[so]
        analysisState[so] = x
        analysisState[so + 3] = analysisState[so + 2]
        analysisState[so + 2] = y
        return y
    }

    // ---- Spatial / reverb helpers ---------------------------------------------

    private fun delayRead(delayFrames: Int, channel: Int): Float {
        val pos = (delayWrite - delayFrames) and (DELAY_RING_FRAMES - 1)
        return delayRing[pos * 2 + channel]
    }

    private fun runReverbChannel(channel: Int, input: Float): Float {
        var sum = 0f
        val combIn = input * COMB_INPUT_GAIN
        for (c in 0 until 8) {
            val ci = channel * 8 + c
            val buf = combBuffers[ci]
            val idx = combIndex[ci]
            val out = buf[idx]
            combFilter[ci] = out * (1f - combDamp) + combFilter[ci] * combDamp
            val fed = combIn + combFilter[ci] * COMB_FEEDBACK
            buf[idx] = if (fed > -1e-15f && fed < 1e-15f) 0f else fed
            combIndex[ci] = if (idx + 1 >= buf.size) 0 else idx + 1
            sum += out
        }
        var wet = sum * 0.125f
        for (a in 0 until 4) {
            val ai = channel * 4 + a
            val buf = allpassBuffers[ai]
            val idx = allpassIndex[ai]
            val bufOut = buf[idx]
            val out = -wet + bufOut
            buf[idx] = wet + bufOut * ALLPASS_FEEDBACK
            allpassIndex[ai] = if (idx + 1 >= buf.size) 0 else idx + 1
            wet = out
        }
        return wet
    }

    private fun clearReverb() {
        for (b in combBuffers) b.fill(0f)
        for (b in allpassBuffers) b.fill(0f)
        combFilter.fill(0f)
        reverbCleared = true
    }

    // ---- Small helpers -----------------------------------------------------------

    private fun sanitize(x: Float): Float = when {
        x.isNaN() || x.isInfinite() -> 0f
        // Real decoded audio never exceeds a few dB over full scale.
        // Clamping absurd magnitudes here means a misdeclared codec
        // buffer can never drive the limiter gain to zero (the
        // "plays in silence" failure) before it is renegotiated.
        x > 2f -> 2f
        x < -2f -> -2f
        else -> x
    }

    private fun clampSample(x: Float): Float {
        if (x.isNaN() || x.isInfinite()) {
            statePoisoned = true
            return 0f
        }
        return x.coerceIn(-CEILING, CEILING)
    }

    private fun manualEq(p: DspParams, i: Int): Float =
        (if (i < p.eqDb.size) p.eqDb[i] else 0f).nanOr(0f)

    private fun clampDb(db: Float, cap: Float): Float =
        db.nanOr(0f).coerceIn(-cap, cap)

    private fun Float.nanOr(fallback: Float): Float =
        if (isNaN()) fallback else this

    private companion object {
        /** FX-path limiter ceiling (about -0.18 dBFS); bypass is bit-exact. */
        const val CEILING = 0.98f
        const val EFFECTIVE_EQ_CAP_DB = 15f
        const val TICK_FRAMES = 32
        const val ANALYSIS_FRAMES = 256
        const val DELAY_RING_FRAMES = 4096 // power of two, >13 ms at 96 kHz
        const val SILENCE_GATE_RMS = 0.0025 // about -52 dBFS
        const val CORRECTION_FACTOR = 0.65f
        const val WET_GAIN_MAX = 0.70f
        const val COMB_INPUT_GAIN = 0.30f
        const val COMB_FEEDBACK = 0.845f
        const val COMB_DAMP = 0.30f
        const val ALLPASS_FEEDBACK = 0.5f
        const val STEREO_SPREAD = 23

        val ANALYSIS_FREQS = doubleArrayOf(60.0, 250.0, 1000.0, 4000.0, 12000.0)

        /**
         * Musical target: relative band levels (dB vs mean band) Auto
         * EQ steers toward — warm punchy bass, flat low-mids (a lift
         * there only adds mud), present vocal, detail and air. The
         * automatic bass/width/reverb offsets stack on top of this,
         * so the bass target stays modest to avoid double-counting.
         */
        val TARGET_REL_DB = floatArrayOf(2.5f, 0f, -0.5f, 0.5f, 1.0f)

        /**
         * Static Auto EQ voicing (dB per band at strengthScale 1):
         * warm bass weight, no low-mid mud, vocal presence, detail
         * and air. Always present while Auto EQ is on so the toggle
         * is clearly audible on any song; the adaptive correction
         * rebalances on top of it per song.
         */
        val STATIC_VOICING_DB = floatArrayOf(2.6f, 0.2f, 0.8f, 1.8f, 1.4f)

        // Freeverb tunings at 44.1 kHz.
        val COMB_TUNINGS = intArrayOf(1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617)
        val ALLPASS_TUNINGS = intArrayOf(556, 441, 341, 225)
    }
}

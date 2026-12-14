package io.github.samyarbahrami.samava

import kotlin.math.ln
import kotlin.math.max
import kotlin.math.pow
import kotlin.math.sqrt

/**
 * Pure Sound Studio math shared by the playback service (which drives
 * the hardware effects) and the UI (which shows the effective values),
 * so what the user reads is exactly what is applied.
 *
 * Precedence rule (clear and predictable): the manual Bass / Width /
 * Reverb sliders are the user's base. While Auto EQ is on it adds a
 * strength-dependent amount on top of that base for every song, and
 * the multiband compressor adapts to the actual signal. Turning
 * Auto EQ off removes every automatic addition (full bypass); the
 * manual base is untouched and persisted either way.
 */
object FxMath {
    /** Samava EQ band centres (Hz), desktop parity. */
    val EQ_TARGETS_HZ = intArrayOf(60, 250, 1000, 4000, 12000)

    /**
     * DynamicsProcessing band cutoff frequencies are UPPER EDGES,
     * not centers: a band processes from the previous cutoff up to
     * its own. Using the UI centers (60/250/1k/4k/12k) put the
     * bass boost below 60 Hz (inaudible on earbuds) and the top
     * cut across 4-12 kHz (dull). These geometric-mean edges put
     * each curve value over the range it was voiced for.
     */
    val DP_BAND_EDGES_HZ = floatArrayOf(120f, 500f, 2000f, 7000f, 20000f)

    /**
     * Musical target curve (dB at the five bands): warm punchy
     * bass, flat low-mids (a lift there only adds mud over the
     * bass), vocal presence lifted so the singer feels closer,
     * detail at 4 kHz and air at 12 kHz. The bass value is
     * deliberately not larger: the automatic Bass offset below
     * stacks on top of it, and the two together previously
     * double-counted the low end (+2.5 curve +2.5 BassBoost),
     * which on bass-heavy earbuds masks the vocal instead of
     * improving the feeling. Earlier curves were also net
     * quieter/darker — "doesn't make it better".
     * Android has no per-song analyzer, so this curve is applied as a
     * static voicing scaled by strength (see autoEqCurveDb) instead of
     * as a correction toward measured band levels.
     */
    private val TARGET_CURVE_DB = floatArrayOf(2.2f, 0f, 0.6f, 1.4f, 1.0f)

    /** Automatic additions on top of the manual base, by strength. */
    data class AutoOffsets(val bassDb: Float, val widthPercent: Float, val reverbPercent: Float)

    fun autoOffsets(autoEq: Boolean, strength: String): AutoOffsets {
        if (!autoEq) return AutoOffsets(0f, 0f, 0f)
        // Balanced must be an obvious A/B improvement (warmth,
        // width, space), Strong clearly more again; the limiter
        // and modest headroom keep it clean, not boomy/washed.
        return when (strength) {
            // Bass offsets stay modest because the curve's bass
            // band already lifts the low end (see TARGET_CURVE_DB);
            // reverb stays subtle because the aux send law is
            // already generous at these percentages.
            "gentle" -> AutoOffsets(bassDb = 0.6f, widthPercent = 12f, reverbPercent = 3f)
            "strong" -> AutoOffsets(bassDb = 2.0f, widthPercent = 45f, reverbPercent = 12f)
            else -> AutoOffsets(bassDb = 1.2f, widthPercent = 30f, reverbPercent = 6f)
        }
    }

    /** Auto EQ correction curve (dB per band); all zero when off. */
    fun autoEqCurveDb(autoEq: Boolean, strength: String): FloatArray {
        if (!autoEq) return FloatArray(5)
        // Balanced applies the desktop target curve as-is; Gentle is
        // roughly half of it and Strong about 1.45x, which keeps the
        // largest boost (+3.1 dB at 60 Hz) inside the desktop
        // per-band boost cap for that band (+4.5 dB).
        val scale = when (strength) {
            "gentle" -> 0.5f
            "strong" -> 1.4f
            else -> 1.0f
        }
        return FloatArray(5) { TARGET_CURVE_DB[it] * scale }
    }

    /**
     * NaN must never reach a hardware effect or the UI label:
     * coerceIn passes NaN straight through, so every input is
     * NaN-guarded here (infinities still clamp to the range ends).
     * Store already rejects non-finite persisted values; this makes
     * FxMath safe for any caller, ramp state included.
     */
    private fun Float.nanOr(fallback: Float): Float = if (isNaN()) fallback else this

    /** Effective EQ gains are capped here, above the manual range. */
    const val EFFECTIVE_EQ_CAP_DB = 14f

    fun effectiveBassDb(manualDb: Float, autoEq: Boolean, strength: String): Float =
        (manualDb.nanOr(0f).coerceIn(-12f, 12f) + autoOffsets(autoEq, strength).bassDb)
            .coerceIn(-12f, 12f)

    /**
     * Width is 100% (natural) to 200% (widest). Android session
     * effects can only widen (Virtualizer); there is no insert effect
     * that narrows toward mono, so values below 100% would be a dead
     * control and are not offered.
     */
    fun effectiveWidthPercent(manualPercent: Float, autoEq: Boolean, strength: String): Float =
        (manualPercent.nanOr(100f).coerceIn(100f, 200f) + autoOffsets(autoEq, strength).widthPercent)
            .coerceIn(100f, 200f)

    fun effectiveReverbPercent(manualPercent: Float, autoEq: Boolean, strength: String): Float =
        (manualPercent.nanOr(0f).coerceIn(0f, 60f) + autoOffsets(autoEq, strength).reverbPercent)
            .coerceIn(0f, 60f)

    private fun manualBandDb(manualDb: FloatArray, i: Int): Float =
        manualDb.getOrElse(i) { 0f }.nanOr(0f).coerceIn(-12f, 12f)

    /** Effective EQ band gains: manual slider plus Auto EQ curve. */
    fun effectiveEqDb(manualDb: FloatArray, autoEq: Boolean, strength: String): FloatArray {
        val curve = autoEqCurveDb(autoEq, strength)
        return FloatArray(5) { i ->
            (manualBandDb(manualDb, i) + curve[i])
                .coerceIn(-EFFECTIVE_EQ_CAP_DB, EFFECTIVE_EQ_CAP_DB)
        }
    }

    /**
     * The Auto EQ amount to apply in a second stage (the
     * DynamicsProcessing pre-EQ) so manual + applied equals
     * [effectiveEqDb] exactly — including at the ±14 dB cap, where
     * adding the raw curve on top of a maxed manual slider would
     * overshoot what the UI shows as effective.
     */
    fun autoEqAppliedCurveDb(manualDb: FloatArray, autoEq: Boolean, strength: String): FloatArray {
        val effective = effectiveEqDb(manualDb, autoEq, strength)
        return FloatArray(5) { i -> effective[i] - manualBandDb(manualDb, i) }
    }

    /**
     * Gain at an arbitrary device band frequency, interpolated in
     * log-frequency between the five Samava bands so intermediate
     * device bands are never left flat between boosts. Outside the
     * target range the nearest band's gain holds.
     */
    fun interpolatedGainDb(freqHz: Int, gainsDb: FloatArray): Float {
        if (gainsDb.isEmpty()) return 0f
        // Non-finite or absurd gains clamp like every other input:
        // interpolating between +inf and -inf would yield NaN.
        fun gainAt(i: Int): Float = gainsDb.getOrElse(i) { gainsDb.last() }
            .let { if (it.isFinite()) it.coerceIn(-24f, 24f) else 0f }
        val targets = EQ_TARGETS_HZ
        if (freqHz <= targets.first()) return gainAt(0)
        if (freqHz >= targets.last()) return gainAt(targets.lastIndex)
        for (i in 0 until targets.lastIndex) {
            if (freqHz <= targets[i + 1]) {
                val f = (ln(freqHz.toFloat()) - ln(targets[i].toFloat())) /
                    (ln(targets[i + 1].toFloat()) - ln(targets[i].toFloat()))
                return gainAt(i) + (gainAt(i + 1) - gainAt(i)) * f
            }
        }
        return gainAt(targets.lastIndex)
    }

    /**
     * Headroom compensation (desktop parity): pull the level down by
     * 60% of the largest automatic boost, capped at 6 dB, so boosts
     * stay audible without clipping; the limiter catches the rest.
     * Returns a negative dB value (0 when Auto EQ is off).
     */
    fun autoHeadroomDb(autoEq: Boolean, strength: String): Float {
        if (!autoEq) return 0f
        val maxBoost = max(
            autoEqCurveDb(true, strength).maxOrNull() ?: 0f,
            autoOffsets(true, strength).bassDb,
        )
        return -boostHeadroomDb(maxBoost)
    }

    /**
     * Positive dB to pull the level down for a largest boost of
     * [maxBoostDb]: 30% of it, capped at 3 dB. The old 60% law
     * made Auto EQ net quieter than Auto-off (perceived as "not
     * better"); the limiter protects peaks instead.
     * Shared by the DynamicsProcessing input gain and the
     * player-volume fallback when no limiter is available.
     */
    fun boostHeadroomDb(maxBoostDb: Float): Float =
        (0.3f * maxBoostDb.nanOr(0f).coerceAtLeast(0f)).coerceIn(0f, 3f)

    /** BassBoost strength 0..1000 for a positive bass amount. */
    fun bassBoostStrength(effectiveBassDb: Float): Int {
        val db = effectiveBassDb.nanOr(0f).coerceIn(0f, 12f)
        if (db <= 0.05f) return 0
        // Square-root law: the first few dB are clearly audible
        // instead of only arriving near the end of the slider.
        return ((db / 12f).pow(0.8f) * 1000f).toInt().coerceIn(0, 1000)
    }

    /** Virtualizer strength 0..1000 for an effective width. */
    fun virtualizerStrength(effectiveWidthPercent: Float): Int {
        val f = ((effectiveWidthPercent.nanOr(100f) - 100f) / 100f).coerceIn(0f, 1f)
        if (f <= 0.005f) return 0
        return (f.pow(0.7f) * 900f).toInt().coerceIn(0, 900)
    }

    /**
     * Aux send level 0..1 for EnvironmentalReverb. The slider's
     * 0..60% range is the wet amount; this maps it to a send that is
     * subtle at low settings and spacious, not washed out, at max.
     */
    fun reverbSendLevel(effectiveReverbPercent: Float): Float {
        val f = (effectiveReverbPercent.nanOr(0f) / 60f).coerceIn(0f, 1f)
        if (f <= 0.005f) return 0f
        return (sqrt(f) * 0.9f).coerceIn(0f, 1f)
    }

    /** Manual EQ sliders normalized exactly as effectiveEqDb reads them. */
    fun manualEqDb(manualDb: FloatArray): FloatArray =
        FloatArray(5) { manualBandDb(manualDb, it) }

    /**
     * Whether one FX ramp tick must rewrite the Equalizer bands.
     * The EQ carries a bass shelf whenever the effective bass is
     * negative (BassBoost cannot cut) or positive-but-not-carried
     * by a controlled BassBoost engine (missing/failed/fixed-
     * strength fallback). The ramp used to rewrite only for the
     * negative case, so with the fallback engaged a Bass/Auto-bass
     * increase was applied once at the OLD (near-zero) ramp value
     * and never followed the ramp up — the slider/Auto bass stayed
     * inaudible while the UI showed it rising. When BassBoost
     * carries a positive bass there is no shelf at either end of
     * the ramp and the bands need no rewrite.
     */
    fun eqShelfNeedsRampUpdate(
        previousEffBassDb: Float,
        currentEffBassDb: Float,
        targetEffBassDb: Float,
        bassBoostCarriesBass: Boolean,
    ): Boolean {
        // Pass 32: the previous tick's value matters, not only
        // the current one. A ramp tick moves 35% of the way to
        // the target, so a large cut-to-boost swing (manual bass
        // -6 -> +12 dB) crosses zero in ONE tick, landing at
        // +0.3 dB: judged on the current value alone ("positive,
        // BassBoost carries it, no shelf") the bands were never
        // rewritten and the -6 dB EQ cut shelf stayed applied
        // under the BassBoost boost until an unrelated setting
        // change — bass audibly wrong while the UI showed +12.
        // The shelf engaged at the previous value must be
        // rewritten away on the crossing tick; after that, a
        // carried positive bass needs no further rewrites.
        if (previousEffBassDb.isNaN() || currentEffBassDb.isNaN() ||
            targetEffBassDb.isNaN()
        ) {
            return true
        }
        return previousEffBassDb < 0f || currentEffBassDb < 0f ||
            targetEffBassDb < 0f || !bassBoostCarriesBass
    }

    // ---- DynamicsProcessing gain staging -------------------------------
    // Chain: input gain -> pre-EQ (Auto curve) -> MBC -> limiter.
    // With Auto EQ on, the MBC postGain makeup must cover the input
    // headroom pull-down so Auto-on is never quieter than Auto-off
    // (flat manual sliders: net +0.77/+0.94/+1.08 dB by strength
    // before MBC gain reduction, which the high thresholds keep
    // small on mastered music, and the -1 dB limiter).
    // With Auto EQ off the MBC is bypassed, so there is no makeup:
    // the full headroom law there was a plain broadband volume
    // drop (up to -3 dB) for a manual EQ/Bass boost, with the
    // limiter already catching peaks. Manual-only therefore takes
    // half the pull-down (max -1.5 dB); the limiter does the rest.

    /** MBC ratio by Auto EQ strength (gentle glue, never squash). */
    fun mbcRatio(strength: String): Float = when (strength) {
        "gentle" -> 1.6f
        "strong" -> 2.2f
        else -> 1.9f
    }

    /** MBC makeup postGain (dB) by strength, covering headroom. */
    fun mbcPostGainDb(strength: String, curveBoostDb: Float): Float {
        val makeup = when (strength) {
            "gentle" -> 1.1f
            "strong" -> 2.0f
            else -> 1.6f
        }
        return max(makeup, boostHeadroomDb(curveBoostDb) + 0.8f)
    }

    /** DynamicsProcessing input gain (negative dB, 0 = unity). */
    fun dynamicsInputGainDb(autoEq: Boolean, totalBoostDb: Float): Float {
        val headroom = boostHeadroomDb(totalBoostDb)
        return if (autoEq) -headroom else -headroom * 0.5f
    }

    // ---- Route scaling -------------------------------------------------
    // Headphones/earbuds (wired, Bluetooth, USB) get the full amount.
    // The phone speaker gets a reduced but NON-ZERO amount: zeroing
    // Width there (the old behaviour) made the Width slider and Auto
    // EQ's automatic spatial widening silently do nothing on speaker,
    // and 0.35x bass made even manual bass nearly inaudible. The
    // reductions below keep the speaker's protection limiter and the
    // stereo centre intact while staying clearly audible.

    fun bassBoostStrengthForRoute(effectiveBassDb: Float, onSpeaker: Boolean): Int {
        val strength = bassBoostStrength(effectiveBassDb)
        return if (onSpeaker) (strength * 0.5f).toInt() else strength
    }

    fun virtualizerStrengthForRoute(effectiveWidthPercent: Float, onSpeaker: Boolean): Int {
        val strength = virtualizerStrength(effectiveWidthPercent)
        // Virtualizer is voiced for headphones; on speaker a capped
        // fraction widens without hollowing the centre vocal.
        return if (onSpeaker) minOf((strength * 0.35f).toInt(), 220) else strength
    }

    fun reverbSendLevelForRoute(effectiveReverbPercent: Float, onSpeaker: Boolean): Float {
        val send = reverbSendLevel(effectiveReverbPercent)
        return if (onSpeaker) send * 0.65f else send
    }

    /**
     * Whether a BassBoost/Virtualizer engine's actually-applied
     * strength is close enough to what was requested to carry the
     * slider. Android documents that when strengthSupported is
     * false, only ONE strength exists and setStrength() rounds to
     * it — so a mild Auto EQ bass request can silently become
     * maximum bass (masking/distortion), or a large manual request
     * can become almost nothing (dead slider). Either way the
     * caller must not enable that engine as-is: bass falls back to
     * the EQ low shelf, width stays off rather than jumping to max.
     * Supported engines may still round to coarse steps; that is
     * the platform's normal behaviour and always acceptable.
     */
    fun strengthRoundingAcceptable(
        requested: Int,
        rounded: Int,
        strengthSupported: Boolean,
    ): Boolean {
        if (strengthSupported || requested <= 0) return true
        val req = requested.coerceIn(0, 1000).toFloat()
        val got = rounded.coerceIn(0, 1000).toFloat()
        val lowestAcceptable = max(req - 250f, req * 0.5f)
        val highestAcceptable = max(req + 250f, req * 1.6f)
        return got in lowestAcceptable..highestAcceptable
    }
}

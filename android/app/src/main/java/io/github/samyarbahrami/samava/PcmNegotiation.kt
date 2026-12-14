package io.github.samyarbahrami.samava

import kotlin.math.abs

/**
 * Pure decision logic for codec-output negotiation and output-rate
 * choice. Kept Android-free so the exact failure modes reported on
 * real phones are unit-testable on the JVM.
 *
 * Why this exists: requesting float PCM from MediaCodec is only a
 * request. Some vendor FLAC decoders accept the configuration, echo
 * "pcm-encoding = float" in their output format, and still emit
 * 16-bit integer samples. Reinterpreting those bytes as float32
 * produces astronomically large values and NaNs; downstream that
 * either blasts noise or (with a limiter) crushes the gain to zero
 * and the track "plays" in silence — the exact FLAC report. The
 * samples themselves are the only trustworthy evidence, so the first
 * buffers are validated and a misdeclared stream is renegotiated as
 * PCM16 instead of being played as garbage.
 */
object PcmNegotiation {

    // AudioFormat encoding values (literals, API-level independent).
    const val ENCODING_PCM_16BIT = 2
    const val ENCODING_PCM_8BIT = 3
    const val ENCODING_PCM_FLOAT = 4
    const val ENCODING_PCM_24BIT_PACKED = 21
    const val ENCODING_PCM_32BIT = 22

    /** Bytes per sample for a declared encoding; unknown means PCM16. */
    fun bytesPerSample(encoding: Int): Int = when (encoding) {
        ENCODING_PCM_FLOAT, ENCODING_PCM_32BIT -> 4
        ENCODING_PCM_8BIT -> 1
        ENCODING_PCM_24BIT_PACKED -> 3
        else -> 2
    }

    /**
     * Statistics over one decoded buffer interpreted as float32.
     * [sampleCount] is the number of float values examined.
     */
    data class FloatStats(
        val sampleCount: Int,
        val maxAbs: Float,
        val nonFiniteCount: Int,
        val tinyCount: Int,
    )

    /**
     * Decide whether a buffer declared as float PCM plausibly is
     * float PCM. Real decoded music is finite and bounded (decoders
     * may overshoot full scale slightly, never by orders of
     * magnitude). Integer samples reinterpreted as float are dominated
     * by huge magnitudes, NaN/Inf, or denormal-tiny values.
     *
     * A genuinely silent buffer (all zeros) is plausible: silence is
     * silence in every encoding, and the next buffer gets judged too
     * until real signal arrives (see [needsMoreEvidence]).
     */
    fun floatPlausible(stats: FloatStats): Boolean {
        if (stats.sampleCount <= 0) return true
        if (stats.nonFiniteCount > 0) return false
        if (stats.maxAbs > MAX_PLAUSIBLE_FLOAT) return false
        // Denormal-dominated data is integer bytes, not audio: real
        // float audio below 1e-30 does not exist outside digital
        // silence (exact zeros, which are not counted as tiny).
        if (stats.tinyCount > stats.sampleCount / 2) return false
        return true
    }

    /**
     * True when a plausible buffer carried no signal, so validation
     * should continue on the next buffer instead of trusting the
     * declared encoding yet. Bounded by the caller.
     */
    fun needsMoreEvidence(stats: FloatStats): Boolean =
        stats.sampleCount > 0 && stats.maxAbs < SIGNAL_FLOOR

    /** Compute [FloatStats] over [count] floats starting at [offset]. */
    fun floatStats(samples: FloatArray, offset: Int, count: Int): FloatStats {
        var maxAbs = 0f
        var nonFinite = 0
        var tiny = 0
        val end = minOf(samples.size, offset + count)
        var i = offset
        while (i < end) {
            val v = samples[i]
            when {
                v.isNaN() || v.isInfinite() -> nonFinite++
                v == 0f -> Unit
                abs(v) < TINY_FLOAT -> tiny++
                abs(v) > maxAbs -> maxAbs = abs(v)
            }
            i++
        }
        return FloatStats(maxOf(0, end - offset), maxAbs, nonFinite, tiny)
    }

    /**
     * Choose the AudioTrack sample rate for a source. Prefer the
     * native source rate (no resampling at all), but never hand a
     * hi-res rate to a mixer that runs slower: several OEM HALs
     * accept a 96/192 kHz float track, report success, advance the
     * playback head — and output silence. When the device's native
     * output rate is below the source rate, we resample ourselves
     * with the high-quality windowed-sinc resampler to that native
     * rate (or 48 kHz when the native rate is unknown), which is
     * both audible everywhere and cleaner than a vendor resampler.
     */
    fun chooseTrackRate(sourceRate: Int, nativeOutputRate: Int): Int {
        if (sourceRate <= 0) return FALLBACK_RATE
        if (sourceRate <= FALLBACK_RATE) return sourceRate
        // Hi-res source: only run the track above 48 kHz when the
        // device says its output actually runs that fast.
        return when {
            nativeOutputRate >= sourceRate -> sourceRate
            nativeOutputRate in (FALLBACK_RATE + 1)..MAX_TRACK_RATE -> nativeOutputRate
            else -> FALLBACK_RATE
        }
    }

    const val FALLBACK_RATE = 48_000
    const val MAX_TRACK_RATE = 192_000

    // Decoders can overshoot 1.0 a little on intersample peaks; 4.0
    // (+12 dBFS) is already far beyond any real decoded signal.
    private const val MAX_PLAUSIBLE_FLOAT = 4f
    private const val TINY_FLOAT = 1e-30f

    // Below about -80 dBFS a buffer proves nothing either way.
    private const val SIGNAL_FLOOR = 1e-4f
}

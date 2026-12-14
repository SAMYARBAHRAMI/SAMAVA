package io.github.samyarbahrami.samava

import kotlin.math.PI
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin

/**
 * High-quality streaming stereo resampler (windowed-sinc, polyphase).
 *
 * Used only when the output track cannot run at the source rate (for
 * example a 96/192 kHz FLAC on a phone whose mixer runs at 48 kHz).
 * The previous linear-interpolation resampler had no anti-alias
 * filter at all: downsampling 192 kHz to 48 kHz folded everything
 * above 24 kHz back into the audible band, which is exactly the
 * harsh, "very low quality" sound reported for hi-res files. This
 * resampler low-passes at 0.94 * min(input, output) Nyquist with a
 * Blackman windowed sinc (~70 dB stop-band), so a hi-res file
 * downsampled here keeps CD-or-better quality instead of aliasing.
 *
 * Pure Kotlin, no Android dependencies, allocation-free in steady
 * state after the first call for a given rate pair. Stateful across
 * buffers (history ring), so there are no clicks at buffer
 * boundaries. Adds a fixed latency of half the kernel width
 * (< 1 ms at hi-res rates); [reset] clears history for seek/track
 * changes.
 */
class StereoResampler {

    private var fromRate = 0
    private var toRate = 0
    private var step = 1.0 // input frames per output frame
    private var halfWidth = 0 // kernel half width, in input frames
    private var table: Array<FloatArray> = emptyArray() // [phase][tap]

    // History ring of interleaved stereo input frames. Absolute frame
    // indices map into the ring modulo HISTORY_FRAMES; frames older
    // than the ring or before the stream start read as silence.
    private val history = FloatArray(HISTORY_FRAMES * 2)
    private var totalInputFrames = 0L // frames received since reset
    private var nextOutputPos = 0.0 // input-frame coordinate of next output

    fun reset() {
        history.fill(0f)
        totalInputFrames = 0L
        nextOutputPos = 0.0
        fromRate = 0
        toRate = 0
        table = emptyArray()
    }

    fun outputFrames(inputFrames: Int, fromRate: Int, toRate: Int): Int =
        ((inputFrames + 2).toLong() * toRate / max(1, fromRate) + 2).toInt()

    /**
     * Resample [inputFrames] interleaved stereo frames from [input]
     * into [output]; returns output frames written. May return fewer
     * than [outputFrames] on the first calls while the kernel fills;
     * the withheld tail is emitted by later calls.
     */
    fun process(
        input: FloatArray,
        inputFrames: Int,
        fromRate: Int,
        toRate: Int,
        output: FloatArray,
    ): Int {
        if (inputFrames <= 0 || fromRate <= 0 || toRate <= 0) return 0
        if (fromRate != this.fromRate || toRate != this.toRate) {
            configure(fromRate, toRate)
        }
        // Append input to the history ring.
        for (i in 0 until inputFrames) {
            val slot = ((totalInputFrames + i) % HISTORY_FRAMES).toInt() * 2
            history[slot] = input[i * 2]
            history[slot + 1] = input[i * 2 + 1]
        }
        totalInputFrames += inputFrames

        val maxOut = output.size / 2
        var outFrames = 0
        // An output frame is emitted only once every input frame its
        // kernel touches has arrived.
        while (outFrames < maxOut &&
            nextOutputPos + halfWidth < totalInputFrames
        ) {
            val center = nextOutputPos.toLong()
            val frac = nextOutputPos - center
            val phase = min(PHASES - 1, (frac * PHASES).toInt())
            val weights = table[phase]
            var left = 0f
            var right = 0f
            val firstTapFrame = center - halfWidth + 1
            for (tap in weights.indices) {
                val frameIndex = firstTapFrame + tap
                if (frameIndex < 0) continue
                if (frameIndex < totalInputFrames - HISTORY_FRAMES) continue
                val slot = (frameIndex % HISTORY_FRAMES).toInt() * 2
                val w = weights[tap]
                left += history[slot] * w
                right += history[slot + 1] * w
            }
            output[outFrames * 2] = left
            output[outFrames * 2 + 1] = right
            outFrames++
            nextOutputPos += step
        }
        return outFrames
    }

    private fun configure(fromRate: Int, toRate: Int) {
        this.fromRate = fromRate
        this.toRate = toRate
        step = fromRate.toDouble() / toRate.toDouble()
        // Cutoff as a fraction of the input Nyquist: when downsampling
        // the output Nyquist is the limit; 0.94 leaves a transition
        // band so the audible top octave stays flat.
        val cutoff = min(1.0, toRate.toDouble() / fromRate.toDouble()) * 0.94
        // Kernel spans ~64 output-rate samples either side, expressed
        // in input frames; capped so extreme ratios stay cheap.
        halfWidth = min(256, max(16, ceil(32.0 / cutoff).toInt()))
        val taps = halfWidth * 2
        table = Array(PHASES) { phase ->
            val frac = phase.toDouble() / PHASES
            val weights = FloatArray(taps)
            var sum = 0.0
            for (tap in 0 until taps) {
                // Distance from kernel centre, in input frames. Tap j
                // reads frame center-halfWidth+1+j, whose centre offset
                // is (j-halfWidth+1) - frac.
                val x = (tap - halfWidth + 1) - frac
                val w = sinc(cutoff * x) * blackman(x / halfWidth)
                weights[tap] = w.toFloat()
                sum += w
            }
            // Normalize DC gain to exactly 1 per phase so steady tones
            // and silence keep their level at every phase.
            if (sum != 0.0) {
                for (tap in 0 until taps) weights[tap] = (weights[tap] / sum).toFloat()
            }
            weights
        }
    }

    private fun sinc(x: Double): Double =
        if (x == 0.0) 1.0 else sin(PI * x) / (PI * x)

    private fun blackman(x: Double): Double {
        if (x <= -1.0 || x >= 1.0) return 0.0
        // Blackman window over [-1, 1].
        return 0.42 + 0.5 * cos(PI * x) + 0.08 * cos(2.0 * PI * x)
    }

    private companion object {
        const val PHASES = 512
        const val HISTORY_FRAMES = 8192 // power of two, > max kernel span
    }
}

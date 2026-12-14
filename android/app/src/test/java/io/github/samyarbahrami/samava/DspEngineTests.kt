package io.github.samyarbahrami.samava

import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.sin
import kotlin.math.sqrt

/**
 * Measurable PCM tests for [DspEngine]: every effect is verified by
 * what it does to actual samples (RMS ratios, tail energy, peak
 * ceiling), not by internal state, because the whole point of the
 * in-app DSP chain is that the sound measurably changes on every
 * phone. Deterministic signals only; 44100 Hz unless a test says
 * otherwise. Parent registers [dspEngineTests] in TestKit's main.
 */

private fun dspSine(
    sr: Int,
    freqHz: Double,
    amp: Float,
    seconds: Double,
    rightAmp: Float = amp,
    rightFreqHz: Double = freqHz,
): FloatArray {
    val frames = (sr * seconds).toInt()
    val buf = FloatArray(frames * 2)
    for (i in 0 until frames) {
        buf[i * 2] = (amp * sin(2.0 * PI * freqHz * i / sr)).toFloat()
        buf[i * 2 + 1] = (rightAmp * sin(2.0 * PI * rightFreqHz * i / sr)).toFloat()
    }
    return buf
}

/** Deterministic pseudo-noise (LCG), decorrelated between channels. */
private fun dspNoise(sr: Int, amp: Float, seconds: Double): FloatArray {
    val frames = (sr * seconds).toInt()
    val buf = FloatArray(frames * 2)
    var seedL = 123456789L
    var seedR = 987654321L
    for (i in 0 until frames) {
        seedL = (seedL * 1103515245L + 12345L) and 0x7fffffffL
        seedR = (seedR * 1103515245L + 12345L) and 0x7fffffffL
        buf[i * 2] = amp * ((seedL / 1073741824.0) - 1.0).toFloat()
        buf[i * 2 + 1] = amp * ((seedR / 1073741824.0) - 1.0).toFloat()
    }
    return buf
}

private fun dspRms(buf: FloatArray, fromFrame: Int, toFrame: Int): Float {
    var sum = 0.0
    var n = 0
    for (i in fromFrame until toFrame) {
        val l = buf[i * 2].toDouble()
        val r = buf[i * 2 + 1].toDouble()
        sum += l * l + r * r
        n += 2
    }
    return if (n == 0) 0f else sqrt(sum / n).toFloat()
}

private fun dspSideRms(buf: FloatArray, fromFrame: Int, toFrame: Int): Float {
    var sum = 0.0
    for (i in fromFrame until toFrame) {
        val side = (buf[i * 2] - buf[i * 2 + 1]) * 0.5
        sum += side.toDouble() * side
    }
    val n = toFrame - fromFrame
    return if (n <= 0) 0f else sqrt(sum / n).toFloat()
}

private fun dspPeak(buf: FloatArray): Float {
    var peak = 0f
    for (v in buf) peak = maxOf(peak, abs(v))
    return peak
}

private fun dspAllFinite(buf: FloatArray): Boolean {
    for (v in buf) if (v.isNaN() || v.isInfinite()) return false
    return true
}

/** Runs [signal] through a fresh engine with [params]; returns output. */
private fun dspRun(sr: Int, params: DspParams, signal: FloatArray): FloatArray {
    val engine = DspEngine(sr)
    engine.params = params
    val buf = signal.copyOf()
    engine.process(buf, buf.size / 2)
    return buf
}

fun dspEngineTests() {
    val sr = 44100

    T.test("dsp flat settings are exact identity") {
        val signal = dspNoise(sr, 0.7f, 0.5)
        val out = dspRun(sr, DspParams(), signal)
        var maxDiff = 0f
        for (i in signal.indices) maxDiff = maxOf(maxDiff, abs(out[i] - signal[i]))
        T.expectTrue(maxDiff == 0f, "flat output must be bit-exact, maxDiff=$maxDiff")
    }

    T.test("dsp 60Hz EQ +12 boosts a 60Hz sine at least 2.5x RMS") {
        // Small amplitude so neither limiter nor headroom masks the boost.
        val signal = dspSine(sr, 60.0, 0.1f, 1.0)
        val flat = dspRun(sr, DspParams(), signal)
        val boosted = dspRun(
            sr,
            DspParams(eqDb = floatArrayOf(12f, 0f, 0f, 0f, 0f)),
            signal,
        )
        val from = sr / 2
        val ratio = dspRms(boosted, from, sr) / dspRms(flat, from, sr)
        T.expectTrue(ratio >= 2.5f, "60Hz +12dB RMS ratio=$ratio (want >= 2.5)")
    }

    T.test("dsp 12kHz shelf +12 boosts a 12kHz sine") {
        val signal = dspSine(sr, 12000.0, 0.1f, 1.0)
        val flat = dspRun(sr, DspParams(), signal)
        val boosted = dspRun(
            sr,
            DspParams(eqDb = floatArrayOf(0f, 0f, 0f, 0f, 12f)),
            signal,
        )
        val from = sr / 2
        val ratio = dspRms(boosted, from, sr) / dspRms(flat, from, sr)
        T.expectTrue(ratio >= 2.2f, "12kHz +12dB RMS ratio=$ratio (want >= 2.2)")
    }

    T.test("dsp 1kHz peaking +12 and -12 move RMS both ways") {
        val signal = dspSine(sr, 1000.0, 0.1f, 1.0)
        val flat = dspRun(sr, DspParams(), signal)
        val up = dspRun(sr, DspParams(eqDb = floatArrayOf(0f, 0f, 12f, 0f, 0f)), signal)
        val down = dspRun(sr, DspParams(eqDb = floatArrayOf(0f, 0f, -12f, 0f, 0f)), signal)
        val from = sr / 2
        val flatRms = dspRms(flat, from, sr)
        val upRatio = dspRms(up, from, sr) / flatRms
        val downRatio = dspRms(down, from, sr) / flatRms
        T.expectTrue(upRatio >= 2.8f, "1kHz +12dB RMS ratio=$upRatio (want >= 2.8)")
        T.expectTrue(downRatio <= 0.45f, "1kHz -12dB RMS ratio=$downRatio (want <= 0.45)")
    }

    T.test("dsp bass +12 boosts a 60Hz sine at least 2.5x RMS") {
        val signal = dspSine(sr, 60.0, 0.1f, 1.0)
        val flat = dspRun(sr, DspParams(), signal)
        val boosted = dspRun(sr, DspParams(bassDb = 12f), signal)
        val from = sr / 2
        val ratio = dspRms(boosted, from, sr) / dspRms(flat, from, sr)
        T.expectTrue(ratio >= 2.5f, "bass +12dB RMS ratio=$ratio (want >= 2.5)")
    }

    T.test("dsp width 0 is mono and width 200 doubles the side signal") {
        val signal = dspSine(sr, 440.0, 0.3f, 1.0, rightAmp = 0.1f)
        val mono = dspRun(sr, DspParams(widthPercent = 0f), signal)
        var maxDiff = 0f
        for (i in sr / 2 until sr) {
            maxDiff = maxOf(maxDiff, abs(mono[i * 2] - mono[i * 2 + 1]))
        }
        T.expectTrue(maxDiff < 1e-6f, "width 0 must give L == R, maxDiff=$maxDiff")

        val natural = dspRun(sr, DspParams(widthPercent = 100f), signal)
        val wide = dspRun(sr, DspParams(widthPercent = 200f), signal)
        val sideRatio = dspSideRms(wide, sr / 2, sr) / dspSideRms(natural, sr / 2, sr)
        T.expectTrue(sideRatio >= 1.8f, "width 200 side RMS ratio=$sideRatio (want >= 1.8)")
    }

    T.test("dsp reverb 60 leaves an audible tail after the signal stops") {
        val burst = dspNoise(sr, 0.5f, 0.2)
        val signal = FloatArray(sr * 2) // 1 s: 0.2 s burst + 0.8 s silence
        burst.copyInto(signal)
        val wet = dspRun(sr, DspParams(reverbPercent = 60f), signal)
        val dry = dspRun(sr, DspParams(reverbPercent = 0f), signal)
        // 200..400 ms after the burst ended.
        val tailFrom = (0.4 * sr).toInt()
        val tailTo = (0.6 * sr).toInt()
        val wetTail = dspRms(wet, tailFrom, tailTo)
        val dryTail = dspRms(dry, tailFrom, tailTo)
        T.expectTrue(wetTail > 0.003f, "reverb tail RMS=$wetTail (want > 0.003)")
        T.expectTrue(dryTail == 0f, "reverb off tail must be silent, RMS=$dryTail")
        T.expectTrue(dspPeak(wet) <= 0.99f, "reverb peak=${dspPeak(wet)} (want <= 0.99)")
    }

    T.test("dsp auto EQ corrects bass-heavy treble-less signal and moves offsets") {
        // Mono, lots of 60 Hz, some 250 Hz / 1 kHz, nothing up top.
        val frames = sr * 4
        val signal = FloatArray(frames * 2)
        for (i in 0 until frames) {
            val v = (0.45 * sin(2.0 * PI * 60.0 * i / sr) +
                0.22 * sin(2.0 * PI * 250.0 * i / sr) +
                0.12 * sin(2.0 * PI * 1000.0 * i / sr)).toFloat()
            signal[i * 2] = v
            signal[i * 2 + 1] = v
        }
        val engine = DspEngine(sr)
        engine.params = DspParams(autoEq = true, autoStrength = "balanced")
        val buf = signal.copyOf()
        engine.process(buf, frames)

        val correction = engine.autoCorrectionDb
        for (i in 0 until 5) {
            T.expectTrue(
                abs(correction[i]) <= 8f,
                "correction[$i]=${correction[i]} exceeds the +/-8 dB cap",
            )
        }
        T.expectTrue(
            correction[0] < -1.5f || correction[4] > 2f,
            "bass-heavy signal must get bass cut or treble boost, " +
                "correction=${correction.joinToString()}",
        )
        T.expectTrue(
            abs(engine.effectiveBassDb) > 0.3f,
            "effective bass must move from manual 0, was ${engine.effectiveBassDb}",
        )
        T.expectTrue(
            engine.effectiveWidthPercent > 105f,
            "effective width must move from manual 100, was ${engine.effectiveWidthPercent}",
        )
        T.expectTrue(
            engine.effectiveReverbPercent > 1f,
            "effective reverb must move from manual 0, was ${engine.effectiveReverbPercent}",
        )
        T.expectTrue(dspAllFinite(buf), "auto EQ output must stay finite")
        T.expectTrue(dspPeak(buf) <= 0.99f, "auto EQ peak=${dspPeak(buf)} (want <= 0.99)")
    }

    T.test("dsp auto EQ strong corrects more than gentle") {
        val frames = sr * 3
        val signal = FloatArray(frames * 2)
        for (i in 0 until frames) {
            val v = (0.45 * sin(2.0 * PI * 60.0 * i / sr) +
                0.2 * sin(2.0 * PI * 1000.0 * i / sr)).toFloat()
            signal[i * 2] = v
            signal[i * 2 + 1] = v
        }
        fun correctionAmount(strength: String): Float {
            val engine = DspEngine(sr)
            engine.params = DspParams(autoEq = true, autoStrength = strength)
            val buf = signal.copyOf()
            engine.process(buf, frames)
            val c = engine.autoCorrectionDb
            return abs(c[0]) + abs(c[4])
        }
        val gentle = correctionAmount("gentle")
        val strong = correctionAmount("strong")
        T.expectTrue(
            strong > gentle + 0.5f,
            "strong correction=$strong must exceed gentle=$gentle",
        )
    }

    T.test("dsp auto EQ off means zero correction and no spatial") {
        // Width 150 forces the full chain; mono in must stay mono out
        // because automatic spatial exists only with Auto EQ on.
        val signal = dspSine(sr, 440.0, 0.3f, 1.0)
        val engine = DspEngine(sr)
        engine.params = DspParams(widthPercent = 150f, autoEq = false)
        val buf = signal.copyOf()
        engine.process(buf, sr)
        for (i in 0 until 5) {
            T.expectTrue(
                engine.autoCorrectionDb[i] == 0f,
                "correction[$i] must be 0 with auto off",
            )
        }
        T.expectFloatEq(150f, engine.effectiveWidthPercent, "effective width", 0.001f)
        var maxDiff = 0f
        for (i in sr / 2 until sr) {
            maxDiff = maxOf(maxDiff, abs(buf[i * 2] - buf[i * 2 + 1]))
        }
        T.expectTrue(maxDiff < 1e-6f, "no spatial with auto off, L-R maxDiff=$maxDiff")
    }

    T.test("dsp automatic spatial decorrelates mono only with auto EQ on") {
        val frames = sr * 2
        val signal = FloatArray(frames * 2)
        for (i in 0 until frames) {
            val v = (0.3 * sin(2.0 * PI * 440.0 * i / sr) +
                0.15 * sin(2.0 * PI * 1760.0 * i / sr)).toFloat()
            signal[i * 2] = v
            signal[i * 2 + 1] = v
        }
        val out = dspRun(sr, DspParams(autoEq = true, autoStrength = "balanced"), signal)
        val side = dspSideRms(out, frames - sr / 2, frames)
        T.expectTrue(side > 0.002f, "auto spatial side RMS=$side (want > 0.002)")
    }

    T.test("dsp silence gate keeps auto EQ at zero on silence") {
        val engine = DspEngine(sr)
        engine.params = DspParams(autoEq = true, autoStrength = "strong")
        val silence = FloatArray(sr * 2 * 2)
        engine.process(silence, sr * 2)
        for (i in 0 until 5) {
            T.expectTrue(
                engine.autoCorrectionDb[i] == 0f,
                "correction[$i] must stay 0 in silence",
            )
        }
        T.expectFloatEq(0f, engine.effectiveBassDb, "effective bass in silence", 0.01f)
        T.expectFloatEq(100f, engine.effectiveWidthPercent, "effective width in silence", 0.5f)
        T.expectFloatEq(0f, engine.effectiveReverbPercent, "effective reverb in silence", 0.5f)
        T.expectTrue(dspPeak(silence) == 0f, "silence in must stay silence out")
    }

    T.test("dsp limiter caps loud boosted signal at 0.98 without muting it") {
        val signal = dspSine(sr, 60.0, 0.95f, 1.0)
        val out = dspRun(
            sr,
            DspParams(
                eqDb = floatArrayOf(12f, 0f, 0f, 0f, 0f),
                bassDb = 12f,
                volume = 1.5f,
            ),
            signal,
        )
        T.expectTrue(dspPeak(out) <= 0.99f, "limited peak=${dspPeak(out)} (want <= 0.99)")
        val rms = dspRms(out, sr / 2, sr)
        T.expectTrue(rms > 0.3f, "limited RMS=$rms must stay loud (want > 0.3)")

        // Flat/bypass is bit-exact: only beyond-full-scale samples
        // clamp at 1.0, loud hi-res peaks are never ducked.
        val flatLoud = dspRun(sr, DspParams(), dspSine(sr, 440.0, 1.4f, 0.5))
        T.expectTrue(
            dspPeak(flatLoud) <= 1.0f && dspPeak(flatLoud) > 0.99f,
            "flat loud peak=${dspPeak(flatLoud)} (want clamp at 1.0)",
        )
    }

    T.test("dsp NaN and Inf input is sanitized and output stays finite") {
        val signal = dspSine(sr, 440.0, 0.3f, 1.0)
        for (i in 0 until sr step 97) {
            signal[i * 2] = Float.NaN
            signal[i * 2 + 1] = Float.POSITIVE_INFINITY
        }
        signal[10] = Float.NEGATIVE_INFINITY
        val out = dspRun(
            sr,
            DspParams(eqDb = floatArrayOf(6f, 0f, 6f, 0f, 6f), reverbPercent = 30f),
            signal,
        )
        T.expectTrue(dspAllFinite(out), "output must never contain NaN/Inf")
        val rms = dspRms(out, sr / 2, sr)
        T.expectTrue(rms > 0.01f, "signal must survive sanitizing, RMS=$rms")
    }

    T.test("dsp parameter step does not click") {
        val engine = DspEngine(sr)
        engine.params = DspParams()
        val before = dspSine(sr, 440.0, 0.3f, 0.2)
        engine.process(before, before.size / 2)
        engine.params = DspParams(volume = 0.2f)
        // Continue the same sine phase-continuously is unnecessary:
        // measure the largest sample-to-sample step inside the block
        // after the change; an unsmoothed volume step would jump by
        // up to 0.24 in one sample.
        val after = dspSine(sr, 440.0, 0.3f, 0.2)
        engine.process(after, after.size / 2)
        var maxStep = 0f
        for (i in 1 until after.size / 2) {
            maxStep = maxOf(maxStep, abs(after[i * 2] - after[(i - 1) * 2]))
        }
        T.expectTrue(maxStep < 0.05f, "max sample step after volume change=$maxStep")
    }

    T.test("dsp volume 0.5 halves RMS") {
        val signal = dspSine(sr, 440.0, 0.4f, 1.0)
        val full = dspRun(sr, DspParams(), signal)
        val half = dspRun(sr, DspParams(volume = 0.5f), signal)
        val ratio = dspRms(half, sr / 2, sr) / dspRms(full, sr / 2, sr)
        T.expectTrue(ratio in 0.45f..0.55f, "volume 0.5 RMS ratio=$ratio")
    }

    T.test("dsp effective getters clamp manual values with auto off") {
        val engine = DspEngine(sr)
        engine.params = DspParams(
            eqDb = floatArrayOf(20f, -20f, 0f, 0f, 0f),
            bassDb = -20f,
            widthPercent = 300f,
            reverbPercent = 90f,
        )
        T.expectFloatEq(12f, engine.effectiveEqDb[0], "eq clamp high", 0.001f)
        T.expectFloatEq(-12f, engine.effectiveEqDb[1], "eq clamp low", 0.001f)
        T.expectFloatEq(-12f, engine.effectiveBassDb, "bass clamp", 0.001f)
        T.expectFloatEq(200f, engine.effectiveWidthPercent, "width clamp", 0.001f)
        T.expectFloatEq(60f, engine.effectiveReverbPercent, "reverb clamp", 0.001f)
    }

    T.test("dsp reset clears reverb tail and auto correction") {
        val engine = DspEngine(sr)
        engine.params = DspParams(reverbPercent = 60f, autoEq = true)
        val burst = dspNoise(sr, 0.5f, 0.5)
        engine.process(burst, burst.size / 2)
        engine.reset()
        val silence = FloatArray(sr) // 0.5 s stereo silence
        engine.process(silence, silence.size / 2)
        T.expectTrue(dspPeak(silence) == 0f, "no tail may survive reset")
        for (i in 0 until 5) {
            T.expectTrue(
                engine.autoCorrectionDb[i] == 0f,
                "correction[$i] must be 0 after reset",
            )
        }
    }

    T.test("dsp sustained 3s everything-on processing stays stable") {
        val frames = sr * 3
        val signal = dspNoise(sr, 0.6f, 3.0)
        // Add low sine weight so the shelves and analysis work hard.
        for (i in 0 until frames) {
            val v = (0.3 * sin(2.0 * PI * 55.0 * i / sr)).toFloat()
            signal[i * 2] += v
            signal[i * 2 + 1] += v
        }
        val out = dspRun(
            sr,
            DspParams(
                eqDb = floatArrayOf(9f, 3f, 6f, 6f, 9f),
                bassDb = 9f,
                widthPercent = 180f,
                reverbPercent = 60f,
                autoEq = true,
                autoStrength = "strong",
            ),
            signal,
        )
        T.expectTrue(dspAllFinite(out), "3s output must stay finite")
        T.expectTrue(dspPeak(out) <= 0.99f, "3s peak=${dspPeak(out)} (want <= 0.99)")
        val lastRms = dspRms(out, frames - sr, frames)
        T.expectTrue(
            lastRms > 0.02f && lastRms < 0.9f,
            "3s last-second RMS=$lastRms must be audible and bounded",
        )
    }

    // Same chain at every rate a phone can hand us: identity when
    // flat, real EQ boost, and finite bounded output with everything
    // on (frequencies clamp below Nyquist at 22050 Hz).
    for (rate in intArrayOf(22050, 44100, 48000, 96000)) {
        T.test("dsp sample rate $rate identity, EQ boost and stability") {
            val flatSignal = dspNoise(rate, 0.7f, 0.25)
            val flatOut = dspRun(rate, DspParams(), flatSignal)
            var maxDiff = 0f
            for (i in flatSignal.indices) {
                maxDiff = maxOf(maxDiff, abs(flatOut[i] - flatSignal[i]))
            }
            T.expectTrue(maxDiff == 0f, "flat identity at $rate Hz, maxDiff=$maxDiff")

            val sine = dspSine(rate, 1000.0, 0.1f, 1.0)
            val boosted = dspRun(
                rate,
                DspParams(eqDb = floatArrayOf(0f, 0f, 12f, 0f, 0f)),
                sine,
            )
            val ratio = dspRms(boosted, rate / 2, rate) / dspRms(sine, rate / 2, rate)
            T.expectTrue(ratio >= 2.5f, "1kHz +12dB ratio at $rate Hz=$ratio")

            val busy = dspRun(
                rate,
                DspParams(
                    eqDb = floatArrayOf(12f, 6f, 6f, 6f, 12f),
                    bassDb = 12f,
                    widthPercent = 200f,
                    reverbPercent = 60f,
                    autoEq = true,
                    autoStrength = "strong",
                ),
                dspNoise(rate, 0.8f, 0.5),
            )
            T.expectTrue(dspAllFinite(busy), "finite output at $rate Hz")
            T.expectTrue(
                dspPeak(busy) <= 0.99f,
                "peak at $rate Hz=${dspPeak(busy)} (want <= 0.99)",
            )
        }
    }
}

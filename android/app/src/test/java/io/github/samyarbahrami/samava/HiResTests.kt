package io.github.samyarbahrami.samava

import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.log10
import kotlin.math.sin
import kotlin.math.sqrt

/**
 * FLAC / hi-res regression tests (2026-12-14 report: FLAC tracks
 * "played" in silence, or sounded very low quality; Auto EQ on/off
 * sounded the same). Every check measures actual PCM: misdeclared
 * codec output detection, resampler alias suppression and SNR,
 * 24-bit/96-192 kHz DSP transparency, and a measurable Auto EQ
 * on-vs-off difference.
 */

private fun hrSine(sr: Int, freqHz: Double, amp: Float, seconds: Double): FloatArray {
    val frames = (sr * seconds).toInt()
    val buf = FloatArray(frames * 2)
    for (i in 0 until frames) {
        val v = (amp * sin(2.0 * PI * freqHz * i / sr)).toFloat()
        buf[i * 2] = v
        buf[i * 2 + 1] = v
    }
    return buf
}

private fun hrRms(buf: FloatArray, fromFrame: Int = 0, toFrame: Int = buf.size / 2): Double {
    var sum = 0.0
    var n = 0
    for (i in fromFrame until toFrame) {
        sum += buf[i * 2].toDouble() * buf[i * 2] + buf[i * 2 + 1].toDouble() * buf[i * 2 + 1]
        n += 2
    }
    return if (n == 0) 0.0 else sqrt(sum / n)
}

private fun hrPeak(buf: FloatArray): Float {
    var peak = 0f
    for (v in buf) peak = maxOf(peak, abs(v))
    return peak
}

/** Resample a whole signal in chunks, like the player does. */
private fun hrResample(input: FloatArray, fromRate: Int, toRate: Int): FloatArray {
    val resampler = StereoResampler()
    val inFrames = input.size / 2
    val out = FloatArray(resampler.outputFrames(inFrames, fromRate, toRate) * 2 + 4096)
    var written = 0
    var pos = 0
    val chunk = 4096
    while (pos < inFrames) {
        val n = minOf(chunk, inFrames - pos)
        val slice = input.copyOfRange(pos * 2, (pos + n) * 2)
        val tmp = FloatArray(resampler.outputFrames(n, fromRate, toRate) * 2 + 64)
        val got = resampler.process(slice, n, fromRate, toRate, tmp)
        tmp.copyInto(out, written * 2, 0, got * 2)
        written += got
        pos += n
    }
    return out.copyOf(written * 2)
}

fun hiResTests() {
    T.test("hires pcm16 bytes declared as float are detected as misdeclared") {
        // Simulate a vendor FLAC decoder emitting PCM16 while its
        // output format claims float: reinterpret the bytes.
        val sr = 96000
        val signal = hrSine(sr, 440.0, 0.5f, 0.1)
        val bytes = ByteBuffer.allocate(signal.size * 2).order(ByteOrder.LITTLE_ENDIAN)
        for (v in signal) bytes.putShort((v * 32767f).toInt().toShort())
        val asFloat = FloatArray(bytes.capacity() / 4)
        bytes.rewind()
        bytes.asFloatBuffer().get(asFloat)
        val stats = PcmNegotiation.floatStats(asFloat, 0, asFloat.size)
        T.expectTrue(
            !PcmNegotiation.floatPlausible(stats),
            "pcm16-as-float must be implausible: $stats",
        )
    }

    T.test("hires real float pcm is plausible, silence needs more evidence") {
        val signal = hrSine(48000, 440.0, 0.9f, 0.05)
        val stats = PcmNegotiation.floatStats(signal, 0, signal.size)
        T.expectTrue(PcmNegotiation.floatPlausible(stats), "real float plausible: $stats")
        T.expectTrue(!PcmNegotiation.needsMoreEvidence(stats), "loud float is evidence")
        val silence = FloatArray(4096)
        val sStats = PcmNegotiation.floatStats(silence, 0, silence.size)
        T.expectTrue(PcmNegotiation.floatPlausible(sStats), "silence plausible")
        T.expectTrue(PcmNegotiation.needsMoreEvidence(sStats), "silence proves nothing")
        val quiet = hrSine(48000, 440.0, 0.001f, 0.05)
        val qStats = PcmNegotiation.floatStats(quiet, 0, quiet.size)
        T.expectTrue(PcmNegotiation.floatPlausible(qStats), "quiet float plausible: $qStats")
    }

    T.test("hires track rate never exceeds native output rate") {
        T.expectTrue(PcmNegotiation.chooseTrackRate(192000, 48000) == 48000, "192k on 48k mixer")
        T.expectTrue(PcmNegotiation.chooseTrackRate(96000, 0) == 48000, "96k unknown native")
        T.expectTrue(PcmNegotiation.chooseTrackRate(96000, 96000) == 96000, "96k native 96k")
        T.expectTrue(PcmNegotiation.chooseTrackRate(192000, 192000) == 192000, "192k native")
        T.expectTrue(PcmNegotiation.chooseTrackRate(44100, 48000) == 44100, "44.1k untouched")
        T.expectTrue(PcmNegotiation.chooseTrackRate(48000, 44100) == 48000, "48k untouched")
        T.expectTrue(PcmNegotiation.chooseTrackRate(88200, 96000) == 88200, "88.2k under native")
    }

    T.test("hires resampler 96k->48k keeps 1kHz level and SNR") {
        val input = hrSine(96000, 1000.0, 0.5f, 0.5)
        val out = hrResample(input, 96000, 48000)
        val frames = out.size / 2
        T.expectTrue(frames in 23000..25000, "output frames=$frames")
        // Skip kernel warm-up; compare against ideal 1 kHz sine.
        var err = 0.0
        var sig = 0.0
        var n = 0
        for (i in 2000 until frames - 100) {
            val ideal = 0.5 * sin(2.0 * PI * 1000.0 * i / 48000)
            val d = out[i * 2] - ideal
            err += d * d
            sig += ideal * ideal
            n++
        }
        val snrDb = 10.0 * log10(sig / maxOf(err, 1e-20))
        T.expectTrue(snrDb > 60.0, "96->48 SNR=${snrDb}dB (want >60)")
    }

    T.test("hires resampler suppresses aliasing 30kHz at 96k->48k") {
        // 30 kHz is above the 48 kHz Nyquist; linear interpolation
        // folds it to 18 kHz at near full level (the reported harsh
        // low quality). Windowed sinc must bury it.
        val input = hrSine(96000, 30000.0, 0.5f, 0.5)
        val out = hrResample(input, 96000, 48000)
        val rms = hrRms(out, 2000, out.size / 2 - 100)
        val db = 20.0 * log10(rms / 0.3535 + 1e-12)
        T.expectTrue(db < -50.0, "alias residue=${db}dB (want <-50)")
    }

    T.test("hires resampler 192k->48k and 44.1k->48k preserve level") {
        val a = hrResample(hrSine(192000, 1000.0, 0.5f, 0.25), 192000, 48000)
        val rmsA = hrRms(a, 2000, a.size / 2 - 100)
        T.expectTrue(abs(rmsA - 0.3535) < 0.01, "192->48 rms=$rmsA")
        val b = hrResample(hrSine(44100, 1000.0, 0.5f, 0.5), 44100, 48000)
        val rmsB = hrRms(b, 2000, b.size / 2 - 100)
        T.expectTrue(abs(rmsB - 0.3535) < 0.01, "44.1->48 rms=$rmsB")
        T.expectTrue(hrPeak(a) <= 0.51f, "192->48 peak=${hrPeak(a)}")
    }

    T.test("hires dsp bypass is bit-exact at 96k and 192k incl loud peaks") {
        for (sr in intArrayOf(96000, 192000)) {
            val signal = hrSine(sr, 1000.0, 0.99f, 0.2)
            val original = signal.copyOf()
            val engine = DspEngine(sr)
            engine.params = DspParams() // flat, auto off, volume 1
            engine.process(signal, signal.size / 2)
            var maxDiff = 0f
            for (i in signal.indices) maxDiff = maxOf(maxDiff, abs(signal[i] - original[i]))
            T.expectTrue(maxDiff == 0f, "sr=$sr bypass maxDiff=$maxDiff (want bit-exact)")
        }
    }

    T.test("hires dsp flat-but-auto-off does not crush loud flac peaks") {
        // Mastered FLAC peaks near 0 dBFS must not be ducked by a
        // -1 dBFS limiter when the user asked for no processing.
        val sr = 96000
        val signal = hrSine(sr, 100.0, 0.98f, 0.5)
        val engine = DspEngine(sr)
        engine.params = DspParams()
        engine.process(signal, signal.size / 2)
        val rms = hrRms(signal, sr / 4, signal.size / 2)
        T.expectTrue(abs(rms - 0.693) < 0.01, "loud bypass rms=$rms")
    }

    T.test("hires auto EQ on vs off measurably differs and moves effective values") {
        val sr = 48000
        // Music-like: bass + vocal + air, decorrelated-ish stereo.
        fun music(): FloatArray {
            val frames = sr * 3
            val buf = FloatArray(frames * 2)
            for (i in 0 until frames) {
                val t = i.toDouble() / sr
                val l = 0.30 * sin(2 * PI * 60 * t) + 0.22 * sin(2 * PI * 250 * t) +
                    0.18 * sin(2 * PI * 1000 * t) + 0.08 * sin(2 * PI * 6000 * t)
                val r = 0.28 * sin(2 * PI * 60 * t + 0.4) + 0.20 * sin(2 * PI * 300 * t) +
                    0.17 * sin(2 * PI * 1200 * t) + 0.07 * sin(2 * PI * 7000 * t)
                buf[i * 2] = l.toFloat()
                buf[i * 2 + 1] = r.toFloat()
            }
            return buf
        }
        val off = music()
        val offEngine = DspEngine(sr)
        offEngine.params = DspParams(autoEq = false)
        offEngine.process(off, off.size / 2)

        val on = music()
        val onEngine = DspEngine(sr)
        onEngine.params = DspParams(autoEq = true, autoStrength = "balanced")
        onEngine.process(on, on.size / 2)

        // Difference signal in the last second (adaptation settled).
        var diff = 0.0
        var ref = 0.0
        for (i in sr * 2 until sr * 3) {
            val d = (on[i * 2] - off[i * 2]).toDouble()
            diff += d * d
            ref += off[i * 2].toDouble() * off[i * 2]
        }
        val diffDb = 10.0 * log10(diff / maxOf(ref, 1e-20))
        T.expectTrue(diffDb > -22.0, "auto on/off diff=${diffDb}dB (want clearly audible)")
        val eff = onEngine.effectiveEqDb
        T.expectTrue(eff.any { abs(it) > 0.8f }, "effective EQ moves: ${eff.toList()}")
        T.expectTrue(
            onEngine.effectiveBassDb > 0.5f || onEngine.effectiveWidthPercent > 108f,
            "effective bass/width move: bass=${onEngine.effectiveBassDb} " +
                "width=${onEngine.effectiveWidthPercent}",
        )
        T.expectTrue(hrPeak(on) <= 1.0f, "auto peak=${hrPeak(on)}")
    }

    T.test("hires auto EQ strong differs more than balanced, gentle still audible") {
        val sr = 96000
        fun run(strength: String?): FloatArray {
            val buf = hrSine(sr, 80.0, 0.3f, 2.0)
            // Add a mid component so EQ balance can move.
            for (i in 0 until buf.size / 2) {
                val v = (0.15 * sin(2.0 * PI * 3000.0 * i / sr)).toFloat()
                buf[i * 2] += v
                buf[i * 2 + 1] += v * 0.8f
            }
            val engine = DspEngine(sr)
            engine.params = if (strength == null) {
                DspParams(autoEq = false)
            } else {
                DspParams(autoEq = true, autoStrength = strength)
            }
            engine.process(buf, buf.size / 2)
            return buf
        }
        val off = run(null)
        fun diffDb(a: FloatArray): Double {
            var diff = 0.0
            var ref = 0.0
            for (i in sr until sr * 2) {
                val d = (a[i * 2] - off[i * 2]).toDouble()
                diff += d * d
                ref += off[i * 2].toDouble() * off[i * 2]
            }
            return 10.0 * log10(diff / maxOf(ref, 1e-20))
        }
        val gentle = diffDb(run("gentle"))
        val balanced = diffDb(run("balanced"))
        val strong = diffDb(run("strong"))
        T.expectTrue(gentle > -30.0, "gentle diff=${gentle}dB")
        T.expectTrue(balanced > gentle - 1.0, "balanced=$balanced gentle=$gentle")
        T.expectTrue(strong > balanced - 1.0, "strong=$strong balanced=$balanced")
    }
}

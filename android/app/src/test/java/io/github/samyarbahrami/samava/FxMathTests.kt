package io.github.samyarbahrami.samava

/** FX bounds: every output stays in range and finite for any input. */
fun fxMathTests() {
    val strengths = listOf("gentle", "balanced", "strong")

    T.test("fx: EQ targets are the five desktop bands") {
        T.expectEq(listOf(60, 250, 1000, 4000, 12000), FxMath.EQ_TARGETS_HZ.toList())
    }

    T.test("fx: auto offsets off / by strength / unknown strength") {
        for (s in strengths) {
            T.expectEq(FxMath.AutoOffsets(0f, 0f, 0f), FxMath.autoOffsets(false, s), "off $s")
        }
        T.expectEq(FxMath.AutoOffsets(0.6f, 12f, 3f), FxMath.autoOffsets(true, "gentle"))
        T.expectEq(FxMath.AutoOffsets(1.2f, 30f, 6f), FxMath.autoOffsets(true, "balanced"))
        T.expectEq(FxMath.AutoOffsets(2.0f, 45f, 12f), FxMath.autoOffsets(true, "strong"))
        // Unknown / mis-cased strength falls back to balanced, never crashes.
        T.expectEq(FxMath.autoOffsets(true, "balanced"), FxMath.autoOffsets(true, ""))
        T.expectEq(FxMath.autoOffsets(true, "balanced"), FxMath.autoOffsets(true, "Strong"))
        // Automatic additions stay inside the desktop caps.
        for (s in strengths) {
            val o = FxMath.autoOffsets(true, s)
            T.expectTrue(o.bassDb in 0f..4f, "bass cap $s")
            T.expectTrue(o.widthPercent in 0f..45f, "width cap $s")
            T.expectTrue(o.reverbPercent in 0f..22f, "reverb cap $s")
        }
    }

    T.test("fx: auto EQ curve off / scaled / capped") {
        T.expectFloatArrayEq(FloatArray(5), FxMath.autoEqCurveDb(false, "strong"), "off")
        T.expectFloatArrayEq(
            floatArrayOf(2.2f, 0f, 0.6f, 1.4f, 1.0f),
            FxMath.autoEqCurveDb(true, "balanced"), "balanced",
        )
        val gentle = FxMath.autoEqCurveDb(true, "gentle")
        val strong = FxMath.autoEqCurveDb(true, "strong")
        T.expectFloatEq(3.08f, strong[0], "strong 60Hz", 0.01f)
        T.expectTrue(strong.max() <= 4.5f, "desktop per-band boost cap")
        for (i in 0 until 5) {
            T.expectTrue(
                kotlin.math.abs(gentle[i]) <= kotlin.math.abs(FxMath.autoEqCurveDb(true, "balanced")[i]) &&
                    kotlin.math.abs(FxMath.autoEqCurveDb(true, "balanced")[i]) <= kotlin.math.abs(strong[i]),
                "strength ordering band $i",
            )
        }
    }

    T.test("fx: effective bass/width/reverb clamp and add") {
        T.expectFloatEq(0f, FxMath.effectiveBassDb(0f, false, "strong"))
        T.expectFloatEq(1.2f, FxMath.effectiveBassDb(0f, true, "balanced"))
        T.expectFloatEq(12f, FxMath.effectiveBassDb(11f, true, "strong"), "clamp high")
        T.expectFloatEq(-10f, FxMath.effectiveBassDb(-12f, true, "strong"), "auto on cut")
        T.expectFloatEq(-12f, FxMath.effectiveBassDb(-99f, false, "balanced"), "clamp low")
        T.expectFloatEq(100f, FxMath.effectiveWidthPercent(50f, false, "balanced"), "width floor")
        T.expectFloatEq(130f, FxMath.effectiveWidthPercent(100f, true, "balanced"))
        T.expectFloatEq(200f, FxMath.effectiveWidthPercent(190f, true, "strong"), "width cap")
        T.expectFloatEq(0f, FxMath.effectiveReverbPercent(-5f, false, "balanced"))
        T.expectFloatEq(6f, FxMath.effectiveReverbPercent(0f, true, "balanced"))
        T.expectFloatEq(60f, FxMath.effectiveReverbPercent(55f, true, "strong"), "reverb cap")
    }

    T.test("fx: NaN and infinity never propagate") {
        T.expectFloatEq(1.2f, FxMath.effectiveBassDb(Float.NaN, true, "balanced"), "bass NaN")
        T.expectFloatEq(12f, FxMath.effectiveBassDb(Float.POSITIVE_INFINITY, false, "balanced"))
        T.expectFloatEq(-12f, FxMath.effectiveBassDb(Float.NEGATIVE_INFINITY, false, "balanced"))
        T.expectFloatEq(130f, FxMath.effectiveWidthPercent(Float.NaN, true, "balanced"), "width NaN")
        T.expectFloatEq(200f, FxMath.effectiveWidthPercent(Float.POSITIVE_INFINITY, false, "balanced"))
        T.expectFloatEq(6f, FxMath.effectiveReverbPercent(Float.NaN, true, "balanced"), "reverb NaN")
        T.expectEq(0, FxMath.bassBoostStrength(Float.NaN))
        T.expectEq(1000, FxMath.bassBoostStrength(Float.POSITIVE_INFINITY))
        T.expectEq(0, FxMath.virtualizerStrength(Float.NaN))
        T.expectEq(900, FxMath.virtualizerStrength(Float.POSITIVE_INFINITY))
        T.expectFloatEq(0f, FxMath.reverbSendLevel(Float.NaN))
        T.expectFloatEq(0.9f, FxMath.reverbSendLevel(Float.POSITIVE_INFINITY))
        T.expectFloatEq(0f, FxMath.boostHeadroomDb(Float.NaN))
        val eq = FxMath.effectiveEqDb(
            floatArrayOf(Float.NaN, Float.POSITIVE_INFINITY, 0f, 0f, Float.NEGATIVE_INFINITY),
            true, "balanced",
        )
        T.expectTrue(eq.all { it.isFinite() }, "effective EQ finite")
        T.expectFloatEq(2.2f, eq[0], "NaN band treated as flat + curve")
    }

    T.test("fx: effective EQ cap, padding, extra bands") {
        val manual = floatArrayOf(12f, 0f, 0f, 0f, -12f)
        val eff = FxMath.effectiveEqDb(manual, true, "strong")
        T.expectFloatEq(14f, eff[0], "cap at +14")
        T.expectFloatEq(-10.6f, eff[4], "manual -12 plus strong curve +1.4", 0.01f)
        T.expectFloatArrayEq(
            floatArrayOf(1f, 2f, 0f, 0f, 0f),
            FxMath.effectiveEqDb(floatArrayOf(1f, 2f), false, "balanced"), "short pads",
        )
        T.expectFloatArrayEq(
            floatArrayOf(1f, 2f, 3f, 4f, 5f),
            FxMath.effectiveEqDb(floatArrayOf(1f, 2f, 3f, 4f, 5f, 99f), false, "balanced"),
            "extra ignored",
        )
        T.expectFloatArrayEq(
            floatArrayOf(12f, -12f, 0f, 0f, 0f),
            FxMath.effectiveEqDb(floatArrayOf(99f, -99f, 0f, 0f, 0f), false, "balanced"),
            "manual clamped",
        )
    }

    T.test("fx: applied curve makes manual + applied == effective") {
        val manuals = listOf(
            FloatArray(5), floatArrayOf(12f, 12f, 12f, 12f, 12f),
            floatArrayOf(-12f, -12f, -12f, -12f, -12f),
            floatArrayOf(12f, -12f, 6f, -6f, 0f),
            floatArrayOf(99f, -99f, Float.NaN, 3f, -3f),
        )
        for (manual in manuals) for (s in strengths) for (auto in listOf(true, false)) {
            val eff = FxMath.effectiveEqDb(manual, auto, s)
            val applied = FxMath.autoEqAppliedCurveDb(manual, auto, s)
            for (i in 0 until 5) {
                val manualClamped = manual.getOrElse(i) { 0f }
                    .let { if (it.isNaN()) 0f else it }.coerceIn(-12f, 12f)
                T.expectFloatEq(eff[i], manualClamped + applied[i], "band $i $s auto=$auto")
            }
            if (!auto) T.expectFloatArrayEq(FloatArray(5), applied, "off applied zero")
        }
        // At the cap the applied amount is less than the raw curve.
        val applied = FxMath.autoEqAppliedCurveDb(
            floatArrayOf(12f, 0f, 0f, 0f, 0f), true, "strong",
        )
        T.expectFloatEq(2f, applied[0], "cap-adjusted applied")
    }

    T.test("fx: interpolated gain at/between/outside bands") {
        val gains = floatArrayOf(6f, 3f, 0f, -3f, -6f)
        T.expectFloatEq(6f, FxMath.interpolatedGainDb(60, gains))
        T.expectFloatEq(3f, FxMath.interpolatedGainDb(250, gains))
        T.expectFloatEq(0f, FxMath.interpolatedGainDb(1000, gains))
        T.expectFloatEq(-6f, FxMath.interpolatedGainDb(12000, gains))
        T.expectFloatEq(6f, FxMath.interpolatedGainDb(20, gains), "below range holds")
        T.expectFloatEq(-6f, FxMath.interpolatedGainDb(20000, gains), "above range holds")
        T.expectFloatEq(6f, FxMath.interpolatedGainDb(0, gains), "zero freq")
        // Log midpoint of 60..250 Hz is ~122 Hz: gain halfway 6->3.
        T.expectFloatEq(4.5f, FxMath.interpolatedGainDb(122, gains), "log midpoint", 0.05f)
        // Monotonic across a falling curve.
        var prev = Float.MAX_VALUE
        for (f in listOf(60, 100, 250, 500, 1000, 2000, 4000, 8000, 12000)) {
            val g = FxMath.interpolatedGainDb(f, gains)
            T.expectTrue(g <= prev + 0.001f, "monotonic at $f")
            prev = g
        }
        T.expectFloatEq(0f, FxMath.interpolatedGainDb(1000, FloatArray(0)), "empty gains")
        T.expectFloatEq(2f, FxMath.interpolatedGainDb(12000, floatArrayOf(2f)), "short gains")
        T.expectFloatEq(
            0f, FxMath.interpolatedGainDb(60, floatArrayOf(Float.NaN, 0f, 0f, 0f, 0f)),
            "NaN gain flat",
        )
    }

    T.test("fx: headroom compensation") {
        T.expectFloatEq(0f, FxMath.autoHeadroomDb(false, "strong"))
        T.expectFloatEq(-0.33f, FxMath.autoHeadroomDb(true, "gentle"), "gentle", 0.01f)
        T.expectFloatEq(-0.66f, FxMath.autoHeadroomDb(true, "balanced"), "balanced", 0.01f)
        T.expectFloatEq(-0.924f, FxMath.autoHeadroomDb(true, "strong"), "strong", 0.01f)
        T.expectFloatEq(0f, FxMath.boostHeadroomDb(0f))
        T.expectFloatEq(0f, FxMath.boostHeadroomDb(-4f), "cut needs none")
        T.expectFloatEq(1.5f, FxMath.boostHeadroomDb(5f))
        T.expectFloatEq(3f, FxMath.boostHeadroomDb(20f), "capped")
        T.expectFloatEq(3f, FxMath.boostHeadroomDb(Float.POSITIVE_INFINITY))
    }

    T.test("fx: DynamicsProcessing edges are upper bounds, not centers") {
        val e = FxMath.DP_BAND_EDGES_HZ
        T.expectEq(5, e.size)
        // Bass curve value must cover audible bass, not only <60 Hz.
        T.expectTrue(e[0] >= 100f, "bass edge covers audible bass")
        T.expectTrue(e[4] >= 16000f, "top band reaches air")
        for (i in 1 until e.size) T.expectTrue(e[i] > e[i-1], "edges ascending $i")
    }

    T.test("fx: hardware strength mappings") {
        T.expectEq(0, FxMath.bassBoostStrength(0f))
        T.expectEq(0, FxMath.bassBoostStrength(-6f), "cut is not boost")
        T.expectEq(0, FxMath.bassBoostStrength(0.05f), "dead zone")
        T.expectEq(329, FxMath.bassBoostStrength(3f), "gentle law")
        T.expectEq(1000, FxMath.bassBoostStrength(12f))
        T.expectEq(1000, FxMath.bassBoostStrength(99f), "clamped")
        T.expectEq(0, FxMath.virtualizerStrength(100f), "natural width")
        T.expectEq(0, FxMath.virtualizerStrength(80f), "below natural")
        T.expectEq(900, FxMath.virtualizerStrength(200f), "widest")
        T.expectEq(900, FxMath.virtualizerStrength(999f), "clamped")
        T.expectFloatEq(0f, FxMath.reverbSendLevel(0f))
        T.expectFloatEq(0f, FxMath.reverbSendLevel(0.25f), "dead zone")
        T.expectFloatEq(0.9f, FxMath.reverbSendLevel(60f))
        T.expectFloatEq(0.9f, FxMath.reverbSendLevel(600f), "clamped")
        // Monotonic over the whole slider range.
        var prevB = -1; var prevV = -1; var prevR = -1f
        for (i in 0..120) {
            val b = FxMath.bassBoostStrength(i / 10f)
            val v = FxMath.virtualizerStrength(100f + i * 100f / 120f)
            val r = FxMath.reverbSendLevel(i / 2f)
            T.expectTrue(b >= prevB && v >= prevV && r >= prevR, "monotonic $i")
            T.expectTrue(b in 0..1000 && v in 0..1000 && r in 0f..1f, "range $i")
            prevB = b; prevV = v; prevR = r
        }
    }

    T.test("fx: effective values bounded over input sweep") {
        var manual = -30f
        while (manual <= 30f) {
            for (s in strengths) for (auto in listOf(true, false)) {
                val bass = FxMath.effectiveBassDb(manual, auto, s)
                val width = FxMath.effectiveWidthPercent(manual * 10f, auto, s)
                val reverb = FxMath.effectiveReverbPercent(manual * 3f, auto, s)
                T.expectTrue(bass in -12f..12f, "bass $bass")
                T.expectTrue(width in 100f..200f, "width $width")
                T.expectTrue(reverb in 0f..60f, "reverb $reverb")
                // Auto on never reduces the manual base (additions >= 0).
                if (auto) {
                    T.expectTrue(bass >= FxMath.effectiveBassDb(manual, false, s) - 0.001f, "bass auto adds")
                    T.expectTrue(width >= FxMath.effectiveWidthPercent(manual * 10f, false, s) - 0.001f, "width auto adds")
                    T.expectTrue(reverb >= FxMath.effectiveReverbPercent(manual * 3f, false, s) - 0.001f, "reverb auto adds")
                }
            }
            manual += 0.7f
        }
    }

    T.test("fx: route scaling keeps speaker audible, headphones full") {
        // Headphone/earbud/BT/wired routes: unchanged full strength.
        T.expectEq(FxMath.bassBoostStrength(3f), FxMath.bassBoostStrengthForRoute(3f, false))
        T.expectEq(FxMath.virtualizerStrength(130f), FxMath.virtualizerStrengthForRoute(130f, false))
        T.expectFloatEq(FxMath.reverbSendLevel(6f), FxMath.reverbSendLevelForRoute(6f, false))
        // Speaker: reduced but never zeroed for a real request —
        // Width/Auto spatial and Bass must not be dead controls there.
        val autoBass = FxMath.effectiveBassDb(0f, true, "balanced") // +1.2 dB
        T.expectTrue(FxMath.bassBoostStrengthForRoute(autoBass, true) > 0, "auto bass on speaker")
        T.expectTrue(
            FxMath.bassBoostStrengthForRoute(autoBass, true) <
                FxMath.bassBoostStrengthForRoute(autoBass, false), "speaker bass reduced")
        T.expectEq(500, FxMath.bassBoostStrengthForRoute(12f, true), "speaker bass cap law")
        val autoWidth = FxMath.effectiveWidthPercent(100f, true, "balanced") // 130%
        T.expectTrue(FxMath.virtualizerStrengthForRoute(autoWidth, true) > 0, "auto width on speaker")
        T.expectEq(220, FxMath.virtualizerStrengthForRoute(200f, true), "speaker width cap")
        T.expectEq(0, FxMath.virtualizerStrengthForRoute(100f, true), "natural width stays off")
        T.expectFloatEq(0.585f, FxMath.reverbSendLevelForRoute(60f, true), "speaker reverb", 0.001f)
        T.expectTrue(FxMath.reverbSendLevelForRoute(6f, true) > 0f, "auto reverb on speaker")
        // Monotonic and bounded on both routes.
        for (speaker in listOf(false, true)) {
            var prevB = -1; var prevV = -1; var prevR = -1f
            for (i in 0..120) {
                val b = FxMath.bassBoostStrengthForRoute(i / 10f, speaker)
                val v = FxMath.virtualizerStrengthForRoute(100f + i * 100f / 120f, speaker)
                val r = FxMath.reverbSendLevelForRoute(i / 2f, speaker)
                T.expectTrue(b >= prevB && v >= prevV && r >= prevR, "route monotonic $speaker $i")
                T.expectTrue(b in 0..1000 && v in 0..900 && r in 0f..1f, "route range $speaker $i")
                prevB = b; prevV = v; prevR = r
            }
        }
        T.expectEq(0, FxMath.bassBoostStrengthForRoute(Float.NaN, true))
        T.expectEq(0, FxMath.virtualizerStrengthForRoute(Float.NaN, true))
        T.expectFloatEq(0f, FxMath.reverbSendLevelForRoute(Float.NaN, true))
    }

    T.test("fx: fixed-strength rounding cannot hijack a slider") {
        // Supported engines: coarse rounding is normal, always carried.
        T.expectTrue(FxMath.strengthRoundingAcceptable(158, 1000, true), "supported")
        T.expectTrue(FxMath.strengthRoundingAcceptable(900, 0, true), "supported zero")
        // Unsupported: mild Auto request rounded to maximum = reject
        // (bass falls back to EQ shelf, width stays off).
        T.expectTrue(!FxMath.strengthRoundingAcceptable(158, 1000, false), "auto bass to max")
        T.expectTrue(!FxMath.strengthRoundingAcceptable(387, 1000, false), "auto width to max")
        // Unsupported: large manual request rounded to ~nothing = reject.
        T.expectTrue(!FxMath.strengthRoundingAcceptable(900, 0, false), "manual to zero")
        T.expectTrue(!FxMath.strengthRoundingAcceptable(574, 100, false), "manual to faint")
        // Unsupported but the one fixed strength is near the request.
        T.expectTrue(FxMath.strengthRoundingAcceptable(500, 500, false), "exact fixed")
        T.expectTrue(FxMath.strengthRoundingAcceptable(158, 300, false), "near fixed")
        T.expectTrue(FxMath.strengthRoundingAcceptable(900, 1000, false), "max request")
        T.expectTrue(FxMath.strengthRoundingAcceptable(1000, 1000, false), "full request")
        // No request: engine stays disabled regardless of rounding.
        T.expectTrue(FxMath.strengthRoundingAcceptable(0, 1000, false), "off request")
        // Out-of-range readbacks clamp instead of crashing/deciding wild.
        T.expectTrue(!FxMath.strengthRoundingAcceptable(158, 99999, false), "clamp high")
        T.expectTrue(!FxMath.strengthRoundingAcceptable(900, -50, false), "clamp low")
    }

    T.test("fx: EQ shelf follows the ramp when BassBoost cannot carry bass") {
        // Regression (pass 10): the ramp rewrote EQ bands only for
        // negative bass, so with the EQ-shelf fallback engaged
        // (BassBoost missing/failed/fixed-strength) a bass increase
        // stayed at the old near-zero shelf — inaudible slider and
        // inaudible Auto bass while the UI showed it rising.
        val autoBass = FxMath.effectiveBassDb(0f, true, "balanced") // +1.2
        // Arguments are (previous, current, target): one ramp
        // tick moves the current value 35% toward the target.
        T.expectTrue(
            FxMath.eqShelfNeedsRampUpdate(0f, 0.42f, autoBass, bassBoostCarriesBass = false),
            "auto bass rise, fallback shelf",
        )
        T.expectTrue(
            FxMath.eqShelfNeedsRampUpdate(4f, 6.8f, 12f, bassBoostCarriesBass = false),
            "manual bass rise, fallback shelf",
        )
        T.expectTrue(
            FxMath.eqShelfNeedsRampUpdate(12f, 9.2f, 4f, bassBoostCarriesBass = false),
            "manual bass fall, fallback shelf",
        )
        // BassBoost carrying a positive bass: no shelf at either
        // end, bands need no ramp rewrite.
        T.expectTrue(
            !FxMath.eqShelfNeedsRampUpdate(4f, 6.8f, 12f, bassBoostCarriesBass = true),
            "carried positive bass",
        )
        // Negative shelf always tracks, whichever way it crosses.
        T.expectTrue(FxMath.eqShelfNeedsRampUpdate(-6f, -1.8f, 6f, true), "cut to boost")
        T.expectTrue(FxMath.eqShelfNeedsRampUpdate(6f, 1.8f, -6f, true), "boost to cut")
        T.expectTrue(FxMath.eqShelfNeedsRampUpdate(Float.NaN, 6f, 6f, true), "NaN previous")
        T.expectTrue(FxMath.eqShelfNeedsRampUpdate(0f, Float.NaN, 6f, true), "NaN current")
        // Pass 32 regression: a large cut-to-boost swing crosses
        // zero in ONE tick (-6 -> +0.3 toward +12). Judged on the
        // current value alone the -6 dB cut shelf was never
        // rewritten away and stayed under the BassBoost boost.
        T.expectTrue(
            FxMath.eqShelfNeedsRampUpdate(-6f, 0.3f, 12f, bassBoostCarriesBass = true),
            "one-tick zero crossing removes cut shelf",
        )
        // A small crossing likewise rewrites once, then settles:
        // the next tick has no shelf at either end.
        T.expectTrue(
            FxMath.eqShelfNeedsRampUpdate(-0.2f, 0.22f, 1f, bassBoostCarriesBass = true),
            "small zero crossing removes cut shelf",
        )
        T.expectTrue(
            !FxMath.eqShelfNeedsRampUpdate(0.22f, 0.49f, 1f, bassBoostCarriesBass = true),
            "after crossing, carried bass needs no rewrite",
        )
    }

    T.test("fx: dynamics gain staging never drops volume on Auto EQ") {
        // Flat manual sliders, Auto on: input headroom + MBC makeup
        // is net positive at every strength (before MBC gain
        // reduction / limiter), so Auto-on is not quieter.
        for (s in strengths) {
            val curveBoost = FxMath.autoEqCurveDb(true, s).max()
            val totalBoost = maxOf(
                curveBoost,
                FxMath.effectiveBassDb(0f, true, s),
            )
            val net = FxMath.dynamicsInputGainDb(true, totalBoost) +
                FxMath.mbcPostGainDb(s, curveBoost)
            T.expectTrue(net >= 0.5f, "auto net makeup $s: $net")
            T.expectTrue(FxMath.mbcRatio(s) in 1.5f..2.5f, "gentle ratio $s")
        }
        T.expectFloatEq(-0.66f, FxMath.dynamicsInputGainDb(true, 2.2f), "auto input", 0.01f)
        T.expectFloatEq(1.6f, FxMath.mbcPostGainDb("balanced", 2.2f), "balanced makeup")
        // Manual-only: MBC bypassed, no makeup, so only half the
        // headroom pull-down (max -1.5 dB) instead of a plain
        // broadband drop of up to -3 dB; limiter catches peaks.
        T.expectFloatEq(-1.5f, FxMath.dynamicsInputGainDb(false, 12f), "manual max")
        T.expectFloatEq(-3f, FxMath.dynamicsInputGainDb(true, 12f), "auto max")
        T.expectFloatEq(-0.3f, FxMath.dynamicsInputGainDb(false, 2f), "manual small", 0.01f)
        T.expectFloatEq(0f, FxMath.dynamicsInputGainDb(false, 0f), "flat")
        T.expectFloatEq(0f, FxMath.dynamicsInputGainDb(true, Float.NaN), "NaN boost")
        T.expectTrue(FxMath.mbcPostGainDb("balanced", Float.NaN).isFinite(), "NaN makeup finite")
        // Unknown strength falls back to balanced staging.
        T.expectFloatEq(FxMath.mbcRatio("balanced"), FxMath.mbcRatio(""))
        T.expectFloatEq(
            FxMath.mbcPostGainDb("balanced", 2.2f), FxMath.mbcPostGainDb("", 2.2f),
        )
    }

    T.test("fx: manual EQ normalization matches effective reading") {
        T.expectFloatArrayEq(
            floatArrayOf(12f, -12f, 0f, 3f, 0f),
            FxMath.manualEqDb(floatArrayOf(99f, -99f, Float.NaN, 3f)), "clamp/NaN/pad")
        T.expectFloatArrayEq(FloatArray(5), FxMath.manualEqDb(FloatArray(0)), "empty")
        // Manual + applied curve still equals effective after normalization.
        val manual = floatArrayOf(12f, 0f, -6f, 6f, 0f)
        val norm = FxMath.manualEqDb(manual)
        val applied = FxMath.autoEqAppliedCurveDb(manual, true, "strong")
        val eff = FxMath.effectiveEqDb(manual, true, "strong")
        for (i in 0 until 5) T.expectFloatEq(eff[i], norm[i] + applied[i], "band $i")
    }
}

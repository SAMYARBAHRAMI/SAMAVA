package io.github.samyarbahrami.samava

import android.content.SharedPreferences
import kotlin.math.abs
import kotlin.system.exitProcess

/**
 * Zero-dependency JVM unit tests for Samava's pure logic
 * (FxMath, TextNorm, LibraryLogic, Store persistence, transitions/focus).
 *
 * Run them with android/run-unit-tests.sh, which compiles the pure
 * main sources plus these tests with kotlinc and runs [main] on a
 * plain JVM — no emulator, no JUnit download, matching the app's
 * zero-dependency design. The files also compile under Gradle's
 * testDebugUnitTest source set, but that task does not execute
 * main(); the script is the canonical runner.
 *
 * Store tests run against [FakePrefs] and the test-only org.json /
 * android.content stand-ins in android/unit-tests/fakes (never in
 * the APK). On device the real framework classes are used.
 */
object T {
    var passed = 0
    var failed = 0
    private val failures = mutableListOf<String>()

    fun test(name: String, block: () -> Unit) {
        try {
            block()
            passed++
        } catch (e: Throwable) {
            failed++
            failures += "$name: ${e.message ?: e.javaClass.simpleName}"
            println("FAIL $name: ${e.message ?: e.javaClass.simpleName}")
        }
    }

    fun expectTrue(cond: Boolean, what: String) {
        if (!cond) throw AssertionError("expected true: $what")
    }

    fun expectFalse(cond: Boolean, what: String) = expectTrue(!cond, what)

    fun <A> expectEq(expected: A, actual: A, what: String = "") {
        if (expected != actual) {
            throw AssertionError("$what expected <$expected> but was <$actual>")
        }
    }

    fun expectFloatEq(expected: Float, actual: Float, what: String = "", tol: Float = 0.001f) {
        if (actual.isNaN() || abs(expected - actual) > tol) {
            throw AssertionError("$what expected <$expected> but was <$actual>")
        }
    }

    fun expectFloatArrayEq(expected: FloatArray, actual: FloatArray, what: String = "") {
        expectEq(expected.size, actual.size, "$what size")
        for (i in expected.indices) expectFloatEq(expected[i], actual[i], "$what[$i]")
    }

    fun summaryAndExit() {
        println("----")
        println("Samava unit tests: $passed passed, $failed failed")
        if (failed > 0) {
            failures.forEach { println("  FAILED: $it") }
            exitProcess(1)
        }
    }
}

/**
 * In-memory SharedPreferences with the real one's observable
 * behavior for what Store relies on: wrong-typed reads throw
 * ClassCastException, putString(key, null) removes, string sets
 * are copied in and out. [raw] lets tests seed corrupt values.
 */
class FakePrefs : SharedPreferences {
    val raw = mutableMapOf<String, Any?>()

    override fun getAll(): Map<String, Any?> = HashMap(raw)

    override fun getString(key: String, defValue: String?): String? {
        val v = raw[key] ?: return defValue
        if (v !is String) throw ClassCastException("$key is not a String")
        return v
    }

    override fun getStringSet(key: String, defValues: Set<String>?): Set<String>? {
        val v = raw[key] ?: return defValues
        if (v !is Set<*>) throw ClassCastException("$key is not a Set")
        @Suppress("UNCHECKED_CAST")
        return HashSet(v as Set<String>)
    }

    override fun getInt(key: String, defValue: Int): Int {
        val v = raw[key] ?: return defValue
        if (v !is Int) throw ClassCastException("$key is not an Int")
        return v
    }

    override fun getLong(key: String, defValue: Long): Long {
        val v = raw[key] ?: return defValue
        if (v !is Long) throw ClassCastException("$key is not a Long")
        return v
    }

    override fun getFloat(key: String, defValue: Float): Float {
        val v = raw[key] ?: return defValue
        if (v !is Float) throw ClassCastException("$key is not a Float")
        return v
    }

    override fun getBoolean(key: String, defValue: Boolean): Boolean {
        val v = raw[key] ?: return defValue
        if (v !is Boolean) throw ClassCastException("$key is not a Boolean")
        return v
    }

    override fun contains(key: String): Boolean = key in raw

    override fun edit(): SharedPreferences.Editor = FakeEditor()

    override fun registerOnSharedPreferenceChangeListener(
        listener: SharedPreferences.OnSharedPreferenceChangeListener,
    ) = Unit

    override fun unregisterOnSharedPreferenceChangeListener(
        listener: SharedPreferences.OnSharedPreferenceChangeListener,
    ) = Unit

    private inner class FakeEditor : SharedPreferences.Editor {
        private val pending = mutableMapOf<String, Any?>()
        private var cleared = false

        override fun putString(key: String, value: String?) = apply { pending[key] = value }
        override fun putStringSet(key: String, values: Set<String>?) =
            apply { pending[key] = values?.let { HashSet(it) } }
        override fun putInt(key: String, value: Int) = apply { pending[key] = value }
        override fun putLong(key: String, value: Long) = apply { pending[key] = value }
        override fun putFloat(key: String, value: Float) = apply { pending[key] = value }
        override fun putBoolean(key: String, value: Boolean) = apply { pending[key] = value }
        override fun remove(key: String) = apply { pending[key] = null }
        override fun clear() = apply { cleared = true }

        override fun commit(): Boolean {
            apply()
            return true
        }

        override fun apply() {
            if (cleared) raw.clear()
            for ((k, v) in pending) {
                if (v == null) raw.remove(k) else raw[k] = v
            }
            pending.clear()
            cleared = false
        }
    }
}

fun main() {
    fxMathTests()
    textNormTests()
    libraryLogicTests()
    m3uTests()
    storeTests()
    queueReorderTests()
    transitionTests()
    coverQueueTests()
    fuzzTests()
    acceptanceTests()
    layoutTests()
    lifecycleTests()
    dspEngineTests()
    hiResTests()
    T.summaryAndExit()
}

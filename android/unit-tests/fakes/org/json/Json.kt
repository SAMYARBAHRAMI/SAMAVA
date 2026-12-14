package org.json

/**
 * TEST-ONLY minimal org.json stand-in so Store's JSON persistence
 * can run on a plain JVM (android/run-unit-tests.sh), where the
 * android.jar org.json classes are stubs that throw. This file is
 * in no Gradle source set and never ships in the APK; on device
 * the real org.json is used.
 *
 * Only the API surface Models.kt uses is implemented, with the
 * same observable semantics as Android's org.json for that surface:
 * opt* accessors return fallbacks instead of throwing, numeric
 * strings coerce to numbers, put(name, null) removes the key, and
 * putting a NaN/Infinity double throws. Tests must not assert
 * exotic coercions beyond what the app relies on.
 */
class JSONException(message: String) : RuntimeException(message)

private object JsonNull {
    override fun toString(): String = "null"
}

private fun toNumber(value: Any?): Number? = when (value) {
    is Number -> value
    is String -> value.toLongOrNull() ?: value.toDoubleOrNull()
    else -> null
}

private fun writeValue(out: StringBuilder, value: Any?) {
    when (value) {
        null, JsonNull -> out.append("null")
        is String -> writeString(out, value)
        is Boolean -> out.append(value)
        is Int, is Long -> out.append(value)
        is Double -> out.append(doubleToString(value))
        is Float -> out.append(doubleToString(value.toDouble()))
        is JSONObject -> value.writeTo(out)
        is JSONArray -> value.writeTo(out)
        else -> writeString(out, value.toString())
    }
}

private fun doubleToString(d: Double): String {
    if (d.isNaN() || d.isInfinite()) throw JSONException("Forbidden numeric value: $d")
    var s = d.toString()
    if ('.' in s && 'e' !in s && 'E' !in s) {
        s = s.trimEnd('0').trimEnd('.')
    }
    return s
}

private fun writeString(out: StringBuilder, value: String) {
    out.append('"')
    for (c in value) {
        when (c) {
            '"' -> out.append("\\\"")
            '\\' -> out.append("\\\\")
            '\b' -> out.append("\\b")
            '\u000C' -> out.append("\\f")
            '\n' -> out.append("\\n")
            '\r' -> out.append("\\r")
            '\t' -> out.append("\\t")
            else -> if (c.code < 0x20) {
                out.append("\\u").append(c.code.toString(16).padStart(4, '0'))
            } else {
                out.append(c)
            }
        }
    }
    out.append('"')
}

/** Small strict JSON parser (objects, arrays, strings, numbers, literals). */
private class JsonParser(private val text: String) {
    private var pos = 0

    fun parseTop(): Any? {
        val value = parseValue()
        skipWs()
        if (pos != text.length) fail("Trailing characters")
        return value
    }

    private fun fail(what: String): Nothing =
        throw JSONException("$what at character $pos")

    private fun skipWs() {
        while (pos < text.length && text[pos] in " \t\n\r") pos++
    }

    private fun parseValue(): Any? {
        skipWs()
        if (pos >= text.length) fail("Unexpected end of input")
        return when (text[pos]) {
            '{' -> parseObject()
            '[' -> parseArray()
            '"' -> parseString()
            't' -> literal("true", true)
            'f' -> literal("false", false)
            'n' -> literal("null", JsonNull)
            else -> parseNumber()
        }
    }

    private fun literal(word: String, value: Any?): Any? {
        if (!text.startsWith(word, pos)) fail("Invalid literal")
        pos += word.length
        return value
    }

    private fun parseObject(): JSONObject {
        val obj = JSONObject()
        pos++ // {
        skipWs()
        if (pos < text.length && text[pos] == '}') {
            pos++
            return obj
        }
        while (true) {
            skipWs()
            if (pos >= text.length || text[pos] != '"') fail("Expected object key")
            val key = parseString()
            skipWs()
            if (pos >= text.length || text[pos] != ':') fail("Expected ':'")
            pos++
            obj.putRaw(key, parseValue())
            skipWs()
            if (pos >= text.length) fail("Unterminated object")
            when (text[pos]) {
                ',' -> pos++
                '}' -> {
                    pos++
                    return obj
                }
                else -> fail("Expected ',' or '}'")
            }
        }
    }

    private fun parseArray(): JSONArray {
        val arr = JSONArray()
        pos++ // [
        skipWs()
        if (pos < text.length && text[pos] == ']') {
            pos++
            return arr
        }
        while (true) {
            arr.putRaw(parseValue())
            skipWs()
            if (pos >= text.length) fail("Unterminated array")
            when (text[pos]) {
                ',' -> pos++
                ']' -> {
                    pos++
                    return arr
                }
                else -> fail("Expected ',' or ']'")
            }
        }
    }

    private fun parseString(): String {
        pos++ // opening quote
        val out = StringBuilder()
        while (true) {
            if (pos >= text.length) fail("Unterminated string")
            val c = text[pos++]
            when (c) {
                '"' -> return out.toString()
                '\\' -> {
                    if (pos >= text.length) fail("Unterminated escape")
                    when (val e = text[pos++]) {
                        '"' -> out.append('"')
                        '\\' -> out.append('\\')
                        '/' -> out.append('/')
                        'b' -> out.append('\b')
                        'f' -> out.append('\u000C')
                        'n' -> out.append('\n')
                        'r' -> out.append('\r')
                        't' -> out.append('\t')
                        'u' -> {
                            if (pos + 4 > text.length) fail("Bad unicode escape")
                            val hex = text.substring(pos, pos + 4)
                            val code = hex.toIntOrNull(16) ?: fail("Bad unicode escape")
                            out.append(code.toChar())
                            pos += 4
                        }
                        else -> fail("Bad escape '\\$e'")
                    }
                }
                else -> {
                    if (c.code < 0x20) fail("Control character in string")
                    out.append(c)
                }
            }
        }
    }

    private fun parseNumber(): Number {
        val start = pos
        if (pos < text.length && text[pos] == '-') pos++
        while (pos < text.length && text[pos].isDigit()) pos++
        var isDouble = false
        if (pos < text.length && text[pos] == '.') {
            isDouble = true
            pos++
            while (pos < text.length && text[pos].isDigit()) pos++
        }
        if (pos < text.length && (text[pos] == 'e' || text[pos] == 'E')) {
            isDouble = true
            pos++
            if (pos < text.length && (text[pos] == '+' || text[pos] == '-')) pos++
            while (pos < text.length && text[pos].isDigit()) pos++
        }
        val raw = text.substring(start, pos)
        if (raw.isEmpty() || raw == "-") fail("Invalid number")
        return if (isDouble) {
            raw.toDoubleOrNull() ?: fail("Invalid number '$raw'")
        } else {
            raw.toLongOrNull() ?: raw.toDoubleOrNull() ?: fail("Invalid number '$raw'")
        }
    }
}

class JSONObject {
    private val map = LinkedHashMap<String, Any?>()

    constructor()

    constructor(source: String) {
        val parsed = JsonParser(source).parseTop()
        if (parsed !is JSONObject) throw JSONException("Value is not an object")
        map.putAll(parsed.map)
    }

    internal fun putRaw(name: String, value: Any?) {
        map[name] = value
    }

    fun put(name: String, value: Any?): JSONObject {
        if (value == null) {
            map.remove(name)
        } else {
            if (value is Double && (value.isNaN() || value.isInfinite())) {
                throw JSONException("Forbidden numeric value: $value")
            }
            map[name] = value
        }
        return this
    }

    fun opt(name: String): Any? = map[name]

    fun optString(name: String): String = optString(name, "")

    fun optString(name: String, fallback: String): String {
        val value = map[name]
        return if (value == null || value === JsonNull) fallback else value.toString()
    }

    fun optLong(name: String): Long = optLong(name, 0L)

    fun optLong(name: String, fallback: Long): Long =
        toNumber(map[name])?.toLong() ?: fallback

    fun optJSONArray(name: String): JSONArray? = map[name] as? JSONArray

    internal fun writeTo(out: StringBuilder) {
        out.append('{')
        var first = true
        for ((key, value) in map) {
            if (!first) out.append(',')
            first = false
            writeString(out, key)
            out.append(':')
            writeValue(out, value)
        }
        out.append('}')
    }

    override fun toString(): String = StringBuilder().also { writeTo(it) }.toString()
}

class JSONArray {
    private val list = mutableListOf<Any?>()

    constructor()

    constructor(source: String) {
        val parsed = JsonParser(source).parseTop()
        if (parsed !is JSONArray) throw JSONException("Value is not an array")
        list.addAll(parsed.list)
    }

    internal fun putRaw(value: Any?) {
        list.add(value)
    }

    fun put(value: Any?): JSONArray {
        if (value is Double && (value.isNaN() || value.isInfinite())) {
            throw JSONException("Forbidden numeric value: $value")
        }
        list.add(value ?: JsonNull)
        return this
    }

    fun length(): Int = list.size

    fun optString(index: Int): String {
        val value = list.getOrNull(index)
        return if (value == null || value === JsonNull) "" else value.toString()
    }

    fun optDouble(index: Int, fallback: Double): Double =
        toNumber(list.getOrNull(index))?.toDouble() ?: fallback

    fun optJSONObject(index: Int): JSONObject? = list.getOrNull(index) as? JSONObject

    internal fun writeTo(out: StringBuilder) {
        out.append('[')
        list.forEachIndexed { i, value ->
            if (i > 0) out.append(',')
            writeValue(out, value)
        }
        out.append(']')
    }

    override fun toString(): String = StringBuilder().also { writeTo(it) }.toString()
}

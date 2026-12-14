package io.github.samyarbahrami.samava

import android.content.Context
import android.content.SharedPreferences
import org.json.JSONArray
import org.json.JSONObject
import java.io.Serializable
import java.text.Normalizer
import java.util.Locale
import java.util.UUID

/** One playable track. [uri] is a MediaStore or SAF content URI string. */
data class Track(
    val uri: String,
    val title: String,
    val artist: String,
    val album: String = "",
    val durationMs: Long = 0,
    val sizeBytes: Long = 0,
    val dateAdded: Long = 0,
    // Search-only metadata: compilations are found by their album
    // artist even when every track artist differs, and genre is a
    // natural search word. Neither is displayed or sorted by.
    val albumArtist: String = "",
    val genre: String = "",
) : Serializable

data class Playlist(
    val id: String = UUID.randomUUID().toString(),
    var name: String,
    val trackUris: MutableList<String> = mutableListOf(),
)

/**
 * Search/sort normalization, desktop parity (src/core.rs `normalize`):
 * NFD + strip combining marks (accents, Arabic vowel marks), map
 * Arabic-script variants Persian users mix (ي/ى→ی, ك→ک, ة→ه, أ/إ→ا),
 * drop tatweel/ZWNJ/ZWJ, lowercase. Matching additionally ignores
 * whitespace, so ZWNJ/space/no-space spellings all match each other.
 * Pure and allocation-light enough to precompute once per track when
 * the library changes instead of re-lowercasing every title, artist
 * and album on every search keystroke / refresh.
 */
object TextNorm {
    fun normalize(value: String): String {
        // NFKD: presentation forms / ligatures from taggers decompose
        // to the letters a user types (desktop parity).
        val nfd = Normalizer.normalize(value, Normalizer.Form.NFKD)
        val out = StringBuilder(nfd.length)
        var i = 0
        while (i < nfd.length) {
            val raw = nfd[i++]
            // Pass 29: supplementary invisible pairs (variation-
            // selector supplement / tag chars) are dropped like
            // their BMP kin below; Char-wise they survived into
            // the haystack, so a plain query typed without them
            // never matched a title carrying one mid-word.
            if (raw.isHighSurrogate() && i < nfd.length &&
                nfd[i].isLowSurrogate() &&
                LibraryLogic.isInvisibleSupplementary(
                    Character.toCodePoint(raw, nfd[i]),
                )
            ) {
                i++
                continue
            }
            // Pass 24 (desktop parity): letters NFKD does not
            // decompose but search must fold anyway — a query typed
            // "strasse" / "aesop" / "soren" finds the sharp-s /
            // ae-ligature / o-with-stroke spellings, exactly as
            // accents already fold. Two-char expansions append both.
            when (raw) {
                'ß', 'ẞ' -> { out.append("ss"); continue }
                'æ', 'Æ' -> { out.append("ae"); continue }
                'œ', 'Œ' -> { out.append("oe"); continue }
                'þ', 'Þ' -> { out.append("th"); continue }
                else -> Unit
            }
            val c = when (raw) {
                'ي', 'ى', 'ئ' -> 'ی'
                'ك' -> 'ک'
                'ة', 'ۀ' -> 'ه'
                // Hamza/madda/wasla carriers fold to their base
                // letter: the plain spelling a Persian user types
                // must find the carrier spelling in the tag.
                'أ', 'إ', 'آ', 'ٱ' -> 'ا'
                'ؤ' -> 'و'
                'ø', 'Ø' -> 'o'
                'đ', 'Đ', 'ð', 'Ð' -> 'd'
                'ł', 'Ł' -> 'l'
                // Persian / Arabic-Indic digits fold to ASCII, so a
                // title tagged "۱۲۳" matches a query typed "123".
                in '\u06f0'..'\u06f9' -> '0' + (raw - '\u06f0')
                in '\u0660'..'\u0669' -> '0' + (raw - '\u0660')
                else -> raw
            }
            if (c in '\u0300'..'\u036f' || c in '\u1ab0'..'\u1aff' ||
                c in '\u1dc0'..'\u1dff' || c in '\u20d0'..'\u20ff' ||
                c in '\ufe20'..'\ufe2f' || c in '\u064b'..'\u065f' ||
                // Qur'anic annotation marks (pass 24, desktop
                // parity): a vocalised title must match the plain
                // query typed without them.
                c in '\u06d6'..'\u06ed' ||
                c == '\u0670' || c == '\u0640' || c == '\u200c' || c == '\u200d' ||
                // Invisible format chars taggers embed (pass 20):
                // ZWSP / word joiner / BOM / soft hyphen in a title
                // must not stop a query typed without them matching.
                c == '\u200b' || c == '\u2060' || c == '\ufeff' || c == '\u00ad' ||
                // Pass 29: the rest of the invisible set
                // isEffectivelyBlank already recognises (pass 24)
                // — CGJ / Arabic letter mark / MVS / variation
                // selectors / Hangul fillers — likewise must not
                // stop a plain query matching.
                c == '\u034f' || c == '\u061c' || c == '\u180e' ||
                c in '\ufe00'..'\ufe0f' ||
                c == '\u115f' || c == '\u1160' ||
                c == '\u3164' || c == '\uffa0' ||
                // Pass 22: bidi overrides/isolates reorder display
                // only; a query typed without them must still match.
                LibraryLogic.isBidiControl(c)
            ) {
                continue
            }
            out.append(c)
        }
        // Lowercasing can itself introduce combining marks (e.g. İ).
        val lowered = out.toString().lowercase(Locale.ROOT)
        if (lowered.none { it in '\u0300'..'\u036f' }) return lowered
        return lowered.filterNot { it in '\u0300'..'\u036f' }
    }

    /**
     * Normalized text with all whitespace and search punctuation
     * removed (match haystack), desktop parity (`normalize_query`):
     * "spider man" finds "Spider-Man", "dont" finds "Don't",
     * "ac dc" finds "AC/DC" and «مرغ سحر» is found without the
     * guillemets. Android previously stripped whitespace only, so
     * those natural queries matched nothing here while working on
     * desktop. Letters, digits and symbols (emoji in a title) are
     * kept, so they stay searchable. The no-break spaces are listed
     * explicitly: Java's isWhitespace excludes them but Rust's
     * char::is_whitespace (desktop) includes them, so a title
     * tagged with U+00A0 would otherwise never match a query typed
     * with a regular space.
     */
    fun compact(value: String): String =
        normalize(value).filterNot {
            it.isWhitespace() || it == '\u00A0' || it == '\u2007' ||
                it == '\u202F' || isSearchPunctuation(it) ||
                // Pass 20: a control char (e.g. %00 decoded from an
                // M3U stem) can never be part of a searchable title.
                it.isISOControl()
        }

    /** Punctuation that must not stop a search match (desktop set). */
    private fun isSearchPunctuation(c: Char): Boolean =
        // ASCII punctuation: !"#$%&'()*+,-./:;<=>?@[\]^_`{|}~
        c in '!'..'/' || c in ':'..'@' || c in '['..'`' || c in '{'..'~' ||
            c in '\u2010'..'\u2015' || // hyphen variants, en/em dash
            c in '\u2018'..'\u201e' || // curly quotes
            c == '\u00ab' || c == '\u00bb' || // « »
            c == '\u2039' || c == '\u203a' || // ‹ ›
            c == '\u060c' || c == '\u061b' || c == '\u061f' || // ، ؛ ؟
            c in '\u066a'..'\u066c' || // ٪ ٫ ٬
            c == '\u00b7' || c == '\u2022' || c == '\u2026' || // · • …
            c == '\u00b4'
}

/**
 * Persisted Samava settings (SharedPreferences + JSON, fully local).
 * The primary constructor takes the preferences directly so the
 * persistence logic can be unit-tested on the JVM with a fake
 * SharedPreferences (see app/src/test); the app uses the Context
 * constructor.
 */
class Store(private val prefs: SharedPreferences) {
    constructor(context: Context) :
        this(context.getSharedPreferences("samava", Context.MODE_PRIVATE))

    // Every getter tolerates a wrong-typed stored value (corruption /
    // downgrade): SharedPreferences throws ClassCastException, which
    // must never crash startup.
    private fun safeString(key: String, fallback: String?): String? =
        try { prefs.getString(key, fallback) } catch (_: Exception) { fallback }
    private fun safeBoolean(key: String, fallback: Boolean): Boolean =
        try { prefs.getBoolean(key, fallback) } catch (_: Exception) { fallback }
    private fun safeFloat(key: String, fallback: Float): Float =
        try { prefs.getFloat(key, fallback) } catch (_: Exception) { fallback }
    private fun safeInt(key: String, fallback: Int): Int =
        try { prefs.getInt(key, fallback) } catch (_: Exception) { fallback }
    private fun Float.finiteOr(fallback: Float): Float = if (isFinite()) this else fallback

    /**
     * True when [raw] nests JSON brackets deeper than any legitimate
     * Samava value (playlists nest ~4 deep). org.json parses
     * recursively, so a corrupt prefs value like "[[[[…" would
     * stack-overflow startup — an Error the catch(Exception) salvage
     * cannot intercept. Reject it before parsing (desktop serde_json
     * has the same recursion limit built in).
     */
    private fun jsonTooDeep(raw: String): Boolean {
        // Pass 24: a real scanner, not a quote toggle. org.json
        // also skips //, /* */ and # comments and accepts
        // single-quoted strings, so a double quote inside any of
        // those ('/*"*/[[[[…', "//\"\n[[[[…", "['\"',[[[[…")
        // flipped the old toggle into "in string" and every real
        // bracket after it was ignored — the recursive parser
        // then stack-overflowed on a value this guard had waved
        // through (the pass-23 floor only covered closers inside
        // a comment). Comments and both string forms are skipped
        // whole; brackets inside them never count, exactly as
        // the parser sees them. A single quote only opens a
        // string where a value/key can start (after [ { , : or
        // at the start): inside an unquoted token ("don't") it is
        // an ordinary character to org.json, and treating it as
        // a string start would re-open the same bypass.
        var depth = 0
        var i = 0
        // Last significant (non-whitespace) char outside any
        // string/comment; 0 = start of input.
        var prev = '\u0000'
        while (i < raw.length) {
            val c = raw[i]
            when {
                c == '"' || (c == '\'' &&
                    (prev == '\u0000' || prev == '[' || prev == '{' ||
                        prev == ',' || prev == ':')) -> {
                    // Skip the string whole, honouring escapes.
                    i++
                    while (i < raw.length) {
                        val s = raw[i++]
                        if (s == '\\') i++ // escaped char, whatever it is
                        else if (s == c) break
                    }
                    prev = c
                }
                c == '#' || (c == '/' && raw.getOrNull(i + 1) == '/') -> {
                    // Line comment: skip to the newline.
                    while (i < raw.length && raw[i] != '\n') i++
                }
                c == '/' && raw.getOrNull(i + 1) == '*' -> {
                    // Block comment: skip to the closing */.
                    i += 2
                    while (i < raw.length &&
                        !(raw[i] == '*' && raw.getOrNull(i + 1) == '/')
                    ) i++
                    i = minOf(i + 2, raw.length)
                }
                c == '[' || c == '{' -> {
                    if (++depth > 64) return true
                    prev = c
                    i++
                }
                c == ']' || c == '}' -> {
                    // Never below zero (pass 23): stray closers
                    // must not offset the real nesting after them.
                    if (depth > 0) depth--
                    prev = c
                    i++
                }
                else -> {
                    if (!c.isWhitespace()) prev = c
                    i++
                }
            }
        }
        return false
    }

    private fun parseJsonArray(raw: String?): JSONArray? {
        if (raw == null || jsonTooDeep(raw)) return null
        return try { JSONArray(raw) } catch (_: Exception) { null }
    }

    private companion object {
        // Collection bounds (desktop parity): a corrupt/hand-edited
        // prefs value cannot produce an unbounded in-memory library
        // or make every save rewrite one.
        const val MAX_PLAYLISTS = 5_000
        const val MAX_TRACKS_PER_PLAYLIST = 200_000
        const val MAX_PICKED_TRACKS = 200_000
        const val MAX_FAVORITES = 200_000
        const val MAX_DURATION_MS = 30L * 24 * 3600 * 1000
    }

    /** "en" | "fa" (validated on read and write, like autoStrength). */
    var language: String
        get() = if (safeString("language", "en") == "fa") "fa" else "en"
        set(v) = prefs.edit().putString("language", if (v == "fa") "fa" else "en").apply()

    /** title | artist | size | recent (validated on read and write). */
    var sortMode: String
        get() = safeString("sort", "title")
            ?.takeIf { it in setOf("title", "artist", "size", "recent") } ?: "title"
        set(v) = prefs.edit().putString(
            "sort",
            if (v in setOf("artist", "size", "recent")) v else "title",
        ).apply()

    var shuffle: Boolean
        get() = safeBoolean("shuffle", false)
        set(v) = prefs.edit().putBoolean("shuffle", v).apply()

    var repeat: Boolean
        get() = safeBoolean("repeat", false)
        set(v) = prefs.edit().putBoolean("repeat", v).apply()

    var autoEq: Boolean
        get() = safeBoolean("auto_eq", false)
        set(v) = prefs.edit().putBoolean("auto_eq", v).apply()

    /** gentle | balanced | strong (validated on read and write). */
    var autoStrength: String
        get() = safeString("auto_strength", "balanced")
            ?.takeIf { it == "gentle" || it == "balanced" || it == "strong" }
            ?: "balanced"
        set(v) = prefs.edit().putString(
            "auto_strength",
            if (v == "gentle" || v == "strong") v else "balanced",
        ).apply()

    // eqDb is read many times per tap (neededFxStages, applyFx,
    // dynamics key, banner) and each read used to re-parse the
    // JSON array on the main thread. Cache keyed by the raw stored
    // string: a write through another Store instance (activity vs
    // service share the prefs) changes the raw value and is seen
    // on the next read; callers get a copy they may mutate.
    // Pass 19: raw+parsed published as ONE volatile pair. Two
    // separate fields could be read torn by a concurrent reader
    // (activity main thread vs a background Store user) — the raw
    // string of one curve paired with the parsed values of
    // another — and then served as a cache hit. The array itself
    // is never mutated after publication (callers get copies).
    @Volatile
    private var eqDbCache: Pair<String, FloatArray>? = null

    var eqDb: FloatArray
        get() {
            // Legitimate form is five numbers (~50 chars); anything
            // huge or deeply nested is corruption, not an EQ curve.
            val raw = safeString("eq_db", null)?.takeIf { it.length <= 4096 }
                ?: return FloatArray(5)
            eqDbCache?.let { if (raw == it.first) return it.second.copyOf() }
            val arr = parseJsonArray(raw) ?: return FloatArray(5)
            val parsed = FloatArray(5) { i ->
                arr.optDouble(i, 0.0).toFloat().finiteOr(0f).coerceIn(-12f, 12f)
            }
            eqDbCache = raw to parsed
            return parsed.copyOf()
        }
        set(v) {
            // Canonical form: exactly five finite, in-range values,
            // whatever array the caller handed over.
            val arr = JSONArray()
            for (i in 0 until 5) {
                arr.put(v.getOrElse(i) { 0f }.finiteOr(0f).coerceIn(-12f, 12f).toDouble())
            }
            prefs.edit().putString("eq_db", arr.toString()).apply()
        }

    /** Manual bass base, -12..+12 dB (desktop parity). */
    var bassDb: Float
        get() = safeFloat("bass_db", 0f).finiteOr(0f).coerceIn(-12f, 12f)
        set(v) = prefs.edit().putFloat("bass_db", v.finiteOr(0f).coerceIn(-12f, 12f)).apply()

    /** Manual width base, 100% (natural) .. 200% (see FxMath). */
    var widthPercent: Float
        get() = safeFloat("width", 100f).finiteOr(100f).coerceIn(100f, 200f)
        set(v) = prefs.edit().putFloat("width", v.finiteOr(100f).coerceIn(100f, 200f)).apply()

    var reverbPercent: Float
        get() = safeFloat("reverb", 0f).finiteOr(0f).coerceIn(0f, 60f)
        set(v) = prefs.edit().putFloat("reverb", v.finiteOr(0f).coerceIn(0f, 60f)).apply()

    /**
     * Last known playing state for the home-screen widget, which
     * must render while the playback process is dead. Written by
     * PlaybackService on every state change (and cleared on stop /
     * service destroy); a process kill can leave it stale, in which
     * case the first widget tap starts the restored track and the
     * service immediately re-syncs the widget.
     */
    var widgetPlaying: Boolean
        get() = safeBoolean("widget_playing", false)
        set(v) = prefs.edit().putBoolean("widget_playing", v).apply()

    /**
     * Last known waiting-for-audio-focus state for the widget, for
     * the same reason as [widgetPlaying]: renders that do not go
     * through the live service (widget placed/resized, language
     * toggle before binding) must not clear the "waiting for audio"
     * line back to plain paused while the service is still waiting
     * — no further state change arrives until the focus grant.
     * Same staleness caveat and tap re-sync as [widgetPlaying].
     */
    var widgetWaiting: Boolean
        get() = safeBoolean("widget_waiting", false)
        set(v) = prefs.edit().putBoolean("widget_waiting", v).apply()

    var askedPermission: Boolean
        get() = safeBoolean("asked_permission", false)
        set(v) = prefs.edit().putBoolean("asked_permission", v).apply()

    /**
     * Notification permission is asked once, at first play. Asking
     * on every tap after a denial re-opened the system dialog over
     * the music the user just started.
     */
    var askedNotificationPermission: Boolean
        get() = safeBoolean("asked_notification_permission", false)
        set(v) = prefs.edit().putBoolean("asked_notification_permission", v).apply()

    var openPlaylistId: String?
        get() = safeString("open_playlist", null)?.takeIf { it.length <= 256 }
        set(v) = prefs.edit()
            .putString("open_playlist", v?.takeIf { it.length <= 256 }).apply()

    /**
     * One-time backfill marker: SAF-picked tracks saved by older
     * builds have no album tag, so album search could never match
     * them. They are re-probed once, then this flag stops the work
     * (a genuinely album-less file must not be re-opened every scan).
     */
    var pickedAlbumBackfilled: Boolean
        get() = safeBoolean("picked_album_backfilled", false)
        set(v) = prefs.edit().putBoolean("picked_album_backfilled", v).apply()

    /**
     * Last played track + position (desktop parity: reopening loads
     * the last track paused). One track only, never the whole queue,
     * so saving on every track change stays O(1) even with a
     * 10k-track queue. Survives process death; the queue itself is
     * rebuilt by the user's next tap.
     */

    /**
     * A usable persisted URI, or null: a content:// URI (the only
     * kind MediaStore and the SAF picker ever produce), bounded, and
     * free of control characters (a newline smuggled into a stored
     * URI would inject fake entries into M3U exports and break
     * rows). Real MediaStore/SAF URIs are percent-encoded and far
     * shorter than the cap. The scheme check (pass 17) keeps the
     * offline guarantee structural: a corrupt or hand-edited prefs
     * value can never make the player/metadata retriever open an
     * http(s):// stream or a raw file:// path — persisted tracks
     * are local content-provider rows only.
     */
    private fun cleanUri(raw: String?): String? {
        val uri = raw?.trim() ?: return null
        if (uri.length !in 11..8192 ||
            !uri.startsWith("content://", ignoreCase = true) ||
            uri.any {
                it.isISOControl() || it.isWhitespace() ||
                    LibraryLogic.isBidiControl(it)
            }
        ) {
            return null
        }
        // Pass 20: a usable content URI names a provider. An empty
        // authority ("content:///x", "content://?x") or userinfo
        // ("content://a@b/x") is corruption, not a track; a literal
        // space likewise (real URIs are percent-encoded, and an
        // unencoded stored URI could never match the library row).
        // The scheme is canonicalised to lowercase so a hand-edited
        // "CONTENT://media/1" dedupes/matches like the real row.
        val rest = uri.substring("content://".length)
        val authority = rest.takeWhile { it != '/' && it != '?' && it != '#' }
        if (authority.isEmpty() || '@' in authority) return null
        return "content://$rest"
    }

    /**
     * Pass 21: a persisted date-added gets the same future clamp
     * as a MediaStore row. Picked tracks stamp "now" at pick time;
     * picked while the device clock was set ahead and then
     * corrected, the far-future stamp pinned the track atop
     * "Recently added" until real time caught up — the scan clamp
     * never saw it because picked tracks bypass the scan.
     */
    private fun cleanDateAdded(rawSec: Long): Long =
        LifecycleLogic.clampDateAddedSec(
            rawSec, System.currentTimeMillis() / 1000,
        )

    /** One track from JSON, or null when it has no usable URI. */
    private fun trackFromJson(o: JSONObject): Track? {
        val uri = cleanUri(o.optString("uri")) ?: return null
        return Track(
            uri = uri,
            title = LibraryLogic.cleanLabel(o.optString("title")).ifEmpty { "Unknown" },
            artist = LibraryLogic.cleanLabel(o.optString("artist")),
            album = LibraryLogic.cleanLabel(o.optString("album")),
            durationMs = o.optLong("duration").coerceIn(0, MAX_DURATION_MS),
            sizeBytes = o.optLong("size").coerceAtLeast(0),
            dateAdded = cleanDateAdded(o.optLong("added")),
            albumArtist = LibraryLogic.cleanLabel(o.optString("album_artist")),
            genre = LibraryLogic.cleanLabel(o.optString("genre")),
        )
    }

    fun lastTrack(): Track? {
        val raw = safeString("last_track", null) ?: return null
        if (jsonTooDeep(raw)) return null
        return try { trackFromJson(JSONObject(raw)) } catch (_: Exception) { null }
    }

    val lastPositionMs: Int
        // Bounded like every seek (TransitionLogic.seekTargetMs):
        // a corrupt/absurd stored position must not make the
        // restored track seek past its end and instantly skip.
        get() = safeInt("last_position_ms", 0)
            .coerceIn(0, TransitionLogic.MAX_SEEK_MS)

    fun saveLastTrack(track: Track, positionMs: Int) {
        val o = JSONObject()
            .put("uri", cleanUri(track.uri) ?: "")
            .put("title", LibraryLogic.cleanLabel(track.title).ifEmpty { "Unknown" })
            .put("artist", LibraryLogic.cleanLabel(track.artist))
            .put("album", LibraryLogic.cleanLabel(track.album))
            .put("album_artist", LibraryLogic.cleanLabel(track.albumArtist))
            .put("genre", LibraryLogic.cleanLabel(track.genre))
            .put("duration", track.durationMs.coerceIn(0, MAX_DURATION_MS))
            .put("size", track.sizeBytes.coerceAtLeast(0))
            .put("added", cleanDateAdded(track.dateAdded))
        prefs.edit()
            .putString("last_track", o.toString())
            .putInt("last_position_ms", positionMs.coerceIn(0, TransitionLogic.MAX_SEEK_MS))
            .apply()
    }

    fun saveLastPosition(positionMs: Int) =
        prefs.edit().putInt(
            "last_position_ms",
            positionMs.coerceIn(0, TransitionLogic.MAX_SEEK_MS),
        ).apply()

    fun favorites(): MutableSet<String> =
        try {
            val out = mutableSetOf<String>()
            for (raw in prefs.getStringSet("favorites", emptySet()) ?: emptySet()) {
                if (out.size >= MAX_FAVORITES) break
                cleanUri(raw)?.let { out.add(it) }
            }
            out
        } catch (_: Exception) {
            mutableSetOf()
        }

    fun saveFavorites(favs: Set<String>) {
        // Copy: SharedPreferences may retain the passed set, so
        // later mutation of the live favorites set must not leak in.
        // Only usable URIs are persisted (same rule as on read).
        val out = HashSet<String>()
        for (raw in favs) {
            if (out.size >= MAX_FAVORITES) break
            cleanUri(raw)?.let { out.add(it) }
        }
        prefs.edit().putStringSet("favorites", out).apply()
    }

    /** SAF-picked tracks persisted by URI (permission taken persistably). */
    fun pickedTracks(): MutableList<Track> {
        val arr = parseJsonArray(safeString("picked_tracks", null))
            ?: return mutableListOf()
        // Salvage per entry: one corrupt record must not discard the
        // whole picked library; duplicate URIs collapse to one row.
        val seen = HashSet<String>()
        val out = mutableListOf<Track>()
        for (i in 0 until arr.length()) {
            if (out.size >= MAX_PICKED_TRACKS) break
            val o = arr.optJSONObject(i) ?: continue
            val track = trackFromJson(o) ?: continue
            if (seen.add(track.uri)) out.add(track)
        }
        return out
    }

    fun savePickedTracks(tracks: List<Track>) {
        // Canonical on write, same rules as on read: usable URIs
        // only, de-duplicated, labels cleaned/capped.
        val arr = JSONArray()
        val seen = HashSet<String>()
        for (t in tracks) {
            if (arr.length() >= MAX_PICKED_TRACKS) break
            val uri = cleanUri(t.uri) ?: continue
            if (!seen.add(uri)) continue
            arr.put(
                JSONObject()
                    .put("uri", uri)
                    .put("title", LibraryLogic.cleanLabel(t.title).ifEmpty { "Unknown" })
                    .put("artist", LibraryLogic.cleanLabel(t.artist))
                    .put("album", LibraryLogic.cleanLabel(t.album))
                    .put("album_artist", LibraryLogic.cleanLabel(t.albumArtist))
                    .put("genre", LibraryLogic.cleanLabel(t.genre))
                    .put("duration", t.durationMs.coerceIn(0, MAX_DURATION_MS))
                    .put("size", t.sizeBytes.coerceAtLeast(0))
                    .put("added", cleanDateAdded(t.dateAdded)),
            )
        }
        prefs.edit().putString("picked_tracks", arr.toString()).apply()
    }

    fun playlists(): MutableList<Playlist> {
        val arr = parseJsonArray(safeString("playlists", null))
            ?: return mutableListOf()
        // Salvage per entry (desktop parity): one corrupt playlist
        // must not discard the rest; ids are made unique (a duplicate
        // id would make open/delete/rename act on several at once),
        // names cleaned/capped, track URIs de-duplicated.
        val seenIds = HashSet<String>()
        val out = mutableListOf<Playlist>()
        for (i in 0 until arr.length()) {
            if (out.size >= MAX_PLAYLISTS) break
            val o = arr.optJSONObject(i) ?: continue
            var id = LibraryLogic.truncateChars(o.optString("id").trim(), 128)
            if (id.isEmpty()) id = UUID.randomUUID().toString()
            if (!seenIds.add(id)) {
                var suffix = 2
                while (!seenIds.add("$id-$suffix")) suffix++
                id = "$id-$suffix"
            }
            val uris = o.optJSONArray("tracks") ?: JSONArray()
            val seenUris = HashSet<String>()
            val trackUris = mutableListOf<String>()
            for (j in 0 until uris.length()) {
                if (trackUris.size >= MAX_TRACKS_PER_PLAYLIST) break
                val uri = cleanUri(uris.optString(j)) ?: continue
                if (seenUris.add(uri)) trackUris.add(uri)
            }
            out.add(
                Playlist(
                    id = id,
                    name = LibraryLogic.cleanLabel(o.optString("name"), 80)
                        .ifEmpty { "Playlist" },
                    trackUris = trackUris,
                ),
            )
        }
        return out
    }

    fun savePlaylists(playlists: List<Playlist>) {
        // Canonical on write, same rules as on read, so what is
        // persisted is exactly what a restart will load.
        val arr = JSONArray()
        val seenIds = HashSet<String>()
        for (p in playlists) {
            if (arr.length() >= MAX_PLAYLISTS) break
            // Ids are made unique on write too, exactly as on read:
            // persisting duplicates would let the next load rename
            // playlists the UI still references by the old id.
            var id = LibraryLogic.truncateChars(p.id.trim(), 128)
            if (id.isEmpty()) id = UUID.randomUUID().toString()
            if (!seenIds.add(id)) {
                var suffix = 2
                while (!seenIds.add("$id-$suffix")) suffix++
                id = "$id-$suffix"
            }
            val uris = JSONArray()
            val seen = HashSet<String>()
            for (raw in p.trackUris) {
                if (uris.length() >= MAX_TRACKS_PER_PLAYLIST) break
                val uri = cleanUri(raw)
                if (uri != null && seen.add(uri)) uris.put(uri)
            }
            arr.put(
                JSONObject()
                    .put("id", id)
                    .put(
                        "name",
                        LibraryLogic.cleanLabel(p.name, 80).ifEmpty { "Playlist" },
                    )
                    .put("tracks", uris),
            )
        }
        prefs.edit().putString("playlists", arr.toString()).apply()
    }
}

/** EN/FA strings (desktop parity; FA renders RTL). */
class Strings(val fa: Boolean) {
    private fun s(en: String, faText: String) = if (fa) faText else en

    val offlinePlayer = s("OFFLINE PLAYER", "پخش‌کننده آفلاین")
    val musicStays = s("Your music stays on this device", "موسیقی شما روی همین دستگاه می‌ماند")
    val addMusic = s("Add music", "افزودن موسیقی")
    val library = s("Music library", "کتابخانه موسیقی")
    val searchHint = s("Search songs, artists, albums", "جستجوی آهنگ، خواننده، آلبوم")
    val all = s("All", "همه")
    val favorites = s("Favorites", "علاقه‌مندی‌ها")
    val playlists = s("Playlists", "لیست‌های پخش")
    val sort = s("Sort", "مرتب‌سازی")
    val sortTitle = s("Title", "عنوان")
    val sortArtist = s("Artist", "خواننده")
    val sortSize = s("Size", "حجم")
    val sortRecent = s("Recently added", "تازه‌ترین")
    val songsOnDevice = s("songs on this device", "آهنگ روی این دستگاه")
    val scanning = s("Scanning your music…", "در حال اسکن موسیقی…")
    val emptyLibrary = s(
        "Your soundtrack starts here.\nChoose audio files — they are read locally and never uploaded.",
        "موسیقی شما از اینجا شروع می‌شود.\nفایل‌های صوتی را انتخاب کنید — محلی خوانده می‌شوند و هرگز بارگذاری نمی‌شوند.",
    )
    val noMatches = s("No songs match your search.", "آهنگی با جستجوی شما پیدا نشد.")
    val noPlaylistMatches = s("No playlists match your search.", "لیست پخشی با جستجوی شما پیدا نشد.")
    val noFavorites = s("No favorites yet. Tap the heart on a song.", "هنوز علاقه‌مندی‌ای نیست. روی قلب یک آهنگ بزنید.")
    val permissionTitle = s("Allow access to your music?", "اجازه دسترسی به موسیقی می‌دهید؟")
    val permissionBody = s(
        "Samava reads music stored on this device so it can play it offline. Nothing is uploaded.",
        "ساماوا موسیقی ذخیره‌شده روی این دستگاه را می‌خواند تا آفلاین پخش کند. چیزی بارگذاری نمی‌شود.",
    )
    val allow = s("Allow", "اجازه می‌دهم")
    val browseFiles = s("Browse files", "انتخاب فایل")
    val openSettings = s("Open settings", "باز کردن تنظیمات")
    val nowPlaying = s("Now playing", "در حال پخش")
    val albumArt = s("Album art", "تصویر آلبوم")
    val albumArtMissing = s("No album art", "بدون تصویر آلبوم")
    val pickSong = s("Pick a song to play", "یک آهنگ برای پخش انتخاب کن")
    val soundStudio = s("Sound studio", "استودیوی صدا")
    val autoEq = s("Auto EQ", "اکولایزر خودکار")
    val autoEqHint = s("Adapts to the playing sound", "با صدای در حال پخش سازگار می‌شود")
    val spatial = s("Spatial Sound · Automatic", "صدای فضایی · خودکار")
    val spatialHint = s("Active with Auto EQ", "همراه اکولایزر خودکار فعال است")
    val spatialNeedsAuto = s("Turn on Auto EQ to use Spatial Sound", "برای صدای فضایی، اکولایزر خودکار را روشن کن")
    val gentle = s("Gentle", "ملایم")
    val balanced = s("Balanced", "متعادل")
    val strong = s("Strong", "قوی")
    val bass = s("Bass", "بیس")
    val width = s("Width", "پهنای صدا")
    val reverb = s("Reverb", "طنین")
    val resetFx = s("Reset FX", "بازنشانی افکت‌ها")
    val fxUnavailable = s(
        "Sound effects are unavailable for this track/session on this device.",
        "افکت‌های صدا برای این آهنگ/دستگاه در دسترس نیست.",
    )
    val newPlaylist = s("New playlist", "لیست پخش جدید")
    val playlistName = s("Playlist name", "نام لیست پخش")
    val create = s("Create", "ساختن")
    val rename = s("Rename", "تغییر نام")
    val delete = s("Delete", "حذف")
    val cancel = s("Cancel", "لغو")
    val save = s("Save", "ذخیره")
    val play = s("Play", "پخش")
    val pause = s("Pause", "مکث")
    val previous = s("Previous", "قبلی")
    val next = s("Next", "بعدی")
    val shufflePlay = s("Shuffle", "پخش تصادفی")
    val repeat = s("Repeat", "تکرار")
    val addRemoveSongs = s("Add / remove songs", "افزودن / حذف آهنگ‌ها")
    val exportM3u = s("Export M3U", "خروجی M3U")
    val importM3u = s("Import M3U", "وارد کردن M3U")
    val importedPlaylist = s("Imported playlist", "لیست پخش واردشده")
    val playlistDefault = s("Playlist", "لیست پخش")
    val songs = s("songs", "آهنگ")
    val noPlaylists = s("No playlists yet — create one.", "هنوز لیست پخشی نیست — یکی بساز.")
    val playlistEmpty = s("This playlist is empty. Add music to it.", "این لیست پخش خالی است. به آن موسیقی اضافه کن.")
    // Playlist/favorites whose tracks are all currently unavailable
    // (permission revoked, file missing) are not "empty": saying so
    // told the user their songs were gone when they are only
    // unreachable right now (desktop distinguishes this too).
    val tracksUnavailable = s(
        "These songs couldn't be found on this device.",
        "این آهنگ‌ها روی این دستگاه پیدا نشدند.",
    )
    val back = s("Back", "بازگشت")
    val deleteConfirm = s("Delete this playlist?", "این لیست پخش حذف شود؟")
    val addToPlaylist = s("Add to playlist", "افزودن به لیست پخش")
    val removeFromPlaylist = s("Remove from playlist", "حذف از لیست پخش")
    val githubTip = s("GitHub — SAMYARBAHRAMI", "گیت‌هاب — SAMYARBAHRAMI")
    val ownerCredit = s("Samava by SAMYARBAHRAMI", "ساماوا ساخته SAMYARBAHRAMI")
    val donate = s("Donate", "حمایت مالی")
    val donateTip = s("Support Samava — open the donate page", "از ساماوا حمایت کن — صفحه دونیت را باز کن")
    val unplayable = s("This file could not be played.", "این فایل پخش نشد.")
    val couldNotPlay = s("Could not play", "پخش نشد")
    val equalizer = s("Equalizer", "اکولایزر")
    val effects = s("Effects", "افکت‌ها")
    val fxActive = s("Active effects", "افکت‌های فعال")
    val fxAppliesWhenPlaying = s(
        "Effects apply as soon as a song plays.",
        "افکت‌ها به‌محض پخش آهنگ اعمال می‌شوند.",
    )
    val preparing = s("Preparing…", "در حال آماده‌سازی…")
    val focusUnavailable = s(
        "Audio is busy with another app or a call. Try again in a moment.",
        "صدا درگیر برنامه دیگری یا تماس است. کمی بعد دوباره تلاش کن.",
    )
    val focusDelayed = s(
        "Audio is busy — Samava will start when it is free.",
        "صدا درگیر است — ساماوا وقتی آزاد شود شروع می‌کند.",
    )
    // Persistent now-playing/notification/widget state while a
    // delayed-focus request (or a call interruption) waits for the
    // AUDIOFOCUS_GAIN grant; the toast above is only momentary.
    val waitingForAudio = s(
        "Waiting for audio — will start when it is free",
        "منتظر آزاد شدن صدا — وقتی آزاد شود شروع می‌شود",
    )
    val close = s("Close", "بستن")
    val on = s("On", "روشن")
    val off = s("Off", "خاموش")
    val effectiveNow = s("Effective now", "مقدار مؤثر فعلی")
    val autoFxHint = s(
        "Manual sliders are your base. Auto EQ adds bass, width and reverb for each song and adapts compression to the sound.",
        "اسلایدرهای دستی پایه شما هستند. اکولایزر خودکار برای هر آهنگ بیس، پهنا و طنین اضافه می‌کند و فشرده‌سازی را با صدا سازگار می‌کند.",
    )
    val widthHint = s(
        "100% is natural width; higher widens the stereo image.",
        "100٪ پهنای طبیعی است؛ بالاتر تصویر استریو را پهن‌تر می‌کند.",
    )
    val queue = s("Queue", "صف پخش")
    val upNext = s("Up next", "بعدی‌ها")
    val queueEmpty = s("Nothing is queued yet. Pick a song to play.", "هنوز چیزی در صف نیست. یک آهنگ برای پخش انتخاب کن.")
    val moveUp = s("Move up", "انتقال به بالا")
    val moveDown = s("Move down", "انتقال به پایین")
    val reorderHint = s(
        "Clear the search and use Title sort to reorder.",
        "برای جابه‌جایی، جستجو را پاک کن و مرتب‌سازی را روی عنوان بگذار.",
    )
    // Screen-reader-only labels (TalkBack): the seek bar, favorite
    // toggle state, playlist-actions affordance and selected tab /
    // strength choice have no visible text of their own.
    val seek = s("Seek", "موقعیت پخش")
    val addFavorite = s("Add to favorites", "افزودن به علاقه‌مندی‌ها")
    val removeFavorite = s("Remove from favorites", "حذف از علاقه‌مندی‌ها")
    val playlistActions = s("Playlist actions", "گزینه‌های لیست پخش")
    val selectedState = s("Selected", "انتخاب‌شده")
    val privateNote = s(
        "Private by design · No accounts · No uploads",
        "خصوصی از طراحی · بدون حساب · بدون بارگذاری",
    )
    // Canonical stored title for a track with no readable title is
    // the English "Unknown" (Models/LibraryLogic persistence); it is
    // localized only at display time so toggling EN/FA re-labels it
    // instead of freezing whichever language scanned it first.
    val unknownTrack = s("Unknown", "آهنگ ناشناخته")
    // Notification channel name/description, shown in system
    // Settings; EN wording unchanged from the original channel.
    val channelName = s("Music playback", "پخش موسیقی")
    val channelDescription = s(
        "Samava playback controls", "کنترل‌های پخش ساماوا",
    )
    // Verbal form of the Sound Studio ✗ stage mark for TalkBack.
    val unavailable = s("Unavailable", "در دسترس نیست")

    /** Display title: localize only the canonical unknown marker. */
    fun displayTitle(title: String): String =
        if (title == "Unknown") unknownTrack else title
}

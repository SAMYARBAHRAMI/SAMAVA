package io.github.samyarbahrami.samava

import java.util.Locale

/**
 * Pure library / playlist / M3U logic with no Android dependencies,
 * extracted from MainActivity so it can be unit-tested on the JVM
 * (see app/src/test and android/run-unit-tests.sh). MainActivity owns
 * the views and intents; every decision that can be made from plain
 * values lives here, so the tested code is the shipped code.
 */
object LibraryLogic {

    // ---------------------------------------------------------- text

    /**
     * Truncate to at most [max] UTF-16 chars without splitting a
     * surrogate pair: a lone high surrogate at the cap renders as a
     * replacement box and can be mangled by JSON/M3U round-trips.
     */
    fun truncateChars(value: String, max: Int): String {
        if (max <= 0) return ""
        if (value.length <= max) return value
        var end = max
        // Loop, not if: consecutive lone high surrogates in corrupt
        // tag text would otherwise still dangle at the cap.
        while (end > 0 && value[end - 1].isHighSurrogate()) end--
        return value.substring(0, end)
    }

    /**
     * True when nothing visible remains: whitespace (including the
     * no-break spaces Java's isWhitespace excludes) and zero-width
     * joiners alone must not count as a name/title — a playlist
     * called "\u200C" would be an unidentifiable blank row.
     */
    /**
     * Bidi embedding/override/isolate controls (pass 22). Unlike
     * the benign LRM/RLM marks Persian titles legitimately use,
     * these reorder the *display* of surrounding text: a tag or
     * playlist name carrying U+202E renders its tail reversed
     * (the classic "song\u202E3pm" extension spoof in an exported
     * file name, a reversed artist in a row). They name nothing,
     * so labels drop them, search ignores them, and a persisted
     * URI containing one is corruption.
     */
    fun isBidiControl(c: Char): Boolean =
        c in '\u202A'..'\u202E' || c in '\u2066'..'\u2069'

    /**
     * Supplementary invisible code points (pass 24 blank check,
     * pass 29 edges/search): variation-selector supplement and
     * tag characters. They arrive as surrogate pairs, so every
     * Char-wise edge/search check missed them — a title carrying
     * one kept it at its label edge (eating the cap, making a
     * visually identical duplicate name) and a plain query typed
     * without it did not match the title that carried it.
     */
    fun isInvisibleSupplementary(cp: Int): Boolean =
        cp in 0xE0100..0xE01EF || cp == 0xE0001 || cp in 0xE0020..0xE007F

    fun isEffectivelyBlank(value: String): Boolean {
        var i = 0
        while (i < value.length) {
            val c = value[i]
            // Supplementary invisible code points (pass 24,
            // desktop parity): variation selectors supplement and
            // tag characters arrive as surrogate pairs, so a
            // Char-wise check saw two "visible" halves and a
            // name of only those rendered as a blank row instead
            // of the default/Unknown fallback.
            if (c.isHighSurrogate() && i + 1 < value.length &&
                value[i + 1].isLowSurrogate()
            ) {
                val cp = Character.toCodePoint(c, value[i + 1])
                if (isInvisibleSupplementary(cp)) {
                    i += 2
                    continue
                }
                return false
            }
            if (!isBlankChar(c)) return false
            i++
        }
        return true
    }

    /** One invisible/space char that names nothing on its own. */
    private fun isBlankChar(c: Char): Boolean =
        c.isWhitespace() || c == '\u00A0' || c == '\u2007' ||
            c == '\u202F' || c == '\u200C' || c == '\u200D' || c == '\uFEFF' ||
            // Pass 21: the same invisible format chars TextNorm
            // strips for search (ZWSP / word joiner / soft hyphen)
            // also name nothing on their own — a playlist or title
            // of only those rendered as an unidentifiable blank row
            // instead of the default/Unknown fallback.
            c == '\u200B' || c == '\u2060' || c == '\u00AD' ||
            // Pass 24 (desktop parity): combining grapheme
            // joiner, Arabic letter mark, Mongolian vowel
            // separator, variation selectors and Hangul fillers
            // are likewise invisible alone.
            c == '\u034F' || c == '\u061C' || c == '\u180E' ||
            c in '\uFE00'..'\uFE0F' ||
            c == '\u115F' || c == '\u1160' ||
            c == '\u3164' || c == '\uFFA0' ||
            isBidiControl(c)

    /** Invisible/space chars trimmed from label edges (never inside). */
    private fun isLabelEdge(c: Char): Boolean =
        c.isISOControl() || isBlankChar(c)

    /**
     * Cap a persisted/displayed label; control chars become spaces
     * (a tag newline must not break list rows), effectively-blank
     * labels collapse to "" so callers can substitute a fallback.
     */
    fun cleanLabel(value: String, max: Int = 300): String {
        if (max <= 0) return ""
        // Cap while scanning, never materialise the whole value:
        // value.map{}.joinToString("") built a boxed-char list of
        // the entire string before truncating, so a corrupt tag /
        // prefs label of megabytes allocated many times its size on
        // the scan/startup path just to keep [max] chars. Leading
        // whitespace/control chars (which the old map+trim removed)
        // are skipped first so the cap counts the same characters.
        val out = StringBuilder(minOf(max, value.length))
        var i = 0
        while (i < value.length) {
            val c = value[i++]
            // Pass 29: a supplementary invisible pair at the
            // leading edge is trimmed like its BMP kin; interior
            // pairs stay (tag sequences are part of flag emoji).
            if (out.isEmpty() && c.isHighSurrogate() &&
                i < value.length && value[i].isLowSurrogate() &&
                isInvisibleSupplementary(Character.toCodePoint(c, value[i]))
            ) {
                i++
                continue
            }
            // Pass 21: edge trim covers NBSP / zero-width chars too,
            // not only Java whitespace — "\u00A0Song\u200B" kept its
            // invisible edges (and they ate the cap). Interior
            // occurrences (Persian ZWNJ) are untouched.
            if (out.isEmpty() && isLabelEdge(c)) continue
            // Pass 22: bidi overrides/isolates are dropped wherever
            // they sit (see isBidiControl), never rendered.
            if (isBidiControl(c)) continue
            // Pass 23: U+2028/U+2029 are line/paragraph
            // separators, not ISO controls: kept verbatim they
            // broke single-line rows and M3U lines like a newline.
            out.append(
                if (c.isISOControl() || c == '\u2028' || c == '\u2029') ' ' else c,
            )
            // One past the cap: truncateChars needs the extra char
            // to see (and drop whole) a surrogate pair straddling it.
            if (out.length > max) break
        }
        var capped = truncateChars(out.toString(), max)
        // Trailing edge, pass 29: BMP invisible chars and
        // supplementary invisible pairs can interleave
        // ("Song<VS-supplement><FE0F>"), so strip both until
        // neither remains; trimEnd alone saw only the BMP half.
        while (true) {
            val trimmed = capped.trimEnd { isLabelEdge(it) }
            capped = if (trimmed.length >= 2 &&
                trimmed[trimmed.length - 2].isHighSurrogate() &&
                trimmed[trimmed.length - 1].isLowSurrogate() &&
                isInvisibleSupplementary(
                    Character.toCodePoint(
                        trimmed[trimmed.length - 2],
                        trimmed[trimmed.length - 1],
                    ),
                )
            ) {
                trimmed.substring(0, trimmed.length - 2)
            } else {
                trimmed
            }
            if (capped == trimmed) break
        }
        return if (isEffectivelyBlank(capped)) "" else capped
    }

    /**
     * Playlist-name rules, desktop parity: trimmed, single-line
     * (a pasted newline must not break rows or M3U export names),
     * capped at 80 chars, blank when nothing visible remains.
     */
    fun cleanPlaylistName(raw: String): String = cleanLabel(raw, 80)

    /**
     * Auto-generated name for a playlist created with a blank name:
     * "[base] N" starting past the current count (desktop parity),
     * skipping numbers already taken. Count+1 alone collided after
     * a deletion (create "Playlist 2", delete "Playlist 1", create
     * blank -> a second indistinguishable "Playlist 2" in the
     * add-to-playlist list). Comparison is case-insensitive, as
     * the names are told apart by eye, not by identity.
     */
    fun defaultPlaylistName(existingNames: List<String>, base: String): String {
        val taken = existingNames.mapTo(HashSet()) { it.trim().lowercase(Locale.ROOT) }
        var n = existingNames.size + 1
        while ("$base $n".lowercase(Locale.ROOT) in taken) n++
        return "$base $n"
    }

    // -------------------------------------------------- search / sort

    /**
     * Precomputed normalized search/sort keys for one track, rebuilt
     * only when the library changes. Searching/sorting used to
     * lowercase title+artist+album for every track on every refresh
     * (30k string allocations per keystroke at 10k tracks, on the
     * main thread); now a refresh is a substring scan over cached
     * haystacks. Normalization matches desktop (accents and
     * Arabic/Persian variants fold together).
     */
    class TrackKeys(val haystack: String, val title: String, val artist: String)

    private fun keysOf(track: Track): TrackKeys = TrackKeys(
        // Album artist + genre are search-only haystack words (a
        // compilation is found by its album artist, "jazz" finds
        // the genre); they never affect display or sort order.
        TextNorm.compact(
            "${track.title} ${track.artist} ${track.album} " +
                "${track.albumArtist} ${track.genre}",
        ),
        TextNorm.normalize(track.title),
        TextNorm.normalize(track.artist),
    )

    fun keysFor(track: Track, cache: Map<String, TrackKeys>): TrackKeys =
        cache[track.uri] ?: keysOf(track)

    fun buildKeys(tracks: List<Track>): Map<String, TrackKeys> {
        // Sized up front: associate{} rehashes repeatedly while a
        // 50k-track library is keyed on the scan thread.
        val out = HashMap<String, TrackKeys>((tracks.size * 4 / 3).coerceAtLeast(16))
        for (t in tracks) out[t.uri] = keysOf(t)
        return out
    }

    /**
     * [buildKeys] reusing the previous scan's keys for tracks whose
     * metadata is unchanged (pass 15). A MediaStore-change rescan
     * re-normalized title+artist+album+albumArtist+genre for the
     * whole library even when one file had changed; Track is a data
     * class, so equality is exactly "every field the keys derive
     * from (and more) is the same". Changed/new tracks are keyed
     * fresh, vanished tracks drop out with the new map.
     */
    fun buildKeys(
        tracks: List<Track>,
        previousByUri: Map<String, Track>,
        previousKeys: Map<String, TrackKeys>,
    ): Map<String, TrackKeys> {
        if (previousKeys.isEmpty()) return buildKeys(tracks)
        val out = HashMap<String, TrackKeys>((tracks.size * 4 / 3).coerceAtLeast(16))
        for (t in tracks) {
            val reused = if (previousByUri[t.uri] == t) previousKeys[t.uri] else null
            out[t.uri] = reused ?: keysOf(t)
        }
        return out
    }

    /**
     * Keys for a subset of an already-keyed library (the picked-only
     * fallback library inside a full scan), reusing [cache] entries
     * instead of re-normalizing every picked track on every scan;
     * only tracks the full merge dropped as duplicates — absent
     * from [cache] — are keyed fresh.
     */
    fun keysSubset(
        tracks: List<Track>,
        cache: Map<String, TrackKeys>,
    ): Map<String, TrackKeys> {
        val out = HashMap<String, TrackKeys>((tracks.size * 4 / 3).coerceAtLeast(16))
        for (t in tracks) out[t.uri] = cache[t.uri] ?: keysOf(t)
        return out
    }

    /**
     * Filter [base] by the normalized, whitespace-insensitive
     * [query] over the cached title+artist+album haystack, then sort
     * by [sortMode] (title | artist | size | recent) over the same
     * cached keys. When [preserveOrderWhenUnfiltered] is set (an
     * open playlist under the default title sort) the playlist's own
     * order is kept while no search is active — a whitespace-only
     * query is not a search and must not reorder it either.
     */
    /**
     * Query tokens for token-AND matching: each whitespace-separated
     * word must appear somewhere in the haystack, in any order, so
     * "aria blue" and "blue aria" both find Aria's "Blue Sky" (the
     * old whole-query substring only matched title-then-artist
     * order). A joined query ("bluesky", "میخواهم") stays one token
     * and still matches the compact haystack. Tokens are computed
     * once per refresh, never per track.
     */
    fun queryTokens(query: String): List<String> {
        // Bounded: a pasted megabyte / hundred-word query must not
        // turn every keystroke over a large library into a
        // tokens x tracks substring storm on the main thread.
        // Labels are capped at 300 chars, so 1024 query chars and
        // 16 distinct tokens cover every realistic search.
        val normalized = TextNorm.normalize(truncateChars(query, 1024))
        val tokens = normalized
            .split(Regex("[\\s\\u00A0\\u2007\\u202F]+"))
            .map { TextNorm.compact(it) }
            .filter { it.isNotEmpty() }
            .distinct()
            // Longest (most selective) token first, so a
            // non-matching track fails on the first contains().
            .sortedByDescending { it.length }
            .take(16)
        if (tokens.isNotEmpty()) return tokens
        // A visible query that compacts to nothing ("!!!", "؟؟؟")
        // is a search that matches nothing, not an empty search
        // that matches the whole library. A truly invisible query
        // (whitespace / ZWNJ / combining marks only, which
        // normalize away) stays tokenless = unfiltered.
        val visible = normalized.any {
            !it.isWhitespace() && it != '\u00A0' && it != '\u2007' && it != '\u202F'
        }
        return if (visible) listOf("\u0000") else emptyList()
    }

    /** True when every query token appears in the compact haystack. */
    fun matchesTokens(haystack: String, tokens: List<String>): Boolean =
        // Length guard first: a token longer than the haystack can
        // never match, and contains() would scan for it in vain.
        tokens.all { it.length <= haystack.length && haystack.contains(it) }

    /**
     * Natural title/artist order: embedded digit runs compare by
     * value, so "Track 2" precedes "Track 10" (and, digits having
     * been folded to ASCII by normalize, "آهنگ ۲" precedes
     * "آهنگ ۱۰"). Plain lexicographic order interleaved 1, 10, 11,
     * 2 in every numbered album. Non-digit text compares exactly
     * as before; equal values with different zero padding fall
     * back to plain comparison so the order stays total.
     */
    fun compareNatural(a: String, b: String): Int {
        var i = 0
        var j = 0
        while (i < a.length && j < b.length) {
            val ca = a[i]
            val cb = b[j]
            if (ca in '0'..'9' && cb in '0'..'9') {
                var endA = i
                while (endA < a.length && a[endA] in '0'..'9') endA++
                var endB = j
                while (endB < b.length && b[endB] in '0'..'9') endB++
                val runA = a.substring(i, endA).trimStart('0')
                val runB = b.substring(j, endB).trimStart('0')
                if (runA.length != runB.length) return runA.length - runB.length
                val byValue = runA.compareTo(runB)
                if (byValue != 0) return byValue
                i = endA
                j = endB
            } else {
                if (ca != cb) return ca.compareTo(cb)
                i++
                j++
            }
        }
        val byLength = (a.length - i) - (b.length - j)
        return if (byLength != 0) byLength else a.compareTo(b)
    }

    fun filterAndSort(
        base: List<Track>,
        query: String,
        sortMode: String,
        preserveOrderWhenUnfiltered: Boolean,
        keys: (Track) -> TrackKeys,
    ): List<Track> {
        val tokens = queryTokens(query)
        val filtered = if (tokens.isEmpty()) base
            else base.filter { matchesTokens(keys(it).haystack, tokens) }
        // Every sort ends in a title/URI tie-break so equal rows
        // (same size, same added-second, same title) have one stable
        // order across rescans instead of shuffling under the finger.
        // Title/artist keys compare naturally (Track 2 < Track 10).
        // Keys are looked up once per track, not once per key field.
        val natural = Comparator<String> { a, b -> compareNatural(a, b) }
        return when (sortMode) {
            "artist" -> filtered
                .map { val k = keys(it); Triple(k.artist, k.title, it) }
                .sortedWith(
                    compareBy<Triple<String, String, Track>, String>(natural) { it.first }
                        .thenBy(natural) { it.second }.thenBy { it.third.uri },
                )
                .map { it.third }
            "size" -> filtered
                .map { Triple(it.sizeBytes, keys(it).title, it) }
                .sortedWith(
                    compareByDescending<Triple<Long, String, Track>> { it.first }
                        .thenBy(natural) { it.second }.thenBy { it.third.uri },
                )
                .map { it.third }
            "recent" -> filtered
                .map { Triple(it.dateAdded, keys(it).title, it) }
                .sortedWith(
                    compareByDescending<Triple<Long, String, Track>> { it.first }
                        .thenBy(natural) { it.second }.thenBy { it.third.uri },
                )
                .map { it.third }
            else -> if (preserveOrderWhenUnfiltered && tokens.isEmpty()) filtered
                    else filtered
                        .map { val k = keys(it); Triple(k.title, k.artist, it) }
                        .sortedWith(
                            compareBy<Triple<String, String, Track>, String>(natural) { it.first }
                                .thenBy(natural) { it.second }.thenBy { it.third.uri },
                        )
                        .map { it.third }
        }
    }

    /**
     * Playlists filtered by name with the same normalized matching
     * as track search. [cache] memoizes name -> compact key per
     * playlist id and is invalidated by the stored name changing.
     */
    fun filterPlaylistsByName(
        playlists: List<Playlist>,
        query: String,
        cache: MutableMap<String, Pair<String, String>>,
    ): List<Playlist> {
        val tokens = queryTokens(query)
        if (tokens.isEmpty()) return playlists
        return playlists.filter { p ->
            val cached = cache[p.id]
            val key = if (cached?.first == p.name) cached.second
                else TextNorm.compact(p.name).also { cache[p.id] = p.name to it }
            matchesTokens(key, tokens)
        }
    }

    /**
     * A MediaStore label with the scanner's "<unknown>" placeholder
     * (any casing) treated as absent, cleaned like every label.
     */
    fun mediaLabel(raw: String?): String =
        cleanLabel(raw ?: "").let { if (it.equals("<unknown>", ignoreCase = true)) "" else it }

    /**
     * Display title for a scanned row: the title tag, else the
     * file-name stem (DISPLAY_NAME), else the canonical "Unknown".
     * Untagged rows whose TITLE is blank/"<unknown>" used to show
     * that placeholder literally and were unsearchable by the file
     * name the user actually knows.
     */
    fun mediaTitle(rawTitle: String?, displayName: String?): String {
        mediaLabel(rawTitle).takeIf { it.isNotEmpty() }?.let { return it }
        // Pass 20: SAF lastPathSegment can carry the whole document
        // path ("primary:Music/song.mp3", backslashes from some
        // providers); only the file name is a title. A dots-only
        // stem ("..mp3", "...") names nothing either.
        val stem = (displayName ?: "").substringAfterLast('/')
            .substringAfterLast('\\')
            .substringBeforeLast('.')
        return mediaLabel(if (stem.all { it == '.' }) "" else stem)
            .ifEmpty { "Unknown" }
    }

    /**
     * The library shown to the user: MediaStore rows plus SAF-picked
     * tracks, de-duplicated.
     *
     * - Same URI twice (a provider returning a row twice, a pick
     *   already in MediaStore under the same URI) collapses to one.
     * - A picked track that is the same file as a MediaStore row —
     *   picked via "Add music" from a folder MediaStore already
     *   scanned, so its document URI differs from the media URI —
     *   collapses to the MediaStore row. Identity is exact size
     *   plus normalized title, with artist/album compatible (equal
     *   or one side untagged) and durations within 1.5 s (the
     *   retriever and MediaStore round differently) or unknown.
     *   Two real copies both in MediaStore are both kept: they are
     *   distinct files the user may keep in distinct playlists.
     * - A picked duplicate is kept when something references its
     *   URI (a playlist, favorites, the last track): dropping it
     *   would silently remove that song from the playlist.
     * - Picked-vs-picked duplicates (same file picked through two
     *   providers) collapse the same way, first pick wins.
     */
    fun mergeLibrary(
        mediaStore: List<Track>,
        picked: List<Track>,
        referencedUris: Set<String>,
    ): List<Track> {
        val out = ArrayList<Track>(mediaStore.size + picked.size)
        val seenUris = HashSet<String>()
        // (compact title, exact size) -> fingerprints already shown,
        // with compact artist/album precomputed at registration
        // (pass 23): isShownDuplicate re-normalized every
        // candidate's artist/album for every picked track, so a
        // library with many same-title/same-size rows (untagged
        // rips, "Track 1" albums) made the merge quadratic in
        // normalization work on the scan thread.
        class Fingerprint(val track: Track, val artist: String, val album: String)
        val shown = HashMap<Pair<String, Long>, MutableList<Fingerprint>>()
        fun fingerprintKey(t: Track): Pair<String, Long>? {
            if (t.sizeBytes <= 0) return null
            val title = TextNorm.compact(t.title)
            if (title.isEmpty()) return null
            // "Unknown" with no artist/album identifies nothing:
            // distinct untagged files must not collapse on size.
            if (t.title == "Unknown" && t.artist.isBlank() && t.album.isBlank()) {
                return null
            }
            return title to t.sizeBytes
        }
        fun isShownDuplicate(t: Track): Boolean {
            val key = fingerprintKey(t) ?: return false
            val candidates = shown[key] ?: return false
            val artist = TextNorm.compact(t.artist)
            val album = TextNorm.compact(t.album)
            return candidates.any { other ->
                (artist.isEmpty() || other.artist.isEmpty() || artist == other.artist) &&
                    (album.isEmpty() || other.album.isEmpty() || album == other.album) &&
                    (t.durationMs <= 0 || other.track.durationMs <= 0 ||
                        kotlin.math.abs(t.durationMs - other.track.durationMs) <= 1500)
            }
        }
        fun register(t: Track) {
            fingerprintKey(t)?.let { key ->
                shown.getOrPut(key) { mutableListOf() }.add(
                    Fingerprint(
                        t, TextNorm.compact(t.artist), TextNorm.compact(t.album),
                    ),
                )
            }
        }
        for (t in mediaStore) {
            if (seenUris.add(t.uri)) {
                out.add(t)
                register(t)
            }
        }
        for (t in picked) {
            if (!seenUris.add(t.uri)) continue
            if (t.uri !in referencedUris && isShownDuplicate(t)) continue
            out.add(t)
            register(t)
        }
        return out
    }

    /**
     * Add/remove-songs merge: keep the playlist's existing order,
     * keep tracks that are currently unavailable (permission revoked
     * / file temporarily missing, i.e. not in [snapshot]) instead of
     * silently deleting them, then append newly checked tracks.
     * Result is de-duplicated even if inputs contain repeats.
     */
    fun mergeAddRemove(
        existingUris: List<String>,
        snapshot: List<Track>,
        checked: BooleanArray,
    ): List<String> {
        val indexByUri = HashMap<String, Int>(snapshot.size)
        snapshot.forEachIndexed { i, t -> indexByUri.putIfAbsent(t.uri, i) }
        val kept = existingUris.filter { uri ->
            val idx = indexByUri[uri]
            idx == null || checked.getOrElse(idx) { false }
        }.distinct()
        val keptSet = kept.toHashSet()
        val added = snapshot.filterIndexed { i, t ->
            checked.getOrElse(i) { false } && t.uri !in keptSet
        }.map { it.uri }.distinct()
        return kept + added
    }

    // ------------------------------------------- reorder / queue view

    /**
     * [list] with the element at [from] moved by [delta] places
     * (playlist-list reorder), or null when the move is impossible
     * (out of range / already at the edge) so callers can no-op
     * instead of persisting an unchanged order.
     */
    fun <T> moved(list: List<T>, from: Int, delta: Int): List<T>? {
        val to = from + delta
        if (from !in list.indices || to !in list.indices || delta == 0) return null
        val out = list.toMutableList()
        val item = out.removeAt(from)
        out.add(to, item)
        return out
    }

    /**
     * Move one displayed playlist track up/down by swapping it with
     * its displayed neighbour *in their underlying slots*.
     * [displayedUris] is the visible subsequence of [trackUris]
     * (tracks currently unavailable — permission revoked, file
     * missing — are hidden from the UI but must keep their slot,
     * never be dropped or jumped over silently). Occurrence-aware:
     * a URI shown twice maps to its two underlying slots in order.
     * Null when the move is impossible or the displayed list is not
     * a subsequence of the playlist (stale UI state).
     */
    fun reorderPlaylistUris(
        trackUris: List<String>,
        displayedUris: List<String>,
        displayedPos: Int,
        delta: Int,
    ): List<String>? {
        val other = displayedPos + delta
        if (displayedPos !in displayedUris.indices ||
            other !in displayedUris.indices || delta == 0
        ) return null
        // Underlying slot of each displayed row, matched in order.
        val slots = IntArray(displayedUris.size) { -1 }
        var scan = 0
        for (d in displayedUris.indices) {
            while (scan < trackUris.size && trackUris[scan] != displayedUris[d]) scan++
            if (scan >= trackUris.size) return null
            slots[d] = scan++
        }
        val out = trackUris.toMutableList()
        val a = slots[displayedPos]
        val b = slots[other]
        val tmp = out[a]; out[a] = out[b]; out[b] = tmp
        return out
    }

    /** One row of the queue (up-next) view. */
    data class QueueRow(
        /** Position in the service play order (jump target). */
        val orderPos: Int,
        /** Index into the queue itself. */
        val queueIndex: Int,
        /** 0 = playing now, 1 = next, … (wraps around the queue). */
        val offset: Int,
    )

    /**
     * Up-next rows for the queue view: the play order rotated so the
     * current track is first, then everything that will play after
     * it in order (shuffle order when shuffling — that is the whole
     * point of the view), wrapping to the tracks already played.
     * Invalid/duplicate entries in a corrupt [playOrder] are dropped
     * rather than shown twice or crashing the view; the service
     * maintains playOrder as a permutation of the queue indices.
     */
    fun queueUpNext(playOrder: List<Int>, orderPos: Int, queueSize: Int): List<QueueRow> {
        if (queueSize <= 0) return emptyList()
        val seen = HashSet<Int>()
        val valid = playOrder.withIndex().filter { (_, qi) ->
            qi in 0 until queueSize && seen.add(qi)
        }
        if (valid.isEmpty()) return emptyList()
        // If orderPos itself pointed at a dropped duplicate/invalid
        // entry, still rotate to that entry's queue track (the one
        // actually playing) instead of falling back to the head,
        // which showed a different song as "now playing".
        val currentQueueIndex = playOrder.getOrNull(orderPos)
        val start = valid.indexOfFirst { it.index == orderPos }
            .takeIf { it >= 0 }
            ?: valid.indexOfFirst { it.value == currentQueueIndex }
                .takeIf { it >= 0 }
            ?: 0
        return (valid.drop(start) + valid.take(start)).mapIndexed { offset, entry ->
            QueueRow(orderPos = entry.index, queueIndex = entry.value, offset = offset)
        }
    }

    /**
     * Identity of one tap-to-play dispatch for the 600 ms
     * duplicate-tap debounce (pass 34). The key used to be
     * size + first URI + last URI + position + target URI, so
     * two different queues with the same size and the same
     * first/last tracks (e.g. two playlists built around the
     * same opener/closer) collided: tapping the same-position
     * same song in the second list within 600 ms was swallowed
     * as a duplicate and playback kept the first queue, so
     * Next later played the wrong list's songs. A rolling hash
     * over every URI in order distinguishes the queues; it is
     * one pass over cached String hash codes with no string
     * building, so it adds nothing measurable before prepare.
     */
    fun tapDebounceKey(tracks: List<Track>, pos: Int): String {
        var hash = -3750763034362895579L // FNV-1a 64 offset basis
        for (track in tracks) {
            hash = (hash xor track.uri.hashCode().toLong()) *
                1099511628211L // FNV prime
            hash = (hash xor track.uri.length.toLong()) *
                1099511628211L
        }
        return "${tracks.size}:$hash:$pos:${tracks.getOrNull(pos)?.uri}"
    }

    // ------------------------------------------------------------ M3U

    /**
     * A tag newline (or any control character, e.g. a NUL that would
     * make the line look corrupt on re-import) must not corrupt the
     * M3U line format.
     */
    fun sanitizeM3uField(value: String): String =
        value.replace(Regex("[\\u202A-\\u202E\\u2066-\\u2069]"), "")
            // Pass 23: U+2028/U+2029 split lines in some parsers
            // exactly like \n, corrupting the entry format.
            .replace(Regex("[\\u0000-\\u001F\\u007F-\\u009F\\u2028\\u2029]+"), " ")
            .trim()

    /** Desktop-parity export file name (reserved chars, cap, fallback). */
    fun sanitizeExportName(name: String, fallback: String): String {
        val cleaned = name.map { c ->
            // Pass 22: bidi overrides in a file name spoof the
            // extension in every file manager ("song\u202E3pm").
            // Pass 23: C1 controls and U+2028/U+2029 too — a
            // line separator in a file name renders as a broken
            // two-line name in file managers.
            if (c in "/\\:*?\"<>|" || c.code < 0x20 || c.code in 0x7F..0x9F ||
                c == '\u2028' || c == '\u2029' || isBidiControl(c)
            ) '_' else c
        }.joinToString("").trim().trimEnd('.').trim()
        if (cleaned.isEmpty() || isEffectivelyBlank(cleaned)) return fallback
        // Cap, then re-trim trailing dot/space Windows would strip;
        // reserved device names (CON.m3u etc.) get a prefix.
        val capped = truncateChars(cleaned, 80).trimEnd('.', ' ')
        if (capped.isEmpty() || isEffectivelyBlank(capped)) return fallback
        val stem = capped.substringBefore('.').trim().uppercase(Locale.ROOT)
        // Pass 20: Win32 also reserves the superscript forms
        // COM\u00b9\u00b2\u00b3 / LPT\u00b9\u00b2\u00b3 (COM0/LPT0 are not reserved).
        val reserved = stem in setOf("CON", "PRN", "AUX", "NUL") ||
            Regex("(COM|LPT)[1-9\u00b9\u00b2\u00b3]").matches(stem)
        // Pass 21: a leading dot (".hidden", "..mix") makes the
        // exported file hidden on Linux/Android file managers, so
        // the user cannot find the playlist they just exported.
        return if (reserved || capped.startsWith('.')) "_$capped" else capped
    }

    /**
     * Render a playlist as M3U text. EXTINF duration is whole
     * seconds, rounded (truncation shaved a second off most tracks);
     * unknown duration is -1 per spec, not 0 (a zero-length track).
     * No dangling " - " when the artist tag is empty. Tracks missing
     * from [byUri] keep their URI line so a later import can still
     * match them by name.
     */
    fun m3uExportText(trackUris: List<String>, byUri: Map<String, Track>): String {
        // UTF-8 BOM, desktop parity: without it Windows players
        // that assume ANSI for .m3u mangle Persian/non-ASCII
        // titles on re-import. Samava's own importer (and every
        // spec-compliant one) skips the BOM.
        val out = StringBuilder("\uFEFF#EXTM3U\n")
        for (trackUri in trackUris) {
            val t = byUri[trackUri]
            if (t != null) {
                // Rounded seconds without overflow: a corrupt
                // Long.MAX_VALUE duration must not wrap negative.
                val seconds = if (t.durationMs > 0) {
                    t.durationMs / 1000 + if (t.durationMs % 1000 >= 500) 1 else 0
                } else -1
                val artist = sanitizeM3uField(t.artist)
                val title = sanitizeM3uField(t.title)
                val label = if (artist.isEmpty()) title else "$artist - $title"
                out.append("#EXTINF:").append(seconds).append(',').append(label).append('\n')
            }
            out.append(sanitizeM3uField(trackUri)).append('\n')
        }
        return out.toString()
    }

    /**
     * Decode an .m3u/.m3u8 file (desktop parity): UTF-16/32 with BOM
     * (common from Windows players) and UTF-8; a UTF-8 BOM is
     * stripped so the first line still parses.
     */
    fun decodeM3uBytes(bytes: ByteArray): String = when {
        bytes.size >= 4 && bytes[0] == 0xFF.toByte() && bytes[1] == 0xFE.toByte() &&
            bytes[2] == 0.toByte() && bytes[3] == 0.toByte() ->
            decodeOrFallback(bytes, 4, "UTF-32LE", Charsets.UTF_16LE)
        bytes.size >= 4 && bytes[0] == 0.toByte() && bytes[1] == 0.toByte() &&
            bytes[2] == 0xFE.toByte() && bytes[3] == 0xFF.toByte() ->
            decodeOrFallback(bytes, 4, "UTF-32BE", Charsets.UTF_16BE)
        bytes.size >= 2 && bytes[0] == 0xFF.toByte() && bytes[1] == 0xFE.toByte() ->
            String(bytes, 2, bytes.size - 2, Charsets.UTF_16LE)
        bytes.size >= 2 && bytes[0] == 0xFE.toByte() && bytes[1] == 0xFF.toByte() ->
            String(bytes, 2, bytes.size - 2, Charsets.UTF_16BE)
        else -> String(bytes, Charsets.UTF_8).trimStart('\uFEFF')
    }

    private fun decodeOrFallback(
        bytes: ByteArray, offset: Int, charset: String, fallback: java.nio.charset.Charset,
    ): String = try {
        String(bytes, offset, bytes.size - offset, java.nio.charset.Charset.forName(charset))
    } catch (_: Exception) {
        // A device without UTF-32 in its charset table still gets the
        // UTF-16 reading rather than a failed import.
        String(bytes, offset, bytes.size - offset, fallback)
    }

    /** Lines longer than this are not plausible entries (desktop parity). */
    private const val MAX_M3U_LINE_CHARS = 8192
    private const val MAX_M3U_LINES = 40_000

    /**
     * Match M3U [text] against the library, returning track URIs in
     * file order, de-duplicated. A line matches by exact URI first
     * (Samava's own export round-trips), then by the preceding
     * EXTINF "Artist - Title", then EXTINF title alone, then the
     * file-name stem (other players' path-based playlists), all with
     * search normalization. Duplicate titles keep every candidate:
     * EXTINF duration disambiguates, preferring a candidate not
     * already imported so two same-title/same-duration recordings
     * both survive.
     */
    fun importM3uUris(
        text: String,
        library: List<Track>,
        byUri: Map<String, Track>,
    ): List<String> {
        val byArtistTitle = HashMap<String, MutableList<Track>>()
        val byTitle = HashMap<String, MutableList<Track>>()
        library.forEach { t ->
            // An empty normalized key (title of pure combining marks)
            // must never become a match bucket for unrelated lines.
            TextNorm.compact(t.title).takeIf { it.isNotEmpty() }?.let { key ->
                byTitle.getOrPut(key) { mutableListOf() }.add(t)
            }
            if (t.artist.isNotBlank()) {
                TextNorm.compact("${t.artist} - ${t.title}")
                    .takeIf { it.isNotEmpty() }?.let { key ->
                        byArtistTitle.getOrPut(key) { mutableListOf() }.add(t)
                    }
            }
        }
        val uris = mutableListOf<String>()
        val seen = HashSet<String>()
        var pendingLabel: String? = null
        var pendingSeconds = -1L
        fun pick(candidates: List<Track>?): Track? {
            if (candidates.isNullOrEmpty()) return null
            if (pendingSeconds > 0) {
                val byDuration = candidates.filter {
                    it.durationMs > 0 &&
                        kotlin.math.abs(it.durationMs / 1000 - pendingSeconds) <= 2
                }
                (byDuration.firstOrNull { it.uri !in seen } ?: byDuration.firstOrNull())
                    ?.let { return it }
            }
            return candidates.firstOrNull { it.uri !in seen } ?: candidates.first()
        }
        fun lookup(index: Map<String, List<Track>>, rawKey: String): Track? {
            val key = TextNorm.compact(rawKey)
            return if (key.isEmpty()) null else pick(index[key])
        }
        var processed = 0
        for (raw in text.lines()) {
            if (++processed > MAX_M3U_LINES) break
            if (raw.length > MAX_M3U_LINE_CHARS) {
                pendingLabel = null
                pendingSeconds = -1
                continue
            }
            val line = raw.trim().trimStart('\uFEFF').trim()
            when {
                // A corrupt entry line (pass 24, desktop parity):
                // its EXTINF label must not attach to the next,
                // unrelated track, and the line itself must not
                // match by a stem with the NUL compacted away.
                '\u0000' in line -> {
                    pendingLabel = null
                    pendingSeconds = -1
                }
                // Case-insensitive (pass 24, desktop parity):
                // some players write "#extinf:"; the label was
                // dropped and the entry matched by file stem only.
                line.startsWith("#EXTINF", ignoreCase = true) -> {
                    val rest = line.substring("#EXTINF".length)
                        .removePrefix(":")
                    // Clamp hostile EXTINF durations (1e30, NaN,
                    // Infinity) so duration matching cannot overflow.
                    pendingSeconds = rest.substringBefore(',')
                        .trim().toDoubleOrNull()
                        ?.takeIf { it.isFinite() }
                        ?.toLong()?.coerceIn(-1, 30L * 24 * 3600) ?: -1
                    pendingLabel = rest.substringAfter(',', "")
                        .trim().takeIf { it.isNotEmpty() }
                }
                line.isNotEmpty() && !line.startsWith("#") -> {
                    val fileStem = percentDecode(
                        line.substringAfterLast('/')
                            .substringAfterLast('\\')
                            .substringBeforeLast('.'),
                    )
                    // A plain path playlist (no EXTINF) usually names
                    // files "Artist - Title.ext": try the stem as an
                    // artist-title pair and as a bare title, not only
                    // as a title, or such imports match nothing.
                    // Exact URI first; then the same line unquoted
                    // (some players quote paths) and percent-decoded
                    // (a re-export through another player may encode
                    // a Samava content URI), before the heuristic
                    // label/stem matches below.
                    val unquoted = line.removeSurrounding("\"")
                    val match = byUri[line]
                        ?: byUri[unquoted]
                        ?: byUri[percentDecode(unquoted)]
                        ?: pendingLabel?.let { lookup(byArtistTitle, it) }
                        // Pass 20: a title that itself contains
                        // " - " (no artist in the EXTINF) only
                        // matches as the full label; the after-dash
                        // form is the artist-stripped fallback.
                        ?: pendingLabel?.let { lookup(byTitle, it) }
                        ?: pendingLabel?.let { lookup(byTitle, it.substringAfter(" - ")) }
                        ?: lookup(byArtistTitle, fileStem)
                        ?: lookup(byTitle, fileStem.substringAfter(" - "))
                        ?: lookup(byTitle, fileStem)
                    match?.let { if (seen.add(it.uri)) uris.add(it.uri) }
                    pendingLabel = null
                    pendingSeconds = -1
                }
            }
        }
        return uris
    }

    /**
     * Decode %XX escapes in a file-name stem (file: URIs and some
     * players percent-encode spaces/non-ASCII). '+' stays literal —
     * it is a real character in file names, not a space. Malformed
     * escapes are left as-is.
     */
    internal fun percentDecode(value: String): String {
        if ('%' !in value) return value
        val bytes = java.io.ByteArrayOutputStream(value.length)
        var i = 0
        var runStart = 0
        while (i < value.length) {
            val hi = if (value[i] == '%' && i + 2 < value.length)
                value[i + 1].digitToIntOrNull(16) else null
            val lo = if (hi != null) value[i + 2].digitToIntOrNull(16) else null
            if (hi != null && lo != null) {
                // Flush the literal run whole so surrogate pairs in
                // it encode correctly.
                if (i > runStart) {
                    bytes.write(value.substring(runStart, i).toByteArray(Charsets.UTF_8))
                }
                bytes.write(hi * 16 + lo)
                i += 3
                runStart = i
            } else {
                i++
            }
        }
        if (value.length > runStart) {
            bytes.write(value.substring(runStart).toByteArray(Charsets.UTF_8))
        }
        return String(bytes.toByteArray(), Charsets.UTF_8)
    }

    // ------------------------------------------------------------ SAF

    /**
     * Persisted SAF read grants that nothing references any more.
     * Android caps persisted URI grants per app (512); grants left
     * behind by older builds / truncated libraries silently eat
     * that budget until takePersistableUriPermission starts
     * failing and newly picked tracks stop surviving a reboot.
     * [referenced] is every URI Samava still persists (picked
     * tracks, favorites, playlists, last track, plus the URIs
     * being picked right now); anything granted but unreferenced
     * is safe to release. Order-preserving, de-duplicated.
     */
    fun stalePersistedGrants(
        grantedUris: List<String>,
        referencedUris: Set<String>,
    ): List<String> = grantedUris.filter { it !in referencedUris }.distinct()

    // ----------------------------------------------------------- misc

    /** Which widget parts fit the placed size (dp, from AppWidget options). */
    data class WidgetLayout(val showPrevNext: Boolean, val showArtist: Boolean)

    /**
     * At the widget's minimum resize width (200 dp) the three
     * transport buttons plus padding leave ~6 dp for the title —
     * the song name vanished. Narrow widgets keep play/pause and a
     * readable title; short widgets drop the artist line instead of
     * clipping both lines. Unknown size (0) shows everything.
     */
    fun widgetLayout(widthDp: Int, heightDp: Int): WidgetLayout = WidgetLayout(
        showPrevNext = widthDp <= 0 || widthDp >= 260,
        showArtist = heightDp <= 0 || heightDp >= 64,
    )

    /**
     * Main-screen layout decisions from plain configuration values
     * (dp / font scale), so narrow, compact, large-font and RTL
     * behaviour is unit-tested instead of eyeballed. RTL needs no
     * separate branch: the views use start/end margins and
     * layoutDirection, so the same sizes mirror.
     */
    data class MainLayout(
        val compact: Boolean,
        val narrow: Boolean,
        val headerTwoRows: Boolean,
        val sidePadDp: Int,
        val titleSp: Float,
        val headerPillPadDp: Int,
        val headerLangMaxDp: Int,
        val headerDonateMaxDp: Int,
        val tabPadDp: Int,
        val tabTextSp: Float,
        val artDp: Int,
        val soundStudioTextSp: Float,
        val soundStudioIconDp: Int,
        val nowCardPadDp: Int,
        val transportGapDp: Int,
        val transportPlayWeight: Float,
    )

    /**
     * The header now carries title + FA/EN pill + Donate pill +
     * GitHub icon. Unweighted pills are measured at their desired
     * width first, so on a narrow screen or at a large font scale
     * they used to squeeze the weighted title to a hard clip (and,
     * past that, push GitHub off the edge) — compact previously
     * only looked at height/font, never width. Decisions:
     * - narrow (<=359 dp: small phones, fold cover, split-screen)
     *   is compact too, with 12 dp side padding;
     * - when width/fontScale < 300 dp the pills move to a second
     *   header row (title + GitHub stay on row one), so every
     *   control keeps its full label and touch target;
     * - in a single row the pills are width-capped and wrap to two
     *   lines instead of overflowing;
     * - tab / Sound Studio padding and text shrink a step when
     *   narrow or large-font, so Playlists and Sound Studio stay
     *   fully visible (the list, not the card, absorbs the rest);
     * - narrow transport: equal button weights, 4 dp gaps and a
     *   10 dp card pad, so every transport button keeps a >=48 dp
     *   touch width down to a 300 dp window (the roomy 1.35x play
     *   weight + 6 dp gaps squeezed shuffle/prev/next/repeat to
     *   ~46 dp at 320 dp and ~39 dp at 280 dp).
     * Unknown width/height (0) keeps the roomy layout.
     */
    fun mainLayout(widthDp: Int, heightDp: Int, fontScale: Float): MainLayout {
        val font = if (fontScale.isFinite() && fontScale > 0f) {
            fontScale.coerceIn(0.5f, 3f)
        } else {
            1f
        }
        val narrow = widthDp in 1..359
        val compact = heightDp in 1..499 || font > 1.15f || narrow
        val tight = narrow || font > 1.15f
        return MainLayout(
            compact = compact,
            narrow = narrow,
            headerTwoRows = widthDp > 0 && widthDp / font < 300f,
            sidePadDp = when {
                widthDp <= 0 -> 16
                narrow -> 12
                else -> maxOf(16, (widthDp - 640) / 2 + 16)
            },
            titleSp = when {
                font > 1.6f -> 18f
                compact -> 20f
                else -> 24f
            },
            headerPillPadDp = if (tight) 10 else 14,
            headerLangMaxDp = 64,
            headerDonateMaxDp = if (narrow) 104 else 128,
            tabPadDp = if (tight) 6 else 14,
            tabTextSp = if (tight) 13f else 14f,
            artDp = when {
                font > 1.6f || heightDp in 1..399 -> 44
                compact -> 56
                else -> 76
            },
            soundStudioTextSp = if (narrow || font > 1.3f) 15f else 17f,
            soundStudioIconDp = if (narrow || font > 1.3f) 20 else 24,
            nowCardPadDp = if (narrow) 10 else 16,
            transportGapDp = if (narrow) 4 else 6,
            transportPlayWeight = if (narrow) 1f else 1.35f,
        )
    }

    /**
     * Seek target for a 0..1000 seek-bar [progress] over
     * [durationMs] (pass 22). Long math: the old Float form
     * (progress / 1000f * duration) has a 24-bit mantissa, so on
     * a multi-hour file the landing point was off by seconds
     * from where the thumb was released. Unknown duration is 0
     * (no seek), progress clamps to the bar's range.
     */
    fun seekMsForProgress(progress: Int, durationMs: Long): Int {
        if (durationMs <= 0L) return 0
        // Pass 23: progress * durationMs overflowed Long for a
        // corrupt/hostile duration above ~9.2e15 ms and wrapped
        // negative, seeking to a negative position. Split the
        // duration so every intermediate stays in range; the
        // result is exact and capped at Int.MAX_VALUE as before.
        val p = progress.coerceIn(0, 1000).toLong()
        val ms = p * (durationMs / 1000L) + p * (durationMs % 1000L) / 1000L
        return ms.coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
    }

    /**
     * Sound Studio slider position (0..1000) for a stored [value]
     * in [min]..[max] (pass 28). The old truncating conversion
     * put the thumb one step low for values the slider itself had
     * produced (float round-trip lands a hair under the integer),
     * so reopening Sound Studio showed a position that did not
     * match the value label beside it. Rounding makes every
     * slider-produced value round-trip exactly; out-of-range
     * values clamp, a non-finite value or empty range is 0.
     */
    fun sliderProgress(value: Float, min: Float, max: Float): Int {
        if (!value.isFinite() || !min.isFinite() || !max.isFinite() ||
            max <= min
        ) return 0
        return kotlin.math.round((value - min) / (max - min) * 1000f)
            .toInt().coerceIn(0, 1000)
    }

    /**
     * Sort applies to songs, not to the playlist list itself
     * (pass 28): deleting the open playlist returns to that list
     * through refreshList alone (no UI rebuild), so the enabled
     * state must be re-derived there, not only in buildUi — the
     * spinner otherwise stayed live over a list it cannot sort.
     */
    fun sortControlEnabled(tab: String, hasOpenPlaylist: Boolean): Boolean =
        !(tab == "playlists" && !hasOpenPlaylist)

    /** m:ss, or h:mm:ss from an hour up; non-positive is 0:00. */
    fun formatTime(ms: Long): String {
        if (ms <= 0) return "0:00"
        // Hand-built instead of String.format (pass 15): this runs
        // per list-row bind while scrolling and per seek-ticker
        // tick, and Formatter allocation/parsing dwarfed the work.
        // Output is byte-identical: m:ss under an hour, h:mm:ss
        // above it, ASCII digits at every locale.
        val totalSec = ms / 1000
        val minutes = totalSec / 60
        val seconds = (totalSec % 60).toInt()
        val out = StringBuilder(8)
        if (minutes >= 60) {
            out.append(minutes / 60).append(':')
            appendTwoDigits(out, (minutes % 60).toInt())
        } else {
            out.append(minutes)
        }
        out.append(':')
        appendTwoDigits(out, seconds)
        return out.toString()
    }

    private fun appendTwoDigits(out: StringBuilder, value: Int) {
        if (value < 10) out.append('0')
        out.append(value)
    }
}

//! Pure helpers ported from the original `core.js` (same semantics, unit-tested).

use unicode_normalization::UnicodeNormalization;

/// Case- and accent-insensitive normalization (NFKD, strip combining
/// marks, lowercase), mirroring `core.js:normalize`. NFKD (not NFD) so
/// Arabic presentation forms and ligatures some taggers emit decompose
/// to the letters a user actually types.
/// The normalized character stream behind `normalize`, exposed
/// crate-internally so `sort_key` can build its key in one pass
/// without materialising the normalized string first (at 10k tracks
/// a sort rebuild used to allocate that intermediate plus the key
/// plus a scratch string per digit run, three allocations per label).
fn normalized_chars(value: &str) -> impl Iterator<Item = char> + '_ {
    value
        .nfkd()
        .flat_map(|c| {
            // Letters NFKD does not decompose but search/sort must
            // fold anyway: a query typed "strasse" / "aesop" /
            // "soren" must find the sharp-s / ae-ligature /
            // o-with-stroke spellings (and vice versa), exactly as
            // accents already fold. Two-char expansions return both.
            let expanded: [Option<char>; 2] = match c {
                '\u{00df}' | '\u{1e9e}' => [Some('s'), Some('s')],
                '\u{00e6}' | '\u{00c6}' => [Some('a'), Some('e')],
                '\u{0153}' | '\u{0152}' => [Some('o'), Some('e')],
                '\u{00f8}' | '\u{00d8}' => [Some('o'), None],
                '\u{0111}' | '\u{0110}' | '\u{00f0}' | '\u{00d0}' => [Some('d'), None],
                '\u{0142}' | '\u{0141}' => [Some('l'), None],
                '\u{00fe}' | '\u{00de}' => [Some('t'), Some('h')],
                _ => {
                    // Arabic-script variants Persian users routinely
                    // mix: Arabic yeh/kaf and teh marbuta match their
                    // Persian equivalents; vowel marks / tatweel /
                    // ZWNJ and other invisibles must not stop an
                    // otherwise identical title matching. Persian and
                    // Arabic-Indic digits fold to ASCII.
                    let c = match c {
                        '\u{064a}' | '\u{0649}' | '\u{0626}' => '\u{06cc}',
                        '\u{0643}' => '\u{06a9}',
                        '\u{0629}' | '\u{06c0}' => '\u{0647}',
                        // Hamza/madda carriers fold to their base
                        // letter: a query typed without them (the
                        // common Persian spelling) must find the
                        // hamza spelling in the tag, and vice versa.
                        '\u{0623}' | '\u{0625}' | '\u{0622}' | '\u{0671}' => '\u{0627}',
                        '\u{0624}' => '\u{0648}',
                        '\u{06f0}'..='\u{06f9}' => {
                            char::from_digit(c as u32 - 0x06f0, 10).unwrap_or(c)
                        }
                        '\u{0660}'..='\u{0669}' => {
                            char::from_digit(c as u32 - 0x0660, 10).unwrap_or(c)
                        }
                        _ => c,
                    };
                    if ('\u{0300}'..='\u{036f}').contains(&c)
                        || ('\u{1ab0}'..='\u{1aff}').contains(&c)
                        || ('\u{1dc0}'..='\u{1dff}').contains(&c)
                        || ('\u{20d0}'..='\u{20ff}').contains(&c)
                        || ('\u{fe20}'..='\u{fe2f}').contains(&c)
                        || ('\u{064b}'..='\u{065f}').contains(&c)
                        // Qur'anic annotation marks: a vocalised
                        // title must match the plain query.
                        || ('\u{06d6}'..='\u{06ed}').contains(&c)
                        || c == '\u{0670}'
                        || c == '\u{0640}' // tatweel
                        || c == '\u{200c}' // ZWNJ
                        || c == '\u{200d}' // ZWJ
                        || c == '\u{200b}' // zero-width space
                        || c == '\u{2060}' // word joiner
                        || c == '\u{feff}' // BOM
                        || c == '\u{00ad}'
                    // soft hyphen
                    {
                        [None, None]
                    } else {
                        [Some(c), None]
                    }
                }
            };
            expanded.into_iter().flatten()
        })
        .flat_map(|c| c.to_lowercase())
        // Lowercasing can itself introduce combining marks (e.g. dotted capital I).
        .filter(|c| !('\u{0300}'..='\u{036f}').contains(c))
}

pub fn normalize(value: &str) -> String {
    normalized_chars(value).collect()
}

/// One character that contributes nothing visible to a label:
/// whitespace (including no-break spaces), control characters,
/// zero-width joiners, BOM, bidi controls, variation selectors
/// and baseless combining marks. Shared by `is_effectively_blank`
/// and the label cleaners, which skip a leading run of these
/// before applying their length caps.
pub(crate) fn is_blank_char(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        // Combining marks with no base letter render as nothing
        // (or a dotted circle in some fonts): a label of only
        // accents is as unidentifiable as a ZWNJ-only one, and a
        // leading run of them must not eat a label cap either.
        || matches!(
            c,
            '\u{0300}'..='\u{036f}'
                | '\u{1ab0}'..='\u{1aff}'
                | '\u{1dc0}'..='\u{1dff}'
                | '\u{20d0}'..='\u{20ff}'
                | '\u{fe20}'..='\u{fe2f}'
                | '\u{064b}'..='\u{065f}'
                | '\u{06d6}'..='\u{06ed}'
                | '\u{0670}'
        )
        || matches!(
            c,
                '\u{00a0}'
                    | '\u{2007}'
                    | '\u{202f}'
                    | '\u{200c}'
                    | '\u{200d}'
                    | '\u{feff}'
                    | '\u{200b}' // zero-width space
                    | '\u{2060}' // word joiner
                    | '\u{00ad}' // soft hyphen
                    | '\u{034f}' // combining grapheme joiner
                    | '\u{061c}' // arabic letter mark
                    | '\u{180e}' // mongolian vowel separator
                    | '\u{202a}'..='\u{202e}' // bidi embedding/override controls
                    | '\u{2066}'..='\u{2069}' // bidi isolates
                    | '\u{fe00}'..='\u{fe0f}' // variation selectors
                    | '\u{e0100}'..='\u{e01ef}' // variation selectors supplement
                    | '\u{e0001}' // language tag
                    | '\u{e0020}'..='\u{e007f}' // tag characters
                    | '\u{115f}' | '\u{1160}' // Hangul choseong/jungseong fillers
                | '\u{3164}' | '\u{ffa0}' // Hangul filler / halfwidth filler
        )
}

/// True when nothing visible remains: a playlist called
/// "\u{200c}" would be an unidentifiable blank row (Android
/// `isEffectivelyBlank` parity).
pub fn is_effectively_blank(value: &str) -> bool {
    value.chars().all(is_blank_char)
}

/// Characters that must never survive into a displayed/persisted
/// label: C0/C1 controls, the Unicode line/paragraph separators
/// (not `is_control`, yet egui breaks the row on them), and bidi
/// embedding/override/isolate controls plus the Arabic letter mark.
/// A tag or playlist name carrying U+202E/U+2066 reorders the
/// shaped Persian/Latin runs around it (title spoofing / garbled
/// rows), and U+2028 in an exported .m3u8 splits the entry line
/// for other players. Cleaners map these to a space. ZWNJ/ZWJ are
/// deliberately kept: Persian orthography needs them.
pub fn is_unsafe_label_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                | '\u{061c}'
        )
}

/// Normalized, whitespace- and punctuation-free form of a search
/// query (or of a track's search haystack). Whitespace-insensitive:
/// ZWNJ/space/no-space spellings of Persian compound words (and
/// double spaces) all match each other. Punctuation-insensitive too:
/// "spider man" must find "Spider-Man", "dont" must find "Don't",
/// and "snowman live" must find the file name "sia-snowman-live.mp3"
/// (the old whitespace-only form kept the hyphens in the haystack, so
/// those natural queries matched nothing). Prepare the query once
/// with `prepare_query`, then test every track against it —
/// normalizing the query and rebuilding a haystack per track made
/// each search keystroke over a 10k library do 10k allocations.
pub fn normalize_query(value: &str) -> String {
    normalize(value)
        .chars()
        .filter(|c| !c.is_whitespace() && !is_search_punctuation(*c))
        .collect()
}

/// Punctuation that must not stop a search match (see
/// `normalize_query`): all ASCII punctuation plus the common
/// typographic / Persian marks taggers and file names actually use.
/// Letters, digits and symbols (e.g. emoji in a title) are kept, so
/// they stay searchable.
fn is_search_punctuation(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(
            c,
            '\u{2010}'..='\u{2015}' // hyphen variants, en/em dash
                | '\u{2018}'..='\u{201e}' // curly quotes
                | '\u{00ab}' | '\u{00bb}' // « »
                | '\u{2039}' | '\u{203a}' // ‹ ›
                | '\u{060c}' | '\u{061b}' | '\u{061f}' // ، ؛ ؟
                | '\u{066a}'..='\u{066c}' // ٪ ٫ ٬
                | '\u{00b7}' | '\u{2022}' | '\u{2026}' // · • …
                | '\u{00b4}'
        )
}

/// True when a prepared haystack (see `normalize_query`) contains a
/// prepared query. An empty query matches everything. Test helper:
/// the UI uses `PreparedQuery` (token-AND) instead.
#[cfg(test)]
pub fn matches_prepared(search_text: &str, prepared_query: &str) -> bool {
    prepared_query.is_empty() || search_text.contains(prepared_query)
}

/// A search query prepared once for testing against every track's
/// haystack. Whitespace-separated tokens must ALL match (in any
/// order, in any field): "sia snowman" and "snowman sia" both find
/// the track whose title is "Snowman" and artist is "Sia" — the old
/// single concatenated substring only matched the order the fields
/// happened to be stored in. A query with no searchable token at
/// all (punctuation only, e.g. "!!!") matches nothing instead of
/// silently matching the whole library; a blank query still
/// matches everything.
pub struct PreparedQuery {
    tokens: Vec<String>,
    impossible: bool,
}

pub fn prepare_query(value: &str) -> PreparedQuery {
    let mut tokens: Vec<String> = Vec::new();
    for token in value.split_whitespace() {
        let token = normalize_query(token);
        if !token.is_empty() && !tokens.contains(&token) {
            tokens.push(token);
            if tokens.len() >= 32 {
                break;
            }
        }
    }
    PreparedQuery {
        impossible: tokens.is_empty() && !is_effectively_blank(value),
        tokens,
    }
}

impl PreparedQuery {
    /// True for a blank query (no filtering needed).
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty() && !self.impossible
    }

    pub fn matches(&self, search_text: &str) -> bool {
        !self.impossible
            && self
                .tokens
                .iter()
                .all(|token| search_text.contains(token.as_str()))
    }
}

/// True when `search_text` (already normalized) matches the query.
/// Convenience wrapper kept for tests; the UI uses the prepared form.
#[cfg(test)]
pub fn matches(search_text: &str, query: &str) -> bool {
    prepare_query(query).matches(&normalize_query(search_text))
}

/// Natural sort key: normalized (case/accent/Persian-variant
/// insensitive, like search) with digit runs length-prefixed, so
/// "Track 2" sorts before "Track 10" instead of after it. Persian/
/// Arabic-Indic digits fold to ASCII in `normalize`, so they order
/// numerically too.
pub fn sort_key(value: &str) -> String {
    // One allocation: the key is built straight from the normalized
    // character stream, and digit runs are buffered on the stack
    // (a run longer than the buffer spills to a String, which real
    // titles never do). Output is byte-identical to the previous
    // normalize-then-pad implementation.
    let mut key = String::with_capacity(value.len() + 16);
    let mut chars = normalized_chars(value).peekable();
    while let Some(c) = chars.next() {
        if !c.is_ascii_digit() {
            key.push(c);
            continue;
        }
        let mut run = [0u8; 24];
        let mut run_len = 0usize;
        let mut overflow = String::new();
        let push_digit =
            |digit: char, run: &mut [u8; 24], run_len: &mut usize, overflow: &mut String| {
                if overflow.is_empty() && *run_len < run.len() {
                    run[*run_len] = digit as u8;
                    *run_len += 1;
                } else {
                    if overflow.is_empty() {
                        overflow.push_str(std::str::from_utf8(&run[..*run_len]).unwrap_or(""));
                    }
                    overflow.push(digit);
                }
            };
        push_digit(c, &mut run, &mut run_len, &mut overflow);
        while let Some(next) = chars.peek() {
            if next.is_ascii_digit() {
                let digit = chars.next().unwrap();
                push_digit(digit, &mut run, &mut run_len, &mut overflow);
            } else {
                break;
            }
        }
        let digits: &str = if overflow.is_empty() {
            std::str::from_utf8(&run[..run_len]).unwrap_or("")
        } else {
            &overflow
        };
        let significant = digits.trim_start_matches('0');
        let significant = if significant.is_empty() {
            "0"
        } else {
            significant
        };
        // Length prefix (3 digits) then the significant digits:
        // lexicographic order of the key is then numeric order.
        // Zero-padding to a fixed width (the previous scheme)
        // silently broke past that width -- a 27-digit run sorted
        // before a 26-digit one. Runs of 999+ digits escape into a
        // longer prefix ("999" + digit-count + length) so order
        // stays numeric at ANY length instead of capping at 999
        // (which sorted a 1000-digit run by its digits against a
        // 999-digit one). Keys are internal sort fodder only,
        // never persisted or displayed.
        let len = significant.len();
        if len < 999 {
            key.push(char::from_digit((len / 100) as u32, 10).unwrap_or('0'));
            key.push(char::from_digit(((len / 10) % 10) as u32, 10).unwrap_or('0'));
            key.push(char::from_digit((len % 10) as u32, 10).unwrap_or('0'));
        } else {
            let len_text = len.to_string();
            key.push_str("999");
            key.push(char::from_digit((len_text.len() / 10) as u32, 10).unwrap_or('0'));
            key.push(char::from_digit((len_text.len() % 10) as u32, 10).unwrap_or('0'));
            key.push_str(&len_text);
        }
        key.push_str(significant);
    }
    key
}

/// Small self-contained PRNG (splitmix64-seeded xorshift64*) for shuffle
/// order and playlist-id suffixes — the only two things the app used
/// `rand` for. Dropping the crate (plus rand_chacha/rand_core/
/// ppv-lite86/getrandom) shrinks the binary; shuffle quality needs no
/// cryptographic strength. Seeded from the clock, pid and a counter so
/// consecutive shuffles/ids in one run still differ.
fn next_random_u64() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static STATE: AtomicU64 = AtomicU64::new(0);
    let mut state = STATE.load(Ordering::Relaxed);
    if state == 0 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9e37_79b9_7f4a_7c15);
        state = nanos ^ ((std::process::id() as u64) << 32) ^ 0x9e37_79b9_7f4a_7c15;
        if state == 0 {
            state = 0x2545_f491_4f6c_dd1d;
        }
    }
    // xorshift64* step; the atomic store races benignly (worst case two
    // callers step from the same state — only shuffle/id cosmetics).
    let mut x = state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    STATE.store(x, Ordering::Relaxed);
    x.wrapping_mul(0x2545_f491_4f6c_dd1d)
}

pub fn random_u32() -> u32 {
    (next_random_u64() >> 32) as u32
}

/// Fisher–Yates shuffle in place.
pub fn shuffle_slice<T>(items: &mut [T]) {
    for i in (1..items.len()).rev() {
        // Modulo bias is irrelevant for play order.
        let j = (next_random_u64() % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

/// Reconcile a playlist's existing track ids with a new selection, exactly
/// like `core.js:reconcileTrackIds`: keep existing order for tracks that stay
/// selected, drop deselected/duplicates, append newly selected in order.
pub fn reconcile_track_ids<T: Eq + std::hash::Hash + Clone>(
    existing: &[T],
    selected: &[T],
) -> Vec<T> {
    // HashSets keep this linear: the Vec::contains version took ~200 ms
    // for a 5k-track playlist (measured), freezing the UI on every add.
    let selected_set: std::collections::HashSet<&T> = selected.iter().collect();
    let mut seen: std::collections::HashSet<T> = std::collections::HashSet::new();
    let mut result: Vec<T> = Vec::new();
    for id in existing {
        if selected_set.contains(id) && seen.insert(id.clone()) {
            result.push(id.clone());
        }
    }
    for id in selected {
        if seen.insert(id.clone()) {
            result.push(id.clone());
        }
    }
    result
}

/// Build a play queue with `first` kept at the front; optionally shuffle the
/// rest. Mirrors `core.js:makeQueue` (input order is not mutated).
pub fn make_queue<T: PartialEq + Clone>(ids: &[T], first: Option<&T>, shuffle: bool) -> Vec<T> {
    // Remove only the first occurrence of `first`: a queue that legitimately
    // contains the same track twice must keep its second copy.
    let first_index = first.and_then(|f| ids.iter().position(|id| id == f));
    let mut remaining: Vec<T> = ids
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != first_index)
        .map(|(_, id)| id.clone())
        .collect();
    if shuffle {
        shuffle_slice(&mut remaining);
    }
    match first {
        Some(f) if ids.contains(f) => {
            let mut queue = Vec::with_capacity(ids.len());
            queue.push(f.clone());
            queue.extend(remaining);
            queue
        }
        _ => remaining,
    }
}

/// `m:ss` / `h:mm:ss`, invalid input becomes `0:00` (`core.js:formatTime`).
pub fn format_time(seconds: f64) -> String {
    let seconds = if seconds.is_finite() && seconds > 0.0 {
        seconds
    } else {
        0.0
    };
    let total = seconds.floor() as u64;
    let minutes = total / 60;
    let secs = total % 60;
    if minutes >= 60 {
        format!("{}:{:02}:{:02}", minutes / 60, minutes % 60, secs)
    } else {
        format!("{}:{:02}", minutes, secs)
    }
}

/// Master volume percent, clamped to 0..=100, invalid -> 80
/// (`core.js:clampVolume`).
pub fn clamp_volume(value: f64) -> u32 {
    if value.is_finite() {
        value.round().clamp(0.0, 100.0) as u32
    } else {
        80
    }
}

/// The level unmute should return to, after any volume change.
/// Every non-zero level becomes the new unmute target — not only a
/// level reached by pressing Mute — so dragging the slider (or a
/// media-key / OS volume change) down to 0 and then unmuting
/// returns to the level the user last actually listened at,
/// instead of a stale level from an earlier mute. Setting 0 keeps
/// the previous target; a corrupt/zero target falls back to 80.
pub fn volume_before_mute_after_set(previous: u32, new_volume: u32) -> u32 {
    if new_volume > 0 {
        new_volume.min(100)
    } else if previous == 0 {
        80
    } else {
        previous.min(100)
    }
}

/// Bounds `(start, end, pos_in_window)` for persisting at most
/// `max` entries of a queue of `len` around the playing position
/// `pos`. A plain head truncation dropped the playing track
/// itself whenever it sat past the cap (a >cap library played
/// from its tail), so the saved context no longer contained
/// `last_track` and was discarded on the next launch. The window
/// keeps the playing track and as much of its neighbourhood —
/// the tracks Next/Previous will actually reach — as fits.
pub fn queue_window_bounds(len: usize, pos: usize, max: usize) -> (usize, usize, usize) {
    if len == 0 || max == 0 {
        return (0, 0, 0);
    }
    let pos = pos.min(len - 1);
    if len <= max {
        return (0, len, pos);
    }
    let start = pos.saturating_sub(max / 2).min(len - max);
    (start, start + max, pos - start)
}

/// Split a file stem into (artist, title) on the first " - ", like the
/// original `makeTrack`. This is only a fallback: embedded metadata tags
/// (probed in the background) override it, because "Title - Artist"
/// filenames are common and cannot be told apart from "Artist - Title"
/// by name alone. Conservative cleanups: leading track numbers and common
/// site/official-video suffixes are stripped.
pub fn split_artist_title(stem: &str) -> (String, String) {
    let mut stem = stem.trim().to_string();
    // Strip leading track number: "01. ", "01 - ", "1) " etc.
    {
        let digits: usize = stem.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && digits <= 3 {
            let rest = stem[digits..].trim_start();
            if let Some(rest) = rest
                .strip_prefix(". ")
                .or_else(|| rest.strip_prefix(") "))
                .or_else(|| rest.strip_prefix("- "))
            {
                stem = rest.trim().to_string();
            }
        }
    }
    // Strip trailing site suffixes like "-musicdel.ir" / " [site.com]".
    // Search the original string (ASCII case-insensitively): searching a
    // lowercased copy gives byte offsets that need not line up with the
    // original when lowercasing changes a character's byte length
    // (e.g. 'İ' -> 'i̇'), which could truncate mid-title.
    for suffix_marker in ["-musicdel", "musicdel.ir"] {
        let pos = stem.char_indices().find_map(|(i, _)| {
            let rest = stem[i..]
                .get(..suffix_marker.len())
                .filter(|head| head.eq_ignore_ascii_case(suffix_marker))
                .map(|_| &stem[i + suffix_marker.len()..])?;
            // Only a trailing site suffix goes: a marker with real
            // title text after it ("(musicdel.ir remix)") is part
            // of the name, and truncating there left a dangling
            // "(" as the title. After the marker only a domain
            // tail (".ir") and closing punctuation may follow.
            let tail = rest
                .strip_prefix('.')
                .map(|domain| domain.trim_start_matches(|c: char| c.is_ascii_alphanumeric()))
                .unwrap_or(rest);
            tail.chars()
                .all(|c| matches!(c, ' ' | '-' | '_' | '[' | ']' | '(' | ')' | '.'))
                .then_some(i)
        });
        if let Some(pos) = pos {
            stem.truncate(pos);
            stem = stem.trim_end_matches([' ', '-', '_', '[', '(']).to_string();
        }
    }
    // Strip trailing "(Official Audio/Video/Lyrics)" style suffixes.
    if let Some(open) = stem.rfind('(') {
        let tail = stem[open..].to_lowercase();
        // Word-boundary aware: "(Officially Yours)" is a title, not
        // a suffix, and "(Live Audio)" is a recording descriptor
        // worth keeping; only the distributor suffixes go.
        let official_suffix = tail
            .strip_prefix("(official")
            .map(|rest| {
                !rest
                    .chars()
                    .next()
                    .map(|c| c.is_alphabetic())
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        // Only when the parenthetical actually ends the stem:
        // "(Official Audio) [Remix]" / "(Lyrics) - Live" carry
        // real title text after it that truncation would eat.
        if tail.trim_end().ends_with(')')
            && (official_suffix
                || tail.contains(" lyrics")
                || tail.contains("(lyrics")
                || tail.contains("lyric video")
                || tail.trim_end() == "(audio)")
        {
            stem.truncate(open);
            stem = stem.trim().to_string();
        }
    }
    let stem = stem.trim();
    if stem.is_empty() {
        return ("Local audio".to_string(), "Unknown track".to_string());
    }
    let clean = |value: &str| -> String {
        value
            .chars()
            .map(|c| if is_unsafe_label_char(c) { ' ' } else { c })
            .collect::<String>()
            .trim()
            .to_string()
    };
    let (artist, title) = match stem.split_once(" - ") {
        Some((artist, title)) if !artist.trim().is_empty() && !title.trim().is_empty() => {
            let (artist, title) = (clean(artist), clean(title));
            // A side that was only control/invisible characters
            // cleans to blank; fall back to the whole stem instead
            // of showing an empty artist/title row.
            if is_effectively_blank(&artist) || is_effectively_blank(&title) {
                ("Local audio".to_string(), clean(stem))
            } else {
                (artist, title)
            }
        }
        _ => ("Local audio".to_string(), clean(stem)),
    };
    // A stem of only control/invisible characters cleans to blank.
    let title = if is_effectively_blank(&title) {
        "Unknown track".to_string()
    } else {
        title
    };
    (artist, title)
}

pub fn format_bytes(bytes: u64) -> String {
    // 0 is the unknown-size sentinel, not a real empty file.
    // Rounding must promote at unit boundaries: 1_048_575 bytes
    // used to read "1024 KB" (and 1 GiB - 1 "1024.0 MB"), a
    // sub-KB file read "0 KB", and multi-GB albums get GB.
    if bytes == 0 {
        "Audio".to_string()
    } else if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        let kb = bytes as f64 / 1024.0;
        if kb.round() >= 1024.0 {
            "1.0 MB".to_string()
        } else {
            format!("{kb:.0} KB")
        }
    } else if bytes < 1024 * 1024 * 1024 {
        let mb = bytes as f64 / (1024.0 * 1024.0);
        if (mb * 10.0).round() / 10.0 >= 1024.0 {
            "1.0 GB".to_string()
        } else {
            format!("{mb:.1} MB")
        }
    } else if bytes < 1024 * 1024 * 1024 * 1024 {
        let gb = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        if (gb * 10.0).round() / 10.0 >= 1024.0 {
            "1.0 TB".to_string()
        } else {
            format!("{gb:.1} GB")
        }
    } else {
        format!(
            "{:.1} TB",
            bytes as f64 / (1024.0 * 1024.0 * 1024.0 * 1024.0)
        )
    }
}

/// What pressing Previous should do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PreviousAction {
    /// More than 3 s into the track: restart it (conventional behaviour).
    Restart,
    /// Go to the previous track in the queue (wrapping around).
    Previous,
}

pub fn previous_action(position_seconds: f64) -> PreviousAction {
    if position_seconds > 3.0 {
        PreviousAction::Restart
    } else {
        PreviousAction::Previous
    }
}

/// Index after moving `offset` steps in a queue of `len`, wrapping around.
/// None for an empty queue. Works for single-track queues (stays at 0).
pub fn wrapped_index(len: usize, pos: usize, offset: isize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    // i128 arithmetic: pos/offset extremes cannot overflow or panic.
    let len_i = len as i128;
    Some((pos as i128 + offset as i128).rem_euclid(len_i) as usize)
}

/// Candidate indices to try when moving `offset` (+1 next / -1 previous)
/// from `pos`, in order, wrapping around, each index at most once and
/// excluding `pos` itself unless it is the only track. Used to skip
/// missing/undecodable files instead of getting stuck on them.
pub fn move_candidates(len: usize, pos: usize, offset: isize) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    if len == 1 {
        return vec![0];
    }
    let step = if offset < 0 { -1 } else { 1 };
    (1..len)
        .filter_map(|n| wrapped_index(len, pos, step * n as isize))
        .collect()
}

/// Next index for auto-advance: no wrap-around (playback stops at the end
/// unless repeat-one is on).
pub fn auto_advance_index(len: usize, pos: usize) -> Option<usize> {
    pos.checked_add(1).filter(|next| *next < len)
}

/// Index that will play after the current track ends on its own:
/// repeat-one replays `pos`, otherwise the next queue entry (no wrap).
/// Used by the queue view ("up next") and the next-track preload, so
/// both always agree with `handle_track_ended`.
pub fn next_queue_index(len: usize, pos: usize, repeat: bool) -> Option<usize> {
    if repeat {
        (pos < len).then_some(pos)
    } else {
        auto_advance_index(len, pos)
    }
}

/// Move the item at `index` by `delta` places (playlist move up/down),
/// swapping with its neighbour. Returns the new index, or None when the
/// move is impossible (empty/out-of-range/at the edge/zero delta) and
/// the list was left untouched.
pub fn move_item<T>(items: &mut [T], index: usize, delta: isize) -> Option<usize> {
    if delta == 0 || index >= items.len() {
        return None;
    }
    let target = index.checked_add_signed(delta)?;
    if target >= items.len() {
        return None;
    }
    items.swap(index, target);
    Some(target)
}

/// The picked subset of `order`, in `order`'s order (each entry at
/// most once). Materialising a `HashSet` selection by iterating the
/// set gave playlist additions a random, run-dependent order
/// instead of the order the picker/library showed them in.
pub fn ordered_selection<T: Eq + std::hash::Hash + Clone>(
    order: &[T],
    picked: &std::collections::HashSet<T>,
) -> Vec<T> {
    let mut seen: std::collections::HashSet<&T> = std::collections::HashSet::new();
    order
        .iter()
        .filter(|item| picked.contains(*item) && seen.insert(*item))
        .cloned()
        .collect()
}

/// Keep the live queue in step when a track is removed from the
/// playlist that is playing. Provenance is the queue base: only
/// when it is exactly the playlist's existing tracks before the
/// removal (`existing_before`) does the removal touch the queue —
/// the same rule `move_in_playlist` uses for reordering, so an
/// unrelated queue is never disturbed. Removing the playing track
/// itself (its sole copy) leaves queue and base untouched (it
/// keeps playing; the base must still contain it or un-shuffling
/// would lose its position); removing another copy of it syncs
/// like any other removal. Unlike reordering (meaningless under shuffle), a
/// removal applies to every queue shape derived from this
/// playlist: the entry leaves the shuffled/rotated queue too
/// (one occurrence, never the playing position, `queue_pos`
/// shifted when it sat before it), and the base always loses it
/// so un-shuffling cannot resurrect it.
/// Returns true when the base was synced.
pub fn sync_queue_after_playlist_remove<T: PartialEq + Clone>(
    queue: &mut Vec<T>,
    queue_pos: &mut usize,
    base: &mut Vec<T>,
    existing_before: &[T],
    index: usize,
    removed: &T,
    current: Option<&T>,
) -> bool {
    if current.is_none() {
        return false;
    }
    if base.as_slice() != existing_before || existing_before.get(index) != Some(removed) {
        return false;
    }
    // Removing the playing track itself never disturbs playback —
    // but a playlist may hold the same track twice, and removing
    // the *other* copy must still sync (value equality alone used
    // to refuse, leaving the removed copy in queue and base to
    // play again / resurrect on un-shuffle). Only a sole copy is
    // necessarily the playing one.
    if current == Some(removed)
        && existing_before
            .iter()
            .filter(|path| *path == removed)
            .count()
            < 2
    {
        return false;
    }
    // Remove one occurrence that is not the playing position. An
    // exact-order queue knows which copy was removed (`index`):
    // taking the first matching copy instead reordered the queue
    // around duplicates ("x a b a" minus the last "a" became
    // "x b a", changing up-next). A shuffled/rotated queue cannot
    // tell copies apart, so any non-playing copy goes.
    let exact_index = (queue.as_slice() == existing_before && index != *queue_pos).then_some(index);
    if let Some(queue_index) = exact_index.or_else(|| {
        queue
            .iter()
            .enumerate()
            .position(|(i, path)| i != *queue_pos && path == removed)
    }) {
        queue.remove(queue_index);
        if *queue_pos > queue_index {
            *queue_pos -= 1;
        }
    }
    base.remove(index);
    true
}

/// Keep the live queue in step when tracks are added to the
/// playlist that is playing (same base-provenance rule as
/// `sync_queue_after_playlist_remove`): newly added existing
/// tracks append to the base and to the end of the queue, so they
/// appear in "up next" and un-shuffling keeps them. An empty
/// `existing_before` never syncs — a just-created/imported
/// playlist must not adopt (or be adopted by) an empty base.
/// Returns true when synced.
pub fn sync_queue_after_playlist_add<T: PartialEq + Clone>(
    queue: &mut Vec<T>,
    base: &mut Vec<T>,
    existing_before: &[T],
    added: &[T],
    has_current: bool,
) -> bool {
    if !has_current || queue.is_empty() || existing_before.is_empty() || added.is_empty() {
        return false;
    }
    if base.as_slice() != existing_before {
        return false;
    }
    base.extend(added.iter().cloned());
    queue.extend(added.iter().cloned());
    true
}

/// How long the UI may sleep before the next repaint while playing.
/// Normally 120 ms (position/spectrum). In the last ~2 s of a track
/// with a known duration the delay halves towards the expected end,
/// so track-end is detected within ~10-60 ms instead of up to a full
/// 120 ms tick — that detection lag was the largest single piece of
/// the audible gap between tracks. Unknown duration keeps 120 ms.
pub fn end_repaint_delay_ms(remaining_seconds: Option<f64>) -> u64 {
    match remaining_seconds {
        Some(remaining) if remaining.is_finite() && remaining < 2.0 => {
            // Halving: each wake-up re-estimates from the real
            // position, so an inaccurate duration cannot overshoot
            // the end by more than the final ~10 ms step.
            ((remaining.max(0.0) * 500.0) as u64).clamp(10, 120)
        }
        _ => 120,
    }
}

/// Sanitize a seek target (seconds) against the track duration.
/// Non-finite / negative targets become 0 (or the end, for +infinity with
/// a known duration); unknown-duration targets are capped at 30 days so a
/// corrupted restored position can never make `Duration::from_secs_f64`
/// panic or overflow.
pub fn seek_target(seconds: f64, duration: f64) -> f64 {
    const MAX_UNKNOWN_SEEK: f64 = 30.0 * 24.0 * 3600.0;
    let known_duration = if duration.is_finite() && duration > 0.0 {
        Some(duration)
    } else {
        None
    };
    if seconds.is_nan() || seconds == f64::NEG_INFINITY {
        return 0.0;
    }
    if seconds == f64::INFINITY {
        return known_duration.unwrap_or(MAX_UNKNOWN_SEEK);
    }
    seconds.clamp(0.0, known_duration.unwrap_or(MAX_UNKNOWN_SEEK))
}

/// Shuffle and Repeat are mutually exclusive. Deterministic resolution for
/// persisted settings that somehow have both on: shuffle wins, repeat is
/// switched off.
pub fn resolve_shuffle_repeat(shuffle: bool, repeat: bool) -> (bool, bool) {
    if shuffle && repeat {
        (true, false)
    } else {
        (shuffle, repeat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_is_case_and_accent_insensitive() {
        let cafe = normalize("Café Sonata Schubert");
        let midnight = normalize("Midnight Jazz");
        assert!(matches(&cafe, "CAFE"));
        assert!(matches(&midnight, "jAzZ"));
        assert!(!matches(&cafe, "jazz"));
        assert!(matches(&cafe, "  "));
        // Prepared form (stored haystack + once-prepared query) agrees.
        let haystack = normalize_query("Café Sonata Schubert");
        assert!(matches_prepared(&haystack, &normalize_query("cafe sonata")));
        assert!(!matches_prepared(&haystack, &normalize_query("jazz")));
        assert!(matches_prepared(&haystack, ""));
    }

    #[test]
    fn search_tokens_match_in_any_order_and_punctuation_only_matches_nothing() {
        // Title stored before artist; the natural artist-first query
        // must still match (token AND, not one concatenated string).
        let haystack = normalize_query("Snowman Sia Everyday Is Christmas");
        assert!(prepare_query("sia snowman").matches(&haystack));
        assert!(prepare_query("christmas sia").matches(&haystack));
        assert!(!prepare_query("sia jazz").matches(&haystack));
        // Punctuation between tokens is ignored, as before.
        assert!(prepare_query("sia - snowman").matches(&haystack));
        // Punctuation-only is a real (unmatchable) query, not "show all".
        assert!(!prepare_query("!!!").matches(&haystack));
        assert!(!prepare_query(" - ").matches(&haystack));
        // Blank / invisible-only still means "no filter".
        assert!(prepare_query("").is_empty());
        assert!(prepare_query("  \u{200c} ").matches(&haystack));
    }

    #[test]
    fn sort_key_orders_numbers_naturally() {
        let mut titles = vec!["Track 10", "Track 2", "Track 1", "track 02b", "Track 2a"];
        titles.sort_by_cached_key(|t| sort_key(t));
        assert_eq!(
            titles,
            vec!["Track 1", "Track 2", "Track 2a", "track 02b", "Track 10"]
        );
        // Persian digits fold before padding; accents/case fold too.
        assert!(sort_key("آهنگ ۲") < sort_key("آهنگ ۱۰"));
        assert_eq!(sort_key("Café"), sort_key("cafe"));
        assert!(sort_key("Song 9") < sort_key("Song 10"));
        assert!(sort_key("A") < sort_key("B"));
        // Leading zeros and very long digit runs (past the stack
        // buffer and the 20-digit pad width) keep natural order.
        assert_eq!(sort_key("Track 007"), sort_key("Track 7"));
        assert_eq!(sort_key("Track 000"), sort_key("Track 0"));
        assert!(
            sort_key("Take 99999999999999999999999999")
                < sort_key("Take 100000000000000000000000000")
        );
        assert_eq!(sort_key("A1B22C333"), "a0011b00222c003333");
        // Digit runs past the 3-digit length prefix stay numeric:
        // 999 digits < 1000 digits < 1001 digits, however the
        // digits themselves compare.
        let run = |digits: usize, first: char| {
            let mut title = String::from("Take ");
            title.push(first);
            title.push_str(&"0".repeat(digits - 1));
            title
        };
        assert!(sort_key(&run(999, '9')) < sort_key(&run(1000, '1')));
        assert!(sort_key(&run(1000, '9')) < sort_key(&run(1001, '1')));
        assert!(sort_key(&run(1000, '1')) < sort_key(&run(1000, '2')));
    }

    #[test]
    fn shuffle_slice_is_a_permutation() {
        let mut items: Vec<u32> = (0..100).collect();
        shuffle_slice(&mut items);
        let mut sorted = items.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..100).collect::<Vec<u32>>());
        // Degenerate sizes must not panic.
        shuffle_slice(&mut Vec::<u32>::new());
        shuffle_slice(&mut [1u32]);
    }

    #[test]
    fn playlist_selection_removes_deselected_and_duplicates() {
        assert_eq!(
            reconcile_track_ids(&["a", "missing", "a"], &["b", "a"]),
            vec!["a", "b"]
        );
        assert_eq!(
            reconcile_track_ids(&["a"], &[] as &[&str]),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn shuffle_keeps_selected_first_without_mutating_order() {
        let ids = vec!["a", "b", "c", "d"];
        let queue = make_queue(&ids, Some(&"c"), true);
        assert_eq!(queue[0], "c");
        let mut sorted = queue.clone();
        sorted.sort();
        assert_eq!(sorted, vec!["a", "b", "c", "d"]);
        assert_eq!(ids, vec!["a", "b", "c", "d"]);
        // Unshuffled queue preserves order after the first track.
        assert_eq!(
            make_queue(&ids, Some(&"b"), false),
            vec!["b", "a", "c", "d"]
        );
    }

    #[test]
    fn duration_formatting_handles_invalid_and_long() {
        assert_eq!(format_time(f64::NAN), "0:00");
        assert_eq!(format_time(-5.0), "0:00");
        assert_eq!(format_time(61.8), "1:01");
        assert_eq!(format_time(3661.0), "1:01:01");
    }

    #[test]
    fn search_folds_non_decomposing_letters_and_invisibles() {
        // Letters NFKD leaves alone must still fold for search
        // and sort, in both directions and either case.
        assert!(matches(&normalize("Stra\u{00df}e"), "strasse"));
        assert!(matches(&normalize("STRASSE"), "stra\u{00df}e"));
        assert!(matches(&normalize("\u{00c6}sop"), "aesop"));
        assert!(matches(&normalize("\u{0152}uvre"), "oeuvre"));
        assert!(matches(&normalize("S\u{00f8}ren"), "soren"));
        assert!(matches(&normalize("\u{0141}\u{00f3}d\u{017a}"), "lodz"));
        assert_eq!(sort_key("Stra\u{00df}e"), sort_key("Strasse"));
        // Zero-width / soft-hyphen / BOM characters in a tag must
        // not stop an otherwise identical query matching.
        assert!(matches(&normalize("Snow\u{200b}man"), "snowman"));
        assert!(matches(&normalize("Snow\u{00ad}man"), "snowman"));
        assert!(matches(&normalize("\u{feff}Snowman"), "snowman"));
        // Invisible-only labels are blank, however they are spelled.
        for blank in [
            "\u{200b}",
            "\u{2060}",
            "\u{00ad}",
            "\u{202e}",
            "\u{2066}\u{2069}",
            "\u{fe0f}",  // variation selector alone
            "\u{e0100}", // supplementary variation selector
            "\u{e0041}", // tag character
            "\u{3164}",  // Hangul filler
            " \u{200b} ",
            "\u{1}\u{7f}",     // control characters only
            "\u{301}\u{20d0}", // combining marks with no base
        ] {
            assert!(is_effectively_blank(blank), "{blank:?} must be blank");
        }
        assert!(!is_effectively_blank("a\u{200b}"));
        assert!(!is_effectively_blank("\u{2764}\u{fe0f}"));
    }

    #[test]
    fn format_bytes_promotes_at_unit_boundaries() {
        assert_eq!(format_bytes(0), "Audio"); // unknown-size sentinel
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1 KB");
        assert_eq!(format_bytes(1024 * 1024 - 1), "1.0 MB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(1024 * 1024 * 1024 - 1), "1.0 GB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
        assert_eq!(format_bytes(1024 * 1024 * 1024 * 1024 - 1), "1.0 TB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024 * 1024 / 2), "1.5 TB");
    }

    #[test]
    fn master_volume_is_clamped() {
        assert_eq!(clamp_volume(35.0), 35);
        assert_eq!(clamp_volume(120.0), 100);
        assert_eq!(clamp_volume(-4.0), 0);
        assert_eq!(clamp_volume(f64::NAN), 80);
    }

    #[test]
    fn unsafe_label_chars_never_survive_filename_labels() {
        // Bidi override / isolate and line/paragraph separators are
        // not `is_control`, but they reorder shaped runs and break
        // label rows (and exported .m3u8 lines): cleaners map them
        // to spaces. ZWNJ (Persian orthography) must survive.
        for c in [
            '\u{202e}', '\u{2066}', '\u{202a}', '\u{061c}', '\u{2028}', '\u{2029}',
        ] {
            assert!(is_unsafe_label_char(c), "{c:?}");
        }
        assert!(!is_unsafe_label_char('\u{200c}'));
        let (artist, title) = split_artist_title("Sia\u{202e} - Snow\u{2028}man\u{2069}");
        assert_eq!(artist, "Sia");
        assert_eq!(title, "Snow man");
        assert!(!artist.chars().any(is_unsafe_label_char));
        assert!(!title.chars().any(is_unsafe_label_char));
    }

    #[test]
    fn artist_title_split() {
        assert_eq!(
            split_artist_title("Schubert - Cafe Sonata"),
            ("Schubert".to_string(), "Cafe Sonata".to_string())
        );
        assert_eq!(
            split_artist_title("Midnight"),
            ("Local audio".to_string(), "Midnight".to_string())
        );
        // Distributor suffixes go; look-alike title words stay.
        assert_eq!(
            split_artist_title("Sia - Snowman (Official Audio)").1,
            "Snowman"
        );
        assert_eq!(
            split_artist_title("Sia - Snowman (Lyric Video)").1,
            "Snowman"
        );
        assert_eq!(
            split_artist_title("Artist - Officially Yours (Live Audio)").1,
            "Officially Yours (Live Audio)"
        );
        // Distributor markers with real title text after them are
        // part of the name, not a suffix to truncate at.
        assert_eq!(
            split_artist_title("Sia - Snowman (Official Audio) [Remix]").1,
            "Snowman (Official Audio) [Remix]"
        );
        assert_eq!(
            split_artist_title("Artist - Song (Lyrics) - Live").1,
            "Song (Lyrics) - Live"
        );
        assert_eq!(
            split_artist_title("Artist - Song (musicdel.ir remix)").1,
            "Song (musicdel.ir remix)"
        );
        // ...while the trailing forms still strip.
        assert_eq!(split_artist_title("Artist - Song [musicdel.ir]").1, "Song");
    }
    #[test]
    fn queue_next_previous_wrap_and_single_track() {
        // Library / favorites / playlist / search-filtered views all reduce
        // to an ordered queue; transitions must wrap at both ends.
        assert_eq!(wrapped_index(5, 4, 1), Some(0));
        assert_eq!(wrapped_index(5, 0, -1), Some(4));
        assert_eq!(wrapped_index(5, 2, 1), Some(3));
        assert_eq!(wrapped_index(5, 2, -1), Some(1));
        assert_eq!(wrapped_index(1, 0, 1), Some(0));
        assert_eq!(wrapped_index(1, 0, -1), Some(0));
        assert_eq!(wrapped_index(0, 0, 1), None);
    }

    #[test]
    fn queue_candidates_skip_missing_in_order() {
        // Next from 0 in a 5-track queue tries 1,2,3,4 (never itself).
        assert_eq!(move_candidates(5, 0, 1), vec![1, 2, 3, 4]);
        // Next from the last track wraps.
        assert_eq!(move_candidates(5, 4, 1), vec![0, 1, 2, 3]);
        // Previous from 0 wraps backwards.
        assert_eq!(move_candidates(5, 0, -1), vec![4, 3, 2, 1]);
        assert_eq!(move_candidates(5, 2, -1), vec![1, 0, 4, 3]);
        // Single track: restart itself; empty: nothing.
        assert_eq!(move_candidates(1, 0, 1), vec![0]);
        assert_eq!(move_candidates(1, 0, -1), vec![0]);
        assert!(move_candidates(0, 0, 1).is_empty());
        // Simulated missing-file skip: tracks 1 and 2 missing, next from 0
        // must land on 3.
        let exists = [true, false, false, true, true];
        let landed = move_candidates(5, 0, 1).into_iter().find(|&i| exists[i]);
        assert_eq!(landed, Some(3));
        let landed_prev = move_candidates(5, 3, -1).into_iter().find(|&i| exists[i]);
        assert_eq!(landed_prev, Some(0));
    }

    #[test]
    fn previous_restarts_after_three_seconds() {
        assert_eq!(previous_action(0.0), PreviousAction::Previous);
        assert_eq!(previous_action(3.0), PreviousAction::Previous);
        assert_eq!(previous_action(3.1), PreviousAction::Restart);
        assert_eq!(previous_action(120.0), PreviousAction::Restart);
    }

    #[test]
    fn auto_advance_stops_at_queue_end() {
        assert_eq!(auto_advance_index(5, 0), Some(1));
        assert_eq!(auto_advance_index(5, 4), None);
        assert_eq!(auto_advance_index(1, 0), None);
        assert_eq!(auto_advance_index(0, 0), None);
    }
    #[test]
    fn shuffle_and_repeat_are_mutually_exclusive() {
        assert_eq!(resolve_shuffle_repeat(true, true), (true, false));
        assert_eq!(resolve_shuffle_repeat(true, false), (true, false));
        assert_eq!(resolve_shuffle_repeat(false, true), (false, true));
        assert_eq!(resolve_shuffle_repeat(false, false), (false, false));
    }
    #[test]
    fn search_matches_persian_arabic_variants() {
        // Arabic ي/ك in metadata, Persian ی/ک in the query (and vice versa).
        let arabic = normalize("يك آهنگ");
        assert!(matches(&arabic, "یک"));
        let persian = normalize("می‌خواهم");
        assert!(matches(&persian, "ميخواهم")); // Arabic ي, no ZWNJ
        assert!(matches(&normalize("سَلام"), "سلام")); // vowel mark stripped
        assert!(matches(&normalize("İstanbul"), "istanbul"));
        assert!(matches(&normalize("می‌خواهم"), "می خواهم"));
        assert!(matches(&normalize("Cafe  Sonata"), "cafe sonata"));
        // Punctuation in the title/file name must not block the
        // natural query (and vice versa).
        assert!(matches(&normalize("Spider-Man"), "spider man"));
        assert!(matches(&normalize("Don't Stop"), "dont stop"));
        assert!(matches(&normalize("sia-snowman-live.mp3"), "snowman live"));
        assert!(matches(&normalize("AC/DC"), "ac dc"));
        assert!(matches(&normalize("«مرغ سحر»"), "مرغ سحر"));
        assert!(matches(&normalize("Song (Live)"), "song live"));
        // Persian / Arabic-Indic digits fold to ASCII both ways.
        assert!(matches(&normalize("آهنگ ۱۲۳"), "123"));
        assert!(matches(&normalize("Track 123"), "١٢٣"));
        // Presentation-form / ligature tag text matches typed letters.
        assert!(matches(&normalize("ﬁnal"), "final"));
        // Hamza/madda spellings match the plain Persian query.
        assert!(matches(&normalize("\u{622}\u{628}"), "\u{627}\u{628}"));
        assert!(matches(
            &normalize("\u{645}\u{624}\u{645}\u{646}"),
            "\u{645}\u{648}\u{645}\u{646}"
        ));
        assert!(matches(
            &normalize("\u{631}\u{626}\u{6cc}\u{633}"),
            "\u{631}\u{6cc}\u{6cc}\u{633}"
        ));
        // Qur'anic annotation marks do not block the plain query.
        assert!(matches(
            &normalize("\u{633}\u{644}\u{627}\u{645}\u{6d6}"),
            "\u{633}\u{644}\u{627}\u{645}"
        ));
    }

    #[test]
    fn seek_target_sanitizes_extremes() {
        assert_eq!(seek_target(30.0, 100.0), 30.0);
        assert_eq!(seek_target(300.0, 100.0), 100.0);
        assert_eq!(seek_target(-5.0, 100.0), 0.0);
        assert_eq!(seek_target(f64::NAN, 100.0), 0.0);
        assert_eq!(seek_target(f64::NEG_INFINITY, 0.0), 0.0);
        assert_eq!(seek_target(f64::INFINITY, 100.0), 100.0);
        // Unknown duration: huge/corrupt positions are capped, never panic.
        assert!(seek_target(1e30, 0.0) <= 30.0 * 24.0 * 3600.0);
        assert!(seek_target(f64::INFINITY, f64::NAN).is_finite());
        assert_eq!(seek_target(42.0, f64::NAN), 42.0);
    }

    #[test]
    fn queue_and_index_extremes_do_not_panic_or_drop_duplicates() {
        assert_eq!(
            wrapped_index(5, usize::MAX, isize::MIN).map(|i| i < 5),
            Some(true)
        );
        assert_eq!(auto_advance_index(5, usize::MAX), None);
        // Duplicate entries: only the selected occurrence moves to front.
        assert_eq!(
            make_queue(&["a", "b", "a"], Some(&"a"), false),
            vec!["a", "b", "a"]
        );
        assert_eq!(previous_action(f64::NAN), PreviousAction::Previous);
    }

    #[test]
    fn filename_fallback_cleanup() {
        assert_eq!(
            split_artist_title("01. Sia - Snowman"),
            ("Sia".to_string(), "Snowman".to_string())
        );
        assert_eq!(
            split_artist_title("02 - Jane - The Long Faces"),
            ("Jane".to_string(), "The Long Faces".to_string())
        );
        assert_eq!(
            split_artist_title("Tame Impala-Let It Happen -musicdel.ir"),
            (
                "Local audio".to_string(),
                "Tame Impala-Let It Happen".to_string()
            )
        );
        assert_eq!(
            split_artist_title("Sia - Snowman (Official Audio)"),
            ("Sia".to_string(), "Snowman".to_string())
        );
        assert_eq!(
            split_artist_title("Midnight"),
            ("Local audio".to_string(), "Midnight".to_string())
        );
        // 'İ' lowercases to two chars; suffix stripping must not mis-truncate.
        assert_eq!(
            split_artist_title("İstanbul - Song -musicdel.ir"),
            ("İstanbul".to_string(), "Song".to_string())
        );
    }

    #[test]
    fn move_item_swaps_neighbours_and_respects_edges() {
        let mut items = vec!["a", "b", "c"];
        assert_eq!(move_item(&mut items, 1, -1), Some(0));
        assert_eq!(items, vec!["b", "a", "c"]);
        assert_eq!(move_item(&mut items, 0, 1), Some(1));
        assert_eq!(items, vec!["a", "b", "c"]);
        // Edges / invalid input: no change, no panic.
        assert_eq!(move_item(&mut items, 0, -1), None);
        assert_eq!(move_item(&mut items, 2, 1), None);
        assert_eq!(move_item(&mut items, 3, -1), None);
        assert_eq!(move_item(&mut items, 1, 0), None);
        assert_eq!(move_item(&mut items, 1, isize::MIN), None);
        assert_eq!(items, vec!["a", "b", "c"]);
        let mut empty: Vec<i32> = Vec::new();
        assert_eq!(move_item(&mut empty, 0, 1), None);
    }

    #[test]
    fn ordered_selection_keeps_display_order_not_hash_order() {
        let order = vec!["a", "b", "c", "d", "e"];
        let picked: std::collections::HashSet<&str> = ["e", "b", "d"].into_iter().collect();
        assert_eq!(ordered_selection(&order, &picked), vec!["b", "d", "e"]);
        // Duplicates in the order list appear once; empty picks stay empty.
        assert_eq!(ordered_selection(&["a", "a", "b"], &picked), vec!["b"]);
        assert_eq!(ordered_selection(&["x", "y"], &picked), Vec::<&str>::new());
        let picked_a: std::collections::HashSet<&str> = ["a"].into_iter().collect();
        assert_eq!(ordered_selection(&["a", "a", "b"], &picked_a), vec!["a"]);
    }

    #[test]
    fn playlist_remove_syncs_only_the_playing_playlists_queue() {
        // Exact-order queue: entry goes, position shifts left past it.
        let existing = vec!["a", "b", "c", "d"];
        let mut queue = existing.clone();
        let mut base = existing.clone();
        let mut pos = 2; // playing "c"
        assert!(sync_queue_after_playlist_remove(
            &mut queue,
            &mut pos,
            &mut base,
            &existing,
            0,
            &"a",
            Some(&"c")
        ));
        assert_eq!(queue, vec!["b", "c", "d"]);
        assert_eq!(base, vec!["b", "c", "d"]);
        assert_eq!(pos, 1);
        assert_eq!(queue[pos], "c");
        // Removing an upcoming track: position unchanged.
        assert!(sync_queue_after_playlist_remove(
            &mut queue,
            &mut pos,
            &mut base,
            &["b", "c", "d"],
            2,
            &"d",
            Some(&"c")
        ));
        assert_eq!(queue, vec!["b", "c"]);
        assert_eq!(pos, 1);
        // Shuffled queue: the entry leaves it too (a removed track
        // must not still play), and the base loses it so
        // un-shuffling cannot resurrect it.
        let mut shuffled = vec!["c", "a", "b"];
        let mut base2 = vec!["a", "b", "c"];
        let mut pos2 = 0;
        assert!(sync_queue_after_playlist_remove(
            &mut shuffled,
            &mut pos2,
            &mut base2,
            &["a", "b", "c"],
            0,
            &"a",
            Some(&"c")
        ));
        assert_eq!(shuffled, vec!["c", "b"]);
        assert_eq!(base2, vec!["b", "c"]);
        // Duplicates: removing the second "a" from an exact-order
        // queue removes that copy, not the first (up-next order
        // around the copies is preserved).
        let existing_dup = vec!["x", "a", "b", "a"];
        let mut queue_dup = existing_dup.clone();
        let mut base_dup = existing_dup.clone();
        let mut pos_dup = 2; // playing "b"
        assert!(sync_queue_after_playlist_remove(
            &mut queue_dup,
            &mut pos_dup,
            &mut base_dup,
            &existing_dup,
            3,
            &"a",
            Some(&"b")
        ));
        assert_eq!(queue_dup, vec!["x", "a", "b"]);
        assert_eq!(base_dup, vec!["x", "a", "b"]);
        assert_eq!(pos_dup, 2);
        // Removing the non-playing copy of the playing track syncs
        // too; only a sole copy is the playing one (below).
        let existing_dup2 = vec!["a", "b", "a"];
        let mut queue_dup2 = existing_dup2.clone();
        let mut base_dup2 = existing_dup2.clone();
        let mut pos_dup2 = 0; // playing the first "a"
        assert!(sync_queue_after_playlist_remove(
            &mut queue_dup2,
            &mut pos_dup2,
            &mut base_dup2,
            &existing_dup2,
            2,
            &"a",
            Some(&"a")
        ));
        assert_eq!(queue_dup2, vec!["a", "b"]);
        assert_eq!(base_dup2, vec!["a", "b"]);
        assert_eq!(pos_dup2, 0);
        // Removing the playing track, an unrelated queue, a stale
        // index, or nothing playing: no sync at all.
        for (index, removed, current) in [
            (2, "c", Some("c")),
            (0, "a", None),
            (9, "a", Some("c")),
            (0, "b", Some("c")),
        ] {
            let mut q = vec!["a", "b", "c"];
            let mut b = q.clone();
            let mut p = 2;
            assert!(!sync_queue_after_playlist_remove(
                &mut q,
                &mut p,
                &mut b,
                &["a", "b", "c"],
                index,
                &removed,
                current.as_ref()
            ));
            assert_eq!(q, vec!["a", "b", "c"]);
            assert_eq!(b, vec!["a", "b", "c"]);
            assert_eq!(p, 2);
        }
        let mut q = vec!["x", "y"];
        let mut b = q.clone();
        let mut p = 0;
        assert!(!sync_queue_after_playlist_remove(
            &mut q,
            &mut p,
            &mut b,
            &["a", "b", "c"],
            0,
            &"a",
            Some(&"x")
        ));
        assert_eq!(q, vec!["x", "y"]);
    }

    #[test]
    fn playlist_add_syncs_only_the_playing_playlists_queue() {
        let mut queue = vec!["b", "a"]; // shuffled order of the playlist
        let mut base = vec!["a", "b"];
        assert!(sync_queue_after_playlist_add(
            &mut queue,
            &mut base,
            &["a", "b"],
            &["c", "d"],
            true
        ));
        assert_eq!(queue, vec!["b", "a", "c", "d"]);
        assert_eq!(base, vec!["a", "b", "c", "d"]);
        // Unrelated base, empty playlist-before, nothing playing,
        // empty queue, or nothing actually added: untouched.
        for (existing, added, has_current) in [
            (vec!["x", "y"], vec!["c"], true),
            (vec![], vec!["c"], true),
            (vec!["a", "b"], vec!["c"], false),
            (vec!["a", "b"], vec![], true),
        ] {
            let mut q = vec!["a", "b"];
            let mut b = q.clone();
            assert!(!sync_queue_after_playlist_add(
                &mut q,
                &mut b,
                &existing,
                &added,
                has_current
            ));
            assert_eq!(q, vec!["a", "b"]);
            assert_eq!(b, vec!["a", "b"]);
        }
        let mut q: Vec<&str> = Vec::new();
        let mut b = vec!["a"];
        assert!(!sync_queue_after_playlist_add(
            &mut q,
            &mut b,
            &["a"],
            &["c"],
            true
        ));
        assert!(q.is_empty());
    }

    #[test]
    fn next_queue_index_matches_auto_advance_and_repeat() {
        assert_eq!(next_queue_index(5, 2, false), Some(3));
        assert_eq!(next_queue_index(5, 4, false), None);
        assert_eq!(next_queue_index(5, 4, true), Some(4));
        assert_eq!(next_queue_index(1, 0, true), Some(0));
        assert_eq!(next_queue_index(0, 0, true), None);
        assert_eq!(next_queue_index(5, 9, true), None);
    }

    #[test]
    fn end_repaint_delay_tightens_near_track_end() {
        assert_eq!(end_repaint_delay_ms(None), 120);
        assert_eq!(end_repaint_delay_ms(Some(60.0)), 120);
        assert_eq!(end_repaint_delay_ms(Some(2.0)), 120);
        assert_eq!(end_repaint_delay_ms(Some(0.24)), 120);
        assert_eq!(end_repaint_delay_ms(Some(0.1)), 50);
        assert_eq!(end_repaint_delay_ms(Some(0.01)), 10);
        assert_eq!(end_repaint_delay_ms(Some(0.0)), 10);
        assert_eq!(end_repaint_delay_ms(Some(-3.0)), 10);
        assert_eq!(end_repaint_delay_ms(Some(f64::NAN)), 120);
        assert_eq!(end_repaint_delay_ms(Some(f64::INFINITY)), 120);
    }

    /// Deterministic xorshift64* for the property/fuzz tests below:
    /// same inputs on every run/platform, no extra dependency.
    struct Fuzz(u64);
    impl Fuzz {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
        fn f64_bits(&mut self) -> f64 {
            f64::from_bits(self.next())
        }
    }

    #[test]
    fn fuzz_search_normalization_is_idempotent_and_token_matching() {
        // Alphabet stressing the folding rules: accents, Arabic/Persian
        // variants, vowel marks, ZWNJ/ZWJ/tatweel, both digit blocks,
        // ligatures, dotted capital I, controls, emoji, whitespace.
        let alphabet: Vec<char> = "aAbBzZ09 éèİﬁﬀيكیکهةأإسلام‌‍ـًَٰ۱۲۳١٢٣\t\n\u{00a0}\u{202f}🎵-_'"
            .chars()
            .collect();
        let mut rng = Fuzz(0x5eed_0001);
        for _ in 0..4_000 {
            let len = rng.below(40);
            let text: String = (0..len)
                .map(|_| alphabet[rng.below(alphabet.len())])
                .collect();
            let once = normalize(&text);
            assert_eq!(normalize(&once), once, "normalize not idempotent: {text:?}");
            let compact = normalize_query(&text);
            assert!(!compact.chars().any(|c| c.is_whitespace()));
            assert!(!compact.chars().any(is_search_punctuation));
            assert_eq!(normalize_query(&compact), compact);
            // Whitespace-only and empty queries match everything.
            assert!(matches_prepared(&compact, ""));
            assert!(matches(&once, "  \t "));
            // A query that is a whole token of the title must match.
            let tokens = ["Café", "سلام", "می‌خواهم", "Track123", "İstanbul", "ﬁnal"];
            let title = format!(
                "{} {} {}",
                tokens[rng.below(tokens.len())],
                tokens[rng.below(tokens.len())],
                tokens[rng.below(tokens.len())]
            );
            let query = tokens[rng.below(tokens.len())];
            if title.contains(query) {
                assert!(matches(&normalize(&title), query), "{title:?} vs {query:?}");
            }
        }
    }

    #[test]
    fn fuzz_split_artist_title_never_yields_blank_or_control_labels() {
        let pieces = [
            "Sia",
            " - ",
            "01. ",
            "02 - ",
            "(Official Audio)",
            "-musicdel.ir",
            "\u{1}",
            "\u{200c}",
            " ",
            "-",
            "🎵",
            "İstanbul",
            "x".repeat(50).leak() as &str,
            "\t",
            "()",
            "(lyrics)",
            "..",
            "a",
        ];
        let mut rng = Fuzz(0x5eed_0002);
        for _ in 0..4_000 {
            let stem: String = (0..rng.below(6))
                .map(|_| pieces[rng.below(pieces.len())])
                .collect();
            let (artist, title) = split_artist_title(&stem);
            assert!(!artist.trim().is_empty(), "blank artist for {stem:?}");
            assert!(!title.trim().is_empty(), "blank title for {stem:?}");
            assert!(
                !artist.chars().any(|c| c.is_control()) && !title.chars().any(|c| c.is_control()),
                "control chars survive for {stem:?}: {artist:?} {title:?}"
            );
        }
        // Control/ZWNJ-only sides fall back instead of blank labels.
        assert_eq!(split_artist_title("Sia - \u{1}").1, "Sia -");
        assert!(!split_artist_title("\u{200c} - Song").0.trim().is_empty());
    }

    #[test]
    fn fuzz_queue_and_numeric_helpers_stay_in_bounds() {
        let mut rng = Fuzz(0x5eed_0003);
        for _ in 0..4_000 {
            // Numeric helpers on raw bit patterns (NaN/inf/subnormal/huge).
            let v = rng.f64_bits();
            let w = rng.f64_bits();
            assert!(clamp_volume(v) <= 100);
            let seek = seek_target(v, w);
            assert!(seek.is_finite() && seek >= 0.0, "seek {v} {w} -> {seek}");
            if w.is_finite() && w > 0.0 {
                assert!(seek <= w);
            } else {
                assert!(seek <= 30.0 * 24.0 * 3600.0);
            }
            assert!((10..=120).contains(&end_repaint_delay_ms(Some(v))));
            let time = format_time(v);
            assert!(time.contains(':'), "format_time({v}) = {time}");
            assert!(!format_bytes(rng.next()).is_empty());
            let _ = previous_action(v);

            // Queue index helpers.
            let len = rng.below(12);
            let pos = if rng.below(8) == 0 {
                usize::MAX
            } else {
                rng.below(16)
            };
            let offset = [isize::MIN, -3, -1, 0, 1, 3, isize::MAX][rng.below(7)];
            match wrapped_index(len, pos, offset) {
                Some(i) => assert!(len > 0 && i < len),
                None => assert_eq!(len, 0),
            }
            if len > 0 && pos < len {
                let candidates = move_candidates(len, pos, offset);
                let mut sorted = candidates.clone();
                sorted.sort_unstable();
                sorted.dedup();
                assert_eq!(sorted.len(), candidates.len(), "dup candidates");
                assert!(candidates.iter().all(|&i| i < len));
                if len == 1 {
                    assert_eq!(candidates, vec![0]);
                } else {
                    assert_eq!(candidates.len(), len - 1);
                    assert!(!candidates.contains(&pos));
                }
            }
            assert_eq!(next_queue_index(len, pos, true), (pos < len).then_some(pos));
            assert_eq!(
                auto_advance_index(len, pos),
                pos.checked_add(1).filter(|n| *n < len)
            );

            // move_item: None leaves the list untouched, Some swaps.
            let mut items: Vec<u32> = (0..len as u32).collect();
            let before = items.clone();
            let delta = [isize::MIN, -2, -1, 0, 1, 2, isize::MAX][rng.below(7)];
            match move_item(&mut items, pos, delta) {
                None => assert_eq!(items, before),
                Some(to) => {
                    assert_eq!(items[to], before[pos]);
                    assert_eq!(items[pos], before[to]);
                    let mut a = items.clone();
                    let mut b = before.clone();
                    a.sort_unstable();
                    b.sort_unstable();
                    assert_eq!(a, b);
                }
            }

            // reconcile / make_queue / shuffle are permutations/subsets.
            let pool: Vec<u32> = (0..8).collect();
            let pick = |rng: &mut Fuzz| -> Vec<u32> {
                (0..rng.below(10))
                    .map(|_| pool[rng.below(pool.len())])
                    .collect()
            };
            let existing = pick(&mut rng);
            let selected = pick(&mut rng);
            let reconciled = reconcile_track_ids(&existing, &selected);
            let mut dedup = reconciled.clone();
            dedup.sort_unstable();
            dedup.dedup();
            assert_eq!(dedup.len(), reconciled.len(), "reconcile dup");
            assert!(reconciled.iter().all(|id| selected.contains(id)));
            // Every selected id appears exactly once.
            for id in &selected {
                assert_eq!(reconciled.iter().filter(|r| *r == id).count(), 1);
            }
            let first = pool[rng.below(pool.len())];
            let queue = make_queue(&existing, Some(&first), rng.below(2) == 0);
            let mut a = queue.clone();
            let mut b = existing.clone();
            a.sort_unstable();
            b.sort_unstable();
            assert_eq!(a, b, "make_queue must keep the same multiset");
            if existing.contains(&first) {
                assert_eq!(queue[0], first);
            }
            let mut shuffled = existing.clone();
            shuffle_slice(&mut shuffled);
            shuffled.sort_unstable();
            assert_eq!(shuffled, b);
        }
    }

    #[test]
    fn unmute_target_tracks_last_audible_level() {
        // Mute at 37, unmute returns to 37.
        assert_eq!(volume_before_mute_after_set(80, 37), 37);
        assert_eq!(volume_before_mute_after_set(37, 0), 37);
        // Slider/OS volume to 0 (no Mute press): unmute must return
        // to the last audible level, not a stale earlier target.
        let target = volume_before_mute_after_set(80, 25);
        assert_eq!(volume_before_mute_after_set(target, 0), 25);
        // Corrupt targets sanitize instead of sticking unmute at 0.
        assert_eq!(volume_before_mute_after_set(0, 0), 80);
        assert_eq!(volume_before_mute_after_set(9_999, 0), 100);
        assert_eq!(volume_before_mute_after_set(80, 9_999), 100);
    }

    #[test]
    fn queue_window_keeps_playing_track_past_the_cap() {
        assert_eq!(queue_window_bounds(0, 0, 10), (0, 0, 0));
        assert_eq!(queue_window_bounds(5, 3, 10), (0, 5, 3));
        assert_eq!(queue_window_bounds(5, 99, 10), (0, 5, 4));
        // Playing from the tail of an over-cap queue: the window
        // ends at the queue end and still contains the position.
        let (start, end, pos) = queue_window_bounds(30_000, 29_999, 20_000);
        assert_eq!((start, end), (10_000, 30_000));
        assert_eq!(start + pos, 29_999);
        // Middle: centred on the playing track.
        let (start, end, pos) = queue_window_bounds(30_000, 15_000, 20_000);
        assert_eq!((start, end, pos), (5_000, 25_000, 10_000));
        // Head: window starts at 0.
        assert_eq!(queue_window_bounds(30_000, 0, 20_000), (0, 20_000, 0));
    }
}

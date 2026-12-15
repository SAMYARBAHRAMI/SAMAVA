//! Local persistence: playlists (with real file paths, so they reconnect
//! after reopening — an improvement over the browser version), favorites,
//! volume, effect settings and last track/position.
//! No network, no account. Three files in the config directory:
//!
//! * `settings.json` — the durable state (playlists, favorites, queue,
//!   effect/UI settings, last track/position). Its format is unchanged
//!   by the sidecars below, so older Samava versions read it exactly as
//!   before and simply ignore the sidecars.
//! * `playback-state.json` — a tiny sidecar holding only the last
//!   track + position, rewritten every few seconds while playing so
//!   the (potentially megabyte-sized) settings file no longer is. It
//!   is applied on load only when it still describes the settings
//!   file's last track and is at least as new as that file, so a
//!   downgrade (which rewrites `settings.json` and ignores the
//!   sidecar) can never have its newer position overwritten by a
//!   stale sidecar on the next upgrade.
//! * `track-cache.json` — probed duration/title/artist/album per
//!   file, validated against the file's size + mtime, so a restored
//!   library is not re-probed file-by-file on every launch. It is a
//!   pure cache: deleting or corrupting it only costs one re-probe.

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::shared_path::{empty_label, shared_label, SharedPath};

/// Bounds for the persisted play-queue context. A queue is normally far
/// smaller; the caps keep a hand-edited/corrupt settings file (or a
/// pathological library) from bloating every periodic settings save.
pub const MAX_SAVED_QUEUE_ENTRIES: usize = 20_000;
const MAX_SAVED_PATH_CHARS: usize = 4096;

/// Cap on persisted probe-cache entries. A 10k library fits with room
/// to spare; the cap keeps a pathological import history (or a
/// hand-edited cache file) from growing the cache without bound.
/// Entries beyond the cap are dropped in caller priority order
/// (current library first), never by corrupting what remains.
pub const MAX_TRACK_CACHE_ENTRIES: usize = 50_000;
/// Longest path kept in the probe cache. Longer paths simply
/// re-probe on each launch instead of bloating every cache write.
const MAX_CACHE_PATH_CHARS: usize = 8192;

/// One playlist entry. Path/title/artist are shared (`Arc`)
/// handles, interned across playlists/favorites/queue at load and
/// reconciled with the library track's handles after import, so a
/// 10k-track playlist costs three pointers per entry instead of
/// three fresh string copies of what the library already holds.
/// Serialized exactly as before: plain JSON strings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTrack {
    pub path: SharedPath,
    pub title: Arc<str>,
    pub artist: Arc<str>,
}

impl Default for SavedTrack {
    fn default() -> Self {
        SavedTrack {
            path: SharedPath::empty(),
            title: empty_label(),
            artist: empty_label(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub tracks: Vec<SavedTrack>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub volume: u32,
    /// Volume to restore on unmute, so muting, restarting and
    /// unmuting returns to the user's level instead of a fixed 80.
    /// Absent in older settings files (defaults to 80).
    #[serde(default = "default_volume_before_mute")]
    pub volume_before_mute: u32,
    pub eq_db: [f32; 5],
    pub bass_db: f32,
    pub width_percent: f32,
    pub reverb_percent: f32,
    pub auto_eq: bool,
    pub shuffle: bool,
    pub repeat: bool,
    pub playlists: Vec<Playlist>,
    pub favorites: Vec<SharedPath>,
    // Note: 1.0.0 wrote a `recently_played` field; it is ignored on load
    // (unknown fields are skipped) and no longer written.
    pub last_track: Option<SharedPath>,
    pub last_position_seconds: f64,
    /// Full play-queue context for `last_track`, so Next/Previous and
    /// auto-advance after a restart continue in the list the user was
    /// actually playing (library search, favorites, a playlist, …)
    /// instead of a one-track queue. `last_queue` is the playing order
    /// (shuffled when shuffle was on); `last_queue_base` is the source
    /// order shuffle-off returns to. Empty in settings written by older
    /// versions — the app then derives a context from the open
    /// playlist / favorites / restored library.
    #[serde(default)]
    pub last_queue: Vec<SharedPath>,
    #[serde(default)]
    pub last_queue_base: Vec<SharedPath>,
    #[serde(default)]
    pub last_queue_pos: usize,
    pub sort: String,
    /// UI language code: "en" (default) or "fa".
    pub language: String,
    /// Playlist that was open in the main view, restored on launch.
    #[serde(default)]
    pub open_playlist: Option<String>,
    /// Auto EQ strength: "gentle" | "balanced" (default) | "strong".
    #[serde(default = "default_auto_strength")]
    pub auto_strength: String,
    /// UI zoom (Ctrl/Cmd +/−/0, egui zoom factor). Persisted so a
    /// low-vision user's text size survives restart instead of
    /// resetting to 100% on every launch. 1.0 = 100%.
    #[serde(default = "default_ui_zoom")]
    pub ui_zoom: f32,
    // Spatial Sound is fully automatic with Auto EQ; a `spatial` field
    // from interim builds is ignored on load. Likewise an interim
    // `eq_preset` field is ignored: the saved manual `eq_db`/`bass_db`
    // values above are kept exactly as they are.
}

fn default_volume_before_mute() -> u32 {
    80
}

fn default_auto_strength() -> String {
    "balanced".to_string()
}

fn default_ui_zoom() -> f32 {
    1.0
}

/// Valid UI zoom range: 60%–200% (WCAG resize-text). Beyond 200% the
/// fixed side column leaves the library unusable at the minimum
/// window size, so larger values are clamped, not honoured.
pub const UI_ZOOM_MIN: f32 = 0.6;
pub const UI_ZOOM_MAX: f32 = 2.0;

impl Default for Settings {
    fn default() -> Self {
        Settings {
            volume: 80,
            volume_before_mute: default_volume_before_mute(),
            eq_db: [0.0; 5],
            bass_db: 0.0,
            width_percent: 100.0,
            reverb_percent: 0.0,
            auto_eq: false,
            shuffle: false,
            repeat: false,
            playlists: Vec::new(),
            favorites: Vec::new(),
            last_track: None,
            last_position_seconds: 0.0,
            last_queue: Vec::new(),
            last_queue_base: Vec::new(),
            last_queue_pos: 0,
            sort: "title".to_string(),
            language: "en".to_string(),
            open_playlist: None,
            auto_strength: default_auto_strength(),
            ui_zoom: default_ui_zoom(),
        }
    }
}

/// `%APPDATA%\Samava\settings.json` on Windows,
/// `~/Library/Application Support/Samava/settings.json` on macOS,
/// `~/.config/samava/settings.json` on Linux.
pub fn settings_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        // `var_os`, not `var`: a non-UTF-8 %APPDATA% (legal on NTFS)
        // must not silently fall through to the ProjectDirs path
        // below, which is a *different* directory
        // (%APPDATA%\Samava\config) — settings would appear to reset.
        if let Some(path) = windows_settings_path(std::env::var_os("APPDATA")) {
            return Some(path);
        }
    }
    directories::ProjectDirs::from("", "", "Samava")
        .map(|dirs| dirs.config_dir().join("settings.json"))
}

/// `%APPDATA%\Samava\settings.json` from the raw environment value.
/// Only an absolute value is honoured: a relative or drive-relative
/// (`C:foo`) APPDATA — hand-set in a shortcut/terminal — would make
/// the settings location depend on the launch working directory, so
/// playlists would come and go with the launch folder. Rejecting it
/// falls back to the Known Folder path via ProjectDirs instead.
#[cfg(any(windows, test))]
fn windows_settings_path(appdata: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let appdata = PathBuf::from(appdata?);
    if !appdata.is_absolute() {
        return None;
    }
    Some(appdata.join("Samava").join("settings.json"))
}

/// `playback-state.json` beside `settings.json` (see module docs).
pub fn playback_state_path() -> Option<PathBuf> {
    settings_path().map(|path| path.with_file_name("playback-state.json"))
}

/// `track-cache.json` beside `settings.json` (see module docs).
pub fn track_cache_path() -> Option<PathBuf> {
    settings_path().map(|path| path.with_file_name("track-cache.json"))
}

/// A filesystem timestamp as nanoseconds since the Unix epoch
/// (negative before 1970), the probe-cache fingerprint unit.
/// `None` when the value does not fit an `i64` (past year 2262).
pub fn system_time_ns(time: std::time::SystemTime) -> Option<i64> {
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(delta) => i64::try_from(delta.as_nanos()).ok(),
        Err(error) => i64::try_from(error.duration().as_nanos())
            .ok()
            .map(|nanos| -nanos),
    }
}

fn now_unix_ms() -> i64 {
    system_time_ns(std::time::SystemTime::now())
        .map(|nanos| nanos.div_euclid(1_000_000))
        .unwrap_or(0)
}

/// Lexically normalize a persisted path (`a/./b`, `a/../b`) without touching
/// the filesystem, so the same file reached via different spellings is one
/// track/playlist entry instead of duplicates. Missing files stay missing.
pub fn normalize_path(path: &std::path::Path) -> std::path::PathBuf {
    use std::path::Component;
    if path.as_os_str().is_empty() {
        return PathBuf::new();
    }
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                let can_pop = matches!(out.components().next_back(), Some(Component::Normal(_)));
                if can_pop {
                    out.pop();
                } else if !path.has_root() {
                    // has_root, not is_absolute: a Windows rooted
                    // path without a drive (`\temp`) is not
                    // absolute, but `..` at its root still cannot
                    // climb anywhere and must be dropped.
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Clean a persisted/tag-derived label (see callers in
/// `Settings::sanitize` and the probe cache): control characters
/// become spaces, length is capped, invisible-only text is empty.
fn clean_label(value: &str) -> Arc<str> {
    // Cap tag-derived labels: a corrupt/hostile tag or hand-edited
    // settings file must not put megabytes of title into memory,
    // the search index and every future settings save.
    // Skip leading blank characters (whitespace, control and
    // invisible padding) BEFORE the cap: a label padded with 400
    // spaces -- or 400 ZWNJs -- used to cap to all-padding and
    // collapse to empty, discarding the real text after the pad.
    let cleaned: String = value
        .chars()
        .skip_while(|c| crate::core::is_blank_char(*c))
        .map(|c| {
            if crate::core::is_unsafe_label_char(c) {
                ' '
            } else {
                c
            }
        })
        .take(300)
        .collect::<String>()
        .trim()
        .to_string();
    // Invisible-only labels (ZWNJ/NBSP) collapse to empty so
    // callers substitute a visible fallback.
    if crate::core::is_effectively_blank(&cleaned) {
        empty_label()
    } else {
        shared_label(cleaned)
    }
}

/// Validate/normalize a persisted track path: `None` for empties,
/// directory spellings and absurd lengths. A persisted track path
/// must name a file, lexically: entries like "/music/." or
/// "/music/.." normalize to a *directory* ("/music"), and "/" has
/// no file name at all — keeping them put unplayable directory
/// rows in playlists/favorites/queue.
fn clean_track_path(path: &SharedPath) -> Option<SharedPath> {
    use std::path::Component;
    // Paths arrive from JSON strings, so they are UTF-8; a
    // non-UTF-8 handle (only constructible in-process) is
    // kept exactly as-is when it names a file, never lossily
    // rewritten into a different name.
    let Some(raw) = path.to_str() else {
        return path.file_name().map(|_| path.normalized());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 32_768 {
        return None;
    }
    // Whitespace can be part of a real file name ("song.mp3 " is a
    // different file from "song.mp3" on Unix/macOS, and Samava
    // itself saved that spelling), so it is preserved verbatim.
    // The one exception is padding before an absolute path
    // (" /m/a.mp3", a hand-edit artefact): no absolute path starts
    // with a space, so that leading run is noise and is dropped
    // (the trailing end is still kept exactly).
    let bytes = trimmed.as_bytes();
    let padded_absolute = raw.starts_with(char::is_whitespace)
        && (trimmed.starts_with(['/', '\\'])
            || (bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'/' | b'\\')));
    let effective = if padded_absolute {
        raw.trim_start()
    } else {
        raw
    };
    // Raw last segment too: Path::components() drops a
    // trailing "." ("/music/." looks like plain "/music").
    let last_segment = effective
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default();
    if matches!(last_segment, "." | "..")
        || matches!(
            std::path::Path::new(effective).components().next_back(),
            Some(Component::CurDir | Component::ParentDir)
        )
    {
        return None;
    }
    if effective == raw {
        // Already-clean spellings keep their allocation (the
        // interning sweep below then shares it everywhere).
        let normalized = path.normalized();
        normalized.file_name()?;
        Some(normalized)
    } else {
        let normalized = normalize_path(std::path::Path::new(effective));
        normalized.file_name()?;
        Some(SharedPath::from_path_buf(normalized))
    }
}

impl Settings {
    /// Clamp every numeric/enum field to its valid range so a hand-edited
    /// or corrupted settings file can never push the DSP/UI out of bounds.
    pub fn sanitize(mut self) -> Settings {
        fn finite(v: f32, fallback: f32) -> f32 {
            if v.is_finite() {
                v
            } else {
                fallback
            }
        }
        // Round persisted floats to the precision the UI can
        // actually set: it keeps settings.json small/stable and
        // makes serialize->parse a fixed point even for corrupt
        // denormal/tiny values a hand edit might contain.
        fn rounded(v: f32, fallback: f32, min: f32, max: f32, scale: f32) -> f32 {
            (finite(v, fallback).clamp(min, max) * scale).round() / scale
        }
        self.volume = self.volume.min(100);
        self.volume_before_mute = match self.volume_before_mute {
            0 => default_volume_before_mute(),
            v => v.min(100),
        };
        for band in &mut self.eq_db {
            *band = rounded(*band, 0.0, -12.0, 12.0, 1_000.0);
        }
        self.bass_db = rounded(self.bass_db, 0.0, -12.0, 12.0, 1_000.0);
        self.width_percent = rounded(self.width_percent, 100.0, 0.0, 200.0, 100.0);
        self.reverb_percent = rounded(self.reverb_percent, 0.0, 0.0, 60.0, 100.0);
        self.ui_zoom = rounded(self.ui_zoom, 1.0, UI_ZOOM_MIN, UI_ZOOM_MAX, 1_000.0);
        if !self.last_position_seconds.is_finite() || self.last_position_seconds < 0.0 {
            self.last_position_seconds = 0.0;
        }
        // Enum spellings from a hand edit or an older/newer build
        // ("FA", "fa-IR", "Artist", " Strong ") mean the same thing;
        // normalize instead of silently resetting the user's choice.
        // Compare without lowercasing the whole value: a corrupt
        // settings file can carry a multi-megabyte "language", and
        // copying it just to reject it is wasted startup allocation.
        // `get(..3)` is None on a non-ASCII boundary, which correctly
        // means "not an fa-* code".
        let language = self.language.trim();
        self.language = if language.eq_ignore_ascii_case("fa")
            || language
                .get(..3)
                .is_some_and(|p| p.eq_ignore_ascii_case("fa-") || p.eq_ignore_ascii_case("fa_"))
        {
            "fa".to_string()
        } else {
            "en".to_string()
        };
        let sort = self.sort.trim();
        self.sort = ["title", "artist", "size", "recent"]
            .into_iter()
            .find(|valid| sort.eq_ignore_ascii_case(valid))
            .unwrap_or("title")
            .to_string();
        let strength = self.auto_strength.trim();
        self.auto_strength = ["gentle", "balanced", "strong"]
            .into_iter()
            .find(|valid| strength.eq_ignore_ascii_case(valid))
            .unwrap_or("balanced")
            .to_string();
        if self.shuffle {
            self.repeat = false; // mutually exclusive; shuffle wins
        }
        self.last_position_seconds =
            (self.last_position_seconds.min(30.0 * 24.0 * 3600.0) * 1_000.0).round() / 1_000.0;
        // Playlists: unique non-empty ids (a duplicated id would make
        // open/delete act on several playlists at once), non-empty names,
        // and no duplicate/empty track paths inside one playlist.
        // HashSets, not Vec::contains: with a 10k-track playlist the
        // quadratic scan cost ~1 s of startup; this is linear.
        use std::collections::HashSet;
        // Bound collection sizes so a corrupt/hand-edited file cannot
        // make every periodic save rewrite an unbounded library.
        self.playlists.truncate(5_000);
        let mut seen_ids: HashSet<String> = HashSet::new();
        for (index, playlist) in self.playlists.iter_mut().enumerate() {
            playlist.id = playlist.id.trim().chars().take(128).collect();
            if playlist.id.is_empty() {
                playlist.id = format!("p-restored-{index}");
            }
            if seen_ids.contains(&playlist.id) {
                let base = playlist.id.clone();
                let mut suffix = 2usize;
                while seen_ids.contains(&format!("{base}-{suffix}")) {
                    suffix += 1;
                }
                playlist.id = format!("{base}-{suffix}");
            }
            seen_ids.insert(playlist.id.clone());
            // Cap before collecting: a corrupt multi-megabyte name
            // must not be copied whole just to keep 80 chars. Leading
            // whitespace/control chars are skipped first so the cap
            // counts the same characters the old trim-then-take did.
            playlist.name = playlist
                .name
                .chars()
                .skip_while(|c| crate::core::is_blank_char(*c))
                .map(|c| {
                    if crate::core::is_unsafe_label_char(c) {
                        ' '
                    } else {
                        c
                    }
                })
                .take(80)
                .collect::<String>()
                .trim_end()
                .to_string();
            if crate::core::is_effectively_blank(&playlist.name) {
                playlist.name = "Playlist".to_string();
            }
            playlist.tracks.truncate(200_000);
            let mut seen_paths: HashSet<SharedPath> = HashSet::new();
            playlist
                .tracks
                .retain_mut(|track| match clean_track_path(&track.path) {
                    Some(path) if seen_paths.insert(path.clone()) => {
                        track.path = path;
                        true
                    }
                    _ => false,
                });
            for track in &mut playlist.tracks {
                track.title = clean_label(&track.title);
                if track.title.is_empty() {
                    // Filename fallback is capped/cleaned like any
                    // other label: a multi-kilobyte file stem must
                    // not become an unbounded title.
                    let stem = track
                        .path
                        .file_stem()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    track.title = clean_label(&stem);
                    if track.title.is_empty() {
                        track.title = shared_label("Unknown track".to_string());
                    }
                }
                track.artist = clean_label(&track.artist);
                if track.artist.is_empty() {
                    track.artist = shared_label("Local audio".to_string());
                }
            }
        }
        if let Some(open) = &self.open_playlist {
            if !self.playlists.iter().any(|p| &p.id == open) {
                self.open_playlist = None;
            }
        }
        // Favorites / last track: drop empties and duplicates.
        let mut seen_favorites: HashSet<SharedPath> = HashSet::new();
        let mut favorites: Vec<SharedPath> = Vec::new();
        for favorite in self.favorites.drain(..) {
            if favorites.len() >= 200_000 {
                break;
            }
            if let Some(favorite) = clean_track_path(&favorite) {
                if seen_favorites.insert(favorite.clone()) {
                    favorites.push(favorite);
                }
            }
        }
        self.favorites = favorites;
        self.last_track = self.last_track.take().and_then(|p| clean_track_path(&p));
        if self.last_track.is_none() {
            self.last_position_seconds = 0.0;
        }
        // Queue context: normalize + bound both orders, and keep them
        // only while they still describe `last_track`. Duplicate
        // entries are legitimate (the same track twice in a queue) and
        // are preserved; `last_queue_pos` picks the exact copy.
        let clean_queue = |paths: Vec<SharedPath>| -> Vec<SharedPath> {
            paths
                .into_iter()
                .filter_map(|path| clean_track_path(&path))
                .filter(|path| {
                    path.to_str()
                        .map(|text| text.chars().count() <= MAX_SAVED_PATH_CHARS)
                        .unwrap_or(true)
                })
                .take(MAX_SAVED_QUEUE_ENTRIES)
                .collect()
        };
        self.last_queue = clean_queue(std::mem::take(&mut self.last_queue));
        self.last_queue_base = clean_queue(std::mem::take(&mut self.last_queue_base));
        match &self.last_track {
            Some(last) if !self.last_queue.is_empty() => {
                if self.last_queue.get(self.last_queue_pos) != Some(last) {
                    match self.last_queue.iter().position(|path| path == last) {
                        Some(pos) => self.last_queue_pos = pos,
                        None => {
                            // Inconsistent context (hand edit / truncation):
                            // drop it; the app derives one instead.
                            self.last_queue.clear();
                            self.last_queue_base.clear();
                            self.last_queue_pos = 0;
                        }
                    }
                }
            }
            _ => {
                self.last_queue.clear();
                self.last_queue_base.clear();
                self.last_queue_pos = 0;
            }
        }
        // Interning sweep: playlists, favorites, last track and both
        // queue orders overlap heavily (the same 10k paths up to five
        // times). Replace every handle with the first-seen allocation
        // for that path/label, so each distinct path, title and
        // artist exists once in memory however many collections
        // mention it. The canonical maps are transient — dropped
        // here, they retain nothing. Identity follows the host
        // filesystem (case-folded on Windows/macOS), so a favorite
        // spelled `C:\\Music\\Song.mp3` and a playlist entry spelled
        // `c:/music/song.mp3` become one shared handle there, while
        // Linux keeps them distinct.
        fn intern_path(
            canonical: &mut std::collections::HashMap<SharedPath, SharedPath>,
            path: &mut SharedPath,
        ) {
            match canonical.get(path) {
                Some(shared) => *path = shared.clone(),
                None => {
                    canonical.insert(path.clone(), path.clone());
                }
            }
        }
        fn intern_label(
            canonical: &mut std::collections::HashMap<Arc<str>, Arc<str>>,
            label: &mut Arc<str>,
        ) {
            match canonical.get(label.as_ref() as &str) {
                Some(shared) => *label = shared.clone(),
                None => {
                    canonical.insert(label.clone(), label.clone());
                }
            }
        }
        let mut canonical_paths: std::collections::HashMap<SharedPath, SharedPath> =
            std::collections::HashMap::new();
        let mut canonical_labels: std::collections::HashMap<Arc<str>, Arc<str>> =
            std::collections::HashMap::new();
        for playlist in &mut self.playlists {
            for track in &mut playlist.tracks {
                intern_path(&mut canonical_paths, &mut track.path);
                intern_label(&mut canonical_labels, &mut track.title);
                intern_label(&mut canonical_labels, &mut track.artist);
            }
        }
        for favorite in &mut self.favorites {
            intern_path(&mut canonical_paths, favorite);
        }
        if let Some(last) = &mut self.last_track {
            intern_path(&mut canonical_paths, last);
        }
        for path in &mut self.last_queue {
            intern_path(&mut canonical_paths, path);
        }
        for path in &mut self.last_queue_base {
            intern_path(&mut canonical_paths, path);
        }
        self
    }
}

/// Rewrite JSON number tokens outside strings whose value is outside
/// the finite f64 range (1e999, huge integers) to ±1e308, so the
/// salvage parser can read the rest of the file. In-range text is
/// returned unchanged apart from the rebuild.
fn clamp_json_numbers(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;
    while i < bytes.len() {
        let byte = bytes[i];
        if in_string {
            // Copy the whole UTF-8 char, not single bytes.
            let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            out.push_str(&text[i..i + ch_len]);
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            i += ch_len;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            out.push('"');
            i += 1;
            continue;
        }
        let starts_number = byte.is_ascii_digit()
            || (byte == b'-' && bytes.get(i + 1).is_some_and(|b| b.is_ascii_digit()));
        if starts_number {
            let start = i;
            while i < bytes.len()
                && matches!(bytes[i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
            {
                i += 1;
            }
            let token = &text[start..i];
            match token.parse::<f64>() {
                Ok(value) if value.is_finite() => out.push_str(token),
                Ok(value) => out.push_str(if value < 0.0 { "-1e308" } else { "1e308" }),
                // Not a well-formed number: leave it for the parser
                // to reject as before.
                Err(_) => out.push_str(token),
            }
            continue;
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// Strip a leading UTF-8 BOM: Windows editors (Notepad's default
/// UTF-8 save) prepend one to a hand-edited settings/sidecar file,
/// and serde_json rejects it outright -- the whole file, playlists
/// included, would be treated as corrupt and reset to defaults
/// over three invisible bytes.
fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// Salvage-path format-version check: `1` and the hand-edited
/// string spelling `"1"` are this build's format; anything else
/// present (2, "2", true, ...) is a newer/foreign file to ignore.
fn salvage_version_is_one(value: &serde_json::Value) -> bool {
    value.as_u64() == Some(1) || value.as_str().map(|s| s.trim()) == Some("1")
}

/// Parse settings text, salvaging every field that is still usable.
///
/// A single wrong-typed field (hand edit, partial write, older/newer
/// version) must not discard the user's playlists/favorites: strict
/// parsing is tried first, then each field is recovered independently
/// from the JSON object, skipping only the values that are unusable.
/// Returns `None` only when the text is not a JSON object at all.
pub fn parse_settings(text: &str) -> Option<Settings> {
    let text = strip_bom(text);
    // Settings are a JSON object. Reject arrays/scalars up front:
    // serde's derived struct deserialization also accepts the
    // sequence form, so "[1,2]" would otherwise parse as
    // volume=1, volume_before_mute=2 with defaults elsewhere
    // instead of being backed up as corrupt.
    if !text.trim_start().starts_with('{') {
        return None;
    }
    if let Ok(settings) = serde_json::from_str::<Settings>(text) {
        return Some(settings.sanitize());
    }
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(value) => value,
        // serde_json rejects out-of-range numbers (1e999, a 400-digit
        // integer) outright; one such field must not discard every
        // playlist. Clamp number tokens to the finite f64 range and
        // retry — sanitize() then clamps each field to its own range.
        Err(_) => serde_json::from_str(&clamp_json_numbers(text)).ok()?,
    };
    let object = value.as_object()?;
    let mut settings = Settings::default();
    // Numbers/booleans as strings ("50", "true", "1") are what a
    // JS-era or hand-edited settings file plausibly contains; the
    // salvage path must read them, not reset the field to default.
    let number = |key: &str| {
        object.get(key).and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        })
    };
    let boolean = |key: &str| {
        object.get(key).and_then(|v| {
            v.as_bool()
                .or_else(|| match v.as_f64() {
                    // Numeric 1/0 booleans (JS-era / hand-edited).
                    Some(1.0) => Some(true),
                    Some(0.0) => Some(false),
                    _ => None,
                })
                .or_else(|| {
                    v.as_str()
                        .and_then(|s| match s.trim().to_ascii_lowercase().as_str() {
                            "true" | "1" | "yes" => Some(true),
                            "false" | "0" | "no" => Some(false),
                            _ => None,
                        })
                })
        })
    };
    let string = |key: &str| {
        object
            .get(key)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    };
    if let Some(volume) = number("volume") {
        if volume.is_finite() {
            settings.volume = volume.round().clamp(0.0, 100.0) as u32;
        }
    }
    if let Some(volume) = number("volume_before_mute") {
        if volume.is_finite() {
            settings.volume_before_mute = volume.round().clamp(0.0, 100.0) as u32;
        }
    }
    if let Some(bands) = object.get("eq_db").and_then(|v| v.as_array()) {
        for (i, band) in bands.iter().take(5).enumerate() {
            let db = band
                .as_f64()
                .or_else(|| band.as_str().and_then(|s| s.trim().parse::<f64>().ok()));
            if let Some(db) = db {
                settings.eq_db[i] = db as f32;
            }
        }
    }
    if let Some(v) = number("bass_db") {
        settings.bass_db = v as f32;
    }
    if let Some(v) = number("width_percent") {
        settings.width_percent = v as f32;
    }
    if let Some(v) = number("reverb_percent") {
        settings.reverb_percent = v as f32;
    }
    if let Some(v) = number("ui_zoom") {
        settings.ui_zoom = v as f32;
    }
    if let Some(v) = boolean("auto_eq") {
        settings.auto_eq = v;
    }
    if let Some(v) = boolean("shuffle") {
        settings.shuffle = v;
    }
    if let Some(v) = boolean("repeat") {
        settings.repeat = v;
    }
    if let Some(playlists) = object.get("playlists").and_then(|v| v.as_array()) {
        settings.playlists = playlists
            .iter()
            .filter_map(|entry| {
                serde_json::from_value::<Playlist>(entry.clone())
                    .ok()
                    .or_else(|| salvage_playlist(entry))
            })
            .collect();
    }
    if let Some(favorites) = object.get("favorites").and_then(|v| v.as_array()) {
        settings.favorites = favorites
            .iter()
            .filter_map(|entry| entry.as_str().map(SharedPath::from))
            .collect();
    }
    settings.last_track = string("last_track").map(SharedPath::from);
    if let Some(v) = number("last_position_seconds") {
        settings.last_position_seconds = v;
    }
    let string_list = |key: &str| {
        object
            .get(key)
            .and_then(|v| v.as_array())
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| entry.as_str().map(SharedPath::from))
                    .collect::<Vec<SharedPath>>()
            })
            .unwrap_or_default()
    };
    settings.last_queue = string_list("last_queue");
    settings.last_queue_base = string_list("last_queue_base");
    if let Some(v) = number("last_queue_pos") {
        if v.is_finite() && v >= 0.0 {
            settings.last_queue_pos = v as usize;
        }
    }
    if let Some(v) = string("sort") {
        settings.sort = v;
    }
    if let Some(v) = string("language") {
        settings.language = v;
    }
    settings.open_playlist = string("open_playlist");
    if let Some(v) = string("auto_strength") {
        settings.auto_strength = v;
    }
    Some(settings.sanitize())
}

/// Salvage one playlist whose strict deserialization failed (e.g. one
/// track entry has a wrong-typed field, or `tracks` is not an array):
/// keep the id/name and every track that still has a usable path,
/// instead of dropping the whole playlist.
fn salvage_playlist(entry: &serde_json::Value) -> Option<Playlist> {
    let object = entry.as_object()?;
    let text = |key: &str| {
        object
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let tracks = object
        .get("tracks")
        .and_then(|v| v.as_array())
        .map(|tracks| {
            tracks
                .iter()
                .filter_map(|track| {
                    serde_json::from_value::<SavedTrack>(track.clone())
                        .ok()
                        .or_else(|| {
                            let track = track.as_object()?;
                            let path = SharedPath::from(track.get("path")?.as_str()?);
                            let label = |key: &str| {
                                track
                                    .get(key)
                                    .and_then(|v| v.as_str())
                                    .unwrap_or_default()
                                    .to_string()
                            };
                            Some(SavedTrack {
                                path,
                                title: shared_label(label("title")),
                                artist: shared_label(label("artist")),
                            })
                        })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Playlist {
        id: text("id"),
        name: text("name"),
        tracks,
    })
}

/// Open `path` only if it is a regular file, without ever blocking
/// on a FIFO/device. A metadata pre-check + `File::open` has a
/// TOCTOU hole: the path can be swapped for a FIFO between stat
/// and open, and the open then blocks until a writer appears
/// (forever, on the UI thread / a worker). On Unix the open itself
/// is `O_NONBLOCK` (a no-op for regular files, an instant success
/// for a FIFO) and the regular-file check runs on the opened
/// handle (`fstat`), so what was checked is what gets read.
pub(crate) fn open_regular_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK: Linux 0o4000, macOS/*BSD 0x0004.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        const O_NONBLOCK: i32 = 0o4000;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        const O_NONBLOCK: i32 = 0x0004;
        options.custom_flags(O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

/// Bounded file read: at most `max_bytes + 1` bytes are ever
/// allocated, so a huge corrupt file cannot OOM startup before a
/// size check runs. Callers compare the length against their cap.
/// The `take` cap, not a metadata pre-check, is what bounds the
/// allocation, so a file that grows between stat and read (or a
/// symlink swapped underneath us) still cannot OOM the process.
pub(crate) fn read_bounded(path: &std::path::Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut file = open_regular_file(path)?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Crash-safe whole-file write: write a pid+counter-unique temp file
/// in the same directory, fsync it, rename over the target, then
/// fsync the directory (Unix) so the rename itself survives power
/// loss. A crash leaves either the old or the new file, never a
/// torn one; concurrent writers (two Samava instances, or a
/// background cache save racing the exit flush) cannot rename each
/// other's half-written temp file.
fn write_atomically(path: &std::path::Path, text: &str) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            // The state directory is app-specific and holds library
            // paths/playlist names: owner-only on Unix, so another
            // local account cannot plant a symlink/temp file in it
            // or replace the state files. Best-effort (a directory
            // we do not own, or a filesystem without modes, simply
            // keeps its mode; the 0600 files still protect content).
            // Windows inherits the per-user %APPDATA% ACL.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
    }
    // `create_new`, never create+truncate: the temp name is
    // predictable (pid + counter), so truncating would follow a
    // pre-planted symlink and overwrite its target (then chmod it
    // 0600). An existing name — stale temp, planted link — just
    // moves us to the next counter value.
    let mut last_error = String::new();
    for _ in 0..128 {
        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("json.tmp-{}-{unique}", std::process::id()));
        let write = |tmp: &std::path::Path| -> std::io::Result<()> {
            use std::io::Write;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            // Settings/cache hold the user's library paths and
            // playlist names: owner-only on Unix (0600), like the
            // single-instance lock file, instead of the umask
            // default 0644 that lets any local account read them.
            // Windows inherits the per-user %APPDATA% ACL. `mode`
            // covers creation; set_permissions undoes a restrictive
            // umask (e.g. 0222 would leave the file unwritable).
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(tmp)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            file.write_all(text.as_bytes())?;
            file.sync_all()
        };
        match write(&tmp) {
            Ok(()) => match std::fs::rename(&tmp, path) {
                Ok(()) => {
                    return finish_atomic_write(path);
                }
                Err(error) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(error.to_string());
                }
            },
            Err(error) => {
                // Only an already-existing temp name is retryable;
                // anything else (permissions, disk full) is final.
                // Our own partial temp is removed; a pre-existing
                // file/link at that name is not ours to delete, and
                // create_new guarantees we never wrote through it.
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    last_error = error.to_string();
                    continue;
                }
                let _ = std::fs::remove_file(&tmp);
                return Err(error.to_string());
            }
        }
    }
    Err(last_error)
}

/// Fsync the directory after the rename in `write_atomically`, so
/// the rename itself survives a power loss (Unix only; Windows
/// rename is already atomic enough here).
fn finish_atomic_write(path: &std::path::Path) -> Result<(), String> {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        if let Ok(dir) = std::fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Write the one-time corrupt-settings backup: `create_new` +
/// owner-only, like every other state file. The previous
/// `exists()` check + `fs::write` created it umask-default (0644,
/// world-readable library paths) and would follow a pre-planted
/// symlink at the backup path, overwriting its target. An existing
/// backup (or planted link) is left exactly as it is: the first
/// corrupt copy is the valuable one.
fn write_backup_once(backup: &std::path::Path, bytes: &[u8]) {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Ok(mut file) = options.open(backup) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        let _ = file.write_all(bytes);
        let _ = file.sync_all();
    }
}

// --- Playback-position sidecar (`playback-state.json`) ---

/// The tiny, frequently rewritten half of "remember where I was":
/// only the last track and its position. The queue context stays in
/// `settings.json` (written when it actually changes), so the
/// every-few-seconds position save is a ~150-byte write instead of
/// rewriting every playlist.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackState {
    /// Wall-clock write time (Unix ms). Compared against the
    /// settings file's mtime on load: a sidecar older than the
    /// settings file is stale (an older Samava, a hand edit or a
    /// copied settings file superseded it) and is ignored.
    pub saved_at_ms: i64,
    pub last_track: SharedPath,
    pub last_position_seconds: f64,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct PlaybackStateFile {
    v: u32,
    saved_at_ms: i64,
    last_track: Option<SharedPath>,
    last_position_seconds: f64,
}

impl Default for PlaybackStateFile {
    fn default() -> Self {
        PlaybackStateFile {
            v: 1,
            saved_at_ms: 0,
            last_track: None,
            last_position_seconds: 0.0,
        }
    }
}

fn sanitize_playback_state(
    saved_at_ms: i64,
    last_track: Option<SharedPath>,
    last_position_seconds: f64,
) -> Option<PlaybackState> {
    let last_track = clean_track_path(&last_track?)?;
    if saved_at_ms < 0 || !last_position_seconds.is_finite() {
        return None;
    }
    Some(PlaybackState {
        saved_at_ms,
        last_track,
        last_position_seconds: (last_position_seconds.clamp(0.0, 30.0 * 24.0 * 3600.0) * 1_000.0)
            .round()
            / 1_000.0,
    })
}

/// Parse the playback sidecar, salvaging usable fields exactly like
/// settings. `None` for anything unusable — the caller then keeps
/// the position stored in `settings.json`.
pub fn parse_playback_state(text: &str) -> Option<PlaybackState> {
    let text = strip_bom(text);
    // Object form only, like settings: serde's derived struct
    // deserialization also accepts the sequence form, so a corrupt
    // `[1, <huge>, "/m/a.mp3", 42]` would otherwise parse as a
    // valid, far-future sidecar and move the restored position.
    if !text.trim_start().starts_with('{') {
        return None;
    }
    if let Ok(file) = serde_json::from_str::<PlaybackStateFile>(text) {
        // A newer format version must be ignored, not misread
        // field-by-field by this older build.
        if file.v != 1 {
            return None;
        }
        return sanitize_playback_state(
            file.saved_at_ms,
            file.last_track,
            file.last_position_seconds,
        );
    }
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => serde_json::from_str(&clamp_json_numbers(text)).ok()?,
    };
    let object = value.as_object()?;
    if object.get("v").is_some_and(|v| !salvage_version_is_one(v)) {
        return None;
    }
    let saved_at_ms = object.get("saved_at_ms").and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_f64().map(|f| f as i64))
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    })?;
    let last_track = object
        .get("last_track")
        .and_then(|v| v.as_str())
        .map(SharedPath::from);
    let position = object
        .get("last_position_seconds")
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        })
        .unwrap_or(0.0);
    sanitize_playback_state(saved_at_ms, last_track, position)
}

pub fn playback_state_json(state: &PlaybackState) -> String {
    let file = PlaybackStateFile {
        v: 1,
        saved_at_ms: state.saved_at_ms,
        last_track: Some(state.last_track.clone()),
        last_position_seconds: state.last_position_seconds,
    };
    // Serializing plain strings/numbers cannot fail; the fallback
    // keeps the function total without an unwrap.
    serde_json::to_string(&file).unwrap_or_else(|_| "{}".to_string())
}

/// Apply a playback sidecar to loaded settings. Only a sidecar that
/// (a) names the same last track as the settings file and (b) was
/// written no earlier than that file may move the position. (a)
/// keeps a deleted/reset settings file from resurrecting a track,
/// and a track change whose full settings save has not landed yet
/// from mixing one track's queue with another's position; (b) keeps
/// a downgrade's newer settings authoritative (see module docs).
/// Returns whether the position was taken from the sidecar.
pub fn apply_playback_state(
    settings: &mut Settings,
    state: &PlaybackState,
    settings_mtime_ms: Option<i64>,
) -> bool {
    if settings.last_track.as_ref() != Some(&state.last_track) {
        return false;
    }
    if let Some(mtime_ms) = settings_mtime_ms {
        if state.saved_at_ms < mtime_ms {
            return false;
        }
    }
    settings.last_position_seconds = state.last_position_seconds;
    true
}

/// Persist the current track/position to the tiny sidecar. Called
/// every few seconds while playing and after every full settings
/// save, so the sidecar is never older than the settings file in
/// normal operation.
pub fn save_playback_state(
    last_track: &SharedPath,
    last_position_seconds: f64,
) -> Result<(), String> {
    let path = playback_state_path().ok_or_else(|| "no config directory".to_string())?;
    let state = PlaybackState {
        saved_at_ms: now_unix_ms(),
        last_track: last_track.clone(),
        last_position_seconds,
    };
    write_atomically(&path, &playback_state_json(&state))
}

fn load_playback_state() -> Option<PlaybackState> {
    let path = playback_state_path()?;
    const MAX_BYTES: u64 = 64 * 1024;
    let bytes = read_bounded(&path, MAX_BYTES).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    parse_playback_state(&String::from_utf8_lossy(&bytes))
}

// --- Probe cache (`track-cache.json`) ---

/// One file's probed duration/tags. The entry's mere presence means
/// "this exact file (size + mtime) was already probed", including
/// the negative result (no duration, no tags) for corrupt or
/// untagged files, so those are not re-probed on every launch
/// either. Short JSON keys keep a 10k-entry cache compact; absent
/// keys are `None` (no such tag / unknown duration).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackCacheEntry {
    #[serde(rename = "p")]
    pub path: SharedPath,
    /// File size in bytes when probed.
    #[serde(rename = "s")]
    pub size: u64,
    /// File mtime (Unix ns, see `system_time_ns`) when probed.
    #[serde(rename = "m")]
    pub mtime_ns: i64,
    #[serde(rename = "d", skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(rename = "t", skip_serializing_if = "Option::is_none")]
    pub title: Option<Arc<str>>,
    #[serde(rename = "a", skip_serializing_if = "Option::is_none")]
    pub artist: Option<Arc<str>>,
    #[serde(rename = "al", skip_serializing_if = "Option::is_none")]
    pub album: Option<Box<str>>,
}

impl TrackCacheEntry {
    /// True when the file on disk is still the file that was probed
    /// (same size and mtime). Any tag edit, re-encode or replacement
    /// changes at least one of them and forces a re-probe; an
    /// unavailable mtime never matches, so such files always probe.
    pub fn matches(&self, size: u64, mtime_ns: Option<i64>) -> bool {
        self.size == size && mtime_ns == Some(self.mtime_ns)
    }

    pub fn duration_seconds(&self) -> Option<f64> {
        self.duration_ms.map(|ms| ms as f64 / 1_000.0)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct TrackCacheFile {
    v: u32,
    entries: Vec<TrackCacheEntry>,
}

impl Default for TrackCacheFile {
    fn default() -> Self {
        TrackCacheFile {
            v: 1,
            entries: Vec::new(),
        }
    }
}

/// Clean, de-duplicate (first entry per path wins, so callers pass
/// current-library entries before older leftovers), cap and sort
/// probe-cache entries. Sorting makes the written file canonical:
/// serialize -> parse -> serialize is a fixed point.
pub fn sanitize_track_cache(entries: Vec<TrackCacheEntry>) -> Vec<TrackCacheEntry> {
    use std::collections::HashSet;
    let mut seen: HashSet<SharedPath> = HashSet::new();
    let mut clean: Vec<TrackCacheEntry> = Vec::new();
    for mut entry in entries {
        if clean.len() >= MAX_TRACK_CACHE_ENTRIES {
            break;
        }
        let Some(path) = clean_track_path(&entry.path) else {
            continue;
        };
        if path
            .to_str()
            .map(|text| text.chars().count() > MAX_CACHE_PATH_CHARS)
            .unwrap_or(true)
        {
            continue;
        }
        if !seen.insert(path.clone()) {
            continue;
        }
        entry.path = path;
        entry.duration_ms = entry
            .duration_ms
            .filter(|ms| (1..=30 * 24 * 3600 * 1_000).contains(ms));
        let clean_optional = |label: Option<Arc<str>>| -> Option<Arc<str>> {
            label
                .map(|text| clean_label(&text))
                .filter(|text| !text.is_empty())
        };
        entry.title = clean_optional(entry.title);
        entry.artist = clean_optional(entry.artist);
        entry.album = entry
            .album
            .map(|text| clean_label(&text))
            .filter(|text| !text.is_empty())
            .map(|text| Box::from(&*text));
        clean.push(entry);
    }
    clean.sort_by_cached_key(|entry| entry.path.to_string_lossy().into_owned());
    clean
}

/// Parse the probe cache, salvaging every usable entry (one bad
/// entry must not discard 10k good ones). Returns an empty cache
/// for anything unusable; the only cost is one re-probe.
pub fn parse_track_cache(text: &str) -> Vec<TrackCacheEntry> {
    let text = strip_bom(text);
    if let Ok(file) = serde_json::from_str::<TrackCacheFile>(text) {
        // Newer format: ignore it (one re-probe) rather than
        // trusting entries whose meaning may have changed.
        if file.v != 1 {
            return Vec::new();
        }
        return sanitize_track_cache(file.entries);
    }
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => match serde_json::from_str(&clamp_json_numbers(text)) {
            Ok(value) => value,
            Err(_) => return Vec::new(),
        },
    };
    // Accept both the versioned object and a bare entry array.
    let entries = match value.as_object() {
        Some(object) => {
            if object.get("v").is_some_and(|v| !salvage_version_is_one(v)) {
                return Vec::new();
            }
            object.get("entries").and_then(|v| v.as_array())
        }
        None => value.as_array(),
    };
    let Some(entries) = entries else {
        return Vec::new();
    };
    let salvaged = entries
        .iter()
        .filter_map(|entry| {
            serde_json::from_value::<TrackCacheEntry>(entry.clone())
                .ok()
                .or_else(|| salvage_cache_entry(entry))
        })
        .collect();
    sanitize_track_cache(salvaged)
}

fn salvage_cache_entry(entry: &serde_json::Value) -> Option<TrackCacheEntry> {
    let object = entry.as_object()?;
    let number = |key: &str| {
        object.get(key).and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        })
    };
    let text = |key: &str| {
        object
            .get(key)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    };
    Some(TrackCacheEntry {
        path: SharedPath::from(text("p")?.as_str()),
        size: number("s").filter(|v| v.is_finite() && *v >= 0.0)? as u64,
        // Exact i64 first: an f64 round-trip would blur nanosecond
        // mtimes and simply never match (safe, but useless).
        mtime_ns: object.get("m").and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_f64().map(|f| f as i64))
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        })?,
        duration_ms: number("d")
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v as u64),
        title: text("t").map(shared_label),
        artist: text("a").map(shared_label),
        album: text("al").map(|s| s.into_boxed_str()),
    })
}

pub fn track_cache_json(entries: Vec<TrackCacheEntry>) -> String {
    let file = TrackCacheFile {
        v: 1,
        entries: sanitize_track_cache(entries),
    };
    serde_json::to_string(&file).unwrap_or_else(|_| "{}".to_string())
}

/// Load the probe cache. Missing/corrupt/oversized all mean an
/// empty cache (one re-probe), never an error worth surfacing.
pub fn load_track_cache() -> Vec<TrackCacheEntry> {
    let Some(path) = track_cache_path() else {
        return Vec::new();
    };
    const MAX_BYTES: u64 = 32 * 1024 * 1024;
    if std::fs::metadata(&path)
        .map(|m| m.len() > MAX_BYTES)
        .unwrap_or(false)
    {
        return Vec::new();
    }
    match read_bounded(&path, MAX_BYTES) {
        Ok(bytes) if bytes.len() as u64 <= MAX_BYTES => {
            parse_track_cache(&String::from_utf8_lossy(&bytes))
        }
        _ => Vec::new(),
    }
}

/// Persist the probe cache crash-safely. `generation` orders
/// overlapping saves (a background save racing the synchronous exit
/// flush): a save whose generation is older than the last one
/// written is skipped, so the newest snapshot always wins however
/// the threads happen to be scheduled.
pub fn save_track_cache(entries: Vec<TrackCacheEntry>, generation: u64) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static LAST_GENERATION: AtomicU64 = AtomicU64::new(0);
    let path = track_cache_path().ok_or_else(|| "no config directory".to_string())?;
    let text = track_cache_json(entries);
    // A poisoned lock only means an earlier writer panicked; the
    // file itself is protected by the atomic rename either way.
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if generation < LAST_GENERATION.load(Ordering::Relaxed) {
        return Ok(());
    }
    write_atomically(&path, &text)?;
    LAST_GENERATION.store(generation, Ordering::Relaxed);
    Ok(())
}

pub fn load() -> Settings {
    let Some(path) = settings_path() else {
        return Settings::default();
    };
    // Keep a copy of an unreadable file for manual recovery instead of
    // silently overwriting it on the next save. Never overwrite an
    // earlier backup: the first corrupt copy is the valuable one.
    let backup_once = |bytes: &[u8]| {
        write_backup_once(&path.with_extension("json.corrupt.bak"), bytes);
    };
    // Bounded read: check metadata first and cap the bytes actually
    // read, so a huge corrupt file cannot OOM startup before the size
    // check below ever runs (fs::read allocated the whole file first).
    const MAX_SETTINGS_BYTES: u64 = 64 * 1024 * 1024;
    // Captured before reading: the playback sidecar is applied only
    // when it is at least as new as this file (see
    // `apply_playback_state`).
    let settings_mtime_ms = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(system_time_ns)
        .map(|nanos| nanos.div_euclid(1_000_000));
    if std::fs::metadata(&path)
        .map(|m| m.len() > MAX_SETTINGS_BYTES)
        .unwrap_or(false)
    {
        // Preserve only a bounded prefix for manual recovery; copying
        // an absurd file whole could fill the disk.
        if let Ok(bytes) = read_bounded(&path, MAX_SETTINGS_BYTES) {
            backup_once(&bytes);
        }
        return Settings::default();
    }
    match read_bounded(&path, MAX_SETTINGS_BYTES) {
        Ok(bytes) => {
            if bytes.len() as u64 > MAX_SETTINGS_BYTES {
                backup_once(&bytes);
                return Settings::default();
            }
            let text = match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(error) => {
                    // Invalid UTF-8 (truncated write, disk corruption):
                    // back it up, then salvage what lossy decoding can
                    // instead of discarding every playlist.
                    let bytes = error.into_bytes();
                    backup_once(&bytes);
                    String::from_utf8_lossy(&bytes).into_owned()
                }
            };
            match parse_settings(&text) {
                Some(mut settings) => {
                    // Fresher position from the tiny sidecar, when
                    // it still describes this settings file. A
                    // missing/corrupt settings file deliberately
                    // does not resurrect a track from the sidecar:
                    // deleting settings.json stays a reset.
                    if let Some(state) = load_playback_state() {
                        apply_playback_state(&mut settings, &state, settings_mtime_ms);
                    }
                    settings
                }
                None => {
                    backup_once(text.as_bytes());
                    Settings::default()
                }
            }
        }
        // Missing file is the normal first run. Any other error
        // (permissions, I/O) must not look like "no settings": back up
        // what is there so the next save cannot destroy it unseen.
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            if let Ok(bytes) = read_bounded(&path, MAX_SETTINGS_BYTES) {
                backup_once(&bytes);
            }
            Settings::default()
        }
        Err(_) => Settings::default(),
    }
}

/// Borrowed view of `Settings` for serialization, so saving never
/// clones the playlists/favorites lists.
#[derive(Serialize)]
pub struct SettingsRef<'a> {
    pub volume: u32,
    pub volume_before_mute: u32,
    pub eq_db: [f32; 5],
    pub bass_db: f32,
    pub width_percent: f32,
    pub reverb_percent: f32,
    pub auto_eq: bool,
    pub shuffle: bool,
    pub repeat: bool,
    pub playlists: &'a [Playlist],
    pub favorites: &'a [SharedPath],
    pub last_track: Option<&'a SharedPath>,
    pub last_position_seconds: f64,
    pub last_queue: &'a [SharedPath],
    pub last_queue_base: &'a [SharedPath],
    pub last_queue_pos: usize,
    pub sort: &'a str,
    pub language: &'a str,
    pub open_playlist: Option<&'a str>,
    pub auto_strength: &'a str,
    pub ui_zoom: f32,
}

pub fn save_ref(settings: &SettingsRef<'_>) -> Result<(), String> {
    let path = settings_path().ok_or_else(|| "no config directory".to_string())?;
    // Never write non-finite scalars (serde_json would emit null, which a
    // strict reader could reject); clamp them exactly like sanitize().
    fn finite(v: f32, fallback: f32, min: f32, max: f32) -> f32 {
        if v.is_finite() {
            v.clamp(min, max)
        } else {
            fallback
        }
    }
    // Persist a bounded window around the playing track, not a
    // head truncation: past the cap the head no longer contains
    // the playing track and sanitize() would drop the whole
    // queue context on the next launch. The base order is
    // windowed around the same track for the same reason.
    let (queue_start, queue_end, queue_pos) = crate::core::queue_window_bounds(
        settings.last_queue.len(),
        settings.last_queue_pos,
        MAX_SAVED_QUEUE_ENTRIES,
    );
    let base_pos = settings
        .last_track
        .and_then(|track| {
            settings
                .last_queue_base
                .iter()
                .position(|path| path == track)
        })
        .unwrap_or(0);
    let (base_start, base_end, _) = crate::core::queue_window_bounds(
        settings.last_queue_base.len(),
        base_pos,
        MAX_SAVED_QUEUE_ENTRIES,
    );
    let clean = SettingsRef {
        volume: settings.volume.min(100),
        volume_before_mute: match settings.volume_before_mute {
            0 => default_volume_before_mute(),
            v => v.min(100),
        },
        eq_db: std::array::from_fn(|i| finite(settings.eq_db[i], 0.0, -12.0, 12.0)),
        bass_db: finite(settings.bass_db, 0.0, -12.0, 12.0),
        width_percent: finite(settings.width_percent, 100.0, 0.0, 200.0),
        reverb_percent: finite(settings.reverb_percent, 0.0, 0.0, 60.0),
        auto_eq: settings.auto_eq,
        shuffle: settings.shuffle,
        repeat: settings.repeat && !settings.shuffle,
        playlists: settings.playlists,
        favorites: settings.favorites,
        last_track: settings.last_track,
        last_position_seconds: if settings.last_position_seconds.is_finite() {
            settings
                .last_position_seconds
                .clamp(0.0, 30.0 * 24.0 * 3600.0)
        } else {
            0.0
        },
        last_queue: &settings.last_queue[queue_start..queue_end],
        last_queue_base: &settings.last_queue_base[base_start..base_end],
        last_queue_pos: queue_pos,
        sort: settings.sort,
        language: settings.language,
        open_playlist: settings.open_playlist,
        auto_strength: settings.auto_strength,
        ui_zoom: finite(settings.ui_zoom, 1.0, UI_ZOOM_MIN, UI_ZOOM_MAX),
    };
    // Compact, not pretty: pretty-printing inflates a large
    // library's settings by ~50% of pure whitespace. (Position-only
    // saves no longer rewrite this file at all — see the playback
    // sidecar — but playlist-sized saves still benefit.) Older
    // pretty-printed files load unchanged.
    let text = serde_json::to_string(&clean).map_err(|e| e.to_string())?;
    write_atomically(&path, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_old_config_defaults() {
        let mut settings = Settings {
            language: "fa".to_string(),
            volume: 42,
            ..Settings::default()
        };
        settings.playlists.push(Playlist {
            id: "p1".to_string(),
            name: "علاقه‌مندی‌ها".to_string(),
            tracks: vec![SavedTrack {
                path: SharedPath::from("/music/مرغ سحر.flac"),
                title: Arc::from("مرغ سحر"),
                artist: Arc::from("شجریان"),
            }],
        });
        let json = serde_json::to_string(&settings).expect("serialize");
        // Shared handles persist as the plain strings older versions
        // wrote (and can still read): no format change.
        assert!(json.contains(r#""path":"/music/مرغ سحر.flac""#), "{json}");
        assert!(json.contains(r#""title":"مرغ سحر""#), "{json}");
        let back: Settings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.language, "fa");
        assert_eq!(back.volume, 42);
        assert_eq!(&*back.playlists[0].tracks[0].title, "مرغ سحر");
        // Old/partial config: missing fields fall back to defaults.
        let old: Settings = serde_json::from_str("{\"volume\": 10}").expect("old config");
        assert_eq!(old.volume, 10);
        assert_eq!(old.language, "en");
        assert!(old.playlists.is_empty());
        // Interim config with a removed EQ-preset field: the field is
        // ignored and the saved manual EQ/bass values are preserved.
        let interim: Settings = serde_json::from_str(
            "{\"eq_preset\": \"soundcore\", \"eq_db\": [-2.0, -1.0, 0.0, 1.0, 1.0], \"bass_db\": -2.0}",
        )
        .expect("interim config");
        assert_eq!(interim.eq_db, [-2.0, -1.0, 0.0, 1.0, 1.0]);
        assert_eq!(interim.bass_db, -2.0);
        // Out-of-range / invalid values are sanitized, never trusted.
        let wild: Settings = serde_json::from_str(
            "{\"volume\": 99999, \"eq_db\": [1e30, -1e30, 0, 5, -5], \"bass_db\": 500, \
              \"width_percent\": -50, \"reverb_percent\": 900, \
              \"last_position_seconds\": -3, \"language\": \"xx\", \"sort\": \"bogus\", \
              \"auto_strength\": \"max\", \"shuffle\": true, \"repeat\": true}",
        )
        .expect("wild config");
        let wild = wild.sanitize();
        assert_eq!(wild.volume, 100);
        assert_eq!(wild.eq_db, [12.0, -12.0, 0.0, 5.0, -5.0]);
        assert_eq!(wild.bass_db, 12.0);
        assert_eq!(wild.width_percent, 0.0);
        assert_eq!(wild.reverb_percent, 60.0);
        assert_eq!(wild.last_position_seconds, 0.0);
        assert_eq!(wild.language, "en");
        assert_eq!(wild.sort, "title");
        assert_eq!(wild.auto_strength, "balanced");
        assert!(wild.shuffle && !wild.repeat);
        // Corrupt config must fail parsing so the caller can use defaults.
        assert!(serde_json::from_str::<Settings>("{not json").is_err());
        assert!(serde_json::from_str::<Settings>("").is_err());
    }

    #[test]
    fn corrupt_fields_do_not_discard_playlists() {
        // One wrong-typed field must not lose everything else.
        let salvaged = parse_settings(
            r#"{"volume": "loud", "eq_db": [3, "x", -2], "shuffle": "true",
                "playlists": [
                  {"id": "a", "name": "One", "tracks": [
                    {"path": "/m/1.mp3", "title": "One", "artist": "A"},
                    {"path": "/m/1.mp3", "title": "Dupe", "artist": "A"},
                    {"path": "  ", "title": "", "artist": ""},
                    {"path": "/m/2.flac"}
                  ]},
                  {"id": "a", "name": "", "tracks": []},
                  {"bogus": true},
                  42
                ],
                "favorites": ["/m/1.mp3", "/m/1.mp3", "", 7],
                "last_position_seconds": 1e30, "open_playlist": "gone"}"#,
        )
        .expect("salvageable object");
        assert_eq!(salvaged.volume, 80); // unusable -> default
        assert_eq!(salvaged.eq_db, [3.0, 0.0, -2.0, 0.0, 0.0]);
        assert!(salvaged.shuffle && !salvaged.repeat);
        // Duplicate-id playlist is kept under a fresh id, not merged/deleted;
        // the field-less playlist gets defaults instead of failing the file.
        assert_eq!(salvaged.playlists.len(), 3);
        assert_eq!(salvaged.playlists[0].id, "a");
        assert_eq!(salvaged.playlists[1].id, "a-2");
        assert_eq!(salvaged.playlists[1].name, "Playlist");
        assert_eq!(salvaged.playlists[0].tracks.len(), 2);
        assert_eq!(&*salvaged.playlists[0].tracks[1].title, "2");
        assert_eq!(salvaged.favorites, vec![SharedPath::from("/m/1.mp3")]);
        assert!(salvaged.last_position_seconds <= 30.0 * 24.0 * 3600.0);
        assert_eq!(salvaged.open_playlist, None);
        // Not a JSON object at all: caller backs it up and uses defaults.
        assert!(parse_settings("{not json").is_none());
        assert!(parse_settings("").is_none());
        assert!(parse_settings("[1,2]").is_none());
        // Legacy/interim fields are ignored, manual EQ preserved.
        let legacy = parse_settings(
            r#"{"recently_played": ["/m/9.mp3"], "spatial": true,
                "eq_preset": "soundcore", "eq_db": [1,2,3,4,5]}"#,
        )
        .expect("legacy");
        assert_eq!(legacy.eq_db, [1.0, 2.0, 3.0, 4.0, 5.0]);
    }

    #[test]
    fn salvage_keeps_playlist_with_one_bad_track_and_caps_labels() {
        // One wrong-typed track field must not drop the whole playlist.
        let salvaged = parse_settings(
            r#"{"playlists":[{"id":"a","name":"Keep","tracks":[
                {"path":"/m/1.mp3","title":123,"artist":"A"},
                {"path":"/m/2.mp3","title":"Two","artist":"B"},
                {"title":"no path"},
                {"path":".","title":"dot","artist":""}]}],
               "favorites":[".","..","/m/1.mp3"],"last_track":".."}"#,
        )
        .expect("salvageable");
        assert_eq!(salvaged.playlists.len(), 1);
        assert_eq!(salvaged.playlists[0].name, "Keep");
        assert_eq!(salvaged.playlists[0].tracks.len(), 2);
        assert_eq!(&*salvaged.playlists[0].tracks[0].title, "1");
        assert_eq!(salvaged.favorites, vec![SharedPath::from("/m/1.mp3")]);
        assert_eq!(salvaged.last_track, None);
        // Absurd tag lengths are capped during sanitize.
        let long = "x".repeat(5000);
        let settings = parse_settings(&format!(
            r#"{{"playlists":[{{"id":"a","name":"P","tracks":[{{"path":"/m/1.mp3","title":"{long}","artist":"{long}"}}]}}]}}"#
        ))
        .expect("long labels");
        assert_eq!(settings.playlists[0].tracks[0].title.chars().count(), 300);
        assert_eq!(settings.playlists[0].tracks[0].artist.chars().count(), 300);
    }

    #[test]
    fn queue_context_round_trips_salvages_and_rejects_inconsistency() {
        // Full context (playing order, source order, exact duplicate
        // copy) survives a round trip.
        let settings = Settings {
            last_track: Some(SharedPath::from("/m/b.mp3")),
            last_queue: vec![
                SharedPath::from("/m/a.mp3"),
                SharedPath::from("/m/b.mp3"),
                SharedPath::from("/m/b.mp3"),
            ],
            last_queue_base: vec![SharedPath::from("/m/b.mp3"), SharedPath::from("/m/a.mp3")],
            last_queue_pos: 2,
            ..Settings::default()
        };
        let json = serde_json::to_string(&settings).expect("serialize");
        let back = parse_settings(&json).expect("parse");
        assert_eq!(back.last_queue.len(), 3);
        assert_eq!(back.last_queue_pos, 2);
        assert_eq!(back.last_queue_base[0], "/m/b.mp3");
        // Interning: the duplicated queue entry, the base entry and
        // the last track are one shared allocation after load.
        assert!(back.last_queue[1].ptr_eq(&back.last_queue[2]));
        assert!(back.last_queue[1].ptr_eq(&back.last_queue_base[0]));
        assert!(back.last_queue[1].ptr_eq(back.last_track.as_ref().expect("last")));
        // Older settings without queue fields load with an empty context
        // (the app derives one), never an error.
        let old = parse_settings(r#"{"last_track":"/m/a.mp3"}"#).expect("old");
        assert!(old.last_queue.is_empty() && old.last_queue_pos == 0);
        // Salvage: wrong-typed entries are dropped, usable ones kept,
        // and a stale position is re-anchored on the last track.
        let salvaged = parse_settings(
            r#"{"volume":"loud","last_track":"/m/./b.mp3",
                "last_queue":["/m/a.mp3",7,"","/m/b.mp3"],
                "last_queue_base":"nope","last_queue_pos":99}"#,
        )
        .expect("salvage");
        assert_eq!(
            salvaged.last_queue,
            vec![SharedPath::from("/m/a.mp3"), SharedPath::from("/m/b.mp3")]
        );
        assert!(salvaged.last_queue_base.is_empty());
        assert_eq!(salvaged.last_queue_pos, 1);
        // A queue that does not contain the last track (or has no last
        // track at all) is inconsistent and dropped, not trusted.
        let orphan = parse_settings(
            r#"{"last_track":"/m/z.mp3","last_queue":["/m/a.mp3"],"last_queue_pos":0}"#,
        )
        .expect("orphan");
        assert!(orphan.last_queue.is_empty());
        let no_last = parse_settings(r#"{"last_queue":["/m/a.mp3"]}"#).expect("no last");
        assert!(no_last.last_queue.is_empty());
    }

    #[test]
    fn path_normalization_dedupes_spellings() {
        use std::path::{Path, PathBuf};
        assert_eq!(
            normalize_path(Path::new("/music/./sub/../a.mp3")),
            PathBuf::from("/music/a.mp3")
        );
        assert_eq!(
            normalize_path(Path::new("../../a.mp3")),
            PathBuf::from("../../a.mp3")
        );
        assert_eq!(normalize_path(Path::new("")), PathBuf::new());
        // `..` at a root cannot climb: dropped on every platform,
        // including Windows rooted-but-driveless spellings.
        assert_eq!(
            normalize_path(Path::new("/../a.mp3")),
            PathBuf::from("/a.mp3")
        );
        assert_eq!(
            normalize_path(Path::new("/a/../../b.mp3")),
            PathBuf::from("/b.mp3")
        );
        // Same file via two spellings in one playlist collapses to one.
        let settings = parse_settings(
            r#"{"playlists":[{"id":"p","name":"P","tracks":[
                {"path":"/m/./a.mp3","title":"A","artist":"X"},
                {"path":"/m/sub/../a.mp3","title":"A","artist":"X"}]}],
               "favorites":["/m/./a.mp3","/m/a.mp3"]}"#,
        )
        .expect("parse");
        assert_eq!(settings.playlists[0].tracks.len(), 1);
        assert_eq!(settings.favorites.len(), 1);
        // Directory spellings are not tracks: "/music/." and
        // "/music/sub/.." normalize to directories, "/" has no file
        // name; none may survive as playlist/favorite/last/queue rows.
        let settings = parse_settings(
            r#"{"playlists":[{"id":"p","name":"P","tracks":[
                {"path":"/music/.","title":"A","artist":"X"},
                {"path":"/music/sub/..","title":"A","artist":"X"},
                {"path":"/","title":"A","artist":"X"},
                {"path":"/music/ok.mp3","title":"A","artist":"X"}]}],
               "favorites":["/music/.","/music/ok.mp3"],
               "last_track":"/music/..",
               "last_queue":["/music/."]}"#,
        )
        .expect("parse");
        assert_eq!(settings.playlists[0].tracks.len(), 1);
        assert_eq!(settings.playlists[0].tracks[0].path, "/music/ok.mp3");
        assert_eq!(settings.favorites, vec![SharedPath::from("/music/ok.mp3")]);
        assert_eq!(settings.last_track, None);
        assert!(settings.last_queue.is_empty());
        // Case variants: one entry on Windows/macOS (case-insensitive
        // filesystems — the same file spelled two ways must not
        // duplicate in a playlist or favorites), two on Linux (they
        // can be genuinely different files there). The first
        // spelling is kept verbatim either way.
        let settings = parse_settings(
            r#"{"playlists":[{"id":"p","name":"P","tracks":[
                {"path":"/Music/Song.mp3","title":"A","artist":"X"},
                {"path":"/music/song.mp3","title":"A","artist":"X"}]}],
               "favorites":["/Music/Song.mp3","/music/song.mp3"],
               "last_track":"/music/song.mp3",
               "last_queue":["/Music/Song.mp3"],"last_queue_pos":0}"#,
        )
        .expect("parse");
        let expected = if crate::shared_path::CASE_INSENSITIVE_FS {
            1
        } else {
            2
        };
        assert_eq!(settings.playlists[0].tracks.len(), expected);
        assert_eq!(settings.favorites.len(), expected);
        assert_eq!(
            settings.playlists[0].tracks[0].path.as_path(),
            Path::new("/Music/Song.mp3")
        );
        // The persisted queue context stays consistent with the last
        // track under the same identity rules (never dropped as
        // inconsistent just for a case difference on Windows/macOS;
        // on Linux the queue simply does not contain that track).
        assert_eq!(
            settings.last_queue.len(),
            if crate::shared_path::CASE_INSENSITIVE_FS {
                1
            } else {
                0
            }
        );
    }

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
    }

    fn assert_settings_invariants(s: &Settings) {
        assert!(s.volume <= 100);
        for band in s.eq_db {
            assert!(band.is_finite() && (-12.0..=12.0).contains(&band));
        }
        assert!(s.bass_db.is_finite() && (-12.0..=12.0).contains(&s.bass_db));
        assert!(s.width_percent.is_finite() && (0.0..=200.0).contains(&s.width_percent));
        assert!(s.reverb_percent.is_finite() && (0.0..=60.0).contains(&s.reverb_percent));
        assert!(s.ui_zoom.is_finite() && (UI_ZOOM_MIN..=UI_ZOOM_MAX).contains(&s.ui_zoom));
        assert!(matches!(s.language.as_str(), "en" | "fa"));
        assert!(matches!(
            s.sort.as_str(),
            "title" | "artist" | "size" | "recent"
        ));
        assert!(matches!(
            s.auto_strength.as_str(),
            "gentle" | "balanced" | "strong"
        ));
        assert!(!(s.shuffle && s.repeat));
        assert!(s.last_position_seconds.is_finite());
        assert!((0.0..=30.0 * 24.0 * 3600.0).contains(&s.last_position_seconds));
        assert!(s.playlists.len() <= 5_000);
        let mut ids = std::collections::HashSet::new();
        for playlist in &s.playlists {
            assert!(!playlist.id.trim().is_empty(), "blank playlist id");
            assert!(
                ids.insert(playlist.id.clone()),
                "dup playlist id {}",
                playlist.id
            );
            assert!(!playlist.name.trim().is_empty(), "blank playlist name");
            assert!(playlist.name.chars().count() <= 80);
            assert!(!playlist.name.chars().any(crate::core::is_unsafe_label_char));
            let mut paths = std::collections::HashSet::new();
            for track in &playlist.tracks {
                assert!(
                    track.path.file_name().is_some(),
                    "dir track {:?}",
                    track.path
                );
                assert!(paths.insert(track.path.clone()), "dup track path");
                for label in [&track.title, &track.artist] {
                    assert!(!label.trim().is_empty(), "blank label");
                    assert!(
                        label.chars().count() <= 300,
                        "label {} chars",
                        label.chars().count()
                    );
                    assert!(!label.chars().any(crate::core::is_unsafe_label_char));
                }
            }
        }
        let mut favorites = std::collections::HashSet::new();
        for favorite in &s.favorites {
            assert!(favorite.file_name().is_some());
            assert!(favorites.insert(favorite.clone()), "dup favorite");
        }
        if let Some(open) = &s.open_playlist {
            assert!(s.playlists.iter().any(|p| &p.id == open));
        }
        assert!(s.last_queue.len() <= MAX_SAVED_QUEUE_ENTRIES);
        assert!(s.last_queue_base.len() <= MAX_SAVED_QUEUE_ENTRIES);
        if s.last_queue.is_empty() {
            assert_eq!(s.last_queue_pos, 0);
        } else {
            assert!(s.last_queue_pos < s.last_queue.len());
            assert_eq!(s.last_track.as_ref(), s.last_queue.get(s.last_queue_pos));
        }
        if s.last_track.is_none() {
            assert_eq!(s.last_position_seconds, 0.0);
        }
    }

    #[test]
    fn fuzz_parse_settings_mutations_never_panic_and_stay_sanitized() {
        let seed = r#"{"volume":42,"eq_db":[1,-2,3,4,5],"bass_db":2.5,"width_percent":130,
            "reverb_percent":10,"auto_eq":true,"shuffle":true,"repeat":true,
            "playlists":[{"id":"a","name":"علاقه‌مندی‌ها","tracks":[
              {"path":"/m/مرغ سحر.flac","title":"مرغ سحر","artist":"شجریان"},
              {"path":"/m/b.mp3","title":"","artist":""}]},
              {"id":"a","name":"","tracks":[]}],
            "favorites":["/m/b.mp3","/m/b.mp3"],"last_track":"/m/b.mp3",
            "last_position_seconds":12.5,"last_queue":["/m/b.mp3","/m/b.mp3"],
            "last_queue_base":["/m/b.mp3"],"last_queue_pos":1,
            "sort":"artist","language":"fa","open_playlist":"a","auto_strength":"strong"}"#;
        let mut rng = Fuzz(0x5eed_0010);
        let alphabet: Vec<char> = "{}[]\",:0123456789.eE+-truefalsn\\/ \n\téی\u{1}\u{200c}"
            .chars()
            .collect();
        for round in 0..3_000 {
            let text = match round % 3 {
                // Truncations of a valid file (partial writes).
                0 => seed[..seed
                    .char_indices()
                    .nth(rng.below(seed.chars().count()))
                    .map(|(i, _)| i)
                    .unwrap_or(0)]
                    .to_string(),
                // Random character mutations of a valid file.
                1 => {
                    let mut chars: Vec<char> = seed.chars().collect();
                    for _ in 0..1 + rng.below(8) {
                        let i = rng.below(chars.len());
                        chars[i] = alphabet[rng.below(alphabet.len())];
                    }
                    chars.into_iter().collect()
                }
                // Pure fragment soup.
                _ => (0..rng.below(120))
                    .map(|_| alphabet[rng.below(alphabet.len())])
                    .collect(),
            };
            if let Some(settings) = parse_settings(&text) {
                assert_settings_invariants(&settings);
                // Sanitized settings round-trip stably: serialize ->
                // parse -> serialize is a fixed point.
                let json = serde_json::to_string(&settings).expect("serialize sanitized");
                let back = parse_settings(&json).expect("reparse sanitized");
                assert_settings_invariants(&back);
                assert_eq!(serde_json::to_string(&back).expect("reserialize"), json);
            }
        }
        // Deeply nested JSON must be rejected, not overflow the stack.
        assert!(parse_settings(&"[".repeat(10_000)).is_none());
        assert!(parse_settings(&format!("{{\"a\":{}}}", "[".repeat(10_000))).is_none());
        // Huge exponents / wrong types salvage to in-range values.
        let wild = parse_settings(
            r#"{"volume":1e999,"eq_db":[1e999,-1e999,"x",null,true],"bass_db":-1e999,
                "width_percent":1e999,"reverb_percent":null,"last_position_seconds":1e999,
                "last_queue_pos":1e999,"playlists":"nope","favorites":{}}"#,
        )
        .expect("wild object");
        assert_settings_invariants(&wild);
    }

    #[test]
    fn fuzz_sanitize_random_structured_settings() {
        let mut rng = Fuzz(0x5eed_0011);
        let labels = ["", " ", "\u{200c}", "\u{1}\n", "🎵 Song", "x", "علاقه‌مندی‌ها"];
        let paths = [
            "",
            " ",
            ".",
            "..",
            "/",
            "/m/a.mp3",
            "/m/./a.mp3",
            "/m/sub/../a.mp3",
            "rel/b.flac",
            "/m/.",
            "C:\\Music\\Song.mp3",
        ];
        for _ in 0..1_000 {
            let mut settings = Settings {
                volume: rng.next() as u32,
                eq_db: std::array::from_fn(|_| f32::from_bits(rng.next() as u32)),
                bass_db: f32::from_bits(rng.next() as u32),
                width_percent: f32::from_bits(rng.next() as u32),
                reverb_percent: f32::from_bits(rng.next() as u32),
                shuffle: rng.below(2) == 0,
                repeat: rng.below(2) == 0,
                last_position_seconds: f64::from_bits(rng.next()),
                language: labels[rng.below(labels.len())].to_string(),
                sort: labels[rng.below(labels.len())].to_string(),
                auto_strength: labels[rng.below(labels.len())].to_string(),
                ..Settings::default()
            };
            for p in 0..rng.below(4) {
                settings.playlists.push(Playlist {
                    id: if p == 0 {
                        "dup".into()
                    } else {
                        labels[rng.below(labels.len())].into()
                    },
                    name: labels[rng.below(labels.len())].repeat(1 + rng.below(30)),
                    tracks: (0..rng.below(6))
                        .map(|_| SavedTrack {
                            path: SharedPath::from(paths[rng.below(paths.len())]),
                            title: Arc::from(
                                labels[rng.below(labels.len())].repeat(1 + rng.below(60)),
                            ),
                            artist: Arc::from(labels[rng.below(labels.len())]),
                        })
                        .collect(),
                });
            }
            settings.favorites = (0..rng.below(6))
                .map(|_| SharedPath::from(paths[rng.below(paths.len())]))
                .collect();
            settings.last_track =
                (rng.below(2) == 0).then(|| SharedPath::from(paths[rng.below(paths.len())]));
            settings.last_queue = (0..rng.below(6))
                .map(|_| SharedPath::from(paths[rng.below(paths.len())]))
                .collect();
            settings.last_queue_base = settings.last_queue.clone();
            settings.last_queue_pos = rng.below(10);
            let sanitized = settings.sanitize();
            assert_settings_invariants(&sanitized);
            // Sanitize is idempotent through a serialize/parse cycle.
            let json = serde_json::to_string(&sanitized).expect("serialize");
            let back = parse_settings(&json).expect("reparse");
            assert_eq!(serde_json::to_string(&back).expect("reserialize"), json);
        }
        // Long file stem with an empty title: the filename fallback
        // label is capped like any other label.
        let long_stem = "y".repeat(2_000);
        let settings = parse_settings(&format!(
            r#"{{"playlists":[{{"id":"a","name":"P","tracks":[{{"path":"/m/{long_stem}.mp3","title":"","artist":""}}]}}]}}"#
        ))
        .expect("long stem");
        assert!(settings.playlists[0].tracks[0].title.chars().count() <= 300);
        // Invisible-only names/labels get visible fallbacks.
        let settings = parse_settings(
            "{\"playlists\":[{\"id\":\"a\",\"name\":\"\\u200c\",\"tracks\":[{\"path\":\"/m/a.mp3\",\"title\":\"\\u200c\",\"artist\":\"\\u00a0\"}]}]}",
        )
        .expect("invisible labels");
        assert_eq!(settings.playlists[0].name, "Playlist");
        assert_eq!(&*settings.playlists[0].tracks[0].title, "a");
        assert_eq!(&*settings.playlists[0].tracks[0].artist, "Local audio");
    }

    #[test]
    fn salvage_numeric_booleans_string_versions_and_invisible_padding() {
        // Numeric 1/0 booleans survive salvage (the string volume
        // forces the salvage path; strict parsing rejects it).
        let settings = parse_settings(r#"{"volume":"50","auto_eq":1,"shuffle":0,"repeat":1}"#)
            .expect("numeric booleans");
        assert_eq!(settings.volume, 50);
        assert!(settings.auto_eq);
        assert!(!settings.shuffle);
        assert!(settings.repeat);
        // String-spelled version/numbers in the sidecars are this
        // build's format; a string "2" is still a newer format.
        let state = parse_playback_state(
            r#"{"v":"1","saved_at_ms":"1700000000000","last_track":"/m/a.mp3","last_position_seconds":"12.5"}"#,
        )
        .expect("string sidecar");
        assert_eq!(state.last_position_seconds, 12.5);
        assert!(parse_playback_state(
            r#"{"v":"2","saved_at_ms":1,"last_track":"/m/a.mp3","last_position_seconds":1}"#
        )
        .is_none());
        let cache = parse_track_cache(
            r#"{"v":"1","entries":[{"p":"/m/a.mp3","s":"123","m":"456","d":"7000"}]}"#,
        );
        assert_eq!(cache.len(), 1);
        assert_eq!(cache[0].size, 123);
        assert_eq!(cache[0].duration_ms, Some(7000));
        // Invisible padding before the real text must not eat the
        // playlist-name / label caps and discard the text.
        let padded_name = format!("{}Road", "\u{200c}".repeat(100));
        let padded_title = format!("{}Song", "\u{200c}".repeat(400));
        let settings = parse_settings(&format!(
            r#"{{"playlists":[{{"id":"a","name":"{padded_name}","tracks":[{{"path":"/m/a.mp3","title":"{padded_title}","artist":"Sia"}}]}}]}}"#
        ))
        .expect("invisible padding");
        assert_eq!(settings.playlists[0].name, "Road");
        assert_eq!(&*settings.playlists[0].tracks[0].title, "Song");
    }

    #[test]
    fn playback_sidecar_round_trip_and_merge_rules() {
        let state = PlaybackState {
            saved_at_ms: 1_700_000_000_000,
            last_track: SharedPath::from("/m/مرغ سحر.flac"),
            last_position_seconds: 83.25,
        };
        let json = playback_state_json(&state);
        // The whole point: ~150 bytes instead of every playlist.
        assert!(json.len() < 200, "{json}");
        assert_eq!(parse_playback_state(&json), Some(state.clone()));

        let settings_with = |track: Option<&str>, position: f64| Settings {
            last_track: track.map(SharedPath::from),
            last_position_seconds: position,
            ..Settings::default()
        };
        // Same track, sidecar newer than (or as new as) settings:
        // the sidecar position wins.
        let mut settings = settings_with(Some("/m/مرغ سحر.flac"), 10.0);
        assert!(apply_playback_state(
            &mut settings,
            &state,
            Some(state.saved_at_ms - 5_000)
        ));
        assert_eq!(settings.last_position_seconds, 83.25);
        let mut settings = settings_with(Some("/m/مرغ سحر.flac"), 10.0);
        assert!(apply_playback_state(
            &mut settings,
            &state,
            Some(state.saved_at_ms)
        ));
        // Settings newer than the sidecar (downgrade rewrote
        // settings.json and ignored the sidecar, hand edit, copied
        // file): settings stay authoritative, no resurrection.
        let mut settings = settings_with(Some("/m/مرغ سحر.flac"), 10.0);
        assert!(!apply_playback_state(
            &mut settings,
            &state,
            Some(state.saved_at_ms + 1)
        ));
        assert_eq!(settings.last_position_seconds, 10.0);
        // Different track (track change not yet in settings, or
        // settings reset): never mix queue and position across
        // tracks, and never resurrect a track into empty settings.
        let mut settings = settings_with(Some("/m/other.mp3"), 10.0);
        assert!(!apply_playback_state(&mut settings, &state, None));
        assert_eq!(settings.last_position_seconds, 10.0);
        let mut settings = settings_with(None, 0.0);
        assert!(!apply_playback_state(&mut settings, &state, None));
        assert_eq!(settings.last_track, None);
        // Unknown settings mtime: same-track sidecar still applies.
        let mut settings = settings_with(Some("/m/مرغ سحر.flac"), 10.0);
        assert!(apply_playback_state(&mut settings, &state, None));

        // Salvage + sanitation, like settings.
        let salvaged = parse_playback_state(
            r#"{"v":1,"saved_at_ms":1700000000000,"last_track":"/m/./a.mp3",
                "last_position_seconds":1e30}"#,
        )
        .expect("salvage");
        assert_eq!(salvaged.last_track, "/m/a.mp3");
        assert_eq!(salvaged.last_position_seconds, 30.0 * 24.0 * 3600.0);
        assert!(parse_playback_state("{not json").is_none());
        assert!(parse_playback_state("{}").is_none());
        assert!(parse_playback_state(
            r#"{"saved_at_ms":-5,"last_track":"/m/a.mp3","last_position_seconds":3}"#
        )
        .is_none());
        assert!(parse_playback_state(
            r#"{"saved_at_ms":5,"last_track":"/music/.","last_position_seconds":3}"#
        )
        .is_none());
        assert!(
            parse_playback_state(r#"{"saved_at_ms":"soon","last_track":"/m/a.mp3"}"#).is_none()
        );
    }

    #[test]
    fn track_cache_round_trip_salvage_and_fingerprint() {
        let entry = |path: &str| TrackCacheEntry {
            path: SharedPath::from(path),
            size: 8_000_000,
            mtime_ns: 1_700_000_000_123_456_789,
            duration_ms: Some(213_456),
            title: Some(Arc::from("مرغ سحر")),
            artist: Some(Arc::from("شجریان")),
            album: Some(Box::from("آلبوم")),
        };
        // Negative result: probed, nothing found. Still an entry, so
        // the file is not re-probed on every launch.
        let negative = TrackCacheEntry {
            path: SharedPath::from("/m/broken.mp3"),
            size: 12,
            mtime_ns: 42,
            ..TrackCacheEntry::default()
        };
        let json = track_cache_json(vec![entry("/m/b.flac"), negative.clone()]);
        assert!(json.contains(r#""p":"/m/b.flac""#), "{json}");
        assert!(json.contains(r#""d":213456"#), "{json}");
        // Absent tags serialize as absent keys, not nulls.
        assert!(!json.contains("null"), "{json}");
        let back = parse_track_cache(&json);
        assert_eq!(back.len(), 2);
        // Canonical order: sorted by path.
        assert_eq!(back[0].path, "/m/b.flac");
        assert_eq!(back[0], entry("/m/b.flac"));
        assert_eq!(back[1], negative);
        assert_eq!(back[0].duration_seconds(), Some(213.456));
        // Serialize -> parse -> serialize is a fixed point.
        assert_eq!(track_cache_json(back), json);

        // Fingerprint: exact size+mtime only.
        let cached = entry("/m/b.flac");
        assert!(cached.matches(8_000_000, Some(1_700_000_000_123_456_789)));
        assert!(!cached.matches(8_000_001, Some(1_700_000_000_123_456_789)));
        assert!(!cached.matches(8_000_000, Some(1_700_000_000_123_456_790)));
        assert!(!cached.matches(8_000_000, None));

        // Salvage: bad entries drop individually, usable fields of
        // wrong-typed entries survive, duplicates keep the first,
        // directory paths and absurd durations are cleaned.
        let salvaged = parse_track_cache(
            r#"{"v":1,"entries":[
                {"p":"/m/a.mp3","s":100,"m":1700000000000000000,"d":61000,
                 "t":"A","a":"X","al":"Alb"},
                {"p":"/m/a.mp3","s":999,"m":1,"t":"Dupe"},
                {"p":"/music/.","s":1,"m":1},
                {"p":"/m/b.mp3","s":"big","m":2},
                {"p":"/m/c.mp3","s":5,"m":3,"d":999999999999,"t":123},
                42,
                {"s":1,"m":1}
            ]}"#,
        );
        assert_eq!(salvaged.len(), 2, "{salvaged:?}");
        assert_eq!(salvaged[0].path, "/m/a.mp3");
        assert_eq!(salvaged[0].size, 100);
        assert_eq!(&*salvaged[0].title.clone().expect("title"), "A");
        assert_eq!(salvaged[1].path, "/m/c.mp3");
        assert_eq!(salvaged[1].duration_ms, None);
        assert_eq!(salvaged[1].title, None);
        // Bare array and garbage are both safe.
        assert_eq!(
            parse_track_cache(r#"[{"p":"/m/a.mp3","s":1,"m":2}]"#).len(),
            1
        );
        assert!(parse_track_cache("{not json").is_empty());
        assert!(parse_track_cache("").is_empty());
        assert!(parse_track_cache("{}").is_empty());

        // Cap: caller priority order wins, then canonical sort.
        let many: Vec<TrackCacheEntry> = (0..MAX_TRACK_CACHE_ENTRIES + 5)
            .map(|i| TrackCacheEntry {
                path: SharedPath::from(format!("/m/{i:06}.mp3").as_str()),
                size: 1,
                mtime_ns: 1,
                ..TrackCacheEntry::default()
            })
            .collect();
        let capped = sanitize_track_cache(many);
        assert_eq!(capped.len(), MAX_TRACK_CACHE_ENTRIES);
        assert_eq!(capped[0].path, "/m/000000.mp3");
    }

    #[test]
    fn fuzz_sidecar_mutations_never_panic_and_stay_sanitized() {
        let cache_seed = track_cache_json(vec![
            TrackCacheEntry {
                path: SharedPath::from("/m/مرغ سحر.flac"),
                size: 8_000_000,
                mtime_ns: 1_700_000_000_123_456_789,
                duration_ms: Some(213_456),
                title: Some(Arc::from("مرغ سحر")),
                artist: Some(Arc::from("شجریان")),
                album: Some(Box::from("آلبوم")),
            },
            TrackCacheEntry {
                path: SharedPath::from("/m/b.mp3"),
                size: 12,
                mtime_ns: -5,
                ..TrackCacheEntry::default()
            },
        ]);
        let playback_seed = playback_state_json(&PlaybackState {
            saved_at_ms: 1_700_000_000_000,
            last_track: SharedPath::from("/m/b.mp3"),
            last_position_seconds: 83.25,
        });
        let mut rng = Fuzz(0x5eed_0020);
        let alphabet: Vec<char> = "{}[]\",:0123456789.eE+-truefalsn\\/ \n\téی\u{1}\u{200c}"
            .chars()
            .collect();
        let mutate = |rng: &mut Fuzz, seed: &str, round: usize| -> String {
            match round % 3 {
                0 => seed[..seed
                    .char_indices()
                    .nth(rng.below(seed.chars().count()))
                    .map(|(i, _)| i)
                    .unwrap_or(0)]
                    .to_string(),
                1 => {
                    let mut chars: Vec<char> = seed.chars().collect();
                    for _ in 0..1 + rng.below(8) {
                        let i = rng.below(chars.len());
                        chars[i] = alphabet[rng.below(alphabet.len())];
                    }
                    chars.into_iter().collect()
                }
                _ => (0..rng.below(120))
                    .map(|_| alphabet[rng.below(alphabet.len())])
                    .collect(),
            }
        };
        for round in 0..3_000 {
            let entries = parse_track_cache(&mutate(&mut rng, &cache_seed, round));
            assert!(entries.len() <= MAX_TRACK_CACHE_ENTRIES);
            let mut seen = std::collections::HashSet::new();
            let mut previous: Option<String> = None;
            for entry in &entries {
                assert!(entry.path.file_name().is_some(), "{entry:?}");
                assert!(seen.insert(entry.path.clone()), "dup {entry:?}");
                let key = entry.path.to_string_lossy().into_owned();
                if let Some(previous) = &previous {
                    assert!(previous <= &key, "unsorted cache");
                }
                previous = Some(key);
                if let Some(ms) = entry.duration_ms {
                    assert!((1..=30 * 24 * 3600 * 1_000).contains(&ms));
                }
                for label in [&entry.title, &entry.artist].into_iter().flatten() {
                    assert!(!label.trim().is_empty());
                    assert!(label.chars().count() <= 300);
                    assert!(!label.chars().any(crate::core::is_unsafe_label_char));
                }
                if let Some(album) = &entry.album {
                    assert!(!album.trim().is_empty());
                    assert!(album.chars().count() <= 300);
                }
            }
            // Round-trip fixed point.
            let json = track_cache_json(entries);
            assert_eq!(track_cache_json(parse_track_cache(&json)), json);

            if let Some(state) = parse_playback_state(&mutate(&mut rng, &playback_seed, round)) {
                assert!(state.saved_at_ms >= 0);
                assert!(state.last_track.file_name().is_some());
                assert!(state.last_position_seconds.is_finite());
                assert!((0.0..=30.0 * 24.0 * 3600.0).contains(&state.last_position_seconds));
                assert_eq!(
                    parse_playback_state(&playback_state_json(&state)),
                    Some(state)
                );
            }
        }
        assert!(parse_track_cache(&"[".repeat(10_000)).is_empty());
        assert!(parse_playback_state(&"[".repeat(10_000)).is_none());
    }

    #[test]
    fn read_bounded_caps_allocation_and_rejects_non_regular_files() {
        let dir =
            std::env::temp_dir().join(format!("samava-bounded-read-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        // Oversized regular file: at most cap+1 bytes come back, so
        // the caller can reject it without allocating it whole.
        let big = dir.join("big.json");
        std::fs::write(&big, vec![b'x'; 10_000]).expect("write big");
        assert_eq!(read_bounded(&big, 100).expect("bounded").len(), 101);
        // A directory is an error, never a blocking/empty read.
        assert!(read_bounded(&dir, 100).is_err());
        // A FIFO in place of settings.json must fail fast instead of
        // blocking startup in File::open forever.
        #[cfg(unix)]
        {
            let fifo = dir.join("settings.json");
            let made = std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if made {
                assert!(read_bounded(&fifo, 100).is_err());
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_huge_enum_and_name_fields_stay_bounded_and_correct() {
        // Multi-megabyte corrupt enum/name values: rejected/capped
        // without a whole-string lowercase/collect copy, and a huge
        // leading blank run must not eat the playlist-name cap.
        let settings = Settings {
            language: format!("fa-{}", "x".repeat(1_000_000)),
            sort: "z".repeat(1_000_000),
            auto_strength: " Strong ".to_string(),
            playlists: vec![Playlist {
                id: "p1".to_string(),
                name: format!("{}Road trip{}", " ".repeat(100_000), "x".repeat(100_000)),
                tracks: Vec::new(),
            }],
            ..Settings::default()
        }
        .sanitize();
        assert_eq!(settings.language, "fa");
        assert_eq!(settings.sort, "title");
        assert_eq!(settings.auto_strength, "strong");
        assert_eq!(settings.playlists[0].name.chars().count(), 80);
        assert!(settings.playlists[0].name.starts_with("Road trip"));
    }

    #[test]
    fn write_atomically_replaces_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join(format!(
            "samava-atomic-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("settings.json");
        write_atomically(&path, "{\"a\":1}").expect("first write");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "{\"a\":1}");
        write_atomically(&path, "{\"a\":2}").expect("replace");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "{\"a\":2}");
        let names: Vec<String> = std::fs::read_dir(&dir)
            .expect("list")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.json".to_string()]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "state files are owner-only");
            let dir_mode = std::fs::metadata(&dir)
                .expect("dir metadata")
                .permissions()
                .mode();
            assert_eq!(dir_mode & 0o777, 0o700, "state dir is owner-only");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_backup_is_owner_only_and_never_follows_a_symlink() {
        let dir = std::env::temp_dir().join(format!(
            "samava-backup-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let backup = dir.join("settings.json.corrupt.bak");
        write_backup_once(&backup, b"corrupt-one");
        write_backup_once(&backup, b"corrupt-two");
        assert_eq!(
            std::fs::read_to_string(&backup).expect("read backup"),
            "corrupt-one",
            "first backup wins"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&backup)
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "backup holds library paths");
            // A pre-planted symlink at the backup path must not be
            // followed into its target.
            let target = dir.join("victim.txt");
            std::fs::write(&target, "original").expect("victim");
            let linked = dir.join("linked.bak");
            std::os::unix::fs::symlink(&target, &linked).expect("link");
            write_backup_once(&linked, b"overwrite");
            assert_eq!(
                std::fs::read_to_string(&target).expect("read victim"),
                "original"
            );
            // Same for a pre-planted symlink at a predictable
            // atomic-write temp name: the write moves to the next
            // name and the link target is untouched.
            let settings = dir.join("settings.json");
            for unique in 0..64 {
                let tmp =
                    settings.with_extension(format!("json.tmp-{}-{unique}", std::process::id()));
                let _ = std::os::unix::fs::symlink(&target, &tmp);
            }
            write_atomically(&settings, "{\"ok\":true}").expect("atomic write");
            assert_eq!(
                std::fs::read_to_string(&settings).expect("read settings"),
                "{\"ok\":true}"
            );
            assert_eq!(
                std::fs::read_to_string(&target).expect("read victim"),
                "original"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 10k-scale sizes/timings for the sidecars vs the old
    /// whole-settings position rewrite. Ignored in the normal suite;
    /// run explicitly in release:
    /// `cargo test --release storage::tests::measure_10k_sidecars -- --ignored --exact --nocapture`
    #[test]
    #[ignore = "measurement; run explicitly in release"]
    fn measure_10k_sidecars() {
        const N: usize = 10_000;
        let entries: Vec<TrackCacheEntry> = (0..N)
            .map(|i| {
                let artist = format!("Artist {:03}", i / 50);
                let album = format!("Album {:02}", (i / 10) % 40);
                TrackCacheEntry {
                    path: SharedPath::from(
                        format!(
                            "/home/samyar/Music/{artist}/{album}/{:02} - Song Title Number {i}.mp3",
                            (i % 10) + 1
                        )
                        .as_str(),
                    ),
                    size: 8_000_000,
                    mtime_ns: 1_700_000_000_123_456_789,
                    duration_ms: Some(213_456),
                    title: Some(shared_label(format!("Song Title Number {i}"))),
                    artist: Some(shared_label(artist)),
                    album: Some(album.into_boxed_str()),
                }
            })
            .collect();
        let started = std::time::Instant::now();
        let cache_json = track_cache_json(entries);
        let serialize = started.elapsed();
        let started = std::time::Instant::now();
        let parsed = parse_track_cache(&cache_json);
        let parse = started.elapsed();
        assert_eq!(parsed.len(), N);

        let mut settings = Settings::default();
        settings.playlists.push(Playlist {
            id: "all".to_string(),
            name: "All".to_string(),
            tracks: parsed
                .iter()
                .map(|entry| SavedTrack {
                    path: entry.path.clone(),
                    title: entry.title.clone().expect("title"),
                    artist: entry.artist.clone().expect("artist"),
                })
                .collect(),
        });
        settings.last_track = parsed.first().map(|e| e.path.clone());
        settings.last_queue = parsed.iter().map(|e| e.path.clone()).collect();
        settings.last_queue_base = settings.last_queue.clone();
        let started = std::time::Instant::now();
        let settings_json = serde_json::to_string(&settings).expect("settings json");
        let settings_serialize = started.elapsed();
        let sidecar_json = playback_state_json(&PlaybackState {
            saved_at_ms: 1_700_000_000_000,
            last_track: settings.last_track.clone().expect("last"),
            last_position_seconds: 83.25,
        });
        eprintln!(
            "10k: track-cache.json {} B (serialize {:?}, parse {:?}); \
             settings.json {} B (serialize {:?}); playback-state.json {} B",
            cache_json.len(),
            serialize,
            parse,
            settings_json.len(),
            settings_serialize,
            sidecar_json.len(),
        );
        std::hint::black_box((cache_json, settings_json, sidecar_json));
    }

    #[test]
    fn fuzz_normalize_path_is_idempotent() {
        let mut rng = Fuzz(0x5eed_0012);
        let parts = ["a", "b.mp3", ".", "..", "", "🎵", "sub"];
        for _ in 0..4_000 {
            let mut path = if rng.below(2) == 0 {
                "/".to_string()
            } else {
                String::new()
            };
            for i in 0..rng.below(6) {
                if i > 0 {
                    path.push('/');
                }
                path.push_str(parts[rng.below(parts.len())]);
            }
            let once = normalize_path(std::path::Path::new(&path));
            let twice = normalize_path(&once);
            assert_eq!(once, twice, "normalize_path({path:?})");
            // No interior "." or ".." survives (leading ".." of a
            // relative path is the only allowed parent component).
            let components: Vec<_> = once.components().collect();
            for (i, component) in components.iter().enumerate() {
                match component {
                    std::path::Component::CurDir => {
                        assert_eq!(components.len(), 1, "{path:?} -> {once:?}")
                    }
                    std::path::Component::ParentDir => {
                        assert!(!once.is_absolute());
                        assert!(components[..i]
                            .iter()
                            .all(|c| matches!(c, std::path::Component::ParentDir)));
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn volume_before_mute_round_trips_and_defaults() {
        // Old settings files have no field: unmute falls back to 80.
        let old = parse_settings(r#"{"volume": 0}"#).expect("old settings");
        assert_eq!(old.volume, 0);
        assert_eq!(old.volume_before_mute, 80);
        // New files keep the user's pre-mute level across restarts.
        let new =
            parse_settings(r#"{"volume": 0, "volume_before_mute": 37}"#).expect("new settings");
        assert_eq!(new.volume_before_mute, 37);
        // Corrupt values sanitize instead of sticking unmute at 0.
        let corrupt = parse_settings(r#"{"volume_before_mute": 0}"#).expect("corrupt");
        assert_eq!(corrupt.volume_before_mute, 80);
        let huge = parse_settings(r#"{"volume_before_mute": 9999}"#).expect("huge");
        assert_eq!(huge.volume_before_mute, 100);
    }

    #[test]
    fn settings_migration_spellings_and_string_scalars() {
        // Region/case variants of the enum fields keep the user's
        // choices instead of resetting to English/title/balanced.
        let migrated =
            parse_settings(r#"{"language":"fa-IR","sort":"Artist","auto_strength":" Strong "}"#)
                .expect("migrated enums");
        assert_eq!(migrated.language, "fa");
        assert_eq!(migrated.sort, "artist");
        assert_eq!(migrated.auto_strength, "strong");
        // String-typed scalars (JS-era / hand-edited file) salvage
        // to their values; one wrong-typed field forces this path.
        let strings = parse_settings(
            r#"{"volume":"35","shuffle":"true","repeat":"0","eq_db":["1.5",-2],
                "bass_db":"3","last_position_seconds":"42.5","playlists":"bad"}"#,
        )
        .expect("string scalars");
        assert_eq!(strings.volume, 35);
        assert!(strings.shuffle);
        assert!(!strings.repeat);
        assert_eq!(strings.eq_db[0], 1.5);
        assert_eq!(strings.eq_db[1], -2.0);
        assert_eq!(strings.bass_db, 3.0);
        assert_eq!(strings.last_position_seconds, 0.0); // no last_track
    }
    #[test]
    fn sidecars_reject_sequence_form_and_newer_versions() {
        // Sequence form is not a sidecar, however plausible the
        // fields look in order (same guard as settings).
        assert!(parse_playback_state(r#"[1, 9999999999999, "/m/a.mp3", 42]"#).is_none());
        assert!(parse_playback_state("42").is_none());
        // A newer format version is ignored, not misread.
        assert!(parse_playback_state(
            r#"{"v":2,"saved_at_ms":9999999999999,"last_track":"/m/a.mp3","last_position_seconds":42}"#
        )
        .is_none());
        assert!(parse_playback_state(
            r#"{"v":"2","saved_at_ms":9999999999999,"last_track":"/m/a.mp3","last_position_seconds":42}"#
        )
        .is_none());
        // The current version still parses, with or without `v`.
        assert!(parse_playback_state(
            r#"{"v":1,"saved_at_ms":1000,"last_track":"/m/a.mp3","last_position_seconds":42}"#
        )
        .is_some());
        assert!(parse_playback_state(
            r#"{"saved_at_ms":1000,"last_track":"/m/a.mp3","last_position_seconds":42}"#
        )
        .is_some());
        // Same version gate for the probe cache; the bare-array
        // salvage form keeps working.
        assert!(parse_track_cache(r#"{"v":2,"entries":[]}"#).is_empty());
        assert_eq!(
            parse_track_cache(r#"[{"p":"/m/a.mp3","s":10,"m":5}]"#).len(),
            1
        );
    }
    #[test]
    fn bom_prefixed_files_parse_like_plain_ones() {
        // Notepad's UTF-8 BOM must not reset settings/playlists.
        let settings = parse_settings(
            "\u{feff}{\"volume\":42,\"playlists\":[{\"id\":\"p1\",\"name\":\"Mix\",\"tracks\":[{\"path\":\"/m/a.mp3\",\"title\":\"A\",\"artist\":\"B\"}]}]}",
        )
        .expect("BOM settings parse");
        assert_eq!(settings.volume, 42);
        assert_eq!(settings.playlists.len(), 1);
        assert_eq!(settings.playlists[0].tracks.len(), 1);
        // Same for both sidecars.
        assert!(parse_playback_state(
            "\u{feff}{\"v\":1,\"saved_at_ms\":1000,\"last_track\":\"/m/a.mp3\",\"last_position_seconds\":42}"
        )
        .is_some());
        assert_eq!(
            parse_track_cache(
                "\u{feff}{\"v\":1,\"entries\":[{\"p\":\"/m/a.mp3\",\"s\":10,\"m\":5}]}"
            )
            .len(),
            1
        );
        // A BOM alone is still not a settings file.
        assert!(parse_settings("\u{feff}").is_none());
        assert!(parse_playback_state("\u{feff}42").is_none());
    }
    #[test]
    fn saved_paths_keep_filename_whitespace_but_drop_absolute_padding() {
        // A trailing space is part of the file name Samava saved;
        // trimming on reload pointed the playlist at a different
        // (or missing) file. Padding before an absolute path is a
        // hand-edit artefact and is still salvaged away.
        let settings = parse_settings(
            r#"{"playlists":[{"id":"a","name":"Mix","tracks":[
              {"path":"/m/a.mp3 ","title":"A","artist":"B"},
              {"path":" /m/b.mp3","title":"B","artist":"B"},
              {"path":" song.mp3","title":"C","artist":"B"}]}],
              "favorites":["/m/a.mp3 "]}"#,
        )
        .expect("settings parse");
        let paths: Vec<&str> = settings.playlists[0]
            .tracks
            .iter()
            .map(|track| track.path.to_str().unwrap_or_default())
            .collect();
        assert_eq!(paths[0], "/m/a.mp3 ");
        // Path comparison, not string: normalization rebuilds the
        // spelling with the host separator (`\m\b.mp3` on Windows).
        assert_eq!(
            std::path::Path::new(paths[1]),
            std::path::Path::new("/m/b.mp3")
        );
        assert_eq!(paths[2], " song.mp3");
        assert_eq!(settings.favorites[0].to_str(), Some("/m/a.mp3 "));
    }

    #[test]
    fn windows_settings_path_requires_absolute_appdata() {
        // Absolute (any spelling the host accepts) is honoured.
        let absolute = std::env::temp_dir();
        assert_eq!(
            windows_settings_path(Some(absolute.clone().into_os_string())),
            Some(absolute.join("Samava").join("settings.json"))
        );
        // Relative / empty / missing fall back to ProjectDirs rather
        // than anchoring settings to the launch working directory.
        assert_eq!(
            windows_settings_path(Some(std::ffi::OsString::from("AppData/Roaming"))),
            None
        );
        assert_eq!(windows_settings_path(Some(std::ffi::OsString::new())), None);
        assert_eq!(windows_settings_path(None), None);
    }
}

//! Shared, reference-counted track paths (`Arc<Path>`), interned so
//! every collection that mentions a track — the library row, the
//! path index, queue, queue base, favorites, selection, playlists,
//! probe/cover channels — clones one allocation instead of owning a
//! fresh `PathBuf`/`String` copy of the same ~60-byte path. At 10k
//! tracks those copies were the single largest block of library RAM
//! (see the `measure_10k_library_ram` test in main.rs).
//!
//! Identity semantics follow the filesystem the app runs on:
//!
//! * Windows (NTFS) and macOS (APFS/HFS+) are case-insensitive by
//!   default, so `Music/Song.MP3` and `music/song.mp3` are the same
//!   file there and must be one library track / favorite / playlist
//!   entry, not duplicates that drift apart. Equality and hashing
//!   therefore fold case on those platforms. The stored spelling is
//!   never rewritten — the first spelling seen wins and is what gets
//!   opened and saved.
//! * macOS volumes are also normalization-insensitive, so NFC and
//!   NFD spellings of the same name fold together there too.
//! * Linux filesystems are case- and normalization-sensitive, so
//!   identity is exact there: two files differing only in case stay
//!   two tracks.
//!
//! Folding is deliberately conservative (the safe direction is a
//! missed merge, never merging two different files):
//!
//! * Only valid UTF-8 components fold. A non-UTF-8 name (unpaired
//!   surrogates on Windows, arbitrary bytes on Unix) compares and
//!   hashes exactly, so lossy conversion can never merge distinct
//!   names into one.
//! * Folding is per-character Unicode lowercase with one guard: the
//!   Kelvin sign (U+212A) lowercases to ASCII `k`, but NTFS keeps it
//!   distinct from `k`/`K`, so it is not folded. Pairs like `ß`/`SS`
//!   and `İ`/`i` likewise stay distinct, matching NTFS/APFS.
//! * Verbatim (`\\?\…`) and plain Windows spellings stay distinct:
//!   they can name different things (trailing-dot names, long
//!   paths), so they are never merged.
//!
//! A case-sensitive APFS/NTFS directory can in principle hold two
//! files differing only in case; on Windows/macOS Samava treats them
//! as one track (the first spelling imported). That matches how
//! those systems' own file dialogs and default volumes behave, and
//! it is the behaviour that stops the same song appearing twice
//! when a folder, playlist and favorites spell its path differently.

use std::ffi::OsStr;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Deref;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use unicode_normalization::UnicodeNormalization;

/// The host filesystem treats paths differing only in letter case as
/// the same file (NTFS, default APFS/HFS+).
pub const CASE_INSENSITIVE_FS: bool = cfg!(any(windows, target_os = "macos"));
/// The host filesystem treats canonically-equivalent Unicode
/// spellings (NFC vs NFD) as the same file (APFS/HFS+).
pub const NORMALIZATION_INSENSITIVE_FS: bool = cfg!(target_os = "macos");

/// One interned track path. Cloning is a refcount bump; the path
/// bytes exist once no matter how many collections reference it.
/// Derefs to `Path`, so `file_name()`, `is_file()`, `display()` etc.
/// work exactly as on a `PathBuf`.
#[derive(Clone)]
pub struct SharedPath(Arc<Path>);

impl SharedPath {
    /// Wrap an owned path without copying its bytes
    /// (`PathBuf -> Box<Path> -> Arc<Path>` reuses the allocation,
    /// shrinking it to exact size if it had spare capacity).
    pub fn from_path_buf(path: PathBuf) -> Self {
        SharedPath(Arc::from(path.into_boxed_path()))
    }

    /// The shared empty path (one process-wide allocation), for
    /// default/placeholder values.
    pub fn empty() -> Self {
        use std::sync::OnceLock;
        static EMPTY: OnceLock<SharedPath> = OnceLock::new();
        EMPTY
            .get_or_init(|| SharedPath(Arc::from(Path::new(""))))
            .clone()
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }

    /// True when both handles point at the very same allocation
    /// (the interning invariant), not merely equal spellings.
    pub fn ptr_eq(&self, other: &SharedPath) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Lexically normalized form (`a/./b`, `a/../b` resolved),
    /// sharing this allocation when the spelling is already clean —
    /// the common case, so restore/import keep one allocation per
    /// track instead of normalizing into a fresh copy. Only a path
    /// that actually contains `.`/`..`/empty segments allocates.
    pub fn normalized(&self) -> SharedPath {
        if needs_normalization(self.as_path()) {
            SharedPath::from_path_buf(crate::storage::normalize_path(self.as_path()))
        } else {
            self.clone()
        }
    }

    /// Identity comparison against a borrowed path, using the host
    /// filesystem's case/normalization rules (see module docs).
    pub fn identity_eq_path(&self, other: &Path) -> bool {
        paths_identity_eq(
            self.as_path(),
            other,
            CASE_INSENSITIVE_FS,
            NORMALIZATION_INSENSITIVE_FS,
        )
    }
}

/// One process-wide empty label, so default titles/artists and
/// not-yet-probed albums share a single allocation instead of each
/// owning an empty `Arc<str>`.
pub fn empty_label() -> Arc<str> {
    use std::sync::OnceLock;
    static EMPTY: OnceLock<Arc<str>> = OnceLock::new();
    EMPTY.get_or_init(|| Arc::from("")).clone()
}

/// A shareable track label (title/artist) from an owned string,
/// reusing its allocation; empty labels share the singleton above.
/// Track rows and playlist entries clone these instead of each
/// owning a `String` copy of the same title/artist.
pub fn shared_label(text: String) -> Arc<str> {
    if text.is_empty() {
        empty_label()
    } else {
        Arc::from(text.into_boxed_str())
    }
}

/// True when the raw spelling contains a segment lexical
/// normalization would rewrite: `.`, `..`, or an empty segment
/// (doubled/trailing separators). Non-UTF-8 spellings take the
/// allocating path too (rare, and always correct). A leading root
/// separator is fine; a Windows UNC `\\server\share` prefix is
/// allowed its doubled separator.
fn needs_normalization(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return !path.as_os_str().is_empty();
    };
    if text.is_empty() {
        return false;
    }
    #[cfg(windows)]
    let is_separator = |c: char| c == '/' || c == '\\';
    #[cfg(not(windows))]
    let is_separator = |c: char| c == '/';
    let mut segments = text.split(is_separator).peekable();
    // One leading empty segment is the root separator.
    if segments.peek() == Some(&"") {
        segments.next();
        // Windows UNC / verbatim prefixes start with two separators.
        #[cfg(windows)]
        if segments.peek() == Some(&"") {
            segments.next();
        }
    }
    segments.any(|segment| matches!(segment, "" | "." | ".."))
}

impl Deref for SharedPath {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for SharedPath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Default for SharedPath {
    fn default() -> Self {
        SharedPath::empty()
    }
}

impl fmt::Debug for SharedPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_path(), f)
    }
}

impl fmt::Display for SharedPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.as_path().display(), f)
    }
}

impl From<PathBuf> for SharedPath {
    fn from(path: PathBuf) -> Self {
        SharedPath::from_path_buf(path)
    }
}

impl From<&Path> for SharedPath {
    fn from(path: &Path) -> Self {
        SharedPath(Arc::from(path))
    }
}

impl From<&str> for SharedPath {
    fn from(path: &str) -> Self {
        SharedPath(Arc::from(Path::new(path)))
    }
}

impl From<String> for SharedPath {
    fn from(path: String) -> Self {
        // PathBuf::from(String) reuses the string's allocation.
        SharedPath::from_path_buf(PathBuf::from(path))
    }
}

impl PartialEq for SharedPath {
    fn eq(&self, other: &Self) -> bool {
        // Interned handles usually share the allocation, making the
        // per-frame comparisons (current track, queue scans) O(1).
        self.ptr_eq(other) || self.identity_eq_path(other.as_path())
    }
}

impl Eq for SharedPath {}

impl PartialEq<Path> for SharedPath {
    fn eq(&self, other: &Path) -> bool {
        self.identity_eq_path(other)
    }
}

impl PartialEq<&Path> for SharedPath {
    fn eq(&self, other: &&Path) -> bool {
        self.identity_eq_path(other)
    }
}

impl PartialEq<PathBuf> for SharedPath {
    fn eq(&self, other: &PathBuf) -> bool {
        self.identity_eq_path(other)
    }
}

impl PartialEq<str> for SharedPath {
    fn eq(&self, other: &str) -> bool {
        self.identity_eq_path(Path::new(other))
    }
}

impl PartialEq<&str> for SharedPath {
    fn eq(&self, other: &&str) -> bool {
        self.identity_eq_path(Path::new(other))
    }
}

impl Hash for SharedPath {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_path_identity(
            self.as_path(),
            state,
            CASE_INSENSITIVE_FS,
            NORMALIZATION_INSENSITIVE_FS,
        );
    }
}

// Persisted exactly as the plain path string older versions wrote,
// so settings files stay compatible in both directions. A non-UTF-8
// path saves lossily, as it did when playlists stored `String`s.
impl serde::Serialize for SharedPath {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_path().to_string_lossy())
    }
}

impl<'de> serde::Deserialize<'de> for SharedPath {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(SharedPath::from(text))
    }
}

/// Folded character stream for one path component: NFC first (when
/// the filesystem is normalization-insensitive), then per-character
/// lowercase (when case-insensitive). Allocation-free.
struct FoldedChars<'a> {
    source: FoldSource<'a>,
    pending: Option<std::char::ToLowercase>,
    case_insensitive: bool,
}

enum FoldSource<'a> {
    Plain(std::str::Chars<'a>),
    Nfc(unicode_normalization::Recompositions<std::str::Chars<'a>>),
}

impl Iterator for FoldSource<'_> {
    type Item = char;
    fn next(&mut self) -> Option<char> {
        match self {
            FoldSource::Plain(chars) => chars.next(),
            FoldSource::Nfc(chars) => chars.next(),
        }
    }
}

fn folded_chars(
    text: &str,
    case_insensitive: bool,
    normalization_insensitive: bool,
) -> FoldedChars<'_> {
    FoldedChars {
        source: if normalization_insensitive {
            FoldSource::Nfc(text.chars().nfc())
        } else {
            FoldSource::Plain(text.chars())
        },
        pending: None,
        case_insensitive,
    }
}

impl Iterator for FoldedChars<'_> {
    type Item = char;
    fn next(&mut self) -> Option<char> {
        loop {
            if let Some(pending) = &mut self.pending {
                if let Some(c) = pending.next() {
                    return Some(c);
                }
                self.pending = None;
            }
            let c = self.source.next()?;
            if !self.case_insensitive {
                return Some(c);
            }
            // Kelvin sign lowercases to ASCII 'k' but NTFS keeps it
            // distinct from k/K; never fold it (module docs).
            if c == '\u{212a}' {
                return Some(c);
            }
            self.pending = Some(c.to_lowercase());
        }
    }
}

/// Component identity under explicit filesystem rules (parameters,
/// not just the host `cfg!`, so Windows/macOS behaviour is unit
/// tested on every platform).
fn os_str_identity_eq(
    a: &OsStr,
    b: &OsStr,
    case_insensitive: bool,
    normalization_insensitive: bool,
) -> bool {
    if a == b {
        return true;
    }
    if !case_insensitive && !normalization_insensitive {
        return false;
    }
    match (a.to_str(), b.to_str()) {
        (Some(a), Some(b)) => folded_chars(a, case_insensitive, normalization_insensitive)
            .eq(folded_chars(b, case_insensitive, normalization_insensitive)),
        // Non-UTF-8 names only ever match exactly (checked above):
        // lossy folding could merge two different files.
        _ => false,
    }
}

fn hash_os_str_identity<H: Hasher>(
    value: &OsStr,
    state: &mut H,
    case_insensitive: bool,
    normalization_insensitive: bool,
) {
    if case_insensitive || normalization_insensitive {
        if let Some(text) = value.to_str() {
            state.write_u8(1);
            for c in folded_chars(text, case_insensitive, normalization_insensitive) {
                state.write_u32(c as u32);
            }
            return;
        }
    }
    // Exact branch. Equal paths always take the same branch (a
    // folded-equal pair is UTF-8 on both sides; an exact-equal
    // non-UTF-8 pair is non-UTF-8 on both sides), so hashes of
    // equal paths always agree.
    state.write_u8(0);
    value.hash(state);
}

/// (kind tag, text) for one component. The prefix text (`C:`,
/// `\\server\share`, `\\?\C:`) folds like any other component, so
/// drive-letter case merges while verbatim/plain stay distinct.
fn component_parts(component: Component<'_>) -> (u8, Option<&OsStr>) {
    match component {
        Component::Prefix(prefix) => (0, Some(prefix.as_os_str())),
        Component::RootDir => (1, None),
        Component::CurDir => (2, None),
        Component::ParentDir => (3, None),
        Component::Normal(name) => (4, Some(name)),
    }
}

fn paths_identity_eq(
    a: &Path,
    b: &Path,
    case_insensitive: bool,
    normalization_insensitive: bool,
) -> bool {
    let mut a_components = a.components();
    let mut b_components = b.components();
    loop {
        match (a_components.next(), b_components.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) => {
                let (a_tag, a_text) = component_parts(a);
                let (b_tag, b_text) = component_parts(b);
                if a_tag != b_tag {
                    return false;
                }
                if let (Some(a_text), Some(b_text)) = (a_text, b_text) {
                    if !os_str_identity_eq(
                        a_text,
                        b_text,
                        case_insensitive,
                        normalization_insensitive,
                    ) {
                        return false;
                    }
                }
            }
            _ => return false,
        }
    }
}

fn hash_path_identity<H: Hasher>(
    path: &Path,
    state: &mut H,
    case_insensitive: bool,
    normalization_insensitive: bool,
) {
    for component in path.components() {
        let (tag, text) = component_parts(component);
        state.write_u8(tag);
        if let Some(text) = text {
            hash_os_str_identity(text, state, case_insensitive, normalization_insensitive);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::hash_map::DefaultHasher;
    use std::collections::HashSet;

    fn identity_hash(path: &Path, ci: bool, ni: bool) -> u64 {
        let mut hasher = DefaultHasher::new();
        hash_path_identity(path, &mut hasher, ci, ni);
        hasher.finish()
    }

    #[test]
    fn clones_share_one_allocation() {
        let path = SharedPath::from("/music/Artist/Song.mp3");
        let clone = path.clone();
        assert!(path.ptr_eq(&clone));
        assert_eq!(path.file_name().and_then(|n| n.to_str()), Some("Song.mp3"));
        // A separately built handle with the same spelling is equal
        // but not the same allocation (interning is by construction
        // at the call sites, not magic).
        let rebuilt = SharedPath::from("/music/Artist/Song.mp3");
        assert_eq!(path, rebuilt);
        assert!(!path.ptr_eq(&rebuilt));
        // Empty/default handles share the singleton.
        assert!(SharedPath::default().ptr_eq(&SharedPath::empty()));
        assert!(empty_label().is_empty());
        assert!(Arc::ptr_eq(&empty_label(), &empty_label()));
    }

    #[test]
    fn case_insensitive_identity_windows_macos_rules() {
        // Windows/macOS rules (ci=true): case variants are one file,
        // with agreeing hashes so HashMap/HashSet dedupe them.
        let a = Path::new("/Music/Artist/Song.MP3");
        let b = Path::new("/music/artist/song.mp3");
        assert!(paths_identity_eq(a, b, true, false));
        assert_eq!(identity_hash(a, true, false), identity_hash(b, true, false));
        // Linux rules (ci=false): they are different files.
        assert!(!paths_identity_eq(a, b, false, false));
        // Relative vs absolute and different names never merge.
        assert!(!paths_identity_eq(
            Path::new("music/song.mp3"),
            b,
            true,
            false
        ));
        assert!(!paths_identity_eq(
            Path::new("/music/other.mp3"),
            b,
            true,
            false
        ));
        // Conservative folds: pairs NTFS/APFS keep distinct stay
        // distinct (missed merge, never a wrong merge).
        for (x, y) in [
            ("/music/\u{212a}.mp3", "/music/k.mp3"), // Kelvin vs k
            ("/music/straße.mp3", "/music/STRASSE.mp3"),
            ("/music/İstanbul.mp3", "/music/istanbul.mp3"),
        ] {
            assert!(
                !paths_identity_eq(Path::new(x), Path::new(y), true, false),
                "{x} vs {y}"
            );
        }
        // Non-ASCII case pairs do fold (Cyrillic, Greek, accents).
        assert!(paths_identity_eq(
            Path::new("/Музыка/Песня.MP3"),
            Path::new("/музыка/песня.mp3"),
            true,
            false
        ));
        assert!(paths_identity_eq(
            Path::new("/music/Café.mp3"),
            Path::new("/MUSIC/CAFÉ.MP3"),
            true,
            false
        ));
    }

    #[test]
    fn normalization_insensitive_identity_macos_rules() {
        // NFC "Café" vs NFD "Cafe + combining acute": one file on
        // macOS (ni=true), two possible files elsewhere.
        let nfc = Path::new("/music/Caf\u{00e9}.mp3");
        let nfd = Path::new("/music/Cafe\u{0301}.mp3");
        assert!(paths_identity_eq(nfc, nfd, true, true));
        assert_eq!(
            identity_hash(nfc, true, true),
            identity_hash(nfd, true, true)
        );
        assert!(!paths_identity_eq(nfc, nfd, true, false));
        assert!(!paths_identity_eq(nfc, nfd, false, false));
        // Case + normalization differences together still merge.
        assert!(paths_identity_eq(
            Path::new("/MUSIC/CAFE\u{0301}.MP3"),
            nfc,
            true,
            true
        ));
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_names_only_match_exactly() {
        use std::os::unix::ffi::OsStrExt;
        let a = Path::new(OsStr::from_bytes(b"/music/\xff.mp3"));
        let same = Path::new(OsStr::from_bytes(b"/music/\xff.mp3"));
        let different = Path::new(OsStr::from_bytes(b"/music/\xfe.mp3"));
        // Even under case-insensitive rules, invalid UTF-8 must not
        // lossy-fold into a different name.
        assert!(paths_identity_eq(a, same, true, true));
        assert_eq!(
            identity_hash(a, true, true),
            identity_hash(same, true, true)
        );
        assert!(!paths_identity_eq(a, different, true, true));
        assert!(!paths_identity_eq(
            a,
            Path::new("/music/\u{fffd}.mp3"),
            true,
            true
        ));
    }

    #[test]
    fn normalized_shares_clean_spellings_and_fixes_dirty_ones() {
        let clean = SharedPath::from("/music/Artist/Song.mp3");
        assert!(clean.normalized().ptr_eq(&clean));
        let dirty = SharedPath::from("/music/./Artist/../Artist/Song.mp3");
        assert_eq!(
            dirty.normalized().as_path(),
            Path::new("/music/Artist/Song.mp3")
        );
        assert_eq!(
            SharedPath::from("/music//Song.mp3").normalized().as_path(),
            Path::new("/music/Song.mp3")
        );
        assert_eq!(
            SharedPath::from("relative/./Song.mp3")
                .normalized()
                .as_path(),
            Path::new("relative/Song.mp3")
        );
        // Identity alone does not resolve `..` (normalization does);
        // stored paths are normalized at entry so this never splits
        // one track into two.
        assert_ne!(
            SharedPath::from("/music/../music/Song.mp3"),
            SharedPath::from("/music/Song.mp3")
        );
    }

    #[test]
    fn hash_set_dedupes_exact_duplicates_on_this_platform() {
        let mut set: HashSet<SharedPath> = HashSet::new();
        assert!(set.insert(SharedPath::from("/music/Song.mp3")));
        assert!(!set.insert(SharedPath::from("/music/Song.mp3")));
        assert_eq!(set.len(), 1);
        // Case variants: one entry on Windows/macOS, two on Linux.
        set.insert(SharedPath::from("/MUSIC/SONG.MP3"));
        assert_eq!(set.len(), if CASE_INSENSITIVE_FS { 1 } else { 2 });
    }

    #[test]
    fn serde_round_trips_as_plain_string() {
        let path = SharedPath::from("/music/مرغ سحر.flac");
        let json = serde_json::to_string(&path).expect("serialize");
        assert_eq!(json, "\"/music/مرغ سحر.flac\"");
        let back: SharedPath = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, path);
        // Wrong-typed values fail cleanly for the salvage parser.
        assert!(serde_json::from_str::<SharedPath>("42").is_err());
    }
}
